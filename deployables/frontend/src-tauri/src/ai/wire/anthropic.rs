//! Messages api of Anthropic

use std::collections::HashMap;

use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::{
    from_status, input_schemas, parse, send, str_of, Block, Call, Delta, Events, Out, Request,
    Result, Turn, UserBlock,
};
use crate::ai::{chat::Effort, provider::Model, AiError};

pub const URL: &str = "https://api.anthropic.com";
const VERSION: &str = "2026-10-21";
/// All models of the api can write this much
const MAX_TOKENS: u32 = 32_000;

pub async fn models(http: &Client, url: &str, key: &str) -> Result<Vec<Model>> {
    #[derive(Deserialize)]
    struct Page {
        data: Vec<Value>,
    }

    let request = http
        .get(format!("{url}/v1/models?limit=1000"))
        .header("x-api-key", key)
        .header("anthropic-version", VERSION);
    let page: Page = send(request)
        .await?
        .json()
        .await
        .map_err(|_| AiError::BadAnswer)?;
    Ok(page.data.iter().map(model).collect())
}

fn model(it: &Value) -> Model {
    let id = str_of(it, "id");
    let name = match str_of(it, "display_name") {
        "" => id,
        name => name,
    };
    let supported = |path: &str| it.pointer(path) == Some(&Value::Bool(true));
    // older models take a token budget instead, those just answer
    let adaptive = supported("/capabilities/thinking/types/adaptive/supported");
    let efforts = [
        ("low", Effort::Low),
        ("medium", Effort::Medium),
        ("high", Effort::High),
        ("xhigh", Effort::XHigh),
        ("max", Effort::Max),
    ];
    Model {
        id: id.to_owned(),
        name: name.strip_prefix("Claude ").unwrap_or(name).to_owned(),
        tools: true,
        efforts: efforts
            .into_iter()
            .filter(|(level, _)| {
                adaptive && supported(&format!("/capabilities/effort/{level}/supported"))
            })
            .map(|(_, effort)| effort)
            .collect(),
    }
}

pub async fn chat(
    http: &Client,
    url: &str,
    key: &str,
    request: &Request<'_>,
    out: &mut Out<'_>,
) -> Result<()> {
    let post = |body: &Value| {
        send(
            http.post(format!("{url}/v1/messages"))
                .header("x-api-key", key)
                .header("anthropic-version", VERSION)
                .json(body),
        )
    };
    let mut body = body(request);
    let response = match post(&body).await {
        // The system text or a tool changed since then, for example with an update of the app while
        // something waited for the user. The model has to think again.
        Err(AiError::Provider { message, .. }) if message.contains(OTHER_CONVERSATION) => {
            forget_thoughts(&mut body);
            post(&body).await?
        }
        response => response?,
    };
    read(Events::new(response), out).await
}

/// https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/fix-bound-to-a-different-conversation
const OTHER_CONVERSATION: &str = "bound to a different conversation";

fn forget_thoughts(body: &mut Value) {
    for message in body["messages"].as_array_mut().into_iter().flatten() {
        if let Some(content) = message["content"].as_array_mut() {
            content.retain(|it| it["type"] != "thinking" && it["type"] != "redacted_thinking");
        }
    }
}

fn body(request: &Request<'_>) -> Value {
    let mut body = json!({
        "model": request.model,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        // the next step of an agent repeats all of this one
        "cache_control": { "type": "ephemeral" },
        "system": request.system,
        "messages": request.turns.iter().map(message).collect::<Vec<_>>(),
    });
    if !request.tools.is_empty() {
        body["tools"] = input_schemas(request.tools);
    }
    let effort = match request.effort {
        None | Some(Effort::Off) => return body,
        Some(Effort::Low) => "low",
        Some(Effort::Medium) => "medium",
        Some(Effort::High) => "high",
        Some(Effort::XHigh) => "xhigh",
        Some(Effort::Max) => "max",
    };
    body["output_config"] = json!({ "effort": effort });
    body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
    body
}

fn message(turn: &Turn) -> Value {
    match turn {
        Turn::User(blocks) => {
            let content: Vec<_> = blocks
                .iter()
                .map(|it| match it {
                    UserBlock::Text(text) => json!({ "type": "text", "text": text }),
                    UserBlock::Result(it) => json!({
                        "type": "tool_result",
                        "tool_use_id": it.id,
                        "content": it.content,
                        "is_error": it.is_error,
                    }),
                })
                .collect();
            json!({ "role": "user", "content": content })
        }
        Turn::Assistant(blocks) => {
            let content: Vec<_> = blocks
                .iter()
                .filter_map(|it| match it {
                    Block::Text { text, .. } => Some(json!({ "type": "text", "text": text })),
                    // the whole block as it came, the api checks that nothing about it changed
                    Block::Thinking { replay, .. } => serde_json::from_str(replay.as_ref()?).ok(),
                    Block::Call(call) => Some(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": call.object(),
                    })),
                })
                .collect();
            json!({ "role": "assistant", "content": content })
        }
    }
}

