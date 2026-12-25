//! Fetches the mails of `message_refetch` again, one at a time and only while nothing else talks to
//! Gmail for the account. Goes on at the next start where it stopped, and never deletes a mail.

use std::{sync::Arc, time::Duration};

use log::{error, info, warn};
use tauri::{async_runtime, AppHandle};
use tauri_specta::Event;
use tokio::time::sleep;

use super::{GmailApiError, GmailClient};
use crate::{AppError, InvalidateEvent};

/// Between two mails, about half of the quota of an account then
const PAUSE: Duration = Duration::from_millis(1500);
/// While a sync or anything else uses the quota
const BUSY_PAUSE: Duration = Duration::from_secs(10);
/// After an error that every mail would run into, like being offline
const ERROR_PAUSE: Duration = Duration::from_secs(600);
/// A mail that fails this often stays as it is
const TRIES: i64 = 3;
/// The list is loaded again after this many mails
const REPORT_EVERY: u32 = 50;

#[derive(Debug, PartialEq)]
pub(super) enum Refetched {
    Nothing,
    Stored,
    Skipped,
}

pub fn spawn(client: Arc<GmailClient>, app: AppHandle) {
    async_runtime::spawn(async move {
        let mut unreported = 0;
        loop {
            if !client.quota.idle() {
                sleep(BUSY_PAUSE).await;
                continue;
            }
            let result = client.refetch_next().await;
            match result {
                Ok(Refetched::Stored) => unreported += 1,
                Ok(Refetched::Nothing | Refetched::Skipped) => {}
                Err(ref e) => warn!("stopped fetching stored mails again for now: {e:?}"),
            }
            let done = matches!(result, Ok(Refetched::Nothing));
            if unreported >= REPORT_EVERY || (done && unreported > 0) {
                unreported = 0;
                let account_id = client.account_id().to_string();
                for event in [
                    InvalidateEvent::ListMessages {
                        account_id: account_id.clone(),
                    },
                    InvalidateEvent::GetMessage { account_id },
                ] {
                    if let Err(e) = event.emit(&app) {
                        error!("failed to emit {event:?}: {e:?}");
                    }
                }
            }
            if done {
                return;
            }
            sleep(if result.is_ok() { PAUSE } else { ERROR_PAUSE }).await;
        }
    });
}

impl GmailClient {
    /// The newest mail of the queue. An error is one of the account, the mail stays queued then.
    pub(super) async fn refetch_next(&self) -> Result<Refetched, AppError> {
        let next: Option<String> = sqlx::query_scalar(
            "SELECT q.provider_msg_id FROM message_refetch AS q
             JOIN messages AS m USING (account_id, provider_msg_id)
             WHERE q.account_id = ? ORDER BY q.tries, m.internal_date DESC LIMIT 1",
        )
        .bind(self.account_id)
        .fetch_optional(&self.db)
        .await?;
        let Some(id) = next else {
            return Ok(Refetched::Nothing);
        };

        match self.refetch(&id).await {
            Ok(()) => {
                info!("fetched message id={id} again");
                self.unqueue(&id).await?;
                Ok(Refetched::Stored)
            }
            Err(AppError::GmailApiErr(e)) if e.is_recurring_err() => Err(e.into()),
            // gone at Gmail, the next sync sees to that
            Err(AppError::GmailApiErr(GmailApiError::Failure(404))) => {
                self.unqueue(&id).await?;
                Ok(Refetched::Skipped)
            }
            Err(e) => {
                warn!("could not fetch message id={id} again: {e:?}");
                sqlx::query(
                    "UPDATE message_refetch SET tries = tries + 1
                     WHERE account_id = ? AND provider_msg_id = ?",
                )
                .bind(self.account_id)
                .bind(&id)
                .execute(&self.db)
                .await?;
                sqlx::query("DELETE FROM message_refetch WHERE account_id = ? AND tries >= ?")
                    .bind(self.account_id)
                    .bind(TRIES)
                    .execute(&self.db)
                    .await?;
                Ok(Refetched::Skipped)
            }
        }
    }

