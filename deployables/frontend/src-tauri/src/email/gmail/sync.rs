//! Keeps the local copy of a mailbox in step with Gmail,
//! see https://developers.google.com/workspace/gmail/api/guides/sync
//!
//! The history cursor only moves after everything before it is stored. Applying the same history
//! twice is safe, so a sync that stops anywhere is picked up by the next one.

use std::future::ready;

use futures::{Stream, StreamExt, TryStreamExt};
use log::{error, info, warn};

use crate::email::gmail::repo::MessageStream;
use crate::email::repo::{AccountConfig, HistoryID, Label, MessageSkeleton, NeedsCacheInvalidate};
use crate::error::{SqlxDbErrorKind, SqlxError};
use crate::{jobs::UpdateChannel, AppError, InvalidateEvent, Progress, ProgressReporter};

use super::{GmailApiError, GmailClient};

mod full;
mod partial;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SyncMode {
    /// Apply the history since the last sync, or do a full sync if that is not possible.
    Incremental,
    /// Compare the whole mailbox.
    Full,
}

/// Which cached data a sync has changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncChanges {
    labels: NeedsCacheInvalidate,
    messages: NeedsCacheInvalidate,
}

impl SyncChanges {
    /// For a failed sync, which may have stored some data before the error.
    pub const UNKNOWN: Self = Self {
        labels: NeedsCacheInvalidate::Yes,
        messages: NeedsCacheInvalidate::Yes,
    };

    /// The frontend caches that are stale now.
    pub fn invalidations(self, account_id: i64) -> Vec<InvalidateEvent> {
        let mut events = Vec::new();
        if self.labels == NeedsCacheInvalidate::Yes {
            events.push(InvalidateEvent::Accounts);
        }
        if self.messages == NeedsCacheInvalidate::Yes {
            let account_id = account_id.to_string();
            events.push(InvalidateEvent::ListMessages {
                account_id: account_id.clone(),
            });
            events.push(InvalidateEvent::GetMessage { account_id });
        }
        events
    }
}

/// How far a failure reaches. Decides whether a sync can work around it.
#[derive(Debug, PartialEq)]
enum FailureScope {
    /// Only this message or history is unusable: skip the message, or replace the history
    /// with a full sync.
    Item,
    /// Everything else would fail the same way: stop, the next sync resumes from the old cursor.
    Account,
}

impl FailureScope {
    fn of(error: &AppError) -> Self {
        match error {
            AppError::GmailApiErr(e) => match e {
                GmailApiError::HttpError
                | GmailApiError::RateLimited
                | GmailApiError::DailyLimitExceeded
                | GmailApiError::MissingToken
                | GmailApiError::Failure(401 | 403) => Self::Account,
                GmailApiError::Failure(_)
                | GmailApiError::BadRequest
                | GmailApiError::JsonDecodeError
                | GmailApiError::UploadSizeLimitExceeded { .. }
                | GmailApiError::MissingAPIKey
                | GmailApiError::Cancelled
                | GmailApiError::FieldClash
                | GmailApiError::Io => Self::Item,
            },
            // the data violates a constraint, e.g. it has a label that was created just now
            AppError::Sqlx(SqlxError::Database {
                kind:
                    SqlxDbErrorKind::UniqueViolation
                    | SqlxDbErrorKind::ForeignKeyViolation
                    | SqlxDbErrorKind::NotNullViolation
                    | SqlxDbErrorKind::CheckViolation,
            }) => Self::Item,
            // disk full, database locked, pool closed, ...
            AppError::Sqlx(_) => Self::Account,
            _ => Self::Item,
        }
    }
}

/// Result of downloading messages.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Backfill {
    stored: u64,
    /// failed on their own, they stay skeletons and are retried by the next sync
    skipped: u64,
}

impl Backfill {
    fn add(self, download: Download) -> Self {
        match download {
            Download::Stored => Self {
                stored: self.stored + 1,
                ..self
            },
            Download::Skipped => Self {
                skipped: self.skipped + 1,
                ..self
            },
        }
    }
}

enum Download {
    Stored,
    Skipped,
}

