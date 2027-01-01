//! Paces all Gmail requests of an account below its quota, and retries idempotent reads.

use std::sync::Mutex;
use std::time::Duration;

use google_gmail1::common::{Delegate, MethodInfo, Response, Retry};
use google_gmail1::hyper_util::client::legacy::Error as HttpError;
use log::warn;
use tokio::time::Instant;

use super::GmailApiError;
use crate::jobs::UpdateChannel;

/// Quota units of a request, by the method id the generated client passes to [`Delegate::begin`].
/// The id doesn't tell the format, so every get is assumed to be `format=full`.
/// https://developers.google.com/workspace/gmail/api/reference/quota
fn cost(method: &str) -> u32 {
    match method {
        "gmail.users.getProfile" | "gmail.users.labels.list" => 1,
        "gmail.users.history.list" => 2,
        "gmail.users.messages.list" | "gmail.users.messages.modify" | "gmail.users.drafts.list" => {
            5
        }
        "gmail.users.drafts.create" | "gmail.users.drafts.delete" => 10,
        "gmail.users.drafts.update" => 15,
        "gmail.users.messages.batchModify" => 50,
        "gmail.users.messages.get" | "gmail.users.drafts.get" => 60,
        "gmail.users.drafts.send" => 100,
        _ => {
            warn!("no quota cost known for {method}");
            200
        }
    }
}

/// Request budget of one account, shared by everything that talks to Gmail for it.
/// Gmail allows 6000 units per minute and user. We use 5000 plus a burst of 900,
/// so no single minute goes over.
pub(super) struct Quota {
    /// requests start in the order they asked, so the backfill can't starve drafts
    turn: tokio::sync::Mutex<()>,
    /// when all units spent so far are paid off; may run ahead of now by `BURST`
    paid_off: Mutex<Instant>,
    per_unit: Duration,
}

impl Quota {
    /// 5000 units per minute
    const PER_UNIT: Duration = Duration::from_millis(12);
    const BURST: Duration = Duration::from_millis(12 * 900);

    pub fn new() -> Self {
        Self {
            turn: tokio::sync::Mutex::new(()),
            paid_off: Mutex::new(Instant::now()),
            per_unit: Self::PER_UNIT,
        }
    }

    /// Requests cost nothing, but still slow down when throttled. For the mock.
    pub fn unlimited() -> Self {
        Self {
            per_unit: Duration::ZERO,
            ..Self::new()
        }
    }

    /// True while everything spent is paid off, so background work takes nothing from anybody
    pub fn idle(&self) -> bool {
        *self.paid_off.lock().unwrap() <= Instant::now()
    }

    /// Waits until an idempotent request may start. Pass the result to `.delegate(&mut ..)`.
    /// `updates` tells the user when Gmail throttles us or the connection drops.
    pub async fn retrying(&self, updates: Option<&UpdateChannel>) -> Backoff<'_> {
        self.acquire().await;
        Backoff {
            quota: self,
            units: 0,
            retry: true,
            attempt: 0,
            updates: updates.cloned(),
        }
    }

    /// Like `retrying`, but never retries: a lost response would repeat the write.
    pub async fn single_attempt(&self) -> Backoff<'_> {
        Backoff {
            retry: false,
            ..self.retrying(None).await
        }
    }

    /// Waits until the account has headroom. [`Backoff`] charges the request once it starts.
    // ponytail: a request on another thread can pass in between; the 100 units of headroom cover it
    async fn acquire(&self) {
        let _turn = self.turn.lock().await;
        loop {
            let wait = self
                .paid_off
                .lock()
                .unwrap()
                .saturating_duration_since(Instant::now())
                .saturating_sub(Self::BURST);
            if wait.is_zero() {
                return;
            }
            // check again afterwards, `pause` may have moved the deadline
            tokio::time::sleep(wait).await;
        }
    }

    fn charge(&self, units: u32) {
        let mut paid_off = self.paid_off.lock().unwrap();
        *paid_off = (*paid_off).max(Instant::now()) + self.per_unit * units;
    }

    /// Hold back new requests for `delay`, and pay for the `units` retried after it.
    fn pause(&self, delay: Duration, units: u32) {
        let mut paid_off = self.paid_off.lock().unwrap();
        *paid_off = (*paid_off).max(Instant::now() + delay + Self::BURST) + self.per_unit * units;
    }
}

