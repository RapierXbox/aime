//! Paces all Gmail requests of an account below its quota, and retries idempotent reads.

use std::sync::Mutex;
use std::time::Duration;

use google_gmail1::common::{Delegate, Response, Retry};
use google_gmail1::hyper_util::client::legacy::Error as HttpError;
use log::warn;
use tauri::ipc::Channel;
use tokio::time::Instant;

use super::GmailApiError;
use crate::{Progress, ProgressReporter};

/// Quota units per request, `*_FULL` is for `format=full`.
/// https://developers.google.com/workspace/gmail/api/reference/quota
pub(super) mod cost {
    pub const GET_PROFILE: u32 = 1;
    pub const LABELS_LIST: u32 = 1;
    pub const HISTORY_LIST: u32 = 2;
    pub const MESSAGES_LIST: u32 = 5;
    pub const MESSAGES_GET_FULL: u32 = 60;
    pub const DRAFTS_LIST: u32 = 5;
    pub const DRAFTS_GET_FULL: u32 = 60;
    pub const DRAFTS_CREATE: u32 = 10;
    pub const DRAFTS_UPDATE: u32 = 15;
    pub const DRAFTS_DELETE: u32 = 10;
    pub const DRAFTS_SEND: u32 = 100;
}

/// Request budget of one account, shared by everything that talks to Gmail for it.
/// Gmail allows 6000 units per minute and user. We use 5000 plus a burst of 900,
/// so no single minute goes over.
pub(super) struct Quota {
    /// requests start in the order they asked, so the backfill can't starve drafts
    turn: tokio::sync::Mutex<()>,
    /// when all units spent so far are paid off; may run ahead of now by `BURST`
    paid_off: Mutex<Instant>,
}

impl Quota {
    /// 5000 units per minute
    const PER_UNIT: Duration = Duration::from_millis(12);
    const BURST: Duration = Duration::from_millis(12 * 900);

    pub fn new() -> Self {
        Self {
            turn: tokio::sync::Mutex::new(()),
            paid_off: Mutex::new(Instant::now()),
        }
    }

    /// Waits until an idempotent request may start. Pass the result to `.delegate(&mut ..)`.
    /// `updates` tells the user when Gmail throttles us or the connection drops.
    pub async fn retrying(&self, units: u32, updates: Option<&Channel<Progress>>) -> Backoff<'_> {
        self.acquire(units).await;
        Backoff {
            quota: self,
            units,
            retry: true,
            attempt: 0,
            updates: updates.cloned(),
        }
    }

    /// Like `retrying`, but never retries: a lost response would repeat the write.
    pub async fn single_attempt(&self, units: u32) -> Backoff<'_> {
        Backoff {
            retry: false,
            ..self.retrying(units, None).await
        }
    }

    async fn acquire(&self, units: u32) {
        let _turn = self.turn.lock().await;
        loop {
            let wait = {
                let mut paid_off = self.paid_off.lock().unwrap();
                let now = Instant::now();
                let wait = paid_off
                    .saturating_duration_since(now)
                    .saturating_sub(Self::BURST);
                if wait.is_zero() {
                    *paid_off = (*paid_off).max(now) + Self::PER_UNIT * units;
                    return;
                }
                wait
            };
            // check again afterwards, `pause` may have moved the deadline
            tokio::time::sleep(wait).await;
        }
    }

    /// Hold back new requests for `delay`, and pay for the `units` retried after it.
    fn pause(&self, delay: Duration, units: u32) {
        let mut paid_off = self.paid_off.lock().unwrap();
        *paid_off = (*paid_off).max(Instant::now() + delay + Self::BURST) + Self::PER_UNIT * units;
    }
}

/// Created by [`Quota`], one per request.
pub(super) struct Backoff<'a> {
    quota: &'a Quota,
    units: u32,
    retry: bool,
    attempt: u32,
    updates: Option<Channel<Progress>>,
}

impl Backoff<'_> {
    /// ~3s in total, a dead connection should fail quickly
    const NETWORK_RETRIES: u32 = 2;
    /// 1+2+4+8+16+32+32 = 95s, outlasts Gmail's one-minute quota window
    const SERVER_RETRIES: u32 = 7;
    /// for the other requests, when the throttled one isn't retried
    const ABORT_PAUSE: Duration = Duration::from_secs(5);

    fn next(&mut self, max_retries: u32) -> Retry {
        if !self.retry || self.attempt >= max_retries {
            return Retry::Abort;
        }
        let secs = (1 << self.attempt).min(32);
        self.attempt += 1;
        Retry::After(Duration::from_millis(
            secs * 1000 + rand::random_range(0..1000),
        ))
    }
}