impl GmailClient {
    /// Synchronizes this account. Syncs of the same account run one after another: a full sync
    /// would delete messages that another sync adds after the mailbox was listed.
    pub async fn sync(
        &self,
        mode: SyncMode,
        updates: UpdateChannel,
    ) -> Result<SyncChanges, AppError> {
        let _running = self.sync_lock.lock().await;

        updates.report_message("Loading labels".into());
        let labels = self.sync_labels(Some(&updates)).await?;

        let AccountConfig::Gmail { history_id, .. } = self.repo.get_account_config().await?;
        info!(
            "sync account_id={} mode={mode:?} history_id={history_id:?}",
            self.account_id
        );

        let incremental = match (mode, history_id) {
            (SyncMode::Incremental, HistoryID::LastSynced(start)) => Some(
                updates
                    .run("sync", "Apply changes", |updates| {
                        self.partial_sync(start, updates)
                    })
                    .await,
            ),
            (SyncMode::Full, _) | (_, HistoryID::KnownStale) => None,
        };

        let messages = match incremental {
            Some(Ok(changed)) => changed,
            Some(Err(e)) if FailureScope::of(&e) == FailureScope::Account => {
                error!("partial sync stopped, keeping the old cursor: {e:?}");
                return Err(e);
            }
            failed_or_skipped => {
                if let Some(Err(e)) = failed_or_skipped {
                    warn!("partial sync failed, trying full sync: {e:?}");
                }
                updates
                    .run("sync", "Compare whole mailbox", |updates| {
                        self.full_sync(updates)
                    })
                    .await?
            }
        };

        Ok(SyncChanges { labels, messages })
    }

    /// Stores new labels. They sort messages into inboxes and include the user's own ones.
    pub(super) async fn sync_labels(
        &self,
        updates: Option<&UpdateChannel>,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        let (_, res) = self
            .client
            .users()
            .labels_list("me")
            .delegate(&mut self.quota.retrying(updates).await)
            .doit()
            .await?;

        let mut changed = NeedsCacheInvalidate::No;
        for label in res.labels.ok_or(AppError::GmailMissingLabels)? {
            changed |= self.repo.add_label(Label::try_from(label)?).await?;
        }
        Ok(changed)
    }

    /// Downloads all messages that are only known by id, as a job of its own if there are any.
    // ponytail: a permanently unparseable message retries on every sync; add a failure counter or backoff once that shows up in logs
    async fn backfill_messages(
        &self,
        updates: &UpdateChannel,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        let MessageStream { stream, total } = self.repo.stream_message_skeletons().await?;
        if total == 0 {
            return Ok(NeedsCacheInvalidate::No);
        }
        let result = updates
            .run(
                "backfill",
                format!("Load emails ({total})"),
                |updates| async move {
                    let result = self.fetch_messages(stream, total, &updates).await?;
                    if result.skipped > 0 {
                        updates.report_message(
                            format!("{} emails failed, retrying next sync", result.skipped).into(),
                        );
                    }
                    Ok::<_, AppError>(result)
                },
            )
            .await?;
        info!("backfill account_id={}: {result:?}", self.account_id);
        Ok((result.stored > 0).into())
    }

    /// Stops at the first account-wide failure, so the caller doesn't commit its cursor.
    async fn fetch_messages(
        &self,
        skeletons: impl Stream<Item = Result<MessageSkeleton, AppError>>,
        total: u64,
        updates: &UpdateChannel,
    ) -> Result<Backfill, AppError> {
        skeletons
            .map(|skeleton| async { self.download(skeleton?, updates).await })
            .buffer_unordered(Self::N_FETCH_WORKERS)
            .try_fold(Backfill::default(), |result, download| {
                let result = result.add(download);
                let completed = result.stored + result.skipped;
                updates.report(Progress::Update {
                    completed,
                    out_of: Some(total.max(completed)),
                });
                ready(Ok(result))
            })
            .await
    }

    /// `Err` only for account-wide failures.
    async fn download(
        &self,
        skeleton: MessageSkeleton,
        updates: &UpdateChannel,
    ) -> Result<Download, AppError> {
        let id = &skeleton.provider_msg_id;
        match self.fetch_and_store(id, updates).await {
            Ok(()) => Ok(Download::Stored),
            Err(e) => {
                let scope = FailureScope::of(&e);
                error!("failed to load message id={id} scope={scope:?}: {e:?}");
                match scope {
                    FailureScope::Item => Ok(Download::Skipped),
                    FailureScope::Account => Err(e),
                }
            }
        }
    }

    async fn fetch_and_store(&self, id: &str, updates: &UpdateChannel) -> Result<(), AppError> {
        let (_, msg) = self
            .client
            .users()
            .messages_get("me", id)
            .format("full")
            .delegate(&mut self.quota.retrying(Some(updates)).await)
            .doit()
            .await?;
        self.repo.backfill_message(Self::parse_message(msg)?).await
    }
}

#[cfg(test)]
mod tests;
