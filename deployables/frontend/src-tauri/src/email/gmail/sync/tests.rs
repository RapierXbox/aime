//! The mock answers in order, so an extra or missing request fails the sync.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{json, Value};

use super::*;
use crate::email::gmail::retry::tests::mock_gmail;
use crate::DbPool;

struct Mailbox {
    db: DbPool,
    path: std::path::PathBuf,
}

impl Mailbox {
    /// Has the labels INBOX and STARRED, and the downloaded message "cached" in INBOX.
    async fn new(history_id: Value) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // a file, since every pooled connection to sqlite::memory: is its own database
        let path = std::env::temp_dir().join(format!(
            "aime-sync-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        let db = DbPool::connect(&format!("sqlite:{}?mode=rwc", path.display()))
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        let config = json!({"Gmail": {"history_id": history_id, "scopes": ["s"]}});
        sqlx::query("INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (1, 'a@b.c', 'test', ?)")
            .bind(config.to_string())
            .execute(&db)
            .await
            .unwrap();
        let mailbox = Self { db, path };
        for sql in [
            "INSERT INTO labels (account_id, id, name, type) VALUES (1, 'INBOX', 'INBOX', 'system'), (1, 'STARRED', 'STARRED', 'system')",
            "INSERT INTO messages (account_id, provider_msg_id, internal_date) VALUES (1, 'cached', 1)",
            "INSERT INTO message_has_label (account_id, provider_msg_id, label_id) VALUES (1, 'cached', 'INBOX')",
        ] {
            mailbox.execute(sql).await;
        }
        mailbox
    }

    async fn execute(&self, sql: &str) {
        sqlx::query(sql).execute(&self.db).await.unwrap();
    }

    /// Syncs against a Gmail that lists its labels and then answers with `responses`.
    async fn sync(
        &self,
        mode: SyncMode,
        responses: Vec<(u16, Value)>,
    ) -> Result<SyncChanges, AppError> {
        let labels = ["INBOX", "STARRED"].map(|l| json!({"id": l, "name": l, "type": "system"}));
        let responses = std::iter::once((200, json!({"labels": labels})))
            .chain(responses)
            .map(|(status, body)| (status, body.to_string()))
            .collect();
        let gmail = mock_gmail(responses).await;
        GmailClient::new(1, self.db.clone(), "a@b.c".into(), gmail)
            .sync(mode, UpdateChannel::default())
            .await
    }

    /// ids with their labels, `None` for a message that isn't downloaded
    async fn messages(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT provider_msg_id, CASE WHEN internal_date IS NULL THEN NULL ELSE
                (SELECT COALESCE(GROUP_CONCAT(label_id), '') FROM message_has_label AS l
                 WHERE l.provider_msg_id = m.provider_msg_id) END
             FROM messages AS m ORDER BY 1",
        )
        .fetch_all(&self.db)
        .await
        .unwrap()
    }

