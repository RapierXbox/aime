//! The proxy of the aime backend (deployables/backend/internal/httpapi/chat.go), paid with credits

use std::{collections::HashMap, sync::Mutex};

use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    input_schemas, parse, str_of, Block, Call, Delta, Events, Out, Request, Result, Turn,
    UserBlock, SILENT_AFTER,
};
use crate::{
    ai::{provider::Model, AiError},
    aime::{client::AimeClient, AimeError},
};

/// The credits for all of it have to be there before the model starts
const MAX_TOKENS: u32 = 8192;

#[derive(Deserialize)]
struct Models {
    models: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    model: String,
    max_tokens: u32,
    #[serde(default)]
    tools: bool,
}

/// How much each model may write, so that not every call has to ask for it first
#[derive(Default)]
pub struct Limits(Mutex<HashMap<String, u32>>);

impl Limits {
    async fn of(&self, client: &AimeClient, model: &str) -> Result<u32> {
        let known = self.0.lock().unwrap().get(model).copied();
        if let Some(limit) = known {
            return Ok(limit);
        }
        listed(client, self).await?;
        let known = self.0.lock().unwrap().get(model).copied();
        known.ok_or(AiError::ModelNotFound)
    }

    fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}

async fn listed(client: &AimeClient, limits: &Limits) -> Result<Vec<Listed>> {
    let Models { models } = client.chat_models().await?;
    *limits.0.lock().unwrap() = models
        .iter()
        .map(|it| (it.model.clone(), it.max_tokens))
        .collect();
    Ok(models)
}

pub async fn models(client: &AimeClient, limits: &Limits) -> Result<Vec<Model>> {
    let listed = listed(client, limits).await?.into_iter().map(|it| Model {
        name: it.model.clone(),
        id: it.model,
        tools: it.tools,
        // set for every model by the server
        efforts: vec![],
    });
    Ok(listed.collect())
}

pub async fn chat(
    client: &AimeClient,
    limits: &Limits,
    request: &Request<'_>,
    out: &mut Out<'_>,
) -> Result<()> {
    let limit = limits.of(client, request.model).await?;
    let body = body(request, limit.min(MAX_TOKENS));
    let response = tokio::time::timeout(SILENT_AFTER, client.chat(&body))
        .await
        .map_err(|_| AiError::Unreachable)?
        .inspect_err(|e| {
            // the models of the server can have changed, the next try asks again
            if matches!(e, AimeError::Rejected { .. }) {
                limits.forget();
            }
        })?;
    read(Events::new(response), out).await
}

fn body(request: &Request<'_>, max_tokens: u32) -> Value {
    let mut body = json!({
        "model": request.model,
        "system": request.system,
        "max_tokens": max_tokens,
        "stream": true,
        "messages": request.turns.iter().map(message).collect::<Vec<_>>(),
    });
    if !request.tools.is_empty() {
        body["tools"] = input_schemas(request.tools);
    }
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
                        "type": "tool_result", "id": it.id, "content": it.content, "is_error": it.is_error,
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
                    Block::Thinking { replay, .. } => serde_json::from_str(replay.as_ref()?).ok(),
                    Block::Call(it) => Some(json!({
                        "type": "tool_call", "id": it.id, "name": it.name, "input": it.object(),
                    })),
                })
                .collect();
            json!({ "role": "assistant", "content": content })
        }
    }
}

