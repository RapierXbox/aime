//! # Aime account
//!
//! Everything that talks to the aime backend lives here and not in the webview, so the device key
//! and the session token never leave this process. The app works without an aime account, only the
//! features that need the backend are missing then.

use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;
use tauri::{App, AppHandle, Manager, State};
use tauri_specta::Event;
use thiserror::Error;

use crate::{secret_store, AppError};
use client::{AimeClient, SecretStore};

mod api;
pub mod client;
mod device_key;
#[cfg(test)]
pub mod tests;

/// Runtime environment, then the environment or .env file of the build (see build.rs), then the
/// address of `task up:local`
pub fn api_url() -> String {
    std::env::var("AIME_API_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| {
            option_env!("AIME_API_URL")
                .unwrap_or("http://localhost:8080")
                .to_owned()
        })
}

#[derive(Error, Debug, Clone, PartialEq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum AimeError {
    #[error("not logged in to aime")]
    LoggedOut,
    #[error("already logged in to aime")]
    AlreadyLoggedIn,
    #[error("cannot reach the aime server")]
    Unreachable,
    #[error("wrong email or password")]
    WrongPassword,
    #[error("enrollment token is wrong, used or expired")]
    InvalidEnrollmentToken,
    #[error("the server did not accept the passkey")]
    PasskeyRefused,
    #[error("could not open the browser")]
    Browser,
    #[error("the browser did not come back in time")]
    BrowserTimeout,
    #[error("cancelled")]
    Cancelled,
    #[error("email is already registered")]
    EmailTaken,
    #[error("device is not on this account")]
    UnknownDevice,
    #[error("too many requests, retry in {retry_after_secs}s")]
    RateLimited { retry_after_secs: u32 },
    #[error("server is busy, retry in {retry_after_secs}s")]
    Busy { retry_after_secs: u32 },
    /// the server found the input invalid and says why
    #[error("rejected: {message}")]
    Rejected { message: String },
    #[error("server failed with status {status}")]
    Server { status: u16 },
    #[error("unexpected answer of the server")]
    BadResponse,
    #[error("could not access the keyring")]
    Keyring,
    #[error("no credits left")]
    OutOfCredits,
    #[error("the search is turned off")]
    SearchOff,
    #[error("the server has a new embedding model, all mail is indexed again")]
    IndexRebuilding,
    #[error("could not access the local database")]
    Database,
    #[error("could not read or write a file")]
    Disk,
    #[error("no backup key on this device")]
    BackupKeyMissing,
    #[error("there is a backup key on this device already")]
    BackupKeyExists,
    #[error("not the words of a backup key")]
    InvalidBackupKey,
    #[error("the backups were made with another key")]
    WrongBackupKey,
    #[error("a backup or restore is running")]
    BackupRunning,
    #[error("the account has as many backups as it can have")]
    BackupLimit,
    #[error("the backups of the account take up all the space it has")]
    AccountFull,
    #[error("another device made a backup at the same time")]
    BackupConflict,
    #[error("the backup does not exist anymore")]
    BackupGone,
    #[error("the backup is larger than the server allows")]
    BackupTooBig,
    #[error("the disk of the server is full")]
    ServerFull,
    #[error("the backup is damaged or was changed")]
    BackupDamaged,
    #[error("the backup is from a newer version of the app")]
    BackupTooNew,
}

impl From<std::io::Error> for AimeError {
    fn from(e: std::io::Error) -> Self {
        error!("local files: {e}");
        Self::Disk
    }
}

impl From<sqlx::Error> for AimeError {
    fn from(e: sqlx::Error) -> Self {
        error!("local database: {e}");
        Self::Database
    }
}

/// Login state of this device, also sent as an event whenever it changes
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
#[serde(tag = "status")]
pub enum AimeAuth {
    LoggedOut {
        /// the login ended because the server does not know this device anymore
        device_removed: bool,
    },
    LoggedIn {
        /// not known yet if the server was never reached after a login with an enrollment token
        email: Option<String>,
    },
}

