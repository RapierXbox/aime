//! Native api of Ollama. Its copy of the OpenAI api has no way to ask for a bigger context, and the
//! default of 4096 tokens on most computers is full after a few mails.

use futures::{stream, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};

use super::{
    error_message, from_status, functions, joined, made_up_id, parse, send, str_of, Block, Call,
    Delta, Lines, Out, Request, Result, Turn, UserBlock,
};
use crate::ai::{chat::Effort, provider::Model, AiError};

pub const URL: &str = "http://127.0.0.1:11434";
/// Has to stay the same for a model, another value loads it again
// ponytail: fits a laptop with 16 GB, ask for more on bigger ones if chats fill it
const CONTEXT: u64 = 16_384;

pub async fn models(http: &Client, url: &str) -> Result<Vec<Model>> {
    let body: Value = send(http.get(format!("{url}/api/tags")))
        .await?
        .json()
        .await
        .map_err(|_| AiError::BadAnswer)?;
    let listed = body
        .get("models")
        .and_then(Value::as_array)
        .ok_or(AiError::BadAnswer)?;
    let names: Vec<String> = listed
        .iter()
        .filter(|it| !in_the_cloud(it))
        .map(|it| str_of(it, "name").to_owned())
        .collect();
    let models: Vec<_> = stream::iter(names)
        .map(|name| async move {
            let shown = show(http, url, &name).await?;
            Ok((!in_the_cloud(&shown) && can(&shown, "completion")).then(|| model(name, &shown)))
        })
        .buffered(8)
        .collect()
        .await;
    models.into_iter().filter_map(Result::transpose).collect()
}

/// Ollama lists models of its cloud among the others. Those are not what "on this device" promises.
fn in_the_cloud(it: &Value) -> bool {
    let name = str_of(it, "name");
    !str_of(it, "remote_host").is_empty()
        || !str_of(it, "remote_model").is_empty()
        || name.ends_with(":cloud")
        || name.ends_with("-cloud")
}

async fn show(http: &Client, url: &str, model: &str) -> Result<Value> {
    let request = http
        .post(format!("{url}/api/show"))
        .json(&json!({ "model": model }));
    send(request)
        .await?
        .json()
        .await
        .map_err(|_| AiError::BadAnswer)
}

fn can(shown: &Value, capability: &str) -> bool {
    let capabilities = shown.get("capabilities").and_then(Value::as_array);
    capabilities.is_some_and(|it| it.iter().any(|it| it == capability))
}

fn context_length(shown: &Value) -> Option<u64> {
    let info = shown.get("model_info")?;
    let family = str_of(info, "general.architecture");
    info.get(format!("{family}.context_length"))?.as_u64()
}

/// The levels as they are sent, `true` and `false` for most models
fn levels(shown: &Value) -> Vec<(Effort, Value)> {
    let named = |it: &Value| {
        Some(match it {
            Value::Bool(false) => Effort::Off,
            Value::Bool(true) => Effort::High,
            Value::String(level) => match level.as_str() {
                "low" => Effort::Low,
                "medium" => Effort::Medium,
                "high" => Effort::High,
                "max" => Effort::Max,
                _ => return None,
            },
            _ => return None,
        })
    };
    match shown.pointer("/thinking/values").and_then(Value::as_array) {
        Some(values) => values
            .iter()
            .filter_map(|it| Some((named(it)?, it.clone())))
            .collect(),
        None if can(shown, "thinking") => {
            vec![(Effort::Off, false.into()), (Effort::High, true.into())]
        }
        None => vec![],
    }
}

fn model(name: String, shown: &Value) -> Model {
    Model {
        tools: can(shown, "tools"),
        efforts: levels(shown)
            .into_iter()
            .map(|(effort, _)| effort)
            .collect(),
        name: name.strip_suffix(":latest").unwrap_or(&name).to_owned(),
        id: name,
    }
}

pub async fn chat(
    http: &Client,
    url: &str,
    request: &Request<'_>,
    out: &mut Out<'_>,
) -> Result<()> {
    let shown = show(http, url, request.model).await?;
    if in_the_cloud(&shown) || in_the_cloud(&json!({ "name": request.model })) {
        return Err(AiError::NotLocal);
    }
    let post = http
        .post(format!("{url}/api/chat"))
        .json(&body(request, &shown));
    read(Lines::new(send(post).await?), out).await
}

fn body(request: &Request<'_>, shown: &Value) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": request.system })];
    for turn in &request.turns {
        match turn {
            Turn::User(blocks) => messages.extend(user(blocks)),
            Turn::Assistant(blocks) => messages.push(assistant(blocks)),
        }
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        // an error is better than a chat that silently lost its beginning
        "truncate": false,
        "shift": false,
        "keep_alive": "10m",
        "options": { "num_ctx": context_length(shown).unwrap_or(CONTEXT).min(CONTEXT) },
    });
    if !request.tools.is_empty() {
        body["tools"] = functions(request.tools);
    }
    let level = levels(shown)
        .into_iter()
        .find(|(effort, _)| Some(*effort) == request.effort);
    if let Some((_, level)) = level {
        body["think"] = level;
    }
    body
}