async fn read(mut events: Events, out: &mut Out<'_>) -> Result<()> {
    while let Some((name, data)) = events.next().await? {
        let event = parse(&data)?;
        match name.as_str() {
            "text" => out(Delta::Text(str_of(&event, "text").to_owned())),
            "thinking" => out(Delta::Thinking(str_of(&event, "text").to_owned())),
            "tool_start" => out(Delta::CallStarted {
                id: str_of(&event, "id").to_owned(),
                name: str_of(&event, "name").to_owned(),
            }),
            "block" => match str_of(&event, "type") {
                "thinking" | "redacted_thinking" => out(Delta::Thought {
                    replay: Some(event.to_string()),
                }),
                "tool_call" => out(Delta::Call(Call {
                    id: str_of(&event, "id").to_owned(),
                    name: str_of(&event, "name").to_owned(),
                    input: event["input"].to_string(),
                    replay: None,
                })),
                _ => {}
            },
            "done" => {
                return match str_of(&event, "stop_reason") {
                    "end" | "tool_use" => Ok(()),
                    "max_tokens" => Err(AiError::CutOff),
                    "context_full" => Err(AiError::ContextFull),
                    "refusal" => Err(AiError::Declined),
                    _ => Err(AiError::BadAnswer),
                }
            }
            "error" => {
                return Err(AiError::Provider {
                    status: None,
                    message: super::short(str_of(&event, "error")),
                })
            }
            _ => {}
        }
    }
    Err(AiError::Unreachable)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        http::StatusCode,
        response::IntoResponse,
        routing::{get, post},
        Json, Router,
    };

    use super::*;
    use crate::{
        ai::wire::tests::{answer, collect, conversation},
        aime::tests::client_of,
    };

    #[tokio::test]
    async fn limits_are_asked_for_once_and_again_after_a_refusal() {
        /// The limit of the server now, how often it was asked for, and what the calls wanted
        #[derive(Default)]
        struct Server {
            limit: u32,
            listed: u32,
            wanted: Vec<Value>,
        }
        let server = Arc::new(Mutex::new(Server {
            limit: 100,
            ..Default::default()
        }));
        let (lists, chats) = (server.clone(), server.clone());
        let list = move || async move {
            let mut server = lists.lock().unwrap();
            server.listed += 1;
            Json(json!({ "models": [{ "model": "model", "max_tokens": server.limit }] }))
        };
        let chat_route = move |Json(body): Json<Value>| async move {
            let mut server = chats.lock().unwrap();
            let wanted = body["max_tokens"].clone();
            server.wanted.push(wanted.clone());
            match wanted.as_u64() > Some(server.limit.into()) {
                true => {
                    let error = Json(json!({ "error": "max_tokens must be 1..50" }));
                    (StatusCode::BAD_REQUEST, error).into_response()
                }
                false => "event: done\ndata: {\"stop_reason\":\"end\"}\n\n".into_response(),
            }
        };
        let routes = Router::new()
            .route("/v1/models", get(list))
            .route("/v1/chat", post(chat_route));
        let client = client_of(routes).await;
        let limits = Limits::default();
        let ask = || async {
            let request = conversation(None, None);
            chat(&client, &limits, &request, &mut |_| {}).await
        };

        assert_eq!(ask().await, Ok(()));
        assert_eq!(ask().await, Ok(()));
        assert_eq!(server.lock().unwrap().listed, 1);

        server.lock().unwrap().limit = 50;
        assert!(matches!(ask().await, Err(AiError::Provider { .. })));
        assert_eq!(ask().await, Ok(()));
        let server = server.lock().unwrap();
        assert_eq!(
            (server.listed, &server.wanted[..]),
            (2, &[100, 100, 100, 50].map(Value::from)[..])
        );
    }

    #[test]
    fn a_conversation_with_tools_goes_out_as_blocks() {
        let thought = json!({ "type": "thinking", "text": "hm", "signature": "s" });
        let body = body(&conversation(None, Some(thought.to_string())), 100);
        assert_eq!(
            body["messages"][0],
            json!({ "role": "user", "content": [{ "type": "text", "text": "Read it" }] })
        );
        assert_eq!(
            body["messages"][1]["content"],
            json!([
                thought,
                { "type": "text", "text": "Let me look." },
                { "type": "tool_call", "id": "c1", "name": "read_mail", "input": { "ids": ["m1"] } },
                { "type": "tool_call", "id": "c2", "name": "read_mail", "input": { "INVALID_JSON": "{" } },
            ])
        );
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    }

    #[tokio::test]
    async fn events_of_the_proxy_are_read_in_order() {
        let body = concat!(
            "event: thinking\ndata: {\"text\":\"hm\"}\n\n",
            ": still working\n\n",
            "event: block\ndata: {\"type\":\"thinking\",\"text\":\"hm\",\"signature\":\"s\"}\n\n",
            "event: text\ndata: {\"text\":\"Hi\"}\n\n",
            "event: tool_start\ndata: {\"id\":\"a\",\"name\":\"x\"}\n\n",
            "event: block\ndata: {\"type\":\"tool_call\",\"id\":\"a\",\"name\":\"x\",\"input\":{\"a\":1}}\n\n",
            "event: done\ndata: {\"stop_reason\":\"tool_use\"}\n\n",
        );
        let (stop, deltas) = collect(answer(body.into()).await, read).await;
        assert_eq!(stop, Ok(()));
        assert_eq!(deltas.len(), 5);
        assert!(matches!(&deltas[4], Delta::Call(it) if it.input == "{\"a\":1}"));
        let failed = "event: error\ndata: {\"error\":\"the model failed\"}\n\n";
        let (stop, _) = collect(answer(failed.into()).await, read).await;
        assert!(
            matches!(stop, Err(AiError::Provider { message, .. }) if message == "the model failed")
        );
    }
}