    async fn history_id(&self) -> Value {
        let config: String = sqlx::query_scalar("SELECT account_config FROM email_accounts")
            .fetch_one(&self.db)
            .await
            .unwrap();
        serde_json::from_str::<Value>(&config).unwrap()["Gmail"]["history_id"].clone()
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

fn rows(expected: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    let own = |(id, labels): &(&str, Option<&str>)| (id.to_string(), labels.map(String::from));
    expected.iter().map(own).collect()
}

fn stub(id: &str) -> Value {
    json!({"id": id, "threadId": "t"})
}

fn message(id: &str, label: &str) -> Value {
    json!({"id": id, "threadId": "t", "internalDate": "2", "labelIds": [label],
        "payload": {"mimeType": "text/plain", "headers": [], "body": {"size": 0}}})
}

fn error_response(status: u16, reason: &str) -> (u16, Value) {
    let errors = [json!({"reason": reason})];
    let error = json!({"code": status, "message": "m", "errors": errors});
    (status, json!({ "error": error }))
}

#[tokio::test]
async fn full_sync_downloads_only_missing_messages_and_refreshes_labels() {
    let mailbox = Mailbox::new(json!("KnownStale")).await;
    mailbox
        .execute(
            "INSERT INTO labels (account_id, id, name, type) VALUES (1, 'GONE', 'GONE', 'user')",
        )
        .await;
    mailbox
        .execute("INSERT INTO message_has_label (account_id, provider_msg_id, label_id) VALUES (1, 'cached', 'GONE')")
        .await;
    let both = json!({"messages": [stub("cached"), stub("new")]});

    let changes = mailbox
        .sync(
            SyncMode::Incremental,
            vec![
                (200, json!({"historyId": "7", "messagesTotal": 2})),
                (200, both.clone()),
                error_response(400, "invalidArgument"), // GONE
                (200, json!({})),                       // INBOX: archived remotely
                (200, both),                            // STARRED
                (200, message("new", "STARRED")),
            ],
        )
        .await
        .unwrap();

    assert_eq!(changes.messages, NeedsCacheInvalidate::Yes);
    assert_eq!(changes.labels, NeedsCacheInvalidate::No);
    assert_eq!(
        mailbox.messages().await,
        rows(&[("cached", Some("STARRED")), ("new", Some("STARRED"))])
    );
    assert_eq!(mailbox.history_id().await, json!({"LastSynced": "7"}));
}

#[tokio::test]
async fn emptied_mailbox_syncs_but_an_unexpected_empty_list_deletes_nothing() {
    let mailbox = Mailbox::new(json!("KnownStale")).await;
    let profile = |total: u32| (200, json!({"historyId": "7", "messagesTotal": total}));

    let res = mailbox
        .sync(SyncMode::Full, vec![profile(1), (200, json!({}))])
        .await;
    assert!(matches!(res, Err(AppError::GmailResponseIncomplete)));
    assert_eq!(mailbox.messages().await, rows(&[("cached", Some("INBOX"))]));
    assert_eq!(mailbox.history_id().await, json!("KnownStale"));

    let empty = || (200, json!({}));
    let responses = vec![profile(0), empty(), empty(), empty()];
    mailbox.sync(SyncMode::Full, responses).await.unwrap();
    assert_eq!(mailbox.messages().await, rows(&[]));
}

#[tokio::test]
async fn partial_sync_reads_all_pages_and_can_replay_deleted_messages() {
    let mailbox = Mailbox::new(json!({"LastSynced": "5"})).await;
    let label = |id: &str| json!([{"message": stub(id), "labelIds": ["STARRED"]}]);

    mailbox
        .sync(
            SyncMode::Incremental,
            vec![
                (
                    200,
                    json!({"historyId": "8", "nextPageToken": "2", "history": [
                        {"messagesAdded": [{"message": stub("new")}]},
                        // an earlier sync already deleted this one
                        {"labelsAdded": label("deleted")},
                        {"messagesDeleted": [{"message": stub("deleted")}]},
                    ]}),
                ),
                // a page without changes isn't the last one
                (200, json!({"historyId": "9", "nextPageToken": "3"})),
                (
                    200,
                    json!({"historyId": "9", "history": [{"labelsAdded": label("cached")}]}),
                ),
                (200, message("new", "INBOX")),
            ],
        )
        .await
        .unwrap();

    assert_eq!(
        mailbox.messages().await,
        rows(&[("cached", Some("INBOX,STARRED")), ("new", Some("INBOX"))])
    );
    assert_eq!(mailbox.history_id().await, json!({"LastSynced": "8"}));
}

#[tokio::test]
async fn expired_or_unreadable_cursor_leads_to_a_full_sync() {
    let full = || {
        let list = json!({"messages": [stub("cached")]});
        vec![
            (200, json!({"historyId": "7", "messagesTotal": 1})),
            (200, list.clone()),
            (200, list),      // INBOX
            (200, json!({})), // STARRED
        ]
    };

    let expired = Mailbox::new(json!({"LastSynced": "5"})).await;
    let mut responses = full();
    responses.insert(0, error_response(404, "notFound"));
    let changes = expired.sync(SyncMode::Incremental, responses).await;
    assert_eq!(changes.unwrap().messages, NeedsCacheInvalidate::No);
    assert_eq!(expired.history_id().await, json!({"LastSynced": "7"}));

    let unreadable = Mailbox::new(json!({"LastSynced": "x"})).await;
    let changes = unreadable.sync(SyncMode::Incremental, full()).await;
    changes.unwrap();
    assert_eq!(unreadable.history_id().await, json!({"LastSynced": "7"}));
}

#[tokio::test]
async fn account_wide_failure_stops_and_keeps_the_cursor() {
    let mailbox = Mailbox::new(json!({"LastSynced": "5"})).await;
    let added = json!({"messagesAdded": [{"message": stub("new")}]});
    let history = json!({"historyId": "8", "history": [added]});

    let res = mailbox
        .sync(
            SyncMode::Incremental,
            vec![(200, history), error_response(403, "dailyLimitExceeded")],
        )
        .await;

    assert!(matches!(
        res,
        Err(AppError::GmailApiErr(GmailApiError::DailyLimitExceeded))
    ));
    assert_eq!(mailbox.history_id().await, json!({"LastSynced": "5"}));
    assert_eq!(
        mailbox.messages().await,
        rows(&[("cached", Some("INBOX")), ("new", None)])
    );
}

#[tokio::test]
async fn failure_of_one_message_is_skipped_and_stays_pending() {
    let mailbox = Mailbox::new(json!({"LastSynced": "5"})).await;
    let added = json!({"messagesAdded": [{"message": stub("new")}]});

    mailbox
        .sync(
            SyncMode::Incremental,
            vec![
                (200, json!({"historyId": "8", "history": [added]})),
                error_response(404, "notFound"),
            ],
        )
        .await
        .unwrap();

    assert_eq!(mailbox.history_id().await, json!({"LastSynced": "8"}));
    assert_eq!(
        mailbox.messages().await,
        rows(&[("cached", Some("INBOX")), ("new", None)])
    );
}

#[test]
fn broken_database_stops_the_sync_but_bad_data_does_not() {
    let database = |kind| AppError::Sqlx(SqlxError::Database { kind });
    for (error, scope) in [
        (
            database(SqlxDbErrorKind::ForeignKeyViolation),
            FailureScope::Item,
        ),
        (database(SqlxDbErrorKind::Other), FailureScope::Account),
        (
            AppError::Sqlx(SqlxError::PoolTimedOut),
            FailureScope::Account,
        ),
    ] {
        assert_eq!(FailureScope::of(&error), scope, "{error:?}");
    }
}