/// The ways to prove who you are. Each one is traded for an enrollment token.
// no Debug: these are credentials
#[derive(Deserialize, Type)]
#[serde(tag = "kind")]
pub enum LoginMethod {
    Password {
        email: String,
        password: String,
    },
    /// created on a device that is already logged in
    EnrollmentToken {
        token: String,
    },
    /// asked for in the browser, see client/passkey.rs
    Passkey,
}

#[derive(Debug, Serialize, Type)]
pub struct LogOutResult {
    /// false if the server could not be reached, the device is then still listed on the account
    device_removed: bool,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimeAccount {
    #[specta(type = Number)]
    account_id: i64,
    email: String,
    #[specta(type = Number)]
    balance_microcredits: i64,
    created_at: String,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimeUsage {
    since: String,
    rows: Vec<AimeUsageRow>,
    total: AimeUsageTotal,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimeUsageRow {
    /// embed, rerank or storage
    kind: String,
    model: String,
    unit: String,
    #[specta(type = Number)]
    calls: i64,
    #[specta(type = Number)]
    quantity: i64,
    #[specta(type = Number)]
    cost_microcredits: i64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimeUsageTotal {
    #[specta(type = Number)]
    calls: i64,
    #[specta(type = Number)]
    cost_microcredits: i64,
}

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimeDevice {
    #[specta(type = Number)]
    id: i64,
    name: String,
    created_at: String,
    /// last time the device opened a session
    last_seen: Option<String>,
    /// this device
    current: bool,
}

/// Newtype because specta only exports an i64 when told how
#[derive(Deserialize, Type)]
pub struct DeviceId(#[specta(type = Number)] i64);

#[derive(Debug, Serialize, Deserialize, Type)]
pub struct AimePasskey {
    #[specta(type = Number)]
    id: i64,
    name: String,
    created_at: String,
    /// last login with it
    last_used: Option<String>,
}

#[derive(Deserialize, Type)]
pub struct PasskeyId(#[specta(type = Number)] i64);

// no Debug: the token is a credential
#[derive(Serialize, Deserialize, Type)]
pub struct EnrollmentToken {
    enrollment_token: String,
    expires_at: String,
}

/// A secret in the system keyring, one entry per server so a dev build can switch between them
pub struct KeyringSecret {
    pub app: AppHandle,
    pub keyring_key: String,
}

impl SecretStore for KeyringSecret {
    fn load(&self) -> Result<Option<String>, AppError> {
        secret_store::get_password(&self.app, &self.keyring_key)
    }

    fn save(&self, secret: &str) -> Result<(), AppError> {
        secret_store::set_password(&self.app, &self.keyring_key, secret)
    }

    fn delete(&self) -> Result<(), AppError> {
        secret_store::delete_password(&self.app, &self.keyring_key)
    }
}

/// Run on setup
/// Instantiates: State<'_, AimeClient>
pub fn setup(app: &App) {
    let api_url = api_url();
    info!("aime server: {api_url}");

    let store = KeyringSecret {
        app: app.handle().clone(),
        keyring_key: secret_store::fmt_aime_device_keyring_user(&api_url),
    };
    let handle = app.handle().clone();
    let on_change = move |auth: AimeAuth| {
        auth.emit(&handle)
            .inspect_err(|e| warn!("failed to emit the aime login state: {e:?}"))
            .ok();
    };
    app.manage(AimeClient::new(
        &api_url,
        Box::new(store),
        Box::new(on_change),
    ));
}

/// What the account calls this device until it is renamed
fn device_name() -> String {
    let host_name = gethostname::gethostname();
    let name: String = host_name
        .to_string_lossy()
        .trim()
        .chars()
        .take(64)
        .collect();
    if name.chars().count() < 2 {
        return "aime desktop".to_owned();
    }
    name
}

#[tauri::command]
#[specta::specta]
/// login state as stored on this device, does not need the server
pub async fn aime_auth(client: State<'_, AimeClient>) -> Result<AimeAuth, AimeError> {
    client.auth()
}

#[tauri::command]
#[specta::specta]
/// creates an account without logging in to it
pub async fn aime_sign_up(
    email: String,
    password: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.sign_up(&email, &password).await
}

#[tauri::command]
#[specta::specta]
/// enrolls this device on the account
pub async fn aime_log_in(
    method: LoginMethod,
    client: State<'_, AimeClient>,
) -> Result<AimeAuth, AimeError> {
    client.log_in(method, &device_name()).await
}

#[tauri::command]
#[specta::specta]
/// removes this device from the account
pub async fn aime_log_out(client: State<'_, AimeClient>) -> Result<LogOutResult, AimeError> {
    client.log_out().await
}

#[tauri::command]
#[specta::specta]
/// removes every device from the account
pub async fn aime_log_out_everywhere(
    client: State<'_, AimeClient>,
) -> Result<LogOutResult, AimeError> {
    client.log_out_everywhere().await
}

#[tauri::command]
#[specta::specta]
pub async fn aime_account(client: State<'_, AimeClient>) -> Result<AimeAccount, AimeError> {
    client.account().await
}

#[tauri::command]
#[specta::specta]
/// what was used in the last `days` (1 to 365)
pub async fn aime_usage(days: u32, client: State<'_, AimeClient>) -> Result<AimeUsage, AimeError> {
    client.usage(days).await
}

#[tauri::command]
#[specta::specta]
pub async fn aime_list_devices(
    client: State<'_, AimeClient>,
) -> Result<Vec<AimeDevice>, AimeError> {
    client.devices().await
}

#[tauri::command]
#[specta::specta]
pub async fn aime_rename_device(
    device_id: DeviceId,
    name: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.rename_device(device_id.0, &name).await
}

#[tauri::command]
#[specta::specta]
/// the device loses access at once, removing this device is the same as logging out
pub async fn aime_remove_device(
    device_id: DeviceId,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.remove_device(device_id.0).await
}

#[tauri::command]
#[specta::specta]
/// a token to log in another device with, valid once and for a few minutes
pub async fn aime_create_enrollment_token(
    password: String,
    client: State<'_, AimeClient>,
) -> Result<EnrollmentToken, AimeError> {
    client.create_enrollment_token(&password).await
}

#[tauri::command]
#[specta::specta]
/// false if the server has passkeys turned off
pub async fn aime_passkeys_offered(client: State<'_, AimeClient>) -> Result<bool, AimeError> {
    client.passkeys_offered().await
}

#[tauri::command]
#[specta::specta]
pub async fn aime_list_passkeys(
    client: State<'_, AimeClient>,
) -> Result<Vec<AimePasskey>, AimeError> {
    client.passkeys().await
}

#[tauri::command]
#[specta::specta]
/// opens the browser and returns once the passkey is on the account
pub async fn aime_add_passkey(
    name: String,
    password: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.add_passkey(&name, &password).await
}

#[tauri::command]
#[specta::specta]
/// ends a login with a passkey or a new passkey that waits for the browser
pub fn aime_cancel_passkey(client: State<'_, AimeClient>) {
    client.cancel_passkey();
}

#[tauri::command]
#[specta::specta]
pub async fn aime_rename_passkey(
    passkey_id: PasskeyId,
    name: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.rename_passkey(passkey_id.0, &name).await
}

#[tauri::command]
#[specta::specta]
/// devices that logged in with it stay logged in
pub async fn aime_delete_passkey(
    passkey_id: PasskeyId,
    password: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.delete_passkey(passkey_id.0, &password).await
}

#[tauri::command]
#[specta::specta]
pub async fn aime_change_password(
    current_password: String,
    new_password: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client
        .change_password(&current_password, &new_password)
        .await
}

#[tauri::command]
#[specta::specta]
/// deletes the account with everything the server has of it, local mail stays
pub async fn aime_delete_account(
    password: String,
    client: State<'_, AimeClient>,
) -> Result<(), AimeError> {
    client.delete_account(&password).await
}
