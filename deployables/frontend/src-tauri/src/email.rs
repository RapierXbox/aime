//! # Email Management
//!
//! ## Inboxes
//! The default inboxes that should be displayed to the user are INBOX, SENT, DRAFT, STARRED, TRASH, SPAM
//! Use with `enum MailBox`
//! They are saved as labels and attached via message_has_label

use std::{collections::HashMap, sync::Arc, time::Duration};

use google_gmail1::{
    api::Label,
    common::Client,
    hyper_rustls::{self, HttpsConnector},
    hyper_util::{self, client::legacy::connect::HttpConnector},
    Gmail,
};
use log::{error, info};
use oauth2::reqwest;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{async_runtime, window::ProgressBarState, App, AppHandle, Manager, State};
use tauri_specta::Event;
use tokio::sync::Mutex;

use crate::{
    email::{
        self,
        gmail::{
            auth::Auth,
            repo::{GmailRepo, ListMessages},
            GmailApiClient,
        },
        repo::Message,
    },
    jobs::{JobKind, Jobs},
    AppError, DbPool, InvalidateEvent,
};

pub mod drafts;
pub mod gmail;
pub mod repo;

#[derive(Debug, Clone, Serialize, Type, sqlx::Type, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
#[sqlx(type_name = "varchar", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MailBox {
    Inbox,
    Sent,
    Draft,
    Starred,
    Trash,
    Spam,
}

#[derive(Clone, Debug)]
pub struct EmailManager {
    // Maps account_id to (email_address, Auth)
    // to use: construct a gmail client with the http_client
    // TODO: wrap in provider-agnostic enum, maybe RwLock
    account_map: Arc<Mutex<HashMap<i64, Arc<email::gmail::GmailClient>>>>,
    /// Hyper Client, cheap to Clone
    http_client: Client<HttpsConnector<HttpConnector>>,
    /// only used for the auth requests
    oauth_reqwest_client: reqwest::Client,
}

impl EmailManager {
    pub async fn get_client(&self, account_id: i64) -> Option<Arc<gmail::GmailClient>> {
        let lock = self.account_map.lock().await;
        lock.get(&account_id).cloned()
    }
}

/// Run on setup
/// Instantiates: State<'_, EMailManager>
///
/// Loads email accounts on startup from the database
pub fn setup(app: &mut App, db: &DbPool) -> Result<(), Box<dyn std::error::Error>> {
    // google_gmail1 uses a hyper client
    // ponytail: legacy hyper client has no total request timeout; connect timeout +
    // h2 keepalive catch dead connections. Wrap `.doit()` in tokio::time::timeout if slow responses hang.
    let mut http_connector = HttpConnector::new();
    http_connector.enforce_http(false);
    http_connector.set_connect_timeout(Some(Duration::from_secs(10)));
    let gmail_http_client =
        hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .timer(hyper_util::rt::TokioTimer::new())
            .http2_keep_alive_interval(Duration::from_secs(10))
            .http2_keep_alive_timeout(Duration::from_secs(5))
            .build(
                hyper_rustls::HttpsConnectorBuilder::new()
                    .with_native_roots()
                    .unwrap()
                    .https_or_http()
                    .enable_http2()
                    .wrap_connector(http_connector),
            );

    // while oauth2 uses a reqwest client,
    // so we need to deal with 2 clients right now.
    // TODO: check if you can use hyper for both
    let oauth_http_client = reqwest::ClientBuilder::new()
        // Following redirects opens the client up to SSRF vulnerabilities.
        .redirect(reqwest::redirect::Policy::none())
        // no default, and a stalled token refresh blocks all requests of the account
        .timeout(Duration::from_secs(30))
        .build()
        .expect("Client should build");

    let app_handle = app.handle();
    let accs = async_runtime::block_on(repo::get_accounts(&db))?;
    let (mocked, accs): (Vec<_>, Vec<_>) = accs.into_iter().partition(gmail::mock::is_mock);

    // populate the email account map from the db
    let auth_clients = {
        let oauth_http_client = oauth_http_client.clone();

        accs.into_iter()
            .map(move |acc| {
                let email = acc.email.clone();
                let account_id = acc.id;
                (
                    email,
                    account_id,
                    Auth::new(&app_handle, acc.clone(), oauth_http_client.clone()),
                )
            })
            .filter_map(|(email, account_id, auth_client)| match auth_client {
                Ok(auth) => Some((
                    account_id,
                    Arc::new(gmail::GmailClient::new(
                        account_id,
                        db.clone(),
                        email,
                        GmailApiClient::new(gmail_http_client.clone(), auth),
                    )),
                )),
                Err(_) => None,
            })
    };

    let mut email_account_map = HashMap::from_iter(auth_clients);
    for acc in mocked {
        let client = gmail::mock::client(app_handle, db, gmail_http_client.clone(), &acc);
        email_account_map.insert(acc.id, Arc::new(client));
    }

    info!("{email_account_map:?}");
    for client in email_account_map.values() {
        gmail::refetch::spawn(client.clone(), app_handle.clone());
    }

    app.manage(EmailManager {
        account_map: Arc::new(Mutex::new(email_account_map)),
        http_client: gmail_http_client,
        oauth_reqwest_client: oauth_http_client.clone(),
    });

    Ok(())
}

