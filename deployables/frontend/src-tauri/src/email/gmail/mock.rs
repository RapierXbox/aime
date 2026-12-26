//! Accounts that talk to the Gmail mock of the dev window instead of Google.
//! The mock itself is a Vite plugin (`devtools/gmailMock.ts`), so nothing of it ships.

use std::sync::Arc;

use google_gmail1::{
    common::Client, hyper_rustls::HttpsConnector,
    hyper_util::client::legacy::connect::HttpConnector,
};
use log::error;
use tauri::{AppHandle, State};
use tauri_specta::Event;

use super::{retry::Quota, GmailApiClient, GmailApiError, GmailClient};
use crate::email::repo::{self, AccountConfig, EmailAccount, HistoryID};
use crate::email::EmailManager;
use crate::{AppError, DbPool, InvalidateEvent};

/// Stored in place of the OAuth scopes, it marks an account as mocked.
const SCOPE: &str = "aime:mock";

pub fn is_mock(account: &EmailAccount) -> bool {
    let AccountConfig::Gmail { scopes, .. } = &account.config;
    scopes.iter().any(|s| s == SCOPE)
}

type Http = Client<HttpsConnector<HttpConnector>>;

/// Gmail API of one mailbox of the mock, e.g. "allen-p".
fn api(app: &AppHandle, http: Http, mailbox: &str) -> GmailApiClient {
    let vite = app.config().build.dev_url.as_ref();
    let url = format!(
        "{}__gmail/{mailbox}/",
        vite.map(|u| u.as_str()).unwrap_or_default()
    );
    let mut api = GmailApiClient::new(http, "mock".to_string());
    api.base_url(url.clone());
    api.root_url(url); // uploads
    api
}

/// The mailbox is kept as the account name.
pub fn client(app: &AppHandle, db: &DbPool, http: Http, account: &EmailAccount) -> GmailClient {
    let api = api(app, http, &account.account_name);
    GmailClient {
        // the mock throttles on request, real pacing would only slow down the backfill
        quota: Quota::unlimited(),
        ..GmailClient::new(account.id, db.clone(), account.email.clone(), api)
    }
}

#[tauri::command]
#[specta::specta]
/// Dev only: replaces the mocked account, including its local mail, with another mailbox.
/// Returns the new account id. Real accounts are not touched.
pub async fn dev_set_mailbox(
    mailbox: String,
    app: AppHandle,
    db: State<'_, DbPool>,
    email_mng: State<'_, EmailManager>,
) -> Result<String, AppError> {
    if !cfg!(debug_assertions) {
        return Err(AppError::AccountTypeMismatch);
    }
    let http = email_mng.http_client.clone();
    let api = api(&app, http.clone(), &mailbox);
    let (_, profile) = api.users().get_profile("me").doit().await.map_err(|e| {
        error!("gmail mock is not reachable: {e:?}");
        GmailApiError::from(e)
    })?;
    let email = profile
        .email_address
        .ok_or(AppError::GmailResponseIncomplete)?;

    let mut accounts = email_mng.account_map.lock().await;
    for old in repo::get_accounts(db.inner()).await? {
        if is_mock(&old) {
            accounts.remove(&old.id);
            sqlx::query("DELETE FROM email_accounts WHERE id = ?")
                .bind(old.id)
                .execute(db.inner())
                .await?;
        }
    }
    let mut account = EmailAccount {
        id: -1,
        email,
        account_name: mailbox,
        config: AccountConfig::Gmail {
            history_id: HistoryID::KnownStale,
            scopes: vec![SCOPE.into()],
        },
    };
    account.id = repo::add_account(db.inner(), account.clone()).await?;
    let client = client(&app, &db, http, &account);
    accounts.insert(account.id, Arc::new(client));
    drop(accounts);

    // SQLite usually hands out the same id again, so an open inbox has to reload
    let account_id = account.id.to_string();
    for event in [
        InvalidateEvent::Accounts,
        InvalidateEvent::ListMessages {
            account_id: account_id.clone(),
        },
        InvalidateEvent::DraftsChanged {
            account_id: account_id.clone(),
        },
    ] {
        let _ = event.emit(&app);
    }
    Ok(account_id)
}
