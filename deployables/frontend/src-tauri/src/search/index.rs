//! Embeds the mail that has no vector yet, in the background and one batch at a time
//!
//! The database knows what is done, so this can stop anywhere and go on later.

use std::time::Duration;

use futures::FutureExt;
use log::{info, warn};
use tauri::async_runtime;

use super::{store::MailId, MailSearch, SearchIndexState};
use crate::aime::AimeError;

/// first pause when the server cannot be reached or fails, doubled each time up to the last
const RETRY_SECS: (u32, u32) = (15, 300);
/// Answers in a row that make no sense until it waits for the user. The server takes credits for each.
const MAX_UNREADABLE: u32 = 3;

type Result<T> = std::result::Result<T, AimeError>;

/// Since the last batch that worked
#[derive(Default)]
pub(super) struct Failures {
    in_a_row: u32,
    unreadable: u32,
}

impl Failures {
    /// Counts a failure. `None`: only the user can do something about it
    pub(super) fn retry_in_secs(&mut self, e: &AimeError) -> Option<u32> {
        let pause = (RETRY_SECS.0 << self.in_a_row.min(8)).min(RETRY_SECS.1);
        self.in_a_row += 1;
        match e {
            AimeError::OutOfCredits | AimeError::LoggedOut => None,
            AimeError::RateLimited { retry_after_secs } | AimeError::Busy { retry_after_secs } => {
                Some((*retry_after_secs).max(1))
            }
            AimeError::BadResponse => {
                self.unreadable += 1;
                (self.unreadable < MAX_UNREADABLE).then_some(pause)
            }
            _ => Some(pause),
        }
    }
}

impl MailSearch {
    /// Never returns. Sleeps until there is new mail, the user asks or a pause is over.
    pub async fn run(&self) {
        let mut failures = Failures::default();
        loop {
            let pause = match self.index_pending(&mut failures).await {
                Ok(()) => None,
                Err(error) => {
                    warn!("indexing mail stopped: {error}");
                    let retry_in_secs = failures.retry_in_secs(&error);
                    // mail that came during the run is no reason to try again at once
                    let _ = self.wake.notified().now_or_never();
                    self.update(|it| {
                        it.state = SearchIndexState::Stopped {
                            error,
                            retry_in_secs,
                        }
                    });
                    retry_in_secs
                }
            };
            match pause {
                None => self.wake.notified().await,
                Some(secs) => {
                    let pause = Duration::from_secs(secs.into());
                    let _ = tokio::time::timeout(pause, self.wake.notified()).await;
                }
            }
        }
    }

    pub(super) async fn index_pending(&self, failures: &mut Failures) -> Result<()> {
        // mails that the server cannot handle, the next run tries them again
        let mut left_out = Vec::new();
        loop {
            let mut pending = self.store.pending().await?;
            pending.retain(|it| !left_out.contains(it));
            let (indexed, total) = self.store.count().await?;
            let enabled = self.store.enabled().await?;
            let work_left = enabled && !pending.is_empty();
            self.update(|it| {
                it.enabled = enabled;
                it.indexed = indexed as u32;
                it.total = total as u32;
                it.state = if work_left {
                    SearchIndexState::Running
                } else {
                    SearchIndexState::Idle
                };
            });
            if !work_left {
                return Ok(());
            }

            match self.index(&pending, failures, &mut left_out).await {
                // turned off on the way, the next round sees that
                Ok(()) | Err(AimeError::SearchOff) => {}
                Err(e) => return Err(e),
            }
        }
    }

    async fn index(
        &self,
        pending: &[MailId],
        failures: &mut Failures,
        left_out: &mut Vec<MailId>,
    ) -> Result<()> {
        let mut rest = pending;
        let mut max_batch = self.embedder.max_batch();
        let mut batch_size = max_batch;

        while !rest.is_empty() && self.store.enabled().await? {
            let batch = &rest[..batch_size.min(rest.len())];
            match self.index_batch(batch).await {
                Ok(()) => {
                    rest = &rest[batch.len()..];
                    batch_size = (batch_size * 2).min(max_batch);
                    *failures = Failures::default();
                    self.update(|it| it.indexed += batch.len() as u32);
                }
                // one mail that the server fails on must not hold up all others, so look for it
                Err(e) if batch.len() > 1 && is_about_the_batch(&e) => {
                    batch_size = batch.len() / 2;
                    if e == (AimeError::Server { status: 504 }) {
                        max_batch = batch_size; // too slow for more at once
                    }
                }
                Err(e) if is_about_the_batch(&e) => {
                    // the mail or the server? any other text tells
                    let other = self.embed_mail(&["mail".to_owned()]).await?;
                    warn!("left out a mail that cannot be embedded: {e}");
                    self.store
                        .save_failure(&rest[0], &other.model, other.dim)
                        .await?;
                    left_out.push(rest[0].clone());
                    rest = &rest[1..];
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    async fn index_batch(&self, batch: &[MailId]) -> Result<()> {
        let mut mails = Vec::with_capacity(batch.len());
        for id in batch {
            mails.extend(self.store.mail(id).await?);
        }
        // parsing html takes a while
        let documents = async_runtime::spawn_blocking(move || {
            mails
                .into_iter()
                .map(|mail| (mail.id, mail.text.document()))
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| AimeError::Database)?;

        let (mut ids, mut texts, mut without_text) = (Vec::new(), Vec::new(), Vec::new());
        for (id, document) in documents {
            match document {
                Some(text) => {
                    ids.push(id);
                    texts.push(text);
                }
                None => without_text.push(id),
            }
        }
        if !texts.is_empty() {
            let embeddings = self.embed_mail(&texts).await?;
            self.store.save(&ids, &embeddings).await?;
        }
        self.store.save_without_text(&without_text).await?;
        info!("indexed {} mails", batch.len());
        Ok(())
    }
}

/// The server answered, but not to these texts. Rejected, a crash of the model or too much at once.
fn is_about_the_batch(e: &AimeError) -> bool {
    matches!(
        e,
        AimeError::Rejected { .. } | AimeError::Server { status: 500 | 504 }
    )
}
