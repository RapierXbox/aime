//! Answers of providers without a provider

use axum::{routing::get, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use super::*;

/// The same talk for every api: a call, a broken call and both results
pub fn conversation(effort: Option<Effort>, replay: Option<String>) -> Request<'static> {
    static TOOLS: std::sync::OnceLock<Vec<ToolSpec>> = std::sync::OnceLock::new();
    let call = |id: &str, input: &str| {
        Block::Call(Call {
            id: id.into(),
            name: "read_mail".into(),
            input: input.into(),
            replay: None,
        })
    };
    let result = |id: &str, content: &str, is_error| {
        UserBlock::Result(ToolResult {
            id: id.into(),
            name: "read_mail".into(),
            content: content.into(),
            is_error,
        })
    };
    Request {
        model: "model",
        effort,
        system: "Be brief",
        tools: TOOLS.get_or_init(|| {
            vec![ToolSpec {
                name: "read_mail",
                description: "Reads",
                schema: json!({ "type": "object", "properties": {} }),
            }]
        }),
        turns: vec![
            Turn::User(vec![UserBlock::Text("Read it".into())]),
            Turn::Assistant(vec![
                Block::Thinking {
                    text: "hm".into(),
                    replay,
                },
                Block::Text {
                    text: "Let me look.".into(),
                    replay: None,
                },
                call("c1", r#"{"ids":["m1"]}"#),
                call("c2", "{"),
            ]),
            Turn::User(vec![
                result("c1", "Hi", false),
                result("c2", "bad", true),
                UserBlock::Text("Go on".into()),
            ]),
        ],
    }
}

pub fn sse(events: &[Value]) -> String {
    events.iter().map(|it| format!("data: {it}\n\n")).collect()
}

/// `body` as it comes over the network
pub async fn response(body: String) -> Response {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let app = Router::new().route("/", get(move || async move { body }));
    tokio::spawn(async move { axum::serve(listener, app).await });
    reqwest::get(url).await.unwrap()
}

pub async fn answer(body: String) -> Events {
    Events::new(response(body).await)
}

pub async fn collect(
    events: Events,
    read: impl AsyncFnOnce(Events, &mut Out<'_>) -> Result<()>,
) -> (Result<()>, Vec<Delta>) {
    let mut deltas = vec![];
    let stop = read(events, &mut |it| deltas.push(it)).await;
    (stop, deltas)
}

#[tokio::test]
async fn events_survive_comments_line_ends_and_a_missing_end() {
    let body =
        ": hi\r\n\r\nevent: a\r\ndata: 1\r\ndata: 2\r\n\r\nid: 7\ndata:3\n\nevent: b\ndata: ü";
    let mut events = answer(body.into()).await;
    let mut seen = vec![];
    while let Some(event) = events.next().await.unwrap() {
        seen.push(event);
    }
    let event = |name: &str, data: &str| (name.to_owned(), data.to_owned());
    assert_eq!(seen, [event("a", "1\n2"), event("", "3"), event("b", "ü")]);
}

#[test]
fn errors_say_what_the_user_can_do() {
    let error = |code: u16, body: &str| {
        let status = StatusCode::from_u16(code).unwrap();
        from_status(status, error_message(body), None)
    };
    assert_eq!(error(401, "{}"), AiError::KeyRefused);
    assert_eq!(error(404, "<html>"), AiError::ModelNotFound);
    assert_eq!(error(529, "{}"), AiError::Busy);
    for full in [
        r#"{"error":{"message":"prompt is too long: 210000 tokens > 200000 maximum"}}"#,
        r#"{"error":{"message":"x","code":"context_length_exceeded"}}"#,
        r#"[{"error":{"message":"The input exceeds the maximum number of tokens allowed"}}]"#,
    ] {
        assert_eq!(error(400, full), AiError::ContextFull, "{full}");
    }
    assert_eq!(
        error(
            400,
            r#"{"error":{"message":"Your credit balance is too low"}}"#
        ),
        AiError::OutOfCredits
    );
    let long = format!(r#"{{"detail":"{}"}}"#, "ü".repeat(1000));
    assert!(
        matches!(error(500, &long), AiError::Provider { message, .. } if message.chars().count() == 300)
    );
}
