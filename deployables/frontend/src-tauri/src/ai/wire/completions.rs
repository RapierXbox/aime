//! Chat completions api of OpenAI, spoken by Google, LiteRT-LM and about every other server

use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};

use super::{
    error_message, from_status, functions, joined, parse, send, str_of, Block, Call, Delta, Events,
    Out, Request, Result, Turn, UserBlock,
};
use crate::ai::{
    chat::Effort,
    provider::{Model, ProviderKind},
    AiError,
};

pub const GOOGLE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

fn with_key(request: RequestBuilder, key: Option<&str>) -> RequestBuilder {
    match key {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

pub async fn models(
    http: &Client,
    kind: ProviderKind,
    url: &str,
    key: Option<&str>,
) -> Result<Vec<Model>> {
    let request = with_key(http.get(format!("{url}/models")), key);
    let body: Value = send(request)
        .await?
        .json()
        .await
        .map_err(|_| AiError::BadAnswer)?;
    let listed = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or(AiError::BadAnswer)?;
    Ok(listed.iter().filter_map(|it| model(kind, it)).collect())
}

fn model(kind: ProviderKind, it: &Value) -> Option<Model> {
    let id = str_of(it, "id");
    let id = id.strip_prefix("models/").unwrap_or(id);
    let google = kind == ProviderKind::Google;
    // the list has everything Google serves, also what cannot chat
    let other = [
        "embedding",
        "tts",
        "image",
        "live",
        "audio",
        "veo",
        "computer-use",
        "robotics",
    ];
    if id.is_empty()
        || google && (!id.starts_with("gemini-") || other.iter().any(|it| id.contains(it)))
    {
        return None;
    }
    let name = ["display_name", "name"]
        .into_iter()
        .map(|key| str_of(it, key))
        .find(|it| !it.is_empty());
    Some(Model {
        id: id.to_owned(),
        name: name.unwrap_or(id).to_owned(),
        tools: true,
        efforts: vec![Effort::Low, Effort::Medium, Effort::High],
    })
}

pub async fn chat(
    http: &Client,
    url: &str,
    key: Option<&str>,
    request: &Request<'_>,
    out: &mut Out<'_>,
) -> Result<()> {
    let post = with_key(http.post(format!("{url}/chat/completions")), key)
        .json(&body(request, url == GOOGLE_URL));
    read(Events::new(send(post).await?), out).await
}

fn body(request: &Request<'_>, google: bool) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": request.system })];
    for turn in &request.turns {
        match turn {
            Turn::User(blocks) => messages.extend(user(blocks)),
            Turn::Assistant(blocks) => messages.push(assistant(blocks, google)),
        }
    }
    let mut body = json!({ "model": request.model, "stream": true, "messages": messages });
    if !request.tools.is_empty() {
        body["tools"] = functions(request.tools);
    }
    if let Some(effort) = request.effort {
        body["reasoning_effort"] = match effort {
            Effort::Off => "none",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh | Effort::Max => "xhigh",
        }
        .into();
    }
    body
}

/// One message per result, then the text
fn user(blocks: &[UserBlock]) -> Vec<Value> {
    let results = blocks.iter().filter_map(|it| match it {
        UserBlock::Result(it) => Some(json!({
            "role": "tool",
            "tool_call_id": it.id,
            "content": it.content,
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

fn assistant(blocks: &[Block], google: bool) -> Value {
    let text = joined(blocks.iter().filter_map(|it| match it {
        Block::Text { text, .. } => Some(text),
        _ => None,
    }));
    let mut calls: Vec<_> = blocks
        .iter()
        .filter_map(|it| match it {
            Block::Call(call) => Some(call),
            _ => None,
        })
        .map(|call| {
            let mut sent = json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.object().to_string() },
            });
            if let Some(extra) = call
                .replay
                .as_ref()
                .and_then(|it| serde_json::from_str::<Value>(it).ok())
            {
                sent["extra_content"] = extra;
            }
            sent
        })
        .collect();

    // google refuses calls without the signature it put there, calls of other models have none
    if google && !calls.is_empty() && calls.iter().all(|it| it.get("extra_content").is_none()) {
        let skip = json!({ "google": { "thought_signature": "skip_thought_signature_validator" } });
        calls[0]["extra_content"] = skip;
    }

    let mut message = json!({ "role": "assistant", "content": text });
    if !calls.is_empty() {
        if text.is_empty() {
            message["content"] = Value::Null;
        }
        message["tool_calls"] = calls.into();
    }
    // some models refuse to go on without what they thought, the replay is the field it came in
    for block in blocks {
        if let Block::Thinking {
            text,
            replay: Some(field),
        } = block
        {
            message[field.as_str()] = text.as_str().into();
        }
    }
    message
}

#[derive(Default)]
struct Writing {
    id: String,
    name: String,
    input: String,
    extra: Option<Value>,
    started: bool,
}

async fn read(mut events: Events, out: &mut Out<'_>) -> Result<()> {
    let mut calls: Vec<Writing> = Vec::new();
    let mut reason = None;
    let mut thinking: Option<&'static str> = None;
    let mut said = false;

    while let Some((_, data)) = events.next().await? {
        if data.trim() == "[DONE]" {
            break;
        }
        let event = parse(&data)?;
        if event.get("error").is_some_and(|it| !it.is_null()) {
            return Err(stream_error(&event));
        }
        // the last event only has the usage
        let Some(choice) = event.pointer("/choices/0") else {
            continue;
        };
        let delta = &choice["delta"];

        for field in ["reasoning_content", "reasoning"] {
            let text = str_of(delta, field);
            if !text.is_empty() {
                thinking = Some(field);
                out(Delta::Thinking(text.to_owned()));
                break;
            }
        }
        let text = str_of(delta, "content");
        let written = delta.get("tool_calls").and_then(Value::as_array);
        if !text.is_empty() || written.is_some_and(|it| !it.is_empty()) {
            if let Some(field) = thinking.take() {
                out(Delta::Thought {
                    replay: Some(field.to_owned()),
                });
            }
        }
        if !text.is_empty() {
            said = true;
            out(Delta::Text(text.to_owned()));
        }
        for (position, piece) in written.into_iter().flatten().enumerate() {
            let index = call_index(piece, position, &calls);
            if calls.len() <= index {
                calls.resize_with(index + 1, Writing::default);
            }
            write(&mut calls[index], index, piece, out);
        }
        if let Some(finish) = choice.get("finish_reason").and_then(Value::as_str) {
            reason = Some(finish.to_owned());
        }
    }

    if let Some(field) = thinking {
        out(Delta::Thought {
            replay: Some(field.to_owned()),
        });
    }
    match reason.as_deref() {
        None => return Err(AiError::Unreachable),
        Some("length") => return Err(AiError::CutOff),
        Some("content_filter") => return Err(AiError::Declined),
        // some servers say "stop" although there are calls
        Some(_) => {}
    }
    let calls: Vec<_> = calls.into_iter().filter(|it| !it.name.is_empty()).collect();
    if calls.is_empty() {
        // google: MALFORMED_FUNCTION_CALL
        return match said || reason.as_deref() == Some("stop") {
            true => Ok(()),
            false => Err(AiError::BadAnswer),
        };
    }
    for call in calls {
        out(Delta::Call(Call {
            id: call.id,
            name: call.name,
            input: match call.input.trim() {
                "" => "{}".into(),
                _ => call.input,
            },
            replay: call.extra.map(|it| it.to_string()),
        }));
    }
    Ok(())
}

/// Which call a piece belongs to. Google changes the index of a call on the way or leaves it out, so
/// the id counts first
fn call_index(piece: &Value, position: usize, calls: &[Writing]) -> usize {
    const MAX_CALLS: usize = 128;
    let id = str_of(piece, "id");
    if let Some(known) = calls.iter().position(|it| !id.is_empty() && it.id == id) {
        return known;
    }
    let new = calls.len().min(MAX_CALLS);
    match piece.get("index").and_then(Value::as_u64) {
        Some(index) => {
            let index = usize::try_from(index).unwrap_or(MAX_CALLS).min(new);
            // another id at a taken index is another call
            let taken = calls
                .get(index)
                .is_some_and(|it| !id.is_empty() && !it.id.is_empty());
            if taken {
                new
            } else {
                index
            }
        }
        None if !id.is_empty() || !str_of(&piece["function"], "name").is_empty() => new,
        None => position.min(new.saturating_sub(1)),
    }
}

fn write(call: &mut Writing, index: usize, piece: &Value, out: &mut Out<'_>) {
    let function = &piece["function"];
    if call.id.is_empty() {
        call.id = str_of(piece, "id").to_owned();
    }
    if call.name.is_empty() {
        call.name = str_of(function, "name").to_owned();
    }
    match function.get("arguments") {
        Some(Value::String(text)) => call.input.push_str(text),
        // an object, as in the api of ollama
        Some(object @ Value::Object(_)) => call.input = object.to_string(),
        _ => {}
    }
    if let Some(extra) = piece.get("extra_content").filter(|it| !it.is_null()) {
        call.extra = Some(extra.clone());
    }
    if !call.started && !call.name.is_empty() {
        call.started = true;
        if call.id.is_empty() {
            call.id = super::made_up_id(index);
        }
        out(Delta::CallStarted {
            id: call.id.clone(),
            name: call.name.clone(),
        });
    }
}

fn stream_error(event: &Value) -> AiError {
    let code = event
        .pointer("/error/code")
        .and_then(Value::as_u64)
        .and_then(|it| u16::try_from(it).ok());
    let status = code.and_then(|it| reqwest::StatusCode::from_u16(it).ok());
    let message = error_message(&event.to_string());
    from_status(
        status.unwrap_or(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
        message,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::wire::tests::{answer, collect, conversation, sse};

    fn chunk(delta: Value) -> Value {
        json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": null }] })
    }
    fn end(reason: &str) -> Value {
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }] })
    }

    #[test]
    fn a_conversation_with_tools_goes_out_as_messages() {
        let mut request = conversation(Some(Effort::Off), Some("reasoning_content".into()));
        if let Turn::Assistant(blocks) = &mut request.turns[1] {
            if let Block::Call(call) = &mut blocks[2] {
                call.replay = Some(r#"{"google":{"thought_signature":"s"}}"#.into());
            }
        }
        let other = super::body(&conversation(None, None), true);
        let skipped =
            &other["messages"][2]["tool_calls"][0]["extra_content"]["google"]["thought_signature"];
        assert_eq!(skipped, "skip_thought_signature_validator");
        let body = body(&request, true);
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["tools"][0]["function"]["name"], "read_mail");
        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<_> = messages
            .iter()
            .map(|it| it["role"].as_str().unwrap())
            .collect();
        assert_eq!(
            roles,
            ["system", "user", "assistant", "tool", "tool", "user"]
        );
        let assistant = &messages[2];
        assert_eq!(assistant["reasoning_content"], "hm");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            r#"{"ids":["m1"]}"#
        );
        assert_eq!(
            assistant["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "s"
        );
        assert_eq!(messages[3]["tool_call_id"], "c1");
    }

    #[tokio::test]
    async fn calls_are_put_together_from_their_pieces() {
        let body = sse(&[
            chunk(json!({ "role": "assistant", "reasoning_content": "hm" })),
            chunk(json!({ "content": "Hi" })),
            chunk(
                json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "x", "arguments": "" } }] }),
            ),
            chunk(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "{\"a\"" } }] })),
            chunk(
                json!({ "tool_calls": [{ "index": 1, "id": "b", "function": { "name": "y", "arguments": "{}" } }] }),
            ),
            chunk(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": ":1}" } }] })),
            // ollama and others say this with calls too
            end("stop"),
            json!({ "choices": [], "usage": {} }),
        ]);
        let (stop, deltas) = collect(answer(format!("{body}data: [DONE]\n\n")).await, read).await;
        assert_eq!(stop, Ok(()));
        let started = |id: &str, name: &str| Delta::CallStarted {
            id: id.into(),
            name: name.into(),
        };
        let call = |id: &str, name: &str, input: &str| {
            Delta::Call(Call {
                id: id.into(),
                name: name.into(),
                input: input.into(),
                replay: None,
            })
        };
        assert_eq!(
            deltas,
            [
                Delta::Thinking("hm".into()),
                Delta::Thought {
                    replay: Some("reasoning_content".into())
                },
                Delta::Text("Hi".into()),
                started("a", "x"),
                started("b", "y"),
                call("a", "x", "{\"a\":1}"),
                call("b", "y", "{}"),
            ]
        );
    }

    #[tokio::test]
    async fn whole_calls_without_index_or_id_are_kept_apart() {
        let extra = json!({ "google": { "thought_signature": "s" } });
        let body = sse(&[
            chunk(json!({ "tool_calls": [
                { "id": "", "function": { "name": "x", "arguments": "{\"a\":1}" }, "extra_content": extra },
                { "id": "", "function": { "name": "x", "arguments": "{\"a\":2}" } },
            ] })),
            end("tool_calls"),
        ]);
        let (_, deltas) = collect(answer(body).await, read).await;
        let calls: Vec<_> = deltas
            .iter()
            .filter_map(|it| match it {
                Delta::Call(call) => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 2);
        assert_ne!(calls[0].id, calls[1].id);
        assert_eq!(calls[1].input, "{\"a\":2}");
        assert_eq!(calls[0].replay.as_deref(), Some(extra.to_string().as_str()));
    }

    #[tokio::test]
    async fn a_call_is_known_by_its_id_when_the_index_changes() {
        let body = sse(&[
            chunk(
                json!({ "tool_calls": [{ "index": 1, "id": "a", "function": { "name": "x", "arguments": "" } }] }),
            ),
            chunk(
                json!({ "tool_calls": [{ "index": 0, "id": "a", "function": { "name": "x", "arguments": "{\"a\":1}" } }] }),
            ),
            chunk(
                json!({ "tool_calls": [{ "index": 0, "id": "b", "function": { "name": "y", "arguments": "{}" } }] }),
            ),
            end("stop"),
        ]);
        let (_, deltas) = collect(answer(body).await, read).await;
        let calls: Vec<_> = deltas
            .iter()
            .filter_map(|it| match it {
                Delta::Call(call) => Some((call.id.as_str(), call.input.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(calls, [("a", "{\"a\":1}"), ("b", "{}")]);
    }

    #[tokio::test]
    async fn errors_in_the_stream_are_errors() {
        let (stop, _) = collect(
            answer(sse(&[chunk(json!({ "content": "Hi" }))])).await,
            read,
        )
        .await;
        assert_eq!(stop, Err(AiError::Unreachable));
        assert_eq!(
            collect(answer(sse(&[end("length")])).await, read).await.0,
            Err(AiError::CutOff)
        );
        // litert-lm: a plain text
        let (stop, _) = collect(
            answer(sse(&[json!({ "error": "engine died" })])).await,
            read,
        )
        .await;
        assert_eq!(
            stop,
            Err(AiError::Provider {
                status: Some(500),
                message: "engine died".into()
            })
        );
    }

    #[test]
    fn only_chat_models_of_google_are_listed() {
        let listed = |id: &str| model(ProviderKind::Google, &json!({ "id": id })).map(|it| it.id);
        assert_eq!(
            listed("models/gemini-3.5-pro").as_deref(),
            Some("gemini-3.5-pro")
        );
        assert_eq!(listed("models/gemini-embedding-001"), None);
        assert_eq!(listed("models/imagen-4"), None);
        assert!(model(ProviderKind::Custom, &json!({ "id": "text-embedding" })).is_some());
    }

    #[tokio::test]
    async fn nothing_at_all_is_no_answer() {
        let read = |reason: &'static str| async move {
            collect(answer(sse(&[end(reason)])).await, read).await.0
        };
        assert_eq!(read("stop").await, Ok(()));
        assert_eq!(
            read("MALFORMED_FUNCTION_CALL").await,
            Err(AiError::BadAnswer)
        );
    }
}
