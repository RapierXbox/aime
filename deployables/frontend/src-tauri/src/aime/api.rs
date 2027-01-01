//! Http access to the aime backend (deployables/backend/internal/httpapi)
//!
//! Knows how the server answers, not who is logged in.

use std::{future::Future, io, path::Path, time::Duration};

use futures::TryStreamExt;
use log::warn;
use reqwest::{
    header::{HeaderMap, CONTENT_LENGTH, RETRY_AFTER, WWW_AUTHENTICATE},
    Body, Method, RequestBuilder, Response, StatusCode,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;
use tokio::{fs::File, io::AsyncWriteExt, sync::watch, time::timeout};
use tokio_util::io::ReaderStream;

use super::AimeError;
use crate::backup::OnProgress;

/// used when the server asks for a pause without saying how long
const DEFAULT_RETRY_AFTER_SECS: u32 = 10;

/// A backup can take as long as it wants, but not without any progress for this long
const STALLED_AFTER: Duration = Duration::from_secs(120);
/// instead of the time a normal request gets
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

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
    /// not about the server, a file on this device could not be read or written
    File(io::Error),
}

impl From<io::Error> for ApiError {
    fn from(e: io::Error) -> Self {
        Self::File(e)
    }
}

impl From<ApiError> for AimeError {
    fn from(e: ApiError) -> Self {
        let (code, message, retry_after_secs) = match e {
            ApiError::Unreachable => return Self::Unreachable,
            ApiError::BadResponse => return Self::BadResponse,
            ApiError::File(e) => return e.into(),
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
            StatusCode::NOT_FOUND if message == "unknown backup" => Self::BackupGone,
            StatusCode::CONFLICT if message.starts_with("backup limit of") => Self::AccountFull,
            StatusCode::CONFLICT if message.starts_with("backup limit") => Self::BackupLimit,
            StatusCode::CONFLICT if message.starts_with("version") => Self::BackupConflict,
            StatusCode::PAYLOAD_TOO_LARGE => Self::BackupTooBig,
            StatusCode::INSUFFICIENT_STORAGE => Self::ServerFull,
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
        let mut request = self.request(method, path, session);
        if let Some(body) = body {
            request = request.json(body);
        }
        Self::send(request).await
    }

    /// The answer may take as long as it wants, whoever reads it has to notice when nothing comes
    pub async fn stream(
        &self,
        path: &str,
        session: &str,
        body: &Value,
    ) -> Result<Response, ApiError> {
        let request = self
            .request(Method::POST, path, Some(session))
            .json(body)
            .timeout(TRANSFER_TIMEOUT);
        Self::send(request).await
    }

    /// Sends a file as the body
    pub async fn upload(
        &self,
        path: &str,
        session: &str,
        headers: HeaderMap,
        file: &Path,
        progress: OnProgress<'_>,
    ) -> Result<Response, ApiError> {
        let file = File::open(file).await?;
        let size = file.metadata().await?.len();
        let (sent, moved) = watch::channel(0);
        let body = ReaderStream::with_capacity(file, 64 * 1024)
            .inspect_ok(move |bytes| sent.send_modify(|it| *it += bytes.len() as u64));

        let request = self
            .request(Method::POST, path, Some(session))
            .headers(headers)
            // the server refuses a body of unknown size
            .header(CONTENT_LENGTH, size)
            .body(Body::wrap_stream(body))
            .timeout(TRANSFER_TIMEOUT);
        unless_stalled(Self::send(request), moved, progress, STALLED_AFTER).await
    }

    /// Writes the answer to a file
    pub async fn download(
        &self,
        path: &str,
        session: &str,
        to: &Path,
        progress: OnProgress<'_>,
    ) -> Result<(), ApiError> {
        let request = self
            .request(Method::GET, path, Some(session))
            .timeout(TRANSFER_TIMEOUT);
        let stalled = |_| {
            warn!("the aime server does not go on with {path}");
            ApiError::Unreachable
        };

        let mut response = timeout(STALLED_AFTER, Self::send(request))
            .await
            .map_err(stalled)??;
        let mut file = File::create(to).await?;
        let mut done = 0;
        while let Some(bytes) = timeout(STALLED_AFTER, response.chunk())
            .await
            .map_err(stalled)?
            .map_err(|e| {
                warn!("the download of {path} was cut off: {e}");
                ApiError::Unreachable
            })?
        {
            file.write_all(&bytes).await?;
            done += bytes.len() as u64;
            progress(done);
        }
        Ok(file.flush().await?)
    }

    fn request(&self, method: Method, path: &str, session: Option<&str>) -> RequestBuilder {
        let request = self
            .http
            .request(method, format!("{}{path}", self.base_url));
        match session {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    async fn send(request: RequestBuilder) -> Result<Response, ApiError> {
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

        let path = response.url().path().to_owned();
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

/// Gives an upload up when `moved` stays the same for too long, also while waiting for the answer
async fn unless_stalled<T>(
    upload: impl Future<Output = Result<T, ApiError>>,
    mut moved: watch::Receiver<u64>,
    progress: OnProgress<'_>,
    limit: Duration,
) -> Result<T, ApiError> {
    tokio::pin!(upload);
    let mut sending = true;
    loop {
        let stalled = tokio::time::sleep(limit);
        tokio::select! {
            result = &mut upload => return result,
            changed = moved.changed(), if sending => {
                sending = changed.is_ok();
                progress(*moved.borrow_and_update());
            }
            _ = stalled => {
                warn!("the upload does not go on");
                return Err(ApiError::Unreachable);
            }
        }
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

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicU64, Ordering::SeqCst},
        time::Duration,
    };

    use tokio::{sync::watch, time::sleep};

    use super::{unless_stalled, ApiError};

    #[tokio::test]
    async fn only_an_upload_without_progress_is_given_up() {
        const LIMIT: Duration = Duration::from_millis(400);
        let seen = AtomicU64::new(0);
        let progress = |done| seen.store(done, SeqCst);

        // takes longer than the limit in total
        let (sent, moved) = watch::channel(0);
        let slow = async {
            for done in 1..=5 {
                sleep(LIMIT / 4).await;
                sent.send(done).unwrap();
            }
            drop(sent);
            sleep(LIMIT / 4).await;
            Ok("answer")
        };
        let answer = unless_stalled(slow, moved, &progress, LIMIT).await;
        assert_eq!(answer.unwrap(), "answer");
        assert_eq!(seen.load(SeqCst), 5);

        for sent_all in [false, true] {
            let (sent, moved) = watch::channel(0);
            let sent = (!sent_all).then_some(sent);
            let stuck = std::future::pending::<Result<(), ApiError>>();
            let result = unless_stalled(stuck, moved, &progress, LIMIT).await;
            assert!(matches!(result, Err(ApiError::Unreachable)));
            drop(sent);
        }
    }
}
