//! Vectors and settings of the search in the local database

use futures::TryStreamExt;
use sqlx::{Row, SqliteConnection};

use super::{text::MailText, Embeddings};
use crate::{email::repo::Message, DbPool};

type Result<T> = std::result::Result<T, sqlx::Error>;

const ENABLED: &str = "mail_search";

#[derive(Debug, Clone, PartialEq)]
pub struct MailId {
    pub account_id: i64,
    pub provider_msg_id: String,
}

pub struct Mail {
    pub id: MailId,
    /// as in the mail list, without contents
    pub message: Message,
    pub text: MailText,
}

pub struct Store(pub DbPool);

impl Store {
    pub async fn enabled(&self) -> Result<bool> {
        let value = sqlx::query_scalar!("SELECT value FROM settings WHERE key = ?", ENABLED)
            .fetch_optional(&self.0)
            .await?;
        Ok(value.as_deref() == Some("on"))
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<()> {
        let value = if enabled { "on" } else { "off" };
        sqlx::query!(
            "INSERT INTO settings (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            ENABLED,
            value
        )
        .execute(&self.0)
        .await?;
        Ok(())
    }

    /// Number of mails that are done
    pub async fn count(&self) -> Result<i64> {
        sqlx::query_scalar!(
            r#"SELECT COUNT(*) AS "count!: i64" FROM message_embeddings e
             WHERE NOT EXISTS (
                SELECT 1 FROM message_has_label l
                WHERE l.account_id = e.account_id AND l.provider_msg_id = e.provider_msg_id
                    AND l.label_id IN ('SPAM', 'TRASH', 'DRAFT'))"#
        )
        .fetch_one(&self.0)
        .await
    }

    /// Mails without a vector, newest first. Skeletons are not loaded yet, and nobody searches in
    /// spam, trash or half written drafts.
    pub async fn pending(&self) -> Result<Vec<MailId>> {
        sqlx::query_as!(
            MailId,
            "SELECT m.account_id, m.provider_msg_id
             FROM messages m
             WHERE m.internal_date IS NOT NULL
                AND NOT EXISTS (
                    SELECT 1 FROM message_embeddings e
                    WHERE e.account_id = m.account_id AND e.provider_msg_id = m.provider_msg_id)
                AND NOT EXISTS (
                    SELECT 1 FROM message_has_label l
                    WHERE l.account_id = m.account_id AND l.provider_msg_id = m.provider_msg_id
                        AND l.label_id IN ('SPAM', 'TRASH', 'DRAFT'))
             ORDER BY m.internal_date DESC"
        )
        .fetch_all(&self.0)
        .await
    }

    /// `None` if it was deleted, or moved to a mailbox that is not searched
    pub async fn mail(&self, id: &MailId) -> Result<Option<Mail>> {
        let Some(row) = sqlx::query!(
            r#"SELECT thread_id, sync_cursor, internal_date, date_header, from_addr, to_addrs,
                cc_addrs, subject, snippet, size_estimate AS "size_estimate: i32"
             FROM messages WHERE account_id = ? AND provider_msg_id = ?"#,
            id.account_id,
            id.provider_msg_id
        )
        .fetch_optional(&self.0)
        .await?
        else {
            return Ok(None);
        };

        let label_ids = sqlx::query_scalar!(
            "SELECT label_id FROM message_has_label WHERE account_id = ? AND provider_msg_id = ?",
            id.account_id,
            id.provider_msg_id
        )
        .fetch_all(&self.0)
        .await?;
        if label_ids
            .iter()
            .any(|it| matches!(it.as_str(), "SPAM" | "TRASH" | "DRAFT"))
        {
            return Ok(None);
        }

        let mut text = MailText {
            subject: row.subject.clone(),
            from_addr: row.from_addr.clone(),
            ..Default::default()
        };
        let contents = sqlx::query!(
            "SELECT mime_type, body FROM message_contents WHERE account_id = ? AND provider_msg_id = ?",
            id.account_id,
            id.provider_msg_id
        )
        .fetch_all(&self.0)
        .await?;
        for part in contents {
            match part.mime_type.as_str() {
                "text/html" => text.html = Some(part.body),
                _ => text.plain = Some(part.body),
            }
        }

        Ok(Some(Mail {
            id: id.clone(),
            message: Message {
                provider_msg_id: Some(id.provider_msg_id.clone()),
                label_ids,
                size_estimate: row.size_estimate,
                thread_id: row.thread_id,
                sync_cursor: row.sync_cursor,
                internal_date: row.internal_date,
                date_header: row.date_header,
                from_addr: row.from_addr,
                to_addrs: row.to_addrs,
                cc_addrs: row.cc_addrs,
                subject: row.subject,
                snippet: row.snippet,
                ..Default::default()
            },
            text,
        }))
    }

    /// `embeddings` has a vector for each of `mails`. Mails deleted in the meantime are skipped.
    pub async fn save(&self, mails: &[MailId], embeddings: &Embeddings) -> Result<()> {
        // immediate: a transaction that reads first fails if a sync writes in between
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        drop_other_model(&mut tx, &embeddings.model, embeddings.dim).await?;
        for (id, vector) in mails.iter().zip(&embeddings.vectors) {
            let bytes: Vec<u8> = vector.iter().flat_map(|it| it.to_le_bytes()).collect();
            insert(&mut tx, id, &embeddings.model, embeddings.dim, bytes).await?;
        }
        tx.commit().await
    }

    /// Mails that have nothing to embed, so they do not count as pending
    pub async fn save_without_text(&self, mails: &[MailId]) -> Result<()> {
        let mut tx = self.0.begin().await?;
        for id in mails {
            insert(&mut tx, id, "", 0, Vec::new()).await?;
        }
        tx.commit().await
    }

    /// Whether vectors had to go because they came from another model
    pub async fn drop_other_model(&self, model: &str, dim: u32) -> Result<bool> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let dropped = drop_other_model(&mut tx, model, dim).await?;
        tx.commit().await?;
        Ok(dropped)
    }

