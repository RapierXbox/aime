//! # Search by meaning
//!
//! Off until the user turns it on, because the text of the mail leaves the device for it. Every mail
//! gets a vector from the embedding model (index.rs), stored next to it (store.rs). A search embeds
//! the query, takes the mails with the closest vectors and lets the reranker sort them.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use log::warn;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{async_runtime, App, AppHandle, Manager, State};
use tauri_specta::Event;
use tokio::sync::Notify;

use crate::{
    aime::{client::AimeClient, AimeAuth, AimeError},
    email::repo::Message,
    DbPool, InvalidateEvent,
};
use store::Store;
use text::first_chars;

mod index;
mod store;
#[cfg(test)]
mod tests;
mod text;

/// Mails that are sent to the reranker and shown. Each costs more than its embedding did.
const RESULTS: usize = 30;
/// Characters of a mail the reranker gets, the start says enough to put the mails in order
const RERANK_CHARS: usize = 1000;
const MAX_QUERY_CHARS: usize = 500;

#[derive(Debug, Clone, Deserialize)]
pub struct Embeddings {
    /// vectors of different models cannot be compared
    pub model: String,
    pub dim: u32,
    /// one per text in the same order, with length 1
    pub vectors: Vec<Vec<f32>>,
}

/// Turns text into vectors. The aime server for now, a model on this device could do it too.
#[async_trait]
pub trait Embedder: Send + Sync {
    fn max_batch(&self) -> usize;
    async fn embed(&self, texts: &[String]) -> Result<Embeddings, AimeError>;
}

#[async_trait]
pub trait Reranker: Send + Sync {
    /// Positions in `docs`, the best one first
    async fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<usize>, AimeError>;
}

struct AimeServer(AppHandle);

#[async_trait]
impl Embedder for AimeServer {
    fn max_batch(&self) -> usize {
        // up to 64 are allowed, but a search has to wait until the server is done with a batch
        16
    }

    async fn embed(&self, texts: &[String]) -> Result<Embeddings, AimeError> {
        self.0.state::<AimeClient>().embed(texts).await
    }
}

#[async_trait]
impl Reranker for AimeServer {
    async fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<usize>, AimeError> {
        self.0.state::<AimeClient>().rerank(query, docs).await
    }
}

/// How far the index is, also sent as an event whenever it changes
#[derive(Debug, Clone, PartialEq, Serialize, Type, Event)]
pub struct SearchIndex {
    enabled: bool,
    /// mails that can be found
    indexed: u32,
    /// all mails, except spam, trash and drafts
    total: u32,
    state: SearchIndexState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum SearchIndexState {
    /// nothing to do, or turned off
    Idle,
    Running,
    Stopped {
        error: AimeError,
        /// null if it waits for the user
        retry_in_secs: Option<u32>,
    },
}

#[derive(Debug, Serialize, Type)]
pub struct SearchHit {
    account_id: String,
    /// without contents
    message: Message,
}

pub struct MailSearch {
    store: Store,
    embedder: Box<dyn Embedder>,
    reranker: Box<dyn Reranker>,
    on_change: Box<dyn Fn(SearchIndex) + Send + Sync>,
    status: Mutex<SearchIndex>,
    /// ends the sleep of the indexer
    wake: Notify,
    /// held while the server works, so a search only waits for one batch and not for the whole index
    turn: tokio::sync::Mutex<()>,
}

impl MailSearch {
    pub fn new(
        db: DbPool,
        embedder: Box<dyn Embedder>,
        reranker: Box<dyn Reranker>,
        on_change: Box<dyn Fn(SearchIndex) + Send + Sync>,
    ) -> Self {
        Self {
            store: Store(db),
            embedder,
            reranker,
            on_change,
            status: Mutex::new(SearchIndex {
                enabled: false,
                indexed: 0,
                total: 0,
                state: SearchIndexState::Idle,
            }),
            wake: Notify::new(),
            turn: tokio::sync::Mutex::new(()),
        }
    }

    pub fn status(&self) -> SearchIndex {
        self.status.lock().unwrap().clone()
    }