impl Delegate for Backoff<'_> {
    fn http_error(&mut self, err: &HttpError) -> Retry {
        warn!("gmail connection error: {err:?}");
        let retry = self.next(Self::NETWORK_RETRIES);
        if let (Retry::After(_), Some(updates)) = (&retry, &self.updates) {
            updates.report_message("Connection lost, retrying".into());
        }
        retry
    }

    fn http_failure(&mut self, res: &Response, body: Option<&serde_json::Value>) -> Retry {
        let error = GmailApiError::from_response(res.status().as_u16(), body);
        warn!(
            "gmail returned {}: {error:?} {}",
            res.status(),
            body.map(|b| b["error"]["message"].to_string())
                .unwrap_or_default()
        );
        match error {
            GmailApiError::RateLimited => {
                if let Some(updates) = &self.updates {
                    updates.report_message("Gmail rate limit reached, slowing down".into());
                }
                let retry = self.next(Self::SERVER_RETRIES);
                // the quota is per account, so every other request has to wait too
                match retry {
                    Retry::After(delay) => self.quota.pause(delay, self.units),
                    Retry::Abort => self.quota.pause(Self::ABORT_PAUSE, 0),
                }
                retry
            }
            GmailApiError::Failure(500..=599) => self.next(Self::SERVER_RETRIES),
            _ => Retry::Abort,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::email::gmail::GmailApiClient;
    use google_gmail1::{hyper_rustls, hyper_util};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Real generated client talking to a local server that answers with `responses` in order.
    pub(in crate::email::gmail) async fn mock_gmail(
        responses: Vec<(u16, String)>,
    ) -> GmailApiClient {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for (status, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let _ = sock.read(&mut [0; 8192]).await.unwrap();
                let res = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(res.as_bytes()).await.unwrap();
            }
        });
        let client =
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build(
                    hyper_rustls::HttpsConnectorBuilder::new()
                        .with_native_roots()
                        .unwrap()
                        .https_or_http()
                        .enable_http1()
                        .build(),
                );
        let mut gmail = GmailApiClient::new(client, "token".to_string());
        gmail.base_url(url);
        gmail
    }

    fn error_body(code: u16, reason: &str) -> String {
        json!({"error": {"code": code, "message": "m", "errors": [{"reason": reason}]}}).to_string()
    }

    #[tokio::test]
    async fn rate_limit_is_retried_until_success() {
        let gmail = mock_gmail(vec![
            (403, error_body(403, "rateLimitExceeded")),
            (200, json!({"historyId": "7"}).to_string()),
        ])
        .await;
        let (_, profile) = gmail
            .users()
            .get_profile("me")
            .delegate(&mut Quota::new().retrying(cost::GET_PROFILE, None).await)
            .doit()
            .await
            .unwrap();
        assert_eq!(profile.history_id, Some(7));
    }

    #[tokio::test]
    async fn permission_error_is_not_retried_and_keeps_its_status() {
        let gmail = mock_gmail(vec![(403, error_body(403, "insufficientPermissions"))]).await;
        let err = gmail
            .users()
            .get_profile("me")
            .delegate(&mut Quota::new().retrying(cost::GET_PROFILE, None).await)
            .doit()
            .await
            .unwrap_err();
        assert!(matches!(
            GmailApiError::from(err),
            GmailApiError::Failure(403)
        ));
    }

    #[test]
    fn classifies_quota_errors() {
        let classify = |code, reason: &str| {
            let body = serde_json::from_str(&error_body(code, reason)).unwrap();
            GmailApiError::from_response(code, Some(&body))
        };
        assert!(matches!(
            classify(403, "userRateLimitExceeded"),
            GmailApiError::RateLimited
        ));
        assert!(matches!(
            classify(403, "dailyLimitExceeded"),
            GmailApiError::DailyLimitExceeded
        ));
        assert!(matches!(
            GmailApiError::from_response(429, None),
            GmailApiError::RateLimited
        ));
        assert!(matches!(
            classify(404, "notFound"),
            GmailApiError::Failure(404)
        ));
    }

    #[tokio::test]
    async fn backoff_outlasts_the_quota_window_then_gives_up() {
        let quota = Quota::new();
        let mut backoff = quota.retrying(1, None).await;
        let mut total = Duration::ZERO;
        while let Retry::After(d) = backoff.next(Backoff::SERVER_RETRIES) {
            total += d;
        }
        assert!(total > Duration::from_secs(60) && total < Duration::from_secs(120));
    }

    #[tokio::test]
    async fn requests_are_paced_once_the_burst_is_spent() {
        let quota = Quota::new();
        let start = Instant::now();
        quota.acquire(900).await;
        quota.acquire(10).await;
        assert!(start.elapsed() < Duration::from_millis(100));
        quota.acquire(1).await;
        assert!(start.elapsed() >= Duration::from_millis(110));
    }

    #[tokio::test]
    async fn rate_limited_write_is_not_retried_but_pauses_the_account() {
        let gmail = mock_gmail(vec![(403, error_body(403, "rateLimitExceeded"))]).await;
        let quota = Quota::new();
        let err = gmail
            .users()
            .drafts_delete("me", "d")
            .delegate(&mut quota.single_attempt(cost::DRAFTS_DELETE).await)
            .doit()
            .await
            .unwrap_err();
        assert!(matches!(
            GmailApiError::from(err),
            GmailApiError::RateLimited
        ));
        let blocked = tokio::time::timeout(Duration::from_millis(200), quota.acquire(1)).await;
        assert!(blocked.is_err());
    }
}