    async fn refetch(&self, id: &str) -> Result<(), AppError> {
        let (_, message) = self
            .client
            .users()
            .messages_get("me", id)
            .format("full")
            .delegate(&mut self.quota.retrying(None).await)
            .doit()
            .await?;
        let mut message = GmailClient::parse_message(message)?;
        // the labels are the business of the sync, storing the mail would replace them
        message.label_ids = sqlx::query_scalar(
            "SELECT label_id FROM message_has_label WHERE account_id = ? AND provider_msg_id = ?",
        )
        .bind(self.account_id)
        .bind(id)
        .fetch_all(&self.db)
        .await?;
        self.repo.backfill_message(message).await
    }

    async fn unqueue(&self, id: &str) -> Result<(), AppError> {
        sqlx::query("DELETE FROM message_refetch WHERE account_id = ? AND provider_msg_id = ?")
            .bind(self.account_id)
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::email::gmail::retry::tests::mock_gmail;
    use crate::DbPool;

    #[tokio::test]
    async fn stored_mails_are_queued_once_and_fetched_without_losing_anything() {
        // one connection, since every connection to sqlite::memory: is its own database
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        for sql in [
            "DROP TABLE message_refetch",
            "INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (1, 'a@b.c', 'test', '{}')",
            "INSERT INTO labels (account_id, id, name, type) VALUES (1, 'STARRED', 'STARRED', 'system')",
            "INSERT INTO messages (account_id, provider_msg_id, internal_date, from_addr) VALUES
                (1, 'encoded', 5, '=?utf-8?q?J=C3=BCrgen?= <j@x.de>'),
                (1, 'empty', 4, 'a@x.de'),
                (1, 'gone', 3, NULL),
                (1, 'fine', 2, 'a@x.de'),
                (1, 'skeleton', NULL, NULL)",
            "INSERT INTO message_contents (account_id, provider_msg_id, mime_type, body) VALUES
                (1, 'encoded', 'text/plain', 'old'), (1, 'fine', 'text/plain', 'b')",
            "INSERT INTO message_has_label (account_id, provider_msg_id, label_id) VALUES (1, 'encoded', 'STARRED')",
        ] {
            sqlx::query(sql).execute(&db).await.unwrap();
        }
        sqlx::raw_sql(include_str!("../../../migrations/0009_message_refetch.sql"))
            .execute(&db)
            .await
            .unwrap();

        let encoded = json!({"id": "encoded", "threadId": "t", "internalDate": "5", "labelIds": [],
            "payload": {"mimeType": "text/plain",
                "headers": [{"name": "From", "value": "=?utf-8?q?J=C3=BCrgen?= <j@x.de>"}],
                "body": {"size": 2, "data": "aGk="}}});
        // only an attachment, so there is no body to store
        let attachment = json!({"id": "empty", "threadId": "t", "internalDate": "4",
            "payload": {"mimeType": "application/pdf", "filename": "a.pdf", "headers": [],
                "body": {"attachmentId": "x", "size": 1}}});
        let gmail = mock_gmail(vec![
            (
                401,
                json!({"error": {"code": 401, "message": "revoked"}}).to_string(),
            ),
            (200, encoded.to_string()),
            (200, attachment.to_string()),
            (
                404,
                json!({"error": {"code": 404, "message": "gone"}}).to_string(),
            ),
        ])
        .await;
        let client = GmailClient::new(1, db.clone(), "a@b.c".into(), gmail);

        // nothing is given up when the account has a problem
        assert!(client.refetch_next().await.is_err());
        for expected in [
            Refetched::Stored,
            Refetched::Stored,
            Refetched::Skipped,
            Refetched::Nothing,
        ] {
            assert_eq!(client.refetch_next().await.unwrap(), expected);
        }

        let (from, body): (String, String) = sqlx::query_as(
            "SELECT from_addr, body FROM messages JOIN message_contents USING (account_id, provider_msg_id)
             WHERE provider_msg_id = 'encoded'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(
            (from.as_str(), body.as_str()),
            ("\"Jürgen\" <j@x.de>", "hi")
        );
        for (table, rows) in [("messages", 5), ("message_has_label", 1)] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&db)
                .await
                .unwrap();
            assert_eq!(count, rows, "{table}");
        }
    }
}