    fn update(&self, change: impl FnOnce(&mut SearchIndex)) {
        let changed = {
            let mut status = self.status.lock().unwrap();
            let before = status.clone();
            change(&mut status);
            (*status != before).then(|| status.clone())
        };
        if let Some(status) = changed {
            (self.on_change)(status);
        }
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<(), AimeError> {
        self.store.set_enabled(enabled).await?;
        self.update(|it| it.enabled = enabled);
        self.wake.notify_one();
        Ok(())
    }

    /// Goes on at once after a stop
    pub fn resume(&self) {
        self.wake.notify_one();
    }

    fn mail_changed(&self) {
        // new mail is no reason to ask the server again before the pause is over
        if !matches!(self.status().state, SearchIndexState::Stopped { .. }) {
            self.wake.notify_one();
        }
    }

    async fn still_on(&self) -> Result<(), AimeError> {
        if self.store.enabled().await? {
            Ok(())
        } else {
            Err(AimeError::SearchOff)
        }
    }

    /// The text of mail only leaves through here. Asks again once it is its turn, the search may
    /// have been turned off while it waited.
    async fn embed_mail(&self, texts: &[String]) -> Result<Embeddings, AimeError> {
        let _turn = self.turn.lock().await;
        self.still_on().await?;
        self.embedder.embed(texts).await
    }

    /// Whoever logs in next has not agreed to anything, so a logout turns the search off
    async fn auth_changed(&self, auth: AimeAuth) {
        match auth {
            AimeAuth::LoggedIn { .. } => self.resume(),
            AimeAuth::LoggedOut { .. } => {
                if let Err(e) = self.set_enabled(false).await {
                    warn!("could not turn the search off after the logout: {e}");
                }
            }
        }
    }

    pub async fn search(&self, query: &str) -> Result<Vec<SearchHit>, AimeError> {
        self.still_on().await?;
        let query = first_chars(query.trim(), MAX_QUERY_CHARS);
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let _turn = self.turn.lock().await;
        self.still_on().await?;
        let embedded = self.embedder.embed(std::slice::from_ref(&query)).await?;
        let vector = embedded.vectors.first().ok_or(AimeError::BadResponse)?;
        if self
            .store
            .drop_other_model(&embedded.model, embedded.dim)
            .await?
        {
            warn!("the server has a new embedding model, all mail is indexed again");
            self.resume();
            return Ok(Vec::new());
        }

        let (mut hits, mut docs) = (Vec::new(), Vec::new());
        for row_id in self.store.nearest(vector).await? {
            let Some(mail) = self.store.mail_of_vector(row_id).await? else {
                continue;
            };
            let Some(text) = mail.text.document() else {
                continue;
            };
            docs.push(first_chars(&text, RERANK_CHARS));
            hits.push(Some(SearchHit {
                account_id: mail.id.account_id.to_string(),
                message: mail.message,
            }));
            if hits.len() == RESULTS {
                break;
            }
        }
        if hits.is_empty() {
            return Ok(Vec::new());
        }

        self.still_on().await?;
        let order = self
            .reranker
            .rerank(&query, &docs)
            .await
            .unwrap_or_else(|e| {
                warn!("search results are not reranked: {e}");
                (0..hits.len()).collect()
            });
        Ok(order
            .into_iter()
            .filter_map(|i| hits.get_mut(i)?.take())
            .collect())
    }
}

/// Run on setup, after the aime client
/// Instantiates: State<'_, Arc<MailSearch>>
pub fn setup(app: &App) {
    let handle = app.handle().clone();
    let on_change = move |status: SearchIndex| {
        status
            .emit(&handle)
            .inspect_err(|e| warn!("failed to emit the state of the search index: {e:?}"))
            .ok();
    };
    let search = Arc::new(MailSearch::new(
        app.state::<DbPool>().inner().clone(),
        Box::new(AimeServer(app.handle().clone())),
        Box::new(AimeServer(app.handle().clone())),
        Box::new(on_change),
    ));

    // every sync that changed something tells the frontend, new mail is indexed for the same reason
    let on_mail = search.clone();
    InvalidateEvent::listen(app, move |event| {
        if let InvalidateEvent::ListMessages { .. } = event.payload {
            on_mail.mail_changed();
        }
    });
    let on_auth = search.clone();
    AimeAuth::listen(app, move |event| {
        let search = on_auth.clone();
        async_runtime::spawn(async move { search.auth_changed(event.payload).await });
    });

    let indexer = search.clone();
    async_runtime::spawn(async move { indexer.run().await });
    app.manage(search);
}

#[tauri::command]
#[specta::specta]
pub async fn search_index(search: State<'_, Arc<MailSearch>>) -> Result<SearchIndex, AimeError> {
    Ok(search.status())
}

#[tauri::command]
#[specta::specta]
/// While on, the text of all mail is sent to the aime server. Nothing is sent before it was turned on.
pub async fn search_set_enabled(
    enabled: bool,
    search: State<'_, Arc<MailSearch>>,
) -> Result<(), AimeError> {
    search.set_enabled(enabled).await
}

#[tauri::command]
#[specta::specta]
/// continues with the index after it stopped
pub async fn search_resume(search: State<'_, Arc<MailSearch>>) -> Result<(), AimeError> {
    search.resume();
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// the mails of all accounts that fit best, best first
pub async fn search_mail(
    query: String,
    search: State<'_, Arc<MailSearch>>,
) -> Result<Vec<SearchHit>, AimeError> {
    search.search(&query).await
}
