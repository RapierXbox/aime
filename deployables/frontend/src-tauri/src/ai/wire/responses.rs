//! Responses api of OpenAI, with a key or with the ChatGPT subscription of the user
//! (https://developers.openai.com/siwc, "plan usage")

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use super::{
    error_message, from_status, joined, parse, send, str_of, Block, Call, Delta, Events, Out,
    Request, Result, Turn, UserBlock,
};
use crate::ai::{chat::Effort, provider::Model, AiError};

pub const URL: &str = "https://api.openai.com/v1";
/// Calls paid by a subscription have to bring their tools in a namespace
const NAMESPACE: &str = "mail";

pub async fn models(http: &Client, url: &str, key: &str, plan: bool) -> Result<Vec<Model>> {
    let request = http.get(format!("{url}/models")).bearer_auth(key);
    let body: Value = send(request)
        .await?
        .json()
        .await
        .map_err(|_| AiError::BadAnswer)?;
    let listed = body
        .get(if plan { "models" } else { "data" })
        .and_then(Value::as_array);
    let listed = listed.ok_or(AiError::BadAnswer)?;
    if plan {
        return Ok(listed.iter().filter_map(plan_model).collect());
    }
    let mut models: Vec<_> = listed
        .iter()
        .filter_map(|it| Some((it.get("created")?.as_u64()?, key_model(it)?)))
        .collect();
    models.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(models.into_iter().map(|(_, model)| model).collect())
}

fn effort_of(name: &str) -> Option<Effort> {
    Some(match name {
        "none" => Effort::Off,
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::XHigh,
        "max" => Effort::Max,
        _ => return None,
    })
}

fn plan_model(it: &Value) -> Option<Model> {
    let id = str_of(it, "slug");
    if id.is_empty() || str_of(it, "visibility") != "list" {
        return None;
    }
    let levels = it
        .get("supported_reasoning_levels")
        .and_then(Value::as_array);
    Some(Model {
        id: id.to_owned(),
        name: match str_of(it, "display_name") {
            "" => id.to_owned(),
            name => name.to_owned(),
        },
        tools: true,
        efforts: levels
            .into_iter()
            .flatten()
            .filter_map(|it| effort_of(str_of(it, "effort")))
            .collect(),
    })
}

/// The list says nothing about what a model can do, only its name does
fn key_model(it: &Value) -> Option<Model> {
    let id = str_of(it, "id");
    let reasons = id.starts_with("gpt-5")
        || id.starts_with("gpt-6")
        || id.starts_with('o') && id[1..].starts_with(|c: char| c.is_ascii_digit());
    let other = [
        "audio",
        "realtime",
        "image",
        "tts",
        "transcribe",
        "search",
        "instruct",
        "embedding",
    ];
    if !(reasons || id.starts_with("gpt-4")) || other.iter().any(|it| id.contains(it)) {
        return None;
    }
    Some(Model {
        id: id.to_owned(),
        name: id.replacen("gpt-", "GPT-", 1),
        tools: true,
        efforts: match reasons {
            true => vec![Effort::Low, Effort::Medium, Effort::High],
            false => vec![],
        },
    })
}

pub async fn chat(
    http: &Client,
    url: &str,
    key: &str,
    plan: bool,
    request: &Request<'_>,
    out: &mut Out<'_>,
) -> Result<()> {
    let post = http
        .post(format!("{url}/responses"))
        .bearer_auth(key)
        .json(&body(request, plan));
    read(
        Events::new(send(post).await.map_err(|e| of_plan(e, plan))?),
        out,
    )
    .await
    .map_err(|e| of_plan(e, plan))
}

/// What went wrong with the subscription is only told by the code
fn of_plan(error: AiError, plan: bool) -> AiError {
    match error {
        AiError::KeyRefused if plan => AiError::LoggedOut,
        AiError::RateLimited { .. } if plan => AiError::PlanUsedUp,
        AiError::Provider { ref message, .. } if message.contains("user_not_eligible") => {
            AiError::PlanNotEligible
        }
        error => error,
    }
}

