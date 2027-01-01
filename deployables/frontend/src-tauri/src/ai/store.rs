//! Chats in the local database

use sqlx::{Row, SqliteConnection};

use super::{
    chat::{ChatMessage, ChatStatus, ChatSummary, MailRef, PermissionMode},
    AiError,
};
use crate::{
    email::{drafts::model::DraftFields, repo::Message},
    DbPool,
};

type Result<T> = std::result::Result<T, AiError>;

// Keep saved chats and tool decisions in sync while Auto is hidden.
fn effective_mode(mode: PermissionMode) -> PermissionMode {
    match mode {
        PermissionMode::Auto => PermissionMode::Ask,
        other => other,
    }
}

#[derive(Clone)]
pub struct Store(pub DbPool);

/// A draft as the model knows it
pub struct ChatDraft {
    pub draft_id: String,
    /// as the model left it
    pub written: DraftFields,
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Store {
    pub async fn create(&self, id: &str, title: &str, mode: PermissionMode) -> Result<()> {
        let now = now();
        sqlx::query!(
            "INSERT INTO chats (id, title, mode, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            id,
            title,
            mode,
            now,
            now
        )
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query!("DELETE FROM chats WHERE id = ?", id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Chats that were created when the app ended, before their first message was saved
    pub async fn delete_empty(&self) -> Result<()> {
        sqlx::query!("DELETE FROM chats WHERE id NOT IN (SELECT chat_id FROM chat_messages)")
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Newest first
    pub async fn list(&self) -> Result<Vec<ChatSummary>> {
        self.summaries(None).await
    }

    pub async fn summary(&self, id: &str) -> Result<ChatSummary> {
        let found = self.summaries(Some(id)).await?.pop();
        found.ok_or(AiError::ChatNotFound)
    }

    async fn summaries(&self, id: Option<&str>) -> Result<Vec<ChatSummary>> {
        let chats = sqlx::query!(
            r#"SELECT id AS "id!", title, mode AS "mode: PermissionMode", status AS "status: ChatStatus", updated_at,
                (SELECT COUNT(*) FROM chat_drafts cd JOIN drafts d ON d.id = cd.draft_id
                 WHERE cd.chat_id = chats.id
                    AND json_extract(d.data, '$.status') NOT IN ('Sent', 'Deleted')) AS "open_drafts!: u32"
             FROM chats WHERE ?1 IS NULL OR id = ?1
             ORDER BY updated_at DESC, id"#,
            id
        )
        .fetch_all(&self.0)
        .await?;
        let mut mails = self.mails_by_chat(id, true).await?;
        Ok(chats
            .into_iter()
            .map(|it| ChatSummary {
                mails: mails.remove(&it.id).unwrap_or_default(),
                id: it.id,
                title: it.title,
                mode: effective_mode(it.mode),
                status: it.status,
                open_drafts: it.open_drafts,
                updated_at: it.updated_at,
            })
            .collect())
    }

    async fn mails_by_chat(
        &self,
        id: Option<&str>,
        only_used: bool,
    ) -> Result<std::collections::HashMap<String, Vec<MailRef>>> {
        let rows = sqlx::query!(
            r#"SELECT chat_id, n AS "n: u32", account_id, provider_msg_id, subject, from_addr, internal_date
             FROM chat_mails WHERE (?1 IS NULL OR chat_id = ?1) AND (used = 1 OR ?2 = 0)
             ORDER BY chat_id, n"#,
            id,
            only_used
        )
        .fetch_all(&self.0)
        .await?;
        let mut by_chat = std::collections::HashMap::<String, Vec<MailRef>>::new();
        for it in rows {
            by_chat.entry(it.chat_id).or_default().push(MailRef {
                n: it.n,
                account_id: it.account_id.to_string(),
                message_id: it.provider_msg_id,
                subject: it.subject,
                from: it.from_addr,
                date: it.internal_date,
            });
        }
        Ok(by_chat)
    }

    pub async fn mails(&self, id: &str) -> Result<Vec<MailRef>> {
        Ok(self
            .mails_by_chat(Some(id), false)
            .await?
            .remove(id)
            .unwrap_or_default())
    }

    pub async fn mode(&self, id: &str) -> Result<PermissionMode> {
        let mode = sqlx::query_scalar!(
            r#"SELECT mode AS "mode: PermissionMode" FROM chats WHERE id = ?"#,
            id
        )
        .fetch_optional(&self.0)
        .await?;
        mode.map(effective_mode).ok_or(AiError::ChatNotFound)
    }

    pub async fn set_mode(&self, id: &str, mode: PermissionMode) -> Result<()> {
        sqlx::query!("UPDATE chats SET mode = ? WHERE id = ?", mode, id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn set_title(&self, id: &str, title: &str) -> Result<()> {
        sqlx::query!("UPDATE chats SET title = ? WHERE id = ?", title, id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn set_status(&self, id: &str, status: ChatStatus) -> Result<()> {
        sqlx::query!("UPDATE chats SET status = ? WHERE id = ?", status, id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn with_status(&self, status: ChatStatus) -> Result<Vec<String>> {
        Ok(
            sqlx::query_scalar!(r#"SELECT id AS "id!" FROM chats WHERE status = ?"#, status)
                .fetch_all(&self.0)
                .await?,
        )
    }

    /// Oldest first
    pub async fn messages(&self, id: &str) -> Result<Vec<ChatMessage>> {
        let rows = sqlx::query_scalar!(
            "SELECT data FROM chat_messages WHERE chat_id = ? ORDER BY seq",
            id
        )
        .fetch_all(&self.0)
        .await?;
        rows.iter()
            .map(|it| Ok(serde_json::from_str(it)?))
            .collect()
    }

    pub async fn save_message(&self, id: &str, message: &ChatMessage) -> Result<()> {
        let data = serde_json::to_string(message)?;
        let now = now();
        let mut tx = self.0.begin().await?;
        sqlx::query!(
            "INSERT INTO chat_messages (chat_id, seq, data) VALUES (?, ?, ?)
             ON CONFLICT (chat_id, seq) DO UPDATE SET data = excluded.data",
            id,
            message.seq,
            data
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("UPDATE chats SET updated_at = ? WHERE id = ?", now, id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_message(&self, id: &str, seq: u32) -> Result<()> {
        sqlx::query!(
            "DELETE FROM chat_messages WHERE chat_id = ? AND seq = ?",
            id,
            seq
        )
        .execute(&self.0)
        .await?;
        Ok(())
    }

    /// Gives every mail its number in the chat, the same as before if it has one
    pub async fn number_mails(
        &self,
        id: &str,
        mails: &[(i64, Message)],
        used: bool,
    ) -> Result<Vec<MailRef>> {
        let mut tx = self.0.begin().await?;
        let mut numbered = Vec::with_capacity(mails.len());
        for (account_id, mail) in mails {
            numbered.push(number_mail(&mut tx, id, *account_id, mail, used).await?);
        }
        tx.commit().await?;
        Ok(numbered)
    }

    pub async fn number_draft(
        &self,
        id: &str,
        draft_id: &str,
        written: &DraftFields,
    ) -> Result<u32> {
        let written = serde_json::to_string(written)?;
        let n = sqlx::query_scalar!(
            r#"INSERT INTO chat_drafts (chat_id, n, draft_id, written)
             VALUES (?1, (SELECT COALESCE(MAX(n), 0) + 1 FROM chat_drafts WHERE chat_id = ?1), ?2, ?3)
             ON CONFLICT (chat_id, draft_id) DO UPDATE SET written = excluded.written
             RETURNING n AS "n!: u32""#,
            id,
            draft_id,
            written
        )
        .fetch_one(&self.0)
        .await?;
        Ok(n)
    }

    pub async fn draft(&self, id: &str, n: u32) -> Result<Option<ChatDraft>> {
        let row = sqlx::query!(
            "SELECT draft_id, written FROM chat_drafts WHERE chat_id = ? AND n = ?",
            id,
            n
        )
        .fetch_optional(&self.0)
        .await?;
        row.map(|it| {
            Ok(ChatDraft {
                draft_id: it.draft_id,
                written: serde_json::from_str(&it.written)?,
            })
        })
        .transpose()
    }

    /// Id and address of every account
    pub async fn accounts(&self) -> Result<Vec<(i64, String)>> {
        let rows = sqlx::query!("SELECT id, email FROM email_accounts ORDER BY id")
            .fetch_all(&self.0)
            .await?;
        Ok(rows.into_iter().map(|it| (it.id, it.email)).collect())
    }

    /// The mails of the conversation that `message_id` is part of, oldest first
    pub async fn thread(&self, account_id: i64, message_id: &str) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar!(
            "SELECT provider_msg_id FROM messages
             WHERE account_id = ?1 AND internal_date IS NOT NULL
                AND thread_id = (SELECT thread_id FROM messages WHERE account_id = ?1 AND provider_msg_id = ?2)
                AND NOT EXISTS (SELECT 1 FROM message_has_label l
                    WHERE l.account_id = messages.account_id AND l.provider_msg_id = messages.provider_msg_id
                        AND l.label_id IN ('SPAM', 'TRASH', 'DRAFT'))
             ORDER BY internal_date",
            account_id,
            message_id
        )
        .fetch_all(&self.0)
        .await?)
    }
}

async fn number_mail(
    db: &mut SqliteConnection,
    id: &str,
    account_id: i64,
    mail: &Message,
    used: bool,
) -> Result<MailRef> {
    let row = sqlx::query(
        "INSERT INTO chat_mails (chat_id, n, account_id, provider_msg_id, subject, from_addr, internal_date, used)
         VALUES (?1, (SELECT COALESCE(MAX(n), 0) + 1 FROM chat_mails WHERE chat_id = ?1), ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (chat_id, account_id, provider_msg_id) DO UPDATE SET used = MAX(used, excluded.used)
         RETURNING n",
    )
    .bind(id)
    .bind(account_id)
    .bind(&mail.provider_msg_id)
    .bind(&mail.subject)
    .bind(&mail.from_addr)
    .bind(mail.internal_date)
    .bind(used)
    .fetch_one(db)
    .await?;
    Ok(MailRef {
        n: row.try_get("n")?,
        account_id: account_id.to_string(),
        message_id: mail.provider_msg_id.clone().unwrap_or_default(),
        subject: mail.subject.clone(),
        from: mail.from_addr.clone(),
        date: mail.internal_date,
    })
}
