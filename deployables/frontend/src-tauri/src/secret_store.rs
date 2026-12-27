//! Get and set keyring passwords for this app
//! when  cfg(debug_assertions), the passwords are stored in a text file

#[cfg(debug_assertions)]
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

#[cfg(debug_assertions)]
use log::error;
use log::info;
use tauri_plugin_keyring::KeyringExt;

use crate::{AppError, KEYRING_SERVICE};

/// The keyring key for storing a refresh token for a given gmail address
pub fn fmt_gmail_keyring_user(email_addr: &str) -> String {
    format!("gmail:refresh:{}", email_addr)
}

/// The keyring key for storing the device that is enrolled on the aime server with this url
pub fn fmt_aime_device_keyring_user(api_url: &str) -> String {
    format!("aime:device:{}", api_url.trim_end_matches('/'))
}

/// The keyring key for storing the words of the key for the backups on this server
pub fn fmt_aime_backup_keyring_user(api_url: &str) -> String {
    format!("aime:backup:{}", api_url.trim_end_matches('/'))
}

/// The keyring key for storing the api key or login of a model provider
pub fn fmt_ai_provider_keyring_user(provider: &str) -> String {
    format!("ai:provider:{provider}")
}

#[cfg(not(debug_assertions))]
/// Use one of the functions in this module to format the email address to the appropriate keyring key
pub fn set_password(
    app: &tauri::AppHandle,
    keyring_key: &str,
    refresh_token: &str,
) -> Result<(), crate::AppError> {
    app.keyring()
        .set_password(KEYRING_SERVICE, &keyring_key, refresh_token)
        .inspect_err(|e| info!("could not save {:?} to keyring: {:?}", keyring_key, e))
        .map_err(|_| crate::AppError::KeyringSaveError)
}

#[cfg(not(debug_assertions))]
/// Use one of the functions in this module to format the email address to the appropriate keyring key
pub fn get_password(
    _app: &tauri::AppHandle,
    keyring_key: &str,
) -> Result<Option<String>, crate::AppError> {
    // not through the plugin, it answers None for every error
    let entry = keyring::Entry::new(KEYRING_SERVICE, keyring_key);
    found(entry.and_then(|it| it.get_password()))
}

#[cfg(not(debug_assertions))]
/// Use one of the functions in this module to format the keyring key
pub fn delete_password(app: &tauri::AppHandle, keyring_key: &str) -> Result<(), crate::AppError> {
    deleted(app.keyring().delete_password(KEYRING_SERVICE, keyring_key))
        .inspect_err(|_| info!("could not delete {keyring_key:?} from keyring"))
}

/// Only a missing entry is None. A locked keyring must not look like there is nothing, a new secret
/// would take the place of the old one.
#[cfg(any(test, not(debug_assertions)))]
fn found(read: keyring::Result<String>) -> Result<Option<String>, AppError> {
    match read {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        // not the error itself, it can carry the bytes of the secret
        Err(_) => {
            info!("could not read from the keyring");
            Err(AppError::KeyringLoadError)
        }
    }
}

/// What is not there is deleted
#[cfg(any(test, not(debug_assertions)))]
fn deleted(result: keyring::Result<()>) -> Result<(), AppError> {
    match result {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(AppError::KeyringSaveError),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked() -> keyring::Error {
        keyring::Error::NoStorageAccess("locked".into())
    }

    #[test]
    fn only_a_missing_entry_is_no_secret() {
        assert!(matches!(found(Ok("a".into())), Ok(Some(_))));
        assert!(matches!(found(Err(keyring::Error::NoEntry)), Ok(None)));
        assert!(found(Err(locked())).is_err());
    }

    #[test]
    fn deleting_what_is_not_there_works() {
        assert!(deleted(Err(keyring::Error::NoEntry)).is_ok());
        assert!(deleted(Err(locked())).is_err());
    }
}

#[cfg(debug_assertions)]
static DEV_KEYRING_MAP_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Every write replaces the whole file, so a parallel one would be lost
#[cfg(debug_assertions)]
static DEV_KEYRING_LOCK: Mutex<()> = Mutex::new(());

/// Use one of the functions in this module to format the email address to the appropriate keyring key
#[cfg(debug_assertions)]
pub fn set_password(
    app: &tauri::AppHandle,
    keyring_key: &str,
    refresh_token: &str,
) -> Result<(), crate::AppError> {
    let _lock = DEV_KEYRING_LOCK.lock().unwrap();
    let mut map = read_dev_token_store(app)?;
    map.insert(keyring_key.to_string(), refresh_token.to_string());
    write_dev_token_store(app, &map)?;

    info!("saved password for keyring_key={keyring_key} in mock key store");

    Ok(())
}

#[cfg(debug_assertions)]
/// Use one of the functions in this module to format the email address to the appropriate keyring key
pub fn get_password(
    app: &tauri::AppHandle,
    keyring_key: &str,
) -> Result<Option<String>, crate::AppError> {
    let _lock = DEV_KEYRING_LOCK.lock().unwrap();
    let map = read_dev_token_store(app)?;

    info!("read password for keyring_key={keyring_key} from mock key store");
    Ok(map.get(keyring_key).cloned())
}

#[cfg(debug_assertions)]
/// Use one of the functions in this module to format the keyring key
pub fn delete_password(app: &tauri::AppHandle, keyring_key: &str) -> Result<(), crate::AppError> {
    let _lock = DEV_KEYRING_LOCK.lock().unwrap();
    let mut map = read_dev_token_store(app)?;
    map.remove(keyring_key);
    write_dev_token_store(app, &map)?;

    info!("deleted password for keyring_key={keyring_key} from mock key store");

    Ok(())
}

#[cfg(debug_assertions)]
fn read_dev_token_store(app: &tauri::AppHandle) -> Result<HashMap<String, String>, AppError> {
    let path = DEV_KEYRING_MAP_PATH.get_or_init(|| create_dev_token_store_file(app));

    let str = std::fs::read_to_string(path).map_err(|e| {
        error!("failed to read dev keyring token store in {path:?} due to {e:?}");
        AppError::KeyringLoadError
    })?;

    serde_json::from_str(&str).map_err(|e| {
        error!("failed to parse dev keyring token store: {e:?}");
        AppError::KeyringLoadError
    })
}

#[cfg(debug_assertions)]
fn write_dev_token_store(
    app: &tauri::AppHandle,
    map: &HashMap<String, String>,
) -> Result<(), AppError> {
    let path = DEV_KEYRING_MAP_PATH.get_or_init(|| create_dev_token_store_file(app));

    let str = serde_json::to_string(map).map_err(|e| {
        error!("failed to serialize dev keyring token store: {e:?}");
        AppError::KeyringSaveError
    })?;

    std::fs::write(path, str).map_err(|e| {
        error!("failed to write dev kering token store {e:?}");
        AppError::KeyringSaveError
    })
}

#[cfg(debug_assertions)]
/// Creates the dev token store file in the user's data directory if it does not exist
/// Returns the path to the dev token store file
fn create_dev_token_store_file(app: &tauri::AppHandle) -> std::path::PathBuf {
    use tauri::Manager;

    let p = app
        .path()
        .app_data_dir()
        .unwrap()
        .join("dev_token_store.json");

    if !p.parent().unwrap().exists() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        info!("creating data dir for dev token store {p:?}");
    }

    if !p.exists() {
        let mut f = std::fs::File::create(&p).unwrap();
        f.write(b"{}").unwrap();
        info!("creating dev token store file {p:?}");
    }

    p
}
