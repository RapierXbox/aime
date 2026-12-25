use std::collections::HashSet;

use google_gmail1::api::ListMessagesResponse;
use log::{error, info, trace};
use tauri::ipc::Channel;

use crate::email::repo::{AccountConfig, HistoryID, MessageSkeleton, NeedsCacheInvalidate};
use crate::{AppError, InvalidateEvent, Progress, ProgressReporter};

use super::{GmailApiError, GmailClient};

impl GmailClient {
    // https://developers.google.com/workspace/gmail/api/guides/sync#full-sync
    // todo: return u64
    pub async fn full_sync(
        &self,
        updates: Channel<Progress>,
    ) -> Result<Vec<InvalidateEvent>, AppError> {
        // TODO: include spam/trash? decide: lazy sync inboxes?

        // capture the mailbox historyId BEFORE listing, so changes made mid-sync aren't lost
        let (_, profile) = self
            .client
            .users()
            .get_profile("me")
            .delegate(&mut self.quota.retrying(Some(&updates)).await)
            .doit()
            .await
            .map_err(GmailApiError::from)?;
        let Some(history_id) = profile.history_id else {
            error!("get_profile returned no history_id {profile:#?}");
            return Err(AppError::GmailResponseIncomplete);
        };

        updates.report_message("Full Sync: Fetching Emails".into());
        let listed_ids = self
            .fetch_and_store_message_skeletons(updates.clone())
            .await?;

        let mut events = Vec::new();
        // drop messages deleted remotely, before backfill so they aren't refetched
        let status = self.repo.delete_messages_not_in(&listed_ids).await?;
        self.add_message_events(status, &mut events);

        // Message bodies never change, only their labels do. Listing each label costs a few
        // requests, refetching every cached message would cost one request per message.
        updates.report_message("Updating Labels".into());
        let status = self.refresh_cached_labels(&updates).await?;
        self.add_message_events(status, &mut events);

        // only download messages we don't have yet
        updates.report_message("Loading Emails".into());
        let status = self
            .backfill_messages(self.repo.stream_message_skeletons().await?, updates.clone())
            .await?;
        self.add_message_events(status, &mut events);

        info!(
            "full_sync: finished backfilling all messages for account_id={}",
            self.account_id
        );
        let config = self.repo.get_account_config().await?;

        let AccountConfig::Gmail { scopes, .. } = config;

        let new_config = AccountConfig::Gmail {
            history_id: HistoryID::LastSynced(history_id.to_string()),
            scopes,
        };

        info!(
            "full sync: updated account config account_id={}, new config={new_config:?}",
            self.account_id
        );

        self.repo.set_account_config(&new_config).await?;

        Ok(events)
    }

    /// Synchronize and store the message skeletons from users.messages.list,
    /// returning the ids of every listed message
    async fn fetch_and_store_message_skeletons(
        &self,
        progress: Channel<Progress>,
    ) -> Result<HashSet<String>, AppError> {
        // https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list
        // list the first 500 messages
        let res = self.list_messages_page(None, None, &progress).await?;

        let messages = match res.messages {
            Some(messages) => messages,
            // an empty mailbox has no messages field
            None if res.next_page_token.is_none() && res.result_size_estimate == Some(0) => {
                Vec::new()
            }
            None => {
                error!("messages_list returned no messages field");
                return Err(AppError::GmailResponseIncomplete);
            }
        };

        self.repo.insert_skeleton_messages(&messages).await?;
        let mut listed_ids: HashSet<String> =
            messages.iter().filter_map(|m| m.id.clone()).collect();

        let mut next_page_token = res.next_page_token;
        // until no new page token is returned,
        while let Some(token) = next_page_token {
            // how many mails there are is only known at the end
            progress.report(Progress::Update {
                completed: 0,
                out_of: Some(1),
            });
            progress.report_message(format!("Listing mails, {} found", listed_ids.len()).into());

            info!("fetching messages page token={token}");

            // fetch the next 500 results
            let res = self
                .list_messages_page(None, Some(&token), &progress)
                .await?;

            let Some(messages) = &res.messages else {
                error!("messages_list returned no messages field {res:#?}");
                if res.next_page_token.is_none() {
                    break;
                } else {
                    return Err(AppError::GmailResponseIncomplete);
                }
            };

            // and insert them into the table to be stored later
            self.repo.insert_skeleton_messages(&messages).await?;
            listed_ids.extend(messages.iter().filter_map(|m| m.id.clone()));

            next_page_token = res.next_page_token;
        }

        trace!(
            "full_sync: finished listing all messages for account_id={}",
            self.account_id
        );

        Ok(listed_ids)
    }

    /// one page of up to 500 message ids, optionally only those carrying `label`
    async fn list_messages_page(
        &self,
        label: Option<&str>,
        page_token: Option<&str>,
        updates: &Channel<Progress>,
    ) -> Result<ListMessagesResponse, GmailApiError> {
        let mut backoff = self.quota.retrying(Some(updates)).await;
        let mut call = self
            .client
            .users()
            .messages_list("me")
            .include_spam_trash(true)
            .max_results(500)
            .delegate(&mut backoff);
        if let Some(label) = label {
            call = call.add_label_ids(label);
        }
        if let Some(token) = page_token {
            call = call.page_token(token);
        }
        let (_, res) = call.doit().await.map_err(|e| {
            error!("failed to list messages: {e:#?}");
            GmailApiError::from(e)
        })?;
        Ok(res)
    }

