use google_gmail1::api::ListHistoryResponse;
use log::info;

use crate::email::gmail::repo::HistoryChange;
use crate::email::repo::NeedsCacheInvalidate;
use crate::{jobs::UpdateChannel, AppError, ProgressReporter};

use super::GmailClient;

/// Everything that happened in the mailbox since a cursor.
struct MailboxHistory {
    changes: Vec<HistoryChange>,
    /// where the next partial sync starts
    next_start: u64,
}

impl GmailClient {
    /// Applies the changes since `start`. Gmail answers 404 when it no longer has that history.
    pub(super) async fn partial_sync(
        &self,
        start: u64,
        updates: UpdateChannel,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        updates.report_message("Loading changes".into());
        let history = self.fetch_history(start, &updates).await?;
        info!(
            "history of account_id={}: {} changes from {start} to {}",
            self.account_id,
            history.changes.len(),
            history.next_start
        );

        let applied = self.repo.apply_history(history.changes).await?;
        let loaded = self.backfill_messages(&updates).await?;

        self.repo.commit_history_id(history.next_start).await?;
        Ok(applied | loaded)
    }

    /// Loads all pages before anything is applied, so unusable history changes nothing.
    async fn fetch_history(
        &self,
        start: u64,
        updates: &UpdateChannel,
    ) -> Result<MailboxHistory, AppError> {
        let first = self.history_page(start, None, updates).await?;
        // later pages may already report a newer id, whose changes the first page doesn't have
        let next_start = first.history_id.ok_or(AppError::GmailResponseIncomplete)?;

        let mut changes = HistoryChange::parse_all(first.history.unwrap_or_default())?;
        let mut page_token = first.next_page_token;
        while let Some(token) = page_token {
            // `history` is absent when a page has no changes
            let page = self.history_page(start, Some(&token), updates).await?;
            changes.extend(HistoryChange::parse_all(page.history.unwrap_or_default())?);
            page_token = page.next_page_token;
        }

        Ok(MailboxHistory {
            changes,
            next_start,
        })
    }

    async fn history_page(
        &self,
        start: u64,
        page_token: Option<&str>,
        updates: &UpdateChannel,
    ) -> Result<ListHistoryResponse, AppError> {
        let mut backoff = self.quota.retrying(Some(updates)).await;
        let mut call = self
            .client
            .users()
            .history_list("me")
            .start_history_id(start)
            .delegate(&mut backoff);
        if let Some(token) = page_token {
            call = call.page_token(token);
        }
        let (_, res) = call.doit().await?;
        Ok(res)
    }
}