    /// Row ids of all vectors, the most similar one first
    /// Reads every vector, about 0.5s for 50k mails. Past that sqlite-vec would be worth it.
    pub async fn nearest(&self, vector: &[f32]) -> Result<Vec<i64>> {
        let mut rows = sqlx::query("SELECT rowid, vector FROM message_embeddings WHERE dim > 0")
            .fetch(&self.0);
        let mut scores: Vec<(f32, i64)> = Vec::new();
        while let Some(row) = rows.try_next().await? {
            scores.push((dot(vector, row.try_get(1)?), row.try_get(0)?));
        }
        scores.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        Ok(scores.into_iter().map(|(_, row_id)| row_id).collect())
    }

    pub async fn mail_of_vector(&self, row_id: i64) -> Result<Option<Mail>> {
        let id = sqlx::query_as!(
            MailId,
            "SELECT account_id, provider_msg_id FROM message_embeddings WHERE rowid = ?",
            row_id
        )
        .fetch_optional(&self.0)
        .await?;
        match id {
            Some(id) => self.mail(&id).await,
            None => Ok(None),
        }
    }
}

async fn drop_other_model(db: &mut SqliteConnection, model: &str, dim: u32) -> Result<bool> {
    let stored = sqlx::query!("SELECT model, dim FROM message_embeddings WHERE dim > 0 LIMIT 1")
        .fetch_optional(&mut *db)
        .await?;
    if stored.is_none_or(|it| it.model == model && it.dim == i64::from(dim)) {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM message_embeddings WHERE dim > 0")
        .execute(db)
        .await?;
    Ok(true)
}

async fn insert(
    db: &mut SqliteConnection,
    id: &MailId,
    model: &str,
    dim: u32,
    vector: Vec<u8>,
) -> Result<()> {
    sqlx::query!(
        "INSERT OR REPLACE INTO message_embeddings (account_id, provider_msg_id, model, dim, vector)
         SELECT account_id, provider_msg_id, ?, ?, ? FROM messages
         WHERE account_id = ? AND provider_msg_id = ?",
        model,
        dim,
        vector,
        id.account_id,
        id.provider_msg_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Cosine similarity, the vectors have length 1
fn dot(a: &[f32], b: &[u8]) -> f32 {
    a.iter()
        .zip(b.as_chunks().0)
        .map(|(a, b)| a * f32::from_le_bytes(*b))
        .sum()
}
