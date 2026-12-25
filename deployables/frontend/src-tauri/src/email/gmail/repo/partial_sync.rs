use google_gmail1::api::History;

use crate::email::repo::{MessageRef, MissingField, NeedsCacheInvalidate};
use crate::AppError;

/// One change of the mailbox, from users.history.list.
#[derive(Debug, PartialEq)]
pub enum HistoryChange {
    MessageAdded(MessageRef),
    LabelsAdded { msg_id: String, labels: Vec<String> },
    LabelsRemoved { msg_id: String, labels: Vec<String> },
    MessageDeleted { msg_id: String },
}

impl HistoryChange {
    /// Flattens the records, in the order the changes have to be applied.
    /// Fails if any change is unclear, because skipping it would leave the mailbox wrong for good.
    pub fn parse_all(history: Vec<History>) -> Result<Vec<Self>, MissingField> {
        let mut changes = Vec::new();
        for record in history {
            for added in record.messages_added.into_iter().flatten() {
                changes.push(Self::MessageAdded(message_ref(added.message)?));
            }
            for added in record.labels_added.into_iter().flatten() {
                changes.push(Self::LabelsAdded {
                    msg_id: message_ref(added.message)?.id,
                    labels: added.label_ids.ok_or(MissingField::LabelIds)?,
                });
            }
            for removed in record.labels_removed.into_iter().flatten() {
                changes.push(Self::LabelsRemoved {
                    msg_id: message_ref(removed.message)?.id,
                    labels: removed.label_ids.ok_or(MissingField::LabelIds)?,
                });
            }
            for deleted in record.messages_deleted.into_iter().flatten() {
                changes.push(Self::MessageDeleted {
                    msg_id: message_ref(deleted.message)?.id,
                });
            }
        }
        Ok(changes)
    }
}

fn message_ref(message: Option<google_gmail1::api::Message>) -> Result<MessageRef, MissingField> {
    message.ok_or(MissingField::MsgId)?.try_into()
}

impl super::GmailRepo {
    /// Applies all changes or none. Applying them again has no effect.
    pub async fn apply_history(
        &self,
        changes: Vec<HistoryChange>,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        let mut tx = self.db_pool.begin().await?;
        let mut changed_rows = 0;

        for change in changes {
            match change {
                HistoryChange::MessageAdded(message) => {
                    changed_rows +=
                        Self::insert_skeleton(self.account_id, &message, &mut *tx).await?;
                }
                HistoryChange::LabelsAdded { msg_id, labels } => {
                    for label in labels {
                        // Only for downloaded messages: a skeleton gets its labels with its
                        // content, and a message we don't have is deleted later in the history.
                        changed_rows += sqlx::query!(
                            "INSERT INTO message_has_label (account_id, provider_msg_id, label_id)
                             SELECT account_id, provider_msg_id, ? FROM messages
                             WHERE account_id = ? AND provider_msg_id = ? AND internal_date IS NOT NULL
                             ON CONFLICT DO NOTHING",
                            label,
                            self.account_id,
                            msg_id
                        )
                        .execute(&mut *tx)
                        .await?
                        .rows_affected();
                    }
                }
                HistoryChange::LabelsRemoved { msg_id, labels } => {
                    for label in labels {
                        changed_rows += sqlx::query!(
                            "DELETE FROM message_has_label WHERE account_id = ? AND provider_msg_id = ? AND label_id = ?",
                            self.account_id,
                            msg_id,
                            label
                        )
                        .execute(&mut *tx)
                        .await?
                        .rows_affected();
                    }
                }
                HistoryChange::MessageDeleted { msg_id } => {
                    changed_rows += sqlx::query!(
                        "DELETE FROM messages WHERE account_id = ? AND provider_msg_id = ?",
                        self.account_id,
                        msg_id,
                    )
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                }
            }
        }

        tx.commit().await?;
        Ok((changed_rows > 0).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use google_gmail1::api::{
        HistoryLabelAdded, HistoryMessageAdded, HistoryMessageDeleted, Message,
    };

    #[test]
    fn unclear_history_is_an_error() {
        let record = History {
            labels_added: Some(vec![HistoryLabelAdded {
                label_ids: Some(vec!["INBOX".into()]),
                message: Some(Message::default()),
            }]),
            ..Default::default()
        };
        assert!(matches!(
            HistoryChange::parse_all(vec![record]),
            Err(MissingField::MsgId)
        ));
    }

    #[tokio::test]
    async fn draft_replacement_history_does_not_delete_the_local_draft() {
        use crate::email::drafts::{
            model::{Draft, DraftFields},
            store::Store,
        };
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::query("INSERT INTO email_accounts(id,email,account_name,account_config) VALUES(1,'me@example.com','Test','{}')").execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO messages(account_id,provider_msg_id,thread_id) VALUES(1,'old','thread')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let store = Store(pool.clone());
        let draft = Draft::new(1, DraftFields::default());
        store.insert(&draft).await.unwrap();
        let repo = super::super::GmailRepo::new(pool.clone(), 1);
        repo.apply_history(
            HistoryChange::parse_all(vec![History {
                messages_deleted: Some(vec![HistoryMessageDeleted {
                    message: Some(Message {
                        id: Some("old".into()),
                        ..Default::default()
                    }),
                }]),
                messages_added: Some(vec![HistoryMessageAdded {
                    message: Some(Message {
                        id: Some("new".into()),
                        thread_id: Some("thread".into()),
                        ..Default::default()
                    }),
                }]),
                ..Default::default()
            }])
            .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(store.get(&draft.id).await.unwrap().id, draft.id);
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT provider_msg_id FROM messages WHERE account_id=1")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(ids, ["new"]);
    }
}