    /// Make the labels of all cached messages match Gmail, without fetching the messages.
    /// Changes made while this runs are picked up by the next partial sync.
    async fn refresh_cached_labels(
        &self,
        updates: &Channel<Progress>,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        let labels = self.repo.label_ids().await?;
        let total = labels.len() as u64;
        let mut changed = NeedsCacheInvalidate::No;

        for (i, label) in labels.iter().enumerate() {
            let mut ids = HashSet::new();
            let mut page_token = None;
            loop {
                let res = match self
                    .list_messages_page(Some(label), page_token.as_deref(), updates)
                    .await
                {
                    Ok(res) => res,
                    // the label was deleted in Gmail, so no message carries it anymore
                    Err(GmailApiError::Failure(400 | 404)) if page_token.is_none() => break,
                    Err(e) => return Err(e.into()),
                };
                // `messages` is absent for labels without messages
                ids.extend(res.messages.into_iter().flatten().filter_map(|m| m.id));
                page_token = res.next_page_token;
                if page_token.is_none() {
                    break;
                }
            }

            if let NeedsCacheInvalidate::Yes = self.repo.set_label_members(label, &ids).await? {
                changed = NeedsCacheInvalidate::Yes;
            }
            updates.report(Progress::Update {
                completed: i as u64 + 1,
                out_of: Some(total),
            });
        }

        Ok(changed)
    }

    /// fetch, parse and store a single message, backfilling a message skeleton
    pub(super) async fn fetch_and_store_skeleton(
        &self,
        s: MessageSkeleton,
        updates: &Channel<Progress>,
    ) -> Result<(), AppError> {
        let (_, msg) = self
            .client
            .users()
            .messages_get("me", &s.provider_msg_id)
            .format("full")
            .delegate(&mut self.quota.retrying(Some(updates)).await)
            .doit()
            .await?;

        let message = GmailClient::parse_message(msg)?;

        self.repo.backfill_message(message).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::email::gmail::retry::tests::mock_gmail;
    use crate::DbPool;
    use serde_json::json;

    /// The mock answers in order, so an extra `messages.get` for the cached message
    /// would receive a wrong response and fail the sync.
    #[tokio::test]
    async fn full_sync_of_an_empty_mailbox_works() {
        // one connection, since every connection to sqlite::memory: is its own database
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        let config = r#"{"Gmail":{"history_id":"KnownStale","scopes":[]}}"#;
        sqlx::query("INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (1, 'a@b.c', 'test', ?)")
            .bind(config)
            .execute(&db)
            .await
            .unwrap();
        let gmail = mock_gmail(vec![
            (200, json!({"historyId": "7"}).to_string()),
            (200, json!({"resultSizeEstimate": 0}).to_string()),
        ])
        .await;
        let client = GmailClient::new(1, db.clone(), "a@b.c".into(), gmail);
        client.full_sync(Channel::new(|_| Ok(()))).await.unwrap();

        let stored: String = sqlx::query_scalar("SELECT account_config FROM email_accounts")
            .fetch_one(&db)
            .await
            .unwrap();
        assert!(stored.contains(r#""LastSynced":"7""#), "{stored}");
    }

    #[tokio::test]
    async fn full_sync_downloads_only_missing_messages_and_refreshes_labels() {
        // a file, since every pooled connection to sqlite::memory: is its own database
        let path =
            std::env::temp_dir().join(format!("aime-full-sync-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = DbPool::connect(&format!("sqlite:{}?mode=rwc", path.display()))
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        let config = AccountConfig::Gmail {
            history_id: HistoryID::KnownStale,
            scopes: vec![],
        };
        sqlx::query("INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (1, 'a@b.c', 'test', ?)")
            .bind(serde_json::to_string(&config).unwrap())
            .execute(&db)
            .await
            .unwrap();
        for sql in [
            "INSERT INTO labels (account_id, id, name, type) VALUES (1, 'GONE', 'GONE', 'user'), (1, 'INBOX', 'INBOX', 'system'), (1, 'STARRED', 'STARRED', 'system')",
            "INSERT INTO messages (account_id, provider_msg_id, internal_date) VALUES (1, 'cached', 1)",
            "INSERT INTO message_has_label (account_id, provider_msg_id, label_id) VALUES (1, 'cached', 'GONE'), (1, 'cached', 'INBOX')",
        ] {
            sqlx::query(sql).execute(&db).await.unwrap();
        }

        let both = json!({"messages": [{"id": "cached", "threadId": "t"}, {"id": "new", "threadId": "t"}]});
        let gmail = mock_gmail(vec![
            (200, json!({"historyId": "7"}).to_string()),
            (200, both.to_string()),
            // GONE
            (
                400,
                json!({"error": {"code": 400, "message": "Invalid label"}}).to_string(),
            ),
            // INBOX: archived remotely
            (200, json!({}).to_string()),
            // STARRED
            (200, both.to_string()),
            // messages.get of "new"
            (
                200,
                json!({"id": "new", "threadId": "t", "internalDate": "2", "labelIds": ["STARRED"],
                "payload": {"mimeType": "text/plain", "headers": [], "body": {"size": 0}}})
                .to_string(),
            ),
        ])
        .await;
        let client = GmailClient::new(1, db.clone(), "a@b.c".into(), gmail);
        client.full_sync(Channel::new(|_| Ok(()))).await.unwrap();

        let labels: Vec<(String, String)> =
            sqlx::query_as("SELECT provider_msg_id, label_id FROM message_has_label ORDER BY 1, 2")
                .fetch_all(&db)
                .await
                .unwrap();
        let missing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE internal_date IS NULL")
                .fetch_one(&db)
                .await
                .unwrap();
        db.close().await;
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            labels,
            [("cached", "STARRED"), ("new", "STARRED")].map(|(m, l)| (m.into(), l.into()))
        );
        assert_eq!(missing, 0);
    }
}
