//! # AI chats
//!
//! Everything that talks to a model lives here and not in the webview: keys, logins and mail go from
//! this process to the one provider the user picked for a run, never to another one.
//!
//! - [`provider`]: which providers there are and their keys, [`chatgpt`] and [`litert`] need more
//! - [`wire`]: the apis of the providers behind one interface
//! - [`agent`]: lets a model work on a chat until it is done or needs the user
//! - [`tools`] and [`permission`]: what a model can do and who decides about it
//! - [`store`]: the chats in the local database

use log::error;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{App, AppHandle, Manager, State};
use thiserror::Error;

use crate::{aime::AimeError, jobs::Jobs, AppError, DbPool};
use agent::Agent;
use chat::{Chat, ChatSummary, ModelChoice, NewPart, PermissionMode};
use provider::{AiSettings, Model, NewProvider, Provider, Providers};
use store::Store;

pub mod agent;
pub mod chat;
mod chatgpt;
mod litert;
mod permission;
pub mod provider;
mod store;
#[cfg(test)]
mod tests;
mod tools;
mod wire;

#[derive(Error, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind")]
pub enum AiError {
    #[error("this provider is not set up")]
    NoProvider,
    #[error("no key for this provider")]
    KeyMissing,
    #[error("the provider did not accept the key")]
    KeyRefused,
    #[error("not logged in")]
    LoggedOut,
    #[error("no answer from the provider")]
    Unreachable,
    #[error("the provider is overloaded")]
    Busy,
    #[error("too many requests")]
    RateLimited { retry_after_secs: Option<u32> },
    #[error("no credits left at the provider")]
    OutOfCredits,
    #[error("the ChatGPT plan has no usage left")]
    PlanUsedUp,
    #[error("the ChatGPT plan cannot be used by apps")]
    PlanNotEligible,
    #[error("the provider does not have this model")]
    ModelNotFound,
    /// Ollama can pass a model of its cloud off as one of this device
    #[error("this model does not run on this device")]
    NotLocal,
    #[error("the chat is too long for this model")]
    ContextFull,
    #[error("the answer got too long")]
    CutOff,
    #[error("the model declined to answer")]
    Declined,
    /// the provider says what is wrong
    #[error("the provider failed")]
    Provider {
        status: Option<u16>,
        message: String,
    },
    #[error("unexpected answer of the provider")]
    BadAnswer,
    #[error("LiteRT-LM is not installed")]
    LiteRtMissing,
    #[error("LiteRT-LM did not start")]
    LiteRtFailed,
    #[error("not the address of a server")]
    InvalidUrl,
    #[error("could not open the browser")]
    Browser,
    #[error("the browser did not come back in time")]
    BrowserTimeout,
    #[error("cancelled")]
    Cancelled,
    #[error("stopped")]
    Stopped,
    #[error("the app was closed")]
    Interrupted,
    #[error("stopped after too many steps")]
    TooManySteps,
    #[error("the chat does not exist anymore")]
    ChatNotFound,
    #[error("the chat is working")]
    ChatBusy,
    /// the user has to agree first that the chat goes there
    #[error("the chat belongs to another provider")]
    OtherProvider,
    #[error("there is nothing to decide anymore")]
    NothingToDecide,
    #[error("could not access the keyring")]
    Keyring,
    #[error("could not access the local database")]
    Database,
}

impl From<sqlx::Error> for AiError {
    fn from(e: sqlx::Error) -> Self {
        error!("local database: {e}");
        Self::Database
    }
}

/// Only for json of our own in the database
impl From<serde_json::Error> for AiError {
    fn from(e: serde_json::Error) -> Self {
        error!("a stored chat is not readable: {:?}", e.classify());
        Self::Database
    }
}

impl From<AppError> for AiError {
    fn from(e: AppError) -> Self {
        match e {
            AppError::KeyringSaveError | AppError::KeyringLoadError => Self::Keyring,
            e => {
                error!("in a chat: {e}");
                Self::Database
            }
        }
    }
}

impl From<AimeError> for AiError {
    fn from(e: AimeError) -> Self {
        match e {
            AimeError::LoggedOut => Self::LoggedOut,
            AimeError::Unreachable => Self::Unreachable,
            AimeError::OutOfCredits => Self::OutOfCredits,
            AimeError::Busy { .. } => Self::Busy,
            AimeError::RateLimited { retry_after_secs } => Self::RateLimited {
                retry_after_secs: Some(retry_after_secs),
            },
            // the client knows this status from backups
            AimeError::BackupTooBig => Self::ContextFull,
            AimeError::Rejected { message } => Self::Provider {
                status: Some(400),
                message,
            },
            AimeError::Server { status } => Self::Provider {
                status: Some(status),
                message: String::new(),
            },
            AimeError::Keyring => Self::Keyring,
            _ => Self::BadAnswer,
        }
    }
}