// Use for listing email accounts in the UI
#[derive(Serialize, Debug, Clone, specta::Type)]
pub struct ListEmailEntry {
    id: String,
    name: String,
    /// the stored login could not be read at the start, only what is stored here can be shown
    signed_out: bool,
}

/// Every account of the database. One whose login cannot be read must not just disappear
async fn list_entries(
    db: &DbPool,
    signed_in: impl Fn(i64) -> bool,
) -> Result<Vec<ListEmailEntry>, AppError> {
    Ok(repo::get_accounts(db)
        .await?
        .into_iter()
        .map(|it| ListEmailEntry {
            id: it.id.to_string(),
            name: it.email,
            signed_out: !signed_in(it.id),
        })
        .collect())
}

#[tauri::command]
#[specta::specta]
/// list all email accounts registered with the application
pub async fn email_list_accounts(
    email: State<'_, EmailManager>,
    db_pool: State<'_, DbPool>,
) -> Result<Vec<ListEmailEntry>, crate::AppError> {
    let lock = email.account_map.lock().await;
    list_entries(&db_pool, |id| lock.contains_key(&id)).await
}

#[tauri::command]
#[specta::specta]
/// Syncs the email account with the given ID
///
/// ### Arguments
/// - `account_id`: The ID of the account to sync, a u64 serialized as a String
///
pub async fn dev_email_full_sync(
    account_id: String,
    email_mng: State<'_, EmailManager>,
    db_pool: State<'_, DbPool>,
    jobs: State<'_, Jobs>,
    app: AppHandle,
) -> Result<(), crate::AppError> {
    info!("do_onboard_sync for {account_id}");

    let account_id = account_id
        .parse::<i64>()
        .map_err(|_| crate::AppError::ParseAccountID)?;

    let client = email_mng
        .inner()
        .get_client(account_id)
        .await
        .ok_or(AppError::AccountNotFound)?;

    let title = format!("Full sync {}", client.email_addr());
    let res = jobs
        .for_account(account_id)
        .run(JobKind::Sync, title, |updates| client.full_sync(updates))
        .await;
    match res {
        Ok(events) => emit_invalidations(&app, events),
        Err(e) => {
            emit_invalidations(&app, account_invalidations(account_id));
            return Err(e);
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// Synchronise an Email Account
/// for Gmail:
/// - first tries to partial sync
/// - fallback to full_sync
///
/// Invalidates Cached queries on changes
pub async fn email_sync(
    account_id: String,
    email_mng: State<'_, EmailManager>,
    jobs: State<'_, Jobs>,
    app: AppHandle,
) -> Result<(), crate::AppError> {
    let account_id = account_id
        .parse::<i64>()
        .map_err(|_| crate::AppError::ParseAccountID)?;

    let client: Arc<gmail::GmailClient> = email_mng
        .inner()
        .get_client(account_id)
        .await
        .ok_or(AppError::AccountNotFound)?;

    let title = format!("Sync {}", client.email_addr());
    let res = jobs
        .for_account(account_id)
        .run(JobKind::Sync, title, |updates| client.sync(updates))
        .await;
    info!("email_sync res = {res:?}");

    match res {
        Ok(events) => emit_invalidations(&app, events),
        Err(e) => {
            emit_invalidations(&app, account_invalidations(account_id));
            return Err(e);
        }
    }
    Ok(())
}

/// every cache of an account; used when a sync failed, since it may still have
/// committed history pages or backfilled messages before the error
fn account_invalidations(account_id: i64) -> Vec<InvalidateEvent> {
    let account_id = account_id.to_string();
    vec![
        InvalidateEvent::Accounts,
        InvalidateEvent::ListMessages {
            account_id: account_id.clone(),
        },
        InvalidateEvent::GetMessage { account_id },
    ]
}

/// emit every collected invalidation, a failed emit only stales the frontend cache
fn emit_invalidations(app: &AppHandle, events: Vec<InvalidateEvent>) {
    for e in events {
        if let Err(err) = e.emit(app) {
            error!("failed to emit invalidate event {e:?}: {err:?}");
        }
    }
}

/// return a list of message stubs
#[tauri::command]
#[specta::specta]
pub async fn list_messages(
    account_id: &str,
    mailbox: MailBox,
    page_index: u32,
    email_mng: State<'_, EmailManager>,
    db_pool: State<'_, DbPool>,
) -> Result<ListMessages, AppError> {
    let account_id = account_id
        .parse::<i64>()
        .map_err(|_| crate::AppError::ParseAccountID)?;

    match email_mng.inner().get_client(account_id).await {
        Some(client) => client.list_messages(mailbox, page_index).await,
        // without a login the stored mail is still there to read
        None => {
            GmailRepo::new(db_pool.inner().clone(), account_id)
                .list_messages(mailbox, page_index)
                .await
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_message(
    account_id: String,
    provider_msg_id: String,
    email_mng: State<'_, EmailManager>,
    db_pool: State<'_, DbPool>,
) -> Result<Message, AppError> {
    let account_id = account_id
        .parse::<i64>()
        .map_err(|_| crate::AppError::ParseAccountID)?;

    match email_mng.inner().get_client(account_id).await {
        Some(client) => client.get_message(&provider_msg_id).await,
        None => {
            GmailRepo::new(db_pool.inner().clone(), account_id)
                .get_message(&provider_msg_id)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_account_without_a_login_stays_in_the_list_with_its_mail() {
        // one connection, since every connection to sqlite::memory: is its own database
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&db).await.unwrap();
        let config = r#"{"Gmail":{"history_id":"KnownStale","scopes":[]}}"#;
        for (id, email) in [(1, "a@x.de"), (2, "b@x.de")] {
            sqlx::query("INSERT INTO email_accounts (id, email, account_name, account_config) VALUES (?, ?, 'n', ?)")
                .bind(id)
                .bind(email)
                .bind(config)
                .execute(&db)
                .await
                .unwrap();
        }

        let mut entries = list_entries(&db, |id| id == 1).await.unwrap();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        let shown: Vec<_> = entries
            .iter()
            .map(|it| (it.name.as_str(), it.signed_out))
            .collect();
        assert_eq!(shown, [("a@x.de", false), ("b@x.de", true)]);
    }
}

#[tauri::command]
#[specta::specta]
pub async fn set_message_read(
    account_id: String,
    provider_msg_id: String,
    read: bool,
    email_mng: State<'_, EmailManager>,
    app: AppHandle,
) -> Result<(), AppError> {
    let id = account_id
        .parse::<i64>()
        .map_err(|_| crate::AppError::ParseAccountID)?;
    set_messages_read(id, &[provider_msg_id], read, &email_mng, &app).await
}

/// All of one account, in one request
pub async fn set_messages_read(
    account_id: i64,
    provider_msg_ids: &[String],
    read: bool,
    email_mng: &EmailManager,
    app: &AppHandle,
) -> Result<(), AppError> {
    let client = email_mng
        .get_client(account_id)
        .await
        .ok_or(AppError::AccountNotFound)?;

    client.set_read(provider_msg_ids, read).await?;
    let account_id = account_id.to_string();
    emit_invalidations(
        app,
        vec![
            InvalidateEvent::ListMessages {
                account_id: account_id.clone(),
            },
            InvalidateEvent::GetMessage { account_id },
        ],
    );
    Ok(())
}