fn body(request: &Request<'_>, plan: bool) -> Value {
    let mut body = json!({
        "model": request.model,
        "instructions": request.system,
        "input": request.turns.iter().flat_map(|turn| items(turn, plan)).collect::<Vec<_>>(),
        // nothing stays at the provider, so what the model thought is sent back encrypted
        "store": false,
        "stream": true,
    });
    // models that do not think refuse this
    if !request.model.starts_with("gpt-4") {
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    if !request.tools.is_empty() {
        let tools: Vec<_> = request
            .tools
            .iter()
            .map(|it| {
                json!({
                    "type": "function",
                    "name": it.name,
                    "description": it.description,
                    "parameters": it.schema,
                    // optional fields are not possible with it
                    "strict": false,
                })
            })
            .collect();
        body["tools"] = match plan {
            true => {
                json!([{ "type": "namespace", "name": NAMESPACE, "description": "The mail of the user", "tools": tools }])
            }
            false => tools.into(),
        };
    }
    if let Some(effort) = request.effort {
        let effort = match effort {
            Effort::Off => "none",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        };
        body["reasoning"] = json!({ "effort": effort, "summary": "auto" });
    }
    body
}

fn items(turn: &Turn, plan: bool) -> Vec<Value> {
    match turn {
        Turn::User(blocks) => {
            let results = blocks.iter().filter_map(|it| match it {
                UserBlock::Result(it) => Some(json!({
                    "type": "function_call_output",
                    "call_id": it.id,
                    "output": it.content,
                })),
                UserBlock::Text(_) => None,
            });
            let text = joined(blocks.iter().filter_map(|it| match it {
                UserBlock::Text(text) => Some(text),
                UserBlock::Result(_) => None,
            }));
            let text = (!text.is_empty()).then(|| json!({ "role": "user", "content": text }));
            results.chain(text).collect()
        }
        Turn::Assistant(blocks) => blocks
            .iter()
            .filter_map(|it| match it {
                Block::Text { text, replay } => {
                    let mut item = json!({ "role": "assistant", "content": text });
                    if let Some(phase) = replay {
                        item["phase"] = phase.as_str().into();
                    }
                    Some(item)
                }
                Block::Thinking { replay, .. } => serde_json::from_str(replay.as_ref()?).ok(),
                Block::Call(call) => {
                    let mut item = json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": call.object().to_string(),
                    });
                    if plan {
                        item["namespace"] = NAMESPACE.into();
                    }
                    Some(item)
                }
            })
            .collect(),
    }
}

async fn read(mut events: Events, out: &mut Out<'_>) -> Result<()> {
    while let Some((_, data)) = events.next().await? {
        if data.trim() == "[DONE]" {
            break;
        }
        let event = parse(&data)?;
        match str_of(&event, "type") {
            "response.output_text.delta" | "response.refusal.delta" => {
                out(Delta::Text(str_of(&event, "delta").to_owned()))
            }
            "response.reasoning_summary_text.delta" => {
                out(Delta::Thinking(str_of(&event, "delta").to_owned()))
            }
            "response.reasoning_summary_part.added"
                if event["summary_index"].as_u64() > Some(0) =>
            {
                out(Delta::Thinking("\n\n".into()))
            }
            "response.output_item.added" if str_of(&event["item"], "type") == "function_call" => {
                out(Delta::CallStarted {
                    id: str_of(&event["item"], "call_id").to_owned(),
                    name: str_of(&event["item"], "name").to_owned(),
                })
            }
            "response.output_item.done" => {
                let item = &event["item"];
                match str_of(item, "type") {
                    "reasoning" => out(Delta::Thought {
                        replay: Some(reasoning(item)),
                    }),
                    // a comment on the work or the answer, models get worse when they cannot tell
                    "message" => {
                        if let Some(phase) = item.get("phase").and_then(Value::as_str) {
                            out(Delta::TextDone {
                                replay: phase.to_owned(),
                            });
                        }
                    }
                    "function_call" => out(Delta::Call(Call {
                        id: str_of(item, "call_id").to_owned(),
                        name: str_of(item, "name").to_owned(),
                        input: match str_of(item, "arguments").trim() {
                            "" => "{}".into(),
                            input => input.to_owned(),
                        },
                        replay: None,
                    })),
                    _ => {}
                }
            }
            "response.completed" => return Ok(()),
            "response.incomplete" => {
                return Err(
                    match event
                        .pointer("/response/incomplete_details/reason")
                        .and_then(Value::as_str)
                    {
                        Some("content_filter") => AiError::Declined,
                        _ => AiError::CutOff,
                    },
                )
            }
            "response.failed" => return Err(failed(event.pointer("/response").unwrap_or(&event))),
            "error" => return Err(failed(&event)),
            _ => {}
        }
    }
    Err(AiError::Unreachable)
}

/// Items without an id are not looked up at the provider, where nothing is stored
fn reasoning(item: &Value) -> String {
    json!({
        "type": "reasoning",
        "summary": item.get("summary").cloned().unwrap_or_else(|| json!([])),
        "encrypted_content": item["encrypted_content"],
    })
    .to_string()
}