async fn read(mut events: Events, out: &mut Out<'_>) -> Result<()> {
    // blocks that are still written, by their index
    let mut open: HashMap<u64, Value> = HashMap::new();
    let mut inputs: HashMap<u64, String> = HashMap::new();
    let mut stop = None;

    while let Some((_, data)) = events.next().await? {
        let event = parse(&data)?;
        let index = event
            .get("index")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        match str_of(&event, "type") {
            "content_block_start" => {
                let block = event.get("content_block").cloned().unwrap_or(Value::Null);
                if str_of(&block, "type") == "tool_use" {
                    out(Delta::CallStarted {
                        id: str_of(&block, "id").to_owned(),
                        name: str_of(&block, "name").to_owned(),
                    });
                }
                open.insert(index, block);
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                match str_of(delta, "type") {
                    "text_delta" => out(Delta::Text(str_of(delta, "text").to_owned())),
                    "thinking_delta" => {
                        let text = str_of(delta, "thinking");
                        append(open.get_mut(&index), "thinking", text);
                        out(Delta::Thinking(text.to_owned()));
                    }
                    "signature_delta" => append(
                        open.get_mut(&index),
                        "signature",
                        str_of(delta, "signature"),
                    ),
                    "input_json_delta" => inputs
                        .entry(index)
                        .or_default()
                        .push_str(str_of(delta, "partial_json")),
                    _ => {}
                }
            }
            "content_block_stop" => {
                let Some(block) = open.remove(&index) else {
                    continue;
                };
                match str_of(&block, "type") {
                    "thinking" | "redacted_thinking" => out(Delta::Thought {
                        replay: Some(block.to_string()),
                    }),
                    "tool_use" => {
                        let input = inputs.remove(&index).filter(|it| !it.trim().is_empty());
                        out(Delta::Call(Call {
                            id: str_of(&block, "id").to_owned(),
                            name: str_of(&block, "name").to_owned(),
                            input: input.unwrap_or_else(|| "{}".into()),
                            replay: None,
                        }));
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(reason) = event.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    stop = Some(reason.to_owned());
                }
            }
            "message_stop" => break,
            "error" => return Err(stream_error(&event)),
            _ => {}
        }
    }

    // without a reason the connection just ended
    match stop.as_deref() {
        Some("end_turn" | "stop_sequence" | "tool_use") => Ok(()),
        Some("max_tokens") => Err(AiError::CutOff),
        Some("model_context_window_exceeded") => Err(AiError::ContextFull),
        Some("refusal") => Err(AiError::Declined),
        Some(_) => Err(AiError::BadAnswer),
        None => Err(AiError::Unreachable),
    }
}

fn append(block: Option<&mut Value>, key: &str, text: &str) {
    let Some(block) = block.and_then(Value::as_object_mut) else {
        return;
    };
    let old = Map::get(block, key)
        .and_then(Value::as_str)
        .unwrap_or_default();
    let new = format!("{old}{text}");
    block.insert(key.to_owned(), new.into());
}

/// The status was 200 already, so the type has to do
fn stream_error(event: &Value) -> AiError {
    let error = &event["error"];
    let status = match str_of(error, "type") {
        "overloaded_error" => StatusCode::SERVICE_UNAVAILABLE,
        "rate_limit_error" => StatusCode::TOO_MANY_REQUESTS,
        "authentication_error" => StatusCode::UNAUTHORIZED,
        "invalid_request_error" => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    from_status(status, super::short(str_of(error, "message")), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::wire::tests::{answer, collect, conversation, sse};

    #[test]
    fn efforts_come_from_the_capabilities() {
        let listed = json!({
            "id": "claude-opus-4-8", "display_name": "Claude Opus 4.8", "max_input_tokens": 1000000,
            "capabilities": {
                "thinking": { "types": { "adaptive": { "supported": true } } },
                "effort": { "low": { "supported": true }, "max": { "supported": true }, "xhigh": { "supported": false } }
            }
        });
        let it = model(&listed);
        assert_eq!(it.name, "Opus 4.8");
        assert_eq!(it.efforts, [Effort::Low, Effort::Max]);
        assert_eq!(model(&json!({ "id": "claude-haiku-4-5" })).efforts, []);
    }

    #[test]
    fn a_conversation_with_tools_goes_out_as_blocks() {
        let thinking = json!({ "type": "thinking", "thinking": "hm", "signature": "s" });
        let body = body(&conversation(
            Some(Effort::High),
            Some(thinking.to_string()),
        ));
        assert_eq!(body["output_config"]["effort"], "high");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(
            body["messages"][1]["content"],
            json!([
                thinking,
                { "type": "text", "text": "Let me look." },
                { "type": "tool_use", "id": "c1", "name": "read_mail", "input": { "ids": ["m1"] } },
                { "type": "tool_use", "id": "c2", "name": "read_mail", "input": { "INVALID_JSON": "{" } },
            ])
        );
        assert_eq!(
            body["messages"][2]["content"],
            json!([
                { "type": "tool_result", "tool_use_id": "c1", "content": "Hi", "is_error": false },
                { "type": "tool_result", "tool_use_id": "c2", "content": "bad", "is_error": true },
                { "type": "text", "text": "Go on" },
            ])
        );
        // haiku 4.5 knows neither
        let plain = super::body(&conversation(None, None));
        assert!(plain.get("thinking").is_none() && plain.get("output_config").is_none());
    }

    #[tokio::test]
    async fn thinking_text_and_calls_are_read_in_order() {
        let body = sse(&[
            json!({ "type": "message_start", "message": {} }),
            json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "", "signature": "" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "hm" } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "signature_delta", "signature": "sig" } }),
            json!({ "type": "content_block_stop", "index": 0 }),
            json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": "" } }),
            json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": "Hé" } }),
            json!({ "type": "content_block_stop", "index": 1 }),
            json!({ "type": "content_block_start", "index": 2, "content_block": { "type": "tool_use", "id": "a", "name": "x", "input": {} } }),
            json!({ "type": "content_block_delta", "index": 2, "delta": { "type": "input_json_delta", "partial_json": "{\"a\"" } }),
            json!({ "type": "content_block_delta", "index": 2, "delta": { "type": "input_json_delta", "partial_json": ":1}" } }),
            json!({ "type": "content_block_stop", "index": 2 }),
            json!({ "type": "content_block_start", "index": 3, "content_block": { "type": "tool_use", "id": "b", "name": "y", "input": {} } }),
            json!({ "type": "content_block_stop", "index": 3 }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } }),
            json!({ "type": "message_stop" }),
        ]);
        let (stop, deltas) = collect(answer(body).await, read).await;
        assert_eq!(stop, Ok(()));
        let call = |id: &str, name: &str, input: &str| {
            Delta::Call(Call {
                id: id.into(),
                name: name.into(),
                input: input.into(),
                replay: None,
            })
        };
        let started = |id: &str, name: &str| Delta::CallStarted {
            id: id.into(),
            name: name.into(),
        };
        let replay =
            json!({ "type": "thinking", "thinking": "hm", "signature": "sig" }).to_string();
        assert_eq!(
            deltas,
            [
                Delta::Thinking("hm".into()),
                Delta::Thought {
                    replay: Some(replay)
                },
                Delta::Text("Hé".into()),
                started("a", "x"),
                call("a", "x", "{\"a\":1}"),
                started("b", "y"),
                call("b", "y", "{}"),
            ]
        );
    }

    #[tokio::test]
    async fn an_answer_that_just_ends_is_not_finished() {
        let text = json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Hi" } });
        let (stop, _) = collect(answer(sse(&[text])).await, read).await;
        assert_eq!(stop, Err(AiError::Unreachable));
        for (reason, error) in [
            ("max_tokens", AiError::CutOff),
            ("refusal", AiError::Declined),
            ("model_context_window_exceeded", AiError::ContextFull),
        ] {
            let end = json!({ "type": "message_delta", "delta": { "stop_reason": reason } });
            assert_eq!(collect(answer(sse(&[end])).await, read).await.0, Err(error));
        }
        let overloaded =
            json!({ "type": "error", "error": { "type": "overloaded_error", "message": "x" } });
        assert_eq!(
            collect(answer(sse(&[overloaded])).await, read).await.0,
            Err(AiError::Busy)
        );
    }

    #[tokio::test]
    async fn thoughts_of_another_conversation_are_left_out() {
        use axum::{routing::post, Json, Router};
        let answer = |Json(body): Json<Value>| async move {
            if body.to_string().contains("\"thinking\":\"hm\"") {
                let message = "messages.1.content.0: Invalid `signature` in `thinking` block. The block is bound to a different conversation.";
                let error = json!({ "type": "error", "error": { "type": "invalid_request_error", "message": message } });
                return (StatusCode::BAD_REQUEST, error.to_string());
            }
            let text = json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Hi" } });
            let end = json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" } });
            (StatusCode::OK, sse(&[text, end]))
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/v1/messages", post(answer));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let thought = json!({ "type": "thinking", "thinking": "hm", "signature": "s" });
        let request = conversation(Some(Effort::High), Some(thought.to_string()));
        let mut said = vec![];
        let mut out = |it| said.push(it);
        let stop = chat(&Client::new(), &url, "key", &request, &mut out).await;
        assert_eq!(stop, Ok(()));
        assert_eq!(said, [Delta::Text("Hi".into())]);
    }
}