fn user(blocks: &[UserBlock]) -> Vec<Value> {
    let results = blocks.iter().filter_map(|it| match it {
        UserBlock::Result(it) => Some(json!({
            "role": "tool",
            "tool_name": it.name,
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

fn assistant(blocks: &[Block]) -> Value {
    let mut message = json!({
        "role": "assistant",
        "content": joined(blocks.iter().filter_map(|it| match it {
            Block::Text { text, .. } => Some(text),
            _ => None,
        })),
    });
    let mut calls = Vec::new();
    for block in blocks {
        match block {
            Block::Thinking { text, .. } => message["thinking"] = text.as_str().into(),
            Block::Call(it) => {
                let function =
                    json!({ "index": calls.len(), "name": it.name, "arguments": it.object() });
                calls.push(json!({ "id": it.id, "function": function }));
            }
            Block::Text { .. } => {}
        }
    }
    if !calls.is_empty() {
        message["tool_calls"] = calls.into();
    }
    message
}

async fn read(mut lines: Lines, out: &mut Out<'_>) -> Result<()> {
    let mut calls = 0;
    let mut thinking = false;
    while let Some(line) = lines.next().await? {
        if line.trim().is_empty() {
            continue;
        }
        let event = parse(&line)?;
        if event.get("error").is_some() {
            let status = reqwest::StatusCode::INTERNAL_SERVER_ERROR;
            return Err(from_status(status, error_message(&line), None));
        }
        let message = &event["message"];
        let thought = str_of(message, "thinking");
        if !thought.is_empty() {
            thinking = true;
            out(Delta::Thinking(thought.to_owned()));
        }
        let text = str_of(message, "content");
        let called = message.get("tool_calls").and_then(Value::as_array);
        let done = event["done"] == true;
        if thinking && (done || !text.is_empty() || called.is_some()) {
            thinking = false;
            out(Delta::Thought { replay: None });
        }
        if !text.is_empty() {
            out(Delta::Text(text.to_owned()));
        }
        for call in called.into_iter().flatten() {
            let function = &call["function"];
            out(Delta::Call(Call {
                id: match str_of(call, "id") {
                    "" => made_up_id(calls),
                    id => id.to_owned(),
                },
                name: str_of(function, "name").to_owned(),
                input: match &function["arguments"] {
                    Value::Null => "{}".into(),
                    input => input.to_string(),
                },
                replay: None,
            }));
            calls += 1;
        }
        if done {
            return match str_of(&event, "done_reason") {
                "length" => Err(AiError::CutOff),
                _ => Ok(()),
            };
        }
    }
    Err(AiError::Unreachable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::wire::tests::{conversation, response};

    fn shown() -> Value {
        json!({
            "capabilities": ["completion", "tools", "thinking"],
            "thinking": { "values": [false, true], "default": true },
            "model_info": { "general.architecture": "qwen", "qwen.context_length": 262144 },
        })
    }

    #[test]
    fn asks_for_a_context_that_fits_a_mail_and_never_drops_messages() {
        let body = body(&conversation(Some(Effort::Off), None), &shown());
        assert_eq!(body["options"]["num_ctx"], CONTEXT);
        assert_eq!(
            (&body["truncate"], &body["think"]),
            (&false.into(), &false.into())
        );
        let roles: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|it| it["role"].as_str().unwrap())
            .collect();
        assert_eq!(
            roles,
            ["system", "user", "assistant", "tool", "tool", "user"]
        );
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"]["ids"][0],
            "m1"
        );
        assert_eq!(body["messages"][3]["tool_name"], "read_mail");

        let small = json!({ "capabilities": [], "model_info": { "general.architecture": "a", "a.context_length": 2048 } });
        let body = super::body(&conversation(Some(Effort::High), None), &small);
        assert_eq!(body["options"]["num_ctx"], 2048);
        // it would answer with an error
        assert!(body.get("think").is_none());
    }

    #[test]
    fn models_of_the_cloud_are_not_local() {
        assert!(in_the_cloud(&json!({ "name": "gpt-oss:120b-cloud" })));
        assert!(in_the_cloud(
            &json!({ "name": "a", "remote_host": "https://ollama.com" })
        ));
        assert!(!in_the_cloud(&json!({ "name": "qwen3.5:4b" })));
        let it = model("qwen3.5:latest".into(), &shown());
        assert_eq!(
            (it.id.as_str(), it.name.as_str(), it.tools),
            ("qwen3.5:latest", "qwen3.5", true)
        );
        assert_eq!(it.efforts, [Effort::Off, Effort::High]);
    }

    #[tokio::test]
    async fn an_answer_is_read_line_by_line() {
        let lines = [
            json!({ "message": { "content": "", "thinking": "hm" }, "done": false }),
            json!({ "message": { "content": "Hi" }, "done": false }),
            json!({ "message": { "content": "", "tool_calls": [{ "function": { "name": "x", "arguments": { "a": 1 } } }] }, "done": false }),
            json!({ "message": { "content": "" }, "done": true, "done_reason": "stop" }),
        ];
        let body: String = lines.iter().map(|it| format!("{it}\n")).collect();
        let mut deltas = vec![];
        let stop = read(Lines::new(response(body).await), &mut |it| deltas.push(it)).await;
        assert_eq!(stop, Ok(()));
        assert_eq!(
            deltas[..3],
            [
                Delta::Thinking("hm".into()),
                Delta::Thought { replay: None },
                Delta::Text("Hi".into()),
            ]
        );
        assert!(
            matches!(&deltas[3], Delta::Call(it) if it.input == "{\"a\":1}" && !it.id.is_empty())
        );

        let cut =
            Lines::new(response("{\"message\":{\"content\":\"H\"},\"done\":false}\n".into()).await);
        assert_eq!(read(cut, &mut |_| {}).await, Err(AiError::Unreachable));
        let failed = Lines::new(
            response("{\"error\":\"the prompt is longer than the context length\"}\n".into()).await,
        );
        assert_eq!(read(failed, &mut |_| {}).await, Err(AiError::ContextFull));
    }
}