/// Run on setup, after the mail accounts and the aime account
/// Instantiates: State<'_, Agent>
pub fn setup(app: &App) {
    let handle = app.handle().clone();
    let db = app.state::<DbPool>().inner().clone();
    let agent = Agent::new(
        Some(handle.clone()),
        app.state::<Jobs>().inner().clone(),
        Store(db.clone()),
        Providers::new(Some(handle.clone()), db),
        Box::new(handle),
    );
    if let Err(e) = tauri::async_runtime::block_on(agent.recover()) {
        error!("could not look for chats that were interrupted: {e}");
    }
    app.manage(agent);
}

/// Run when the app ends, the runtime for local models would outlive it
pub fn shutdown(app: &AppHandle) {
    if let Some(agent) = app.try_state::<Agent>() {
        agent.providers().litert.stop();
    }
}

#[tauri::command]
#[specta::specta]
pub async fn ai_providers(agent: State<'_, Agent>) -> Result<Vec<Provider>, AiError> {
    agent.providers().list().await
}

#[tauri::command]
#[specta::specta]
/// adds a provider or changes it, a key for another address has to be entered again
pub async fn ai_save_provider(
    provider: NewProvider,
    agent: State<'_, Agent>,
) -> Result<Provider, AiError> {
    agent.providers().save(provider).await
}

#[tauri::command]
#[specta::specta]
/// also forgets its key or login
pub async fn ai_delete_provider(id: String, agent: State<'_, Agent>) -> Result<(), AiError> {
    agent.providers().delete(&id).await
}

#[tauri::command]
#[specta::specta]
/// asks the provider, so this also tells if its key works
pub async fn ai_models(provider: String, agent: State<'_, Agent>) -> Result<Vec<Model>, AiError> {
    agent.providers().models(&provider).await
}

#[tauri::command]
#[specta::specta]
pub async fn ai_settings(agent: State<'_, Agent>) -> Result<AiSettings, AiError> {
    agent.providers().settings().await
}

#[tauri::command]
#[specta::specta]
pub async fn ai_save_settings(
    settings: AiSettings,
    agent: State<'_, Agent>,
) -> Result<(), AiError> {
    agent.providers().save_settings(&settings).await
}

#[tauri::command]
#[specta::specta]
/// opens the browser and adds the provider once the user agreed there
pub async fn ai_chatgpt_log_in(agent: State<'_, Agent>) -> Result<Provider, AiError> {
    agent.providers().chatgpt_log_in().await
}

#[tauri::command]
#[specta::specta]
/// ends the wait for the browser
pub async fn ai_chatgpt_cancel(agent: State<'_, Agent>) -> Result<(), AiError> {
    agent.providers().chatgpt.cancel();
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// newest first
pub async fn list_chats(agent: State<'_, Agent>) -> Result<Vec<ChatSummary>, AiError> {
    agent.list().await
}

#[tauri::command]
#[specta::specta]
/// follow the [`chat::ChatEvent`]s first, then nothing falls in between
pub async fn get_chat(chat_id: String, agent: State<'_, Agent>) -> Result<Chat, AiError> {
    agent.get(&chat_id).await
}

#[tauri::command]
#[specta::specta]
/// starts a new chat without a `chat_id`. Calls that still wait for approval count as refused. `share` if
/// another provider than before may get all of the chat.
pub async fn send_chat_message(
    chat_id: Option<String>,
    parts: Vec<NewPart>,
    model: ModelChoice,
    mode: PermissionMode,
    share: bool,
    agent: State<'_, Agent>,
) -> Result<ChatSummary, AiError> {
    agent.send(chat_id, parts, model, mode, share).await
}

#[tauri::command]
#[specta::specta]
/// goes on where an error, a stop or a restart ended the last run, `share` as for a message
pub async fn continue_chat(
    chat_id: String,
    model: ModelChoice,
    share: bool,
    agent: State<'_, Agent>,
) -> Result<(), AiError> {
    agent.go_on(&chat_id, model, share).await
}

#[tauri::command]
#[specta::specta]
/// the run goes on once every call of the step is decided
pub async fn answer_approval(
    chat_id: String,
    call_id: String,
    approved: bool,
    agent: State<'_, Agent>,
) -> Result<(), AiError> {
    agent.answer_approval(&chat_id, &call_id, approved).await
}

#[tauri::command]
#[specta::specta]
/// takes or drops the change the model suggested for an edited draft, `seq` is the one of the message
pub async fn answer_proposal(
    chat_id: String,
    seq: u32,
    call_id: String,
    accepted: bool,
    agent: State<'_, Agent>,
) -> Result<(), AiError> {
    agent
        .answer_proposal(&chat_id, seq, &call_id, accepted)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn stop_chat(chat_id: String, agent: State<'_, Agent>) -> Result<(), AiError> {
    agent.stop(&chat_id);
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// also counts for the run that is going on
pub async fn set_chat_mode(
    chat_id: String,
    mode: PermissionMode,
    agent: State<'_, Agent>,
) -> Result<(), AiError> {
    agent.set_mode(&chat_id, mode).await
}

#[tauri::command]
#[specta::specta]
/// its drafts stay
pub async fn delete_chat(chat_id: String, agent: State<'_, Agent>) -> Result<(), AiError> {
    agent.delete(&chat_id).await
}
