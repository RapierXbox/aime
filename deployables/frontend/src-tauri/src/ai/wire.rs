//! Talks to models. Every provider gets the same [`Request`] and answers with the same [`Delta`]s, what
//! differs between their apis stays in the modules below.
//!
//! An adapter only passes tool calls on, it never runs them. Dropping its future ends the request.

use std::time::Duration;

use log::warn;
use reqwest::{header::RETRY_AFTER, RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use tokio::time::timeout;

use super::{chat::Effort, AiError};

pub mod aime;
pub mod anthropic;
pub mod completions;
pub mod ollama;
pub mod responses;
#[cfg(test)]
pub mod tests;

pub type Result<T> = std::result::Result<T, AiError>;

/// Models think for minutes without a word, and a local one is loaded first
pub const SILENT_AFTER: Duration = Duration::from_secs(10 * 60);
/// A single event holds at most the input of one tool call
const MAX_LINE: usize = 8 * 1024 * 1024;
/// Providers put the reason of an error first
const MAX_ERROR: usize = 300;

pub struct Request<'a> {
    pub model: &'a str,
    pub effort: Option<Effort>,
    pub system: &'a str,
    pub tools: &'a [ToolSpec],
    /// user and assistant take turns, the user is first and last
    pub turns: Vec<Turn>,
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// json schema of an object
    pub schema: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Turn {
    User(Vec<UserBlock>),
    Assistant(Vec<Block>),
}

/// Results come before the text of the user
#[derive(Debug, Clone, PartialEq)]
pub enum UserBlock {
    Result(ToolResult),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// `replay` as it came in [`Delta::TextDone`]
    Text {
        text: String,
        replay: Option<String>,
    },
    /// `replay` as it came in [`Delta::Thought`]
    Thinking {
        text: String,
        replay: Option<String>,
    },
    Call(Call),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// as the model wrote it, not always valid json
    pub input: String,
    /// what the provider wants back with the call
    pub replay: Option<String>,
}

impl Call {
    /// Apis want an object, so the model gets to see what it wrote instead
    pub fn object(&self) -> Value {
        match serde_json::from_str(&self.input) {
            Ok(input @ Value::Object(_)) => input,
            _ => json!({ "INVALID_JSON": self.input }),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    /// ends the text so far, only sent if the provider wants something back
    TextDone {
        replay: String,
    },
    Thinking(String),
    /// ends the thinking so far, with what the provider wants back
    Thought {
        replay: Option<String>,
    },
    CallStarted {
        id: String,
        name: String,
    },
    Call(Call),
}

/// Receives the answer piece by piece
pub type Out<'a> = dyn FnMut(Delta) + Send + 'a;

/// Sends a request and turns every status but 2xx into an error
pub async fn send(request: RequestBuilder) -> Result<Response> {
    let response = timeout(SILENT_AFTER, request.send())
        .await
        .map_err(|_| AiError::Unreachable)?
        .map_err(|e| {
            // without the url, a custom one can carry a key
            warn!("no answer from the model provider: {}", e.without_url());
            AiError::Unreachable
        })?;
    if response.status().is_success() {
        return Ok(response);
    }
    Err(refused(response).await)
}

async fn refused(response: Response) -> AiError {
    let status = response.status();
    let retry_after_secs = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|it| it.to_str().ok()?.parse().ok());
    let message = error_message(&error_body(response).await);
    // the message can quote mail or a part of the key, so it is shown but not logged
    warn!("the model provider answered {status}");
    from_status(status, message, retry_after_secs)
}

/// Nobody promised that it is short or that it ends
async fn error_body(mut response: Response) -> String {
    const MAX: usize = 64 * 1024;
    let mut body = Vec::new();
    let read = async {
        while let (true, Ok(Some(chunk))) = (body.len() < MAX, response.chunk().await) {
            body.extend_from_slice(&chunk);
        }
    };
    timeout(Duration::from_secs(10), read).await.ok();
    String::from_utf8_lossy(&body).into_owned()
}

pub fn from_status(status: StatusCode, message: String, retry_after_secs: Option<u32>) -> AiError {
    let lower = message.to_lowercase();
    match status {
        _ if context_is_full(&lower) => AiError::ContextFull,
        StatusCode::UNAUTHORIZED => AiError::KeyRefused,
        StatusCode::PAYMENT_REQUIRED => AiError::OutOfCredits,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::BAD_REQUEST
            // google also calls it a quota when there were just too many requests
            if ["credit balance", "insufficient_quota"]
                .iter()
                .any(|it| lower.contains(it)) =>
        {
            AiError::OutOfCredits
        }
        StatusCode::TOO_MANY_REQUESTS => AiError::RateLimited { retry_after_secs },
        StatusCode::NOT_FOUND => AiError::ModelNotFound,
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => {
            AiError::Busy
        }
        // anthropic: overloaded
        _ if status.as_u16() == 529 => AiError::Busy,
        _ => AiError::Provider {
            status: Some(status.as_u16()),
            message,
        },
    }
}

fn context_is_full(message: &str) -> bool {
    [
        "prompt is too long",
        "context_length_exceeded",
        "maximum context length",
        "context window",
        "longer than the context length",
        "exceeds the maximum number of tokens",
    ]
    .iter()
    .any(|it| message.contains(it))
}

/// `{"error": {"message", "code"}}`, `{"error": "..."}`, `{"detail": "..."}` or a list of the first
pub fn error_message(body: &str) -> String {
    let Ok(body) = serde_json::from_str::<Value>(body) else {
        // a page of a proxy is of no use to anybody
        return String::new();
    };
    let body = body.get(0).unwrap_or(&body);
    let error = body.get("error").unwrap_or(body);
    let text = |key: &str| error.get(key).and_then(Value::as_str);
    let message = error
        .as_str()
        .or_else(|| text("message"))
        .or_else(|| text("detail"))
        .unwrap_or_default();
    match text("code") {
        Some(code) if !message.contains(code) => short(&format!("{message} ({code})")),
        _ => short(message),
    }
}

pub fn short(text: &str) -> String {
    text.chars().take(MAX_ERROR).collect()
}

/// The lines of an answer while it arrives
pub struct Lines {
    response: Response,
    buffer: Vec<u8>,
    /// up to here there is no line end
    searched: usize,
    ended: bool,
}

impl Lines {
    pub fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            searched: 0,
            ended: false,
        }
    }

    /// `None` at the end
    pub async fn next(&mut self) -> Result<Option<String>> {
        loop {
            if let Some(at) = self.buffer[self.searched..]
                .iter()
                .position(|&b| b == b'\n')
            {
                let end = self.searched + at;
                let line = text(&self.buffer[..end]);
                self.buffer.drain(..=end);
                self.searched = 0;
                return line.map(Some);
            }
            self.searched = self.buffer.len();
            if self.ended {
                let rest = std::mem::take(&mut self.buffer);
                self.searched = 0;
                return match rest.is_empty() {
                    true => Ok(None),
                    false => text(&rest).map(Some),
                };
            }
            if self.buffer.len() > MAX_LINE {
                return Err(AiError::BadAnswer);
            }
            let chunk = timeout(SILENT_AFTER, self.response.chunk())
                .await
                .map_err(|_| AiError::Unreachable)?
                .map_err(|e| {
                    warn!("the answer of the model was cut off: {}", e.without_url());
                    AiError::Unreachable
                })?;
            match chunk {
                Some(bytes) => self.buffer.extend_from_slice(&bytes),
                None => self.ended = true,
            }
        }
    }
}