fn failed(response: &Value) -> AiError {
    let error = response
        .get("error")
        .filter(|it| it.is_object())
        .unwrap_or(response);
    let code = str_of(error, "code");
    let status = match code {
        "context_length_exceeded" => return AiError::ContextFull,
        "insufficient_quota" => return AiError::OutOfCredits,
        "server_is_overloaded" | "slow_down" => StatusCode::SERVICE_UNAVAILABLE,
        _ if code.contains("usage_limit") || code.contains("rate_limit") => {
            StatusCode::TOO_MANY_REQUESTS
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    from_status(status, error_message(&error.to_string()), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::wire::tests::{answer, collect, conversation, sse};

    #[test]
    fn a_conversation_with_tools_goes_out_as_items() {
        let thought = json!({ "type": "reasoning", "summary": [], "encrypted_content": "e" });
        let request = conversation(Some(Effort::High), Some(thought.to_string()));
        let with_key = body(&request, false);
        assert_eq!(with_key["store"], false);
        assert_eq!(with_key["tools"][0]["name"], "read_mail");
        assert_eq!(
            with_key["input"],
            json!([
                { "role": "user", "content": "Read it" },
                thought,
                { "role": "assistant", "content": "Let me look." },
                { "type": "function_call", "call_id": "c1", "name": "read_mail", "arguments": "{\"ids\":[\"m1\"]}" },
                { "type": "function_call", "call_id": "c2", "name": "read_mail", "arguments": "{\"INVALID_JSON\":\"{\"}" },
                { "type": "function_call_output", "call_id": "c1", "output": "Hi" },
                { "type": "function_call_output", "call_id": "c2", "output": "bad" },
                { "role": "user", "content": "Go on" },
            ])
        );
        let plan = body(&request, true);
        assert_eq!(plan["tools"][0]["type"], "namespace");
        assert_eq!(plan["tools"][0]["tools"][0]["name"], "read_mail");
        assert_eq!(plan["input"][3]["namespace"], NAMESPACE);
    }

    #[tokio::test]
    async fn thinking_text_and_calls_are_read_in_order() {
        let item =
            json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "e" });
        let call = json!({ "type": "function_call", "id": "fc_1", "call_id": "a", "name": "x", "arguments": "{\"a\":1}" });
        let body = sse(&[
            json!({ "type": "response.created" }),
            json!({ "type": "response.reasoning_summary_text.delta", "delta": "hm" }),
            json!({ "type": "response.output_item.done", "item": item }),
            json!({ "type": "response.output_text.delta", "delta": "Hi" }),
            json!({ "type": "response.output_item.done", "item": { "type": "message", "phase": "commentary" } }),
            json!({ "type": "response.output_item.added", "item": { "type": "function_call", "call_id": "a", "name": "x" } }),
            json!({ "type": "response.output_item.done", "item": call }),
            json!({ "type": "response.completed", "response": {} }),
        ]);
        let (stop, deltas) = collect(answer(body).await, read).await;
        assert_eq!(stop, Ok(()));
        let replay =
            json!({ "type": "reasoning", "summary": [], "encrypted_content": "e" }).to_string();
        assert_eq!(
            deltas,
            [
                Delta::Thinking("hm".into()),
                Delta::Thought {
                    replay: Some(replay)
                },
                Delta::Text("Hi".into()),
                Delta::TextDone {
                    replay: "commentary".into()
                },
                Delta::CallStarted {
                    id: "a".into(),
                    name: "x".into()
                },
                Delta::Call(Call {
                    id: "a".into(),
                    name: "x".into(),
                    input: "{\"a\":1}".into(),
                    replay: None
                }),
            ]
        );
    }

    #[tokio::test]
    async fn only_a_completed_answer_is_finished() {
        let text = json!({ "type": "response.output_text.delta", "delta": "Hi" });
        assert_eq!(
            collect(answer(sse(&[text])).await, read).await.0,
            Err(AiError::Unreachable)
        );
        let failed = |code: &str| json!({ "type": "response.failed", "response": { "error": { "code": code, "message": "x" } } });
        for (event, error) in [
            (failed("context_length_exceeded"), AiError::ContextFull),
            (failed("insufficient_quota"), AiError::OutOfCredits),
            (
                failed("subscription_sharing_usage_limit_exceeded"),
                AiError::RateLimited {
                    retry_after_secs: None,
                },
            ),
            (
                json!({ "type": "response.incomplete", "response": {} }),
                AiError::CutOff,
            ),
        ] {
            assert_eq!(
                collect(answer(sse(&[event])).await, read).await.0,
                Err(error)
            );
        }
        let limited = AiError::RateLimited {
            retry_after_secs: None,
        };
        assert_eq!(of_plan(limited, true), AiError::PlanUsedUp);
    }

    #[test]
    fn only_models_that_chat_are_listed() {
        let listed = |id: &str| key_model(&json!({ "id": id })).is_some();
        assert!(listed("gpt-6.1-sol") && listed("o4-mini") && listed("gpt-4.1"));
        assert!(
            !listed("gpt-4o-realtime-preview") && !listed("omni-moderation-latest") && !listed("o")
        );
        let hidden = json!({ "slug": "x", "visibility": "hide" });
        assert_eq!(plan_model(&hidden), None);
        let shown = json!({
            "slug": "gpt-6.1-sol", "display_name": "GPT-6.1 Sol", "visibility": "list",
            "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "new" }]
        });
        assert_eq!(plan_model(&shown).unwrap().efforts, [Effort::Low]);
    }
}
