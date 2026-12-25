//! Http access to the aime backend (deployables/backend/internal/httpapi)
//!
//! Knows how the server answers, not who is logged in.

use std::time::Duration;

use log::warn;
use reqwest::{
    header::{HeaderMap, RETRY_AFTER, WWW_AUTHENTICATE},
    Method, Response, StatusCode,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;

use super::AimeError;

/// used when the server asks for a pause without saying how long
const DEFAULT_RETRY_AFTER_SECS: u32 = 10;

#[derive(Debug)]
pub enum ApiError {
    /// no answer: offline, wrong url, server down or timeout
    Unreachable,
    /// The bearer token is unknown or expired. A wrong password is a 401 too, but only a rejected
    /// session carries a `WWW-Authenticate` header.
    SessionRejected,
    Status {
        code: StatusCode,
        message: String,
        retry_after_secs: Option<u32>,
    },
    BadResponse,
}

impl From<ApiError> for AimeError {
    fn from(e: ApiError) -> Self {
        let (code, message, retry_after_secs) = match e {
            ApiError::Unreachable => return Self::Unreachable,
            ApiError::BadResponse => return Self::BadResponse,
            ApiError::SessionRejected => (StatusCode::UNAUTHORIZED, String::new(), None),
            ApiError::Status {
                code,
                message,
                retry_after_secs,
            } => (code, message, retry_after_secs),
        };
        match code {
            StatusCode::BAD_REQUEST => Self::Rejected { message },
            StatusCode::CONFLICT if message.contains("passkey") => Self::Rejected { message },
            StatusCode::UNAUTHORIZED if !message.is_empty() => Self::WrongPassword,
            // a 404 from a proxy or a wrong url must not look like a removed device
            StatusCode::NOT_FOUND if message == "unknown device" => Self::UnknownDevice,
            StatusCode::PAYMENT_REQUIRED => Self::OutOfCredits,
            StatusCode::TOO_MANY_REQUESTS => Self::RateLimited {
                retry_after_secs: retry_after_secs.unwrap_or(DEFAULT_RETRY_AFTER_SECS),
            },
            StatusCode::SERVICE_UNAVAILABLE if retry_after_secs.is_some() => Self::Busy {
                retry_after_secs: retry_after_secs.unwrap_or(DEFAULT_RETRY_AFTER_SECS),
            },
            _ => Self::Server {
                status: code.as_u16(),
            },
        }
    }
}

#[derive(Debug)]
pub struct Api {
    http: reqwest::Client,
    base_url: String,
}

impl Api {
    pub fn new(base_url: &str) -> Self {
        let http = reqwest::Client::builder()
            // a redirect would carry passwords to wherever it points
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            // the server gives up on a model after 30s and says so
            .timeout(Duration::from_secs(45))
            .build()
            .expect("Client should build");

        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
        }
    }

    /// Every status other than 2xx is an error
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        session: Option<&str>,
        body: Option<&Value>,
    ) -> Result<Response, ApiError> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base_url));
        if let Some(token) = session {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }

        let response = request.send().await.map_err(|e| {
            warn!("no answer from the aime server: {e}");
            ApiError::Unreachable
        })?;

        let code = response.status();
        if code.is_success() {
            return Ok(response);
        }
        if code == StatusCode::UNAUTHORIZED && response.headers().contains_key(WWW_AUTHENTICATE) {
            return Err(ApiError::SessionRejected);
        }

        let retry_after_secs = retry_after(response.headers());
        let message = response
            .json::<ErrorBody>()
            .await
            .map(|body| body.error)
            .unwrap_or_default();
        warn!("aime server answered {code} on {path}: {message}");
        Err(ApiError::Status {
            code,
            message,
            retry_after_secs,
        })
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

fn retry_after(headers: &HeaderMap) -> Option<u32> {
    headers.get(RETRY_AFTER)?.to_str().ok()?.parse().ok()
}

pub async fn json<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    response.json().await.map_err(|e| {
        // only the outer message: the cause can quote the body, which may be a token
        warn!("could not read an answer of the aime server: {e}");
        if e.is_decode() {
            ApiError::BadResponse
        } else {
            ApiError::Unreachable
        }
    })
}
