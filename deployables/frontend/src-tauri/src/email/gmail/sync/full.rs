use std::collections::HashSet;

use google_gmail1::api::ListMessagesResponse;
use log::{error, info};

use crate::email::repo::{MessageRef, NeedsCacheInvalidate};
use crate::{jobs::UpdateChannel, AppError, Progress, ProgressReporter};

use super::{GmailApiError, GmailClient};

impl GmailClient {
    /// Makes the local mailbox match Gmail, downloading only the messages we don't have.
    pub(super) async fn full_sync(
        &self,
        updates: UpdateChannel,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        // TODO: include spam/trash? decide: lazy sync inboxes?

        // capture the mailbox historyId BEFORE listing, so changes made mid-sync aren't lost
        let (_, profile) = self
            .client
            .users()
            .get_profile("me")
            .delegate(&mut self.quota.retrying(Some(&updates)).await)
            .doit()
            .await?;
        let history_id = profile
            .history_id
            .ok_or(AppError::GmailResponseIncomplete)?;
        let total = profile.messages_total.and_then(|n| u64::try_from(n).ok());

        updates.report_message("Listing emails".into());
        let listed = self
            .list_message_refs(None, &updates, |listed| {
                updates.report(Progress::Update {
                    completed: listed,
                    out_of: Some(total.unwrap_or_default().max(listed)),
                })
            })
            .await?;
        // the list decides what gets deleted, so don't trust an empty one without a second source
        if listed.is_empty() && total != Some(0) {
            error!("gmail listed no messages, but the profile has {total:?}");
            return Err(AppError::GmailResponseIncomplete);
        }

        self.repo.insert_skeleton_messages(&listed).await?;
        // drop messages deleted remotely, before backfill so they aren't refetched
        let listed: HashSet<String> = listed.into_iter().map(|m| m.id).collect();
        let deleted = self.repo.delete_messages_not_in(&listed).await?;

        // Message bodies never change, only their labels do. Listing each label costs a few
        // requests, refetching every cached message would cost one request per message.
        updates.report_message("Updating labels".into());
        let relabeled = self.refresh_cached_labels(&updates).await?;

        let loaded = self.backfill_messages(&updates).await?;

        self.repo.commit_history_id(history_id).await?;
        info!(
            "full sync of account_id={} done: {} messages, history_id={history_id}",
            self.account_id,
            listed.len()
        );
        Ok(deleted | relabeled | loaded)
    }

    /// All messages of the mailbox, or only those carrying `label`.
    /// Calls `on_page` with the number of messages listed so far.
    async fn list_message_refs(
        &self,
        label: Option<&str>,
        updates: &UpdateChannel,
        on_page: impl Fn(u64),
    ) -> Result<Vec<MessageRef>, AppError> {
        let mut refs = Vec::new();
        let mut page_token = None;
        loop {
            let page = match self
                .list_messages_page(label, page_token.as_deref(), updates)
                .await
            {
                // the label was deleted in Gmail, so no message carries it anymore
                Err(GmailApiError::Failure(400 | 404))
                    if label.is_some() && page_token.is_none() =>
                {
                    return Ok(refs)
                }
                page => page?,
            };
            // `messages` is absent when there are none
            for message in page.messages.into_iter().flatten() {
                refs.push(MessageRef::try_from(message)?);
            }
            on_page(refs.len() as u64);
            page_token = page.next_page_token;
            if page_token.is_none() {
                return Ok(refs);
            }
        }
    }

    /// one page of up to 500 message ids, optionally only those carrying `label`
    /// https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list
    async fn list_messages_page(
        &self,
        label: Option<&str>,
        page_token: Option<&str>,
        updates: &UpdateChannel,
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
        let (_, res) = call.doit().await?;
        Ok(res)
    }

    /// Make the labels of all cached messages match Gmail, without fetching the messages.
    /// Changes made while this runs are picked up by the next partial sync.
    async fn refresh_cached_labels(
        &self,
        updates: &UpdateChannel,
    ) -> Result<NeedsCacheInvalidate, AppError> {
        let labels = self.repo.label_ids().await?;
        let mut changed = NeedsCacheInvalidate::No;
        for (i, label) in labels.iter().enumerate() {
            let members = self
                .list_message_refs(Some(label), updates, |_| {})
                .await?
                .into_iter()
                .map(|m| m.id)
                .collect();
            changed |= self.repo.set_label_members(label, &members).await?;
            updates.report(Progress::Update {
                completed: i as u64 + 1,
                out_of: Some(labels.len() as u64),
            });
        }
        Ok(changed)
    }
}