fn text(line: &[u8]) -> Result<String> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8(line.to_vec()).map_err(|_| AiError::BadAnswer)
}

/// Server sent events, only the part of the format that model providers use
pub struct Events(Lines);

impl Events {
    pub fn new(response: Response) -> Self {
        Self(Lines::new(response))
    }

    /// Name and data of the next event, `None` at the end
    pub async fn next(&mut self) -> Result<Option<(String, String)>> {
        let mut name = String::new();
        let mut data: Option<String> = None;
        while let Some(line) = self.0.next().await? {
            if line.is_empty() {
                match data.take() {
                    Some(data) => return Ok(Some((name, data))),
                    None => name.clear(),
                }
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => name = value.to_owned(),
                "data" => match &mut data {
                    Some(data) => {
                        data.push('\n');
                        data.push_str(value);
                    }
                    None => data = Some(value.to_owned()),
                },
                // comments keep the connection alive
                _ => {}
            }
        }
        // some servers leave out the empty line at the very end
        Ok(data.map(|data| (name, data)))
    }
}

pub fn parse(data: &str) -> Result<Value> {
    serde_json::from_str(data).map_err(|_| AiError::BadAnswer)
}

/// Text of a field, empty if it is missing or something else
pub fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// All texts of a message in one, for apis that have no blocks
pub fn joined<'a>(texts: impl Iterator<Item = &'a String>) -> String {
    texts.map(String::as_str).collect::<Vec<_>>().join("\n\n")
}

/// The tools as OpenAI wants them
pub fn functions(tools: &[ToolSpec]) -> Value {
    let function = |it: &ToolSpec| json!({ "name": it.name, "description": it.description, "parameters": it.schema });
    let tools = tools.iter();
    tools
        .map(|it| json!({ "type": "function", "function": function(it) }))
        .collect()
}

/// The tools as Anthropic wants them
pub fn input_schemas(tools: &[ToolSpec]) -> Value {
    let tools = tools.iter();
    tools
        .map(|it| json!({ "name": it.name, "description": it.description, "input_schema": it.schema }))
        .collect()
}

/// For servers that leave it out. Only has to be unique within a chat, so not just the position.
fn made_up_id(index: usize) -> String {
    format!("call_{index}_{}", crate::email::drafts::model::random_id())
}