/// Created by [`Quota`], one per request.
pub(super) struct Backoff<'a> {
    quota: &'a Quota,
    units: u32,
    retry: bool,
    attempt: u32,
    updates: Option<UpdateChannel>,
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
    fn begin(&mut self, info: MethodInfo) {
        self.units = cost(info.id);
        self.quota.charge(self.units);
    }

    fn http_error(&mut self, err: &HttpError) -> Retry {
        warn!("gmail connection error: {err:?}");
        let retry = self.next(Self::NETWORK_RETRIES);
        if let (Retry::After(_), Some(updates)) = (&retry, &self.updates) {
            updates.report_message("Connection lost, retrying");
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
                    updates.report_message("Gmail rate limit reached, slowing down");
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
        gmail.base_url(url.clone());
        gmail.root_url(url); // uploads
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
            .delegate(&mut Quota::new().retrying(None).await)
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
            .delegate(&mut Quota::new().retrying(None).await)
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
        let mut backoff = quota.retrying(None).await;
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
        quota.charge(900);
        quota.acquire().await;
        quota.charge(10);
        assert!(start.elapsed() < Duration::from_millis(100));
        quota.acquire().await;
        assert!(start.elapsed() >= Duration::from_millis(110));
    }

    #[tokio::test]
    async fn rate_limited_write_is_not_retried_but_pauses_the_account() {
        let gmail = mock_gmail(vec![(403, error_body(403, "rateLimitExceeded"))]).await;
        let quota = Quota::new();
        let err = gmail
            .users()
            .drafts_delete("me", "d")
            .delegate(&mut quota.single_attempt().await)
            .doit()
            .await
            .unwrap_err();
        assert!(matches!(
            GmailApiError::from(err),
            GmailApiError::RateLimited
        ));
        let blocked = tokio::time::timeout(Duration::from_millis(200), quota.acquire()).await;
        assert!(blocked.is_err());
    }

    /// A typo in a route id would silently fall back to the default cost.
    #[tokio::test]
    async fn every_route_we_call_has_its_cost() {
        use google_gmail1::api::Draft;
        use std::io::Cursor;

        // no responses, so every request fails right after `begin`
        let gmail = mock_gmail(vec![]).await;
        let users = || gmail.users();
        let mime = || "message/rfc822".parse().unwrap();
        let body = || Cursor::new(Vec::new());
        let quota = Quota::new();
        macro_rules! charged {
            ($call:expr, $send:ident $(, $arg:expr)*) => {{
                let mut backoff = quota.single_attempt().await;
                let _ = $call.delegate(&mut backoff).$send($($arg),*).await;
                backoff.units
            }};
        }

        assert_eq!(charged!(users().get_profile("me"), doit), 1);
        assert_eq!(charged!(users().labels_list("me"), doit), 1);
        assert_eq!(charged!(users().history_list("me"), doit), 2);
        assert_eq!(charged!(users().messages_list("me"), doit), 5);
        assert_eq!(charged!(users().messages_get("me", "m"), doit), 60);
        let modify = users().messages_modify(Default::default(), "me", "m");
        assert_eq!(charged!(modify, doit), 5);
        let batch = users().messages_batch_modify(Default::default(), "me");
        assert_eq!(charged!(batch, doit), 50);
        assert_eq!(charged!(users().drafts_list("me"), doit), 5);
        assert_eq!(charged!(users().drafts_get("me", "d"), doit), 60);
        assert_eq!(charged!(users().drafts_delete("me", "d"), doit), 10);
        let create = users().drafts_create(Draft::default(), "me");
        assert_eq!(charged!(create, upload, body(), mime()), 10);
        let update = users().drafts_update(Draft::default(), "me", "d");
        assert_eq!(charged!(update, upload, body(), mime()), 15);
        let send = users().drafts_send(Draft::default(), "me");
        assert_eq!(charged!(send, upload, body(), mime()), 100);
    }
}
