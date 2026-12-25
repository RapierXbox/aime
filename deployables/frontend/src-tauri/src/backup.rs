//! # Encrypted backup
//!
//! Off until the user creates or enters a key. A backup is a copy of the database (files.rs) that is
//! encrypted on this device (blob.rs) with a key only the user has (key.rs). The aime server keeps it
//! and cannot read it.
//!
//! What identifies this device is not in the database but in the keyring, so it is not in a backup:
//! the logins to google and aime, and the key itself.

use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use log::{error, info, warn};
use qrcode::{render::svg, QrCode};
use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;
use tauri::{async_runtime, App, AppHandle, Manager, State};
use tauri_specta::Event;
use tokio::time::timeout;
use zeroize::Zeroizing;

use crate::{
    aime::{
        self,
        client::{AimeClient, SecretStore},
        AimeError,
    },
    secret_store, DbPool, MIGRATOR,
};
use blob::Meta;
use files::{LocalCopy, WorkDir};
use key::BackupKey;

mod blob;
pub mod files;
mod key;
#[cfg(test)]
pub mod tests;

type Result<T> = std::result::Result<T, AimeError>;

/// How long to wait for a sync that uses the database, before the app is restarted anyway
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// Gets the number of bytes that are done
pub type OnProgress<'a> = &'a (dyn Fn(u64) + Send + Sync);

#[derive(Debug, Clone, Deserialize)]
pub struct ServerBackups {
    pub backups: Vec<ServerBackup>,
    /// the number the next upload has to be encrypted for
    pub next_version: i64,
    pub storage_used_bytes: i64,
    /// for all backups together, not there if the server has no limit
    pub storage_limit_bytes: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerBackup {
    pub id: i64,
    pub version: i64,
    /// `full`, or `delta` which this app does not make
    pub kind: String,
    pub size_bytes: i64,
    pub meta: serde_json::Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub struct NewBackup {
    pub file: PathBuf,
    pub version: i64,
    /// json in ascii
    pub meta: String,
    /// hex sha256 of the file
    pub checksum: String,
}

/// Keeps blobs. The aime server does, and it is not trusted with anything but keeping them.
#[async_trait]
pub trait BackupServer: Send + Sync {
    async fn list(&self) -> Result<ServerBackups>;
    async fn upload(&self, backup: &NewBackup, progress: OnProgress<'_>) -> Result<()>;
    async fn download(&self, id: i64, to: &Path, progress: OnProgress<'_>) -> Result<()>;
    async fn delete(&self, id: i64) -> Result<()>;
}

struct AimeServer(AppHandle);

#[async_trait]
impl BackupServer for AimeServer {
    async fn list(&self) -> Result<ServerBackups> {
        self.0.state::<AimeClient>().backups().await
    }

    async fn upload(&self, backup: &NewBackup, progress: OnProgress<'_>) -> Result<()> {
        let client = self.0.state::<AimeClient>();
        client.upload_backup(backup, progress).await
    }

    async fn download(&self, id: i64, to: &Path, progress: OnProgress<'_>) -> Result<()> {
        let client = self.0.state::<AimeClient>();
        client.download_backup(id, to, progress).await
    }

    async fn delete(&self, id: i64) -> Result<()> {
        self.0.state::<AimeClient>().delete_backup(id).await
    }
}

/// What runs right now, also sent as an event whenever it changes
#[derive(Debug, Clone, PartialEq, Serialize, Type, Event)]
#[serde(tag = "kind")]
pub enum BackupActivity {
    Idle,
    Running {
        step: BackupStep,
        percent: u8,
    },
    /// the last backup or restore did not work, everything is as it was before
    Failed {
        error: AimeError,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
pub enum BackupStep {
    Copying,
    Encrypting,
    Uploading,
    Downloading,
    Decrypting,
    Checking,
}

#[derive(Debug, Serialize, Type)]
pub struct BackupStatus {
    /// this device has a key
    enabled: bool,
    activity: BackupActivity,
    copies: Vec<LocalCopy>,
}

#[derive(Debug, Serialize, Type)]
pub struct BackupList {
    /// newest first
    backups: Vec<Backup>,
    #[specta(type = Number)]
    storage_used_bytes: i64,
    /// null if there is no limit
    #[specta(type = Option<Number>)]
    storage_limit_bytes: Option<i64>,
}

#[derive(Debug, Serialize, Type)]
pub struct Backup {
    #[specta(type = Number)]
    id: i64,
    /// unix seconds
    #[specta(type = Number)]
    created_at: i64,
    #[specta(type = Number)]
    size_bytes: i64,
    /// null if it can be restored on this device
    problem: Option<BackupProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
pub enum BackupProblem {
    NoKey,
    OtherKey,
    /// made by a newer version of the app
    TooNew,
}

// no Debug: the words are the key
#[derive(Serialize, Type)]
pub struct NewBackupKey {
    words: Vec<String>,
    /// the words as a qr code, an svg image
    qr_code: String,
}

/// Newtype because specta only exports an i64 when told how
#[derive(Deserialize, Type)]
pub struct BackupId(#[specta(type = Number)] i64);

impl ServerBackup {
    fn problem(&self, key: Option<&BackupKey>) -> std::result::Result<Meta, BackupProblem> {
        let meta = serde_json::from_value::<Meta>(self.meta.clone())
            .ok()
            .filter(|it| it.is_known_format() && self.kind == "full")
            .ok_or(BackupProblem::TooNew)?;
        let key = key.ok_or(BackupProblem::NoKey)?;
        if meta.key_id != key.id() {
            return Err(BackupProblem::OtherKey);
        }
        if meta.schema > schema() {
            return Err(BackupProblem::TooNew);
        }
        Ok(meta)
    }
}

/// Number of the newest migration
fn schema() -> i64 {
    MIGRATOR.iter().map(|it| it.version).max().unwrap_or(0)
}

#[derive(Default)]
struct Keys {
    /// false until the store was read once, so a failed read is tried again
    loaded: bool,
    key: Option<BackupKey>,
    /// shown to the user, who did not confirm yet that it is written down
    new: Option<BackupKey>,
}

pub struct Backups {
    db: DbPool,
    /// for the copies of the database
    dir: PathBuf,
    server: Box<dyn BackupServer>,
    store: Box<dyn SecretStore>,
    on_change: Box<dyn Fn(BackupActivity) + Send + Sync>,
    activity: Mutex<BackupActivity>,
    keys: Mutex<Keys>,
}

impl Backups {
    /// `failed`: why the restore of the last run did not work
    pub fn new(
        db: DbPool,
        dir: PathBuf,
        server: Box<dyn BackupServer>,
        store: Box<dyn SecretStore>,
        on_change: Box<dyn Fn(BackupActivity) + Send + Sync>,
        failed: Option<AimeError>,
    ) -> Self {
        Self {
            db,
            dir,
            server,
            store,
            on_change,
            activity: Mutex::new(match failed {
                Some(error) => BackupActivity::Failed { error },
                None => BackupActivity::Idle,
            }),
            keys: Mutex::default(),
        }
    }

    pub fn status(&self) -> Result<BackupStatus> {
        Ok(BackupStatus {
            enabled: self.key()?.is_some(),
            activity: self.activity.lock().unwrap().clone(),
            copies: files::copies(&self.dir)?,
        })
    }

    fn key(&self) -> Result<Option<BackupKey>> {
        let mut keys = self.keys.lock().unwrap();
        if !keys.loaded {
            let words = self.store.load().map_err(|_| AimeError::Keyring)?;
            keys.key = match words.map(Zeroizing::new) {
                // never treat it as if there was none, a new key would take its place
                Some(words) => Some(BackupKey::from_words(&words).ok_or(AimeError::Keyring)?),
                None => None,
            };
            keys.loaded = true;
        }
        Ok(keys.key.clone())
    }

    fn save_key(&self, key: BackupKey) -> Result<()> {
        if let Some(current) = self.key()? {
            return match current == key {
                true => Ok(()),
                false => Err(AimeError::BackupKeyExists),
            };
        }
        let mut keys = self.keys.lock().unwrap();
        self.store
            .save(&key.words())
            .map_err(|_| AimeError::Keyring)?;
        keys.key = Some(key);
        keys.new = None;
        Ok(())
    }

    /// Nothing is stored before `keep_new_key`
    pub fn new_key(&self) -> Result<NewBackupKey> {
        let key = BackupKey::generate();
        let words = key.words();
        let qr_code = QrCode::new(words.as_bytes()).expect("80 characters fit into a qr code");
        self.keys.lock().unwrap().new = Some(key);
        Ok(NewBackupKey {
            words: words.split(' ').map(str::to_owned).collect(),
            qr_code: qr_code.render::<svg::Color>().build(),
        })
    }

    pub fn keep_new_key(&self) -> Result<()> {
        let key = self.keys.lock().unwrap().new.clone();
        self.save_key(key.ok_or(AimeError::BackupKeyMissing)?)
    }

    /// Takes the key of another device, if it is the one that the backups were made with
    pub async fn enter_key(&self, words: &str) -> Result<()> {
        let key = BackupKey::from_words(words).ok_or(AimeError::InvalidBackupKey)?;
        let backups = self.server.list().await?.backups;
        let fits = |it: &ServerBackup| it.meta["key_id"] == key.id();
        if !backups.is_empty() && !backups.iter().any(fits) {
            return Err(AimeError::WrongBackupKey);
        }
        self.save_key(key)
    }

    pub fn forget_key(&self) -> Result<()> {
        let mut keys = self.keys.lock().unwrap();
        self.store.delete().map_err(|_| AimeError::Keyring)?;
        keys.key = None;
        keys.loaded = true;
        Ok(())
    }

    /// The key and every copy, for somebody who leaves this computer. The mail in use stays.
    pub fn remove_local(&self) -> Result<()> {
        if matches!(
            *self.activity.lock().unwrap(),
            BackupActivity::Running { .. }
        ) {
            return Err(AimeError::BackupRunning);
        }
        // the copies first: if one cannot be deleted, the key stays and it shows as not done
        for copy in files::copies(&self.dir)? {
            files::delete_copy(&self.dir.join(copy.name))?;
        }
        // what a restore that was cut off has left, not encrypted either
        WorkDir::new(&self.dir).map(drop)?;
        self.forget_key()
    }

    pub async fn list(&self) -> Result<BackupList> {
        let key = self.key()?;
        let list = self.server.list().await?;
        let backups = list.backups.iter().map(|it| {
            let meta = it.problem(key.as_ref());
            Backup {
                id: it.id,
                created_at: match &meta {
                    Ok(meta) => meta.created_at,
                    Err(_) => it.created_at.timestamp(),
                },
                size_bytes: it.size_bytes,
                problem: meta.err(),
            }
        });
        Ok(BackupList {
            backups: backups.collect(),
            storage_used_bytes: list.storage_used_bytes,
            storage_limit_bytes: list.storage_limit_bytes,
        })
    }

    pub async fn delete(&self, id: i64) -> Result<()> {
        self.server.delete(id).await
    }

    /// Encrypts and uploads the whole database
    pub async fn create(self: &Arc<Self>) -> Result<()> {
        self.run(BackupStep::Copying, self.upload_snapshot()).await
    }

    async fn upload_snapshot(self: &Arc<Self>) -> Result<()> {
        let key = self.key()?.ok_or(AimeError::BackupKeyMissing)?;
        // first, so that a missing connection or login shows at once
        let version = self.server.list().await?.next_version;

        let work = WorkDir::new(&self.dir)?;
        let (database, file) = (work.database(), work.blob());
        files::snapshot(&self.db, &database).await?;

        self.step(BackupStep::Encrypting);
        let size = std::fs::metadata(&database)?.len();
        let (meta, checksum) = self
            .blocking({
                let file = file.clone();
                move |backups| {
                    let progress = |done| backups.progress(done, size);
                    let blob = blob::encrypt(&database, &file, &key, version, schema(), progress)?;
                    std::fs::remove_file(&database)?;
                    Ok(blob)
                }
            })
            .await?;

        self.step(BackupStep::Uploading);
        let size = std::fs::metadata(&file)?.len();
        let backup = NewBackup {
            file,
            version,
            meta: serde_json::to_string(&meta).map_err(|_| AimeError::BadResponse)?,
            checksum,
        };
        let progress = |done| self.progress(done, size);
        self.server.upload(&backup, &progress).await?;
        info!("uploaded a backup with {size} bytes");
        Ok(())
    }

    /// Downloads a backup and checks everything about it. Nothing is replaced: it becomes a copy of
    /// the database, for `use_copy`.
    pub async fn restore(self: &Arc<Self>, id: i64) -> Result<()> {
        self.run(BackupStep::Downloading, self.download_copy(id))
            .await
    }

    async fn download_copy(self: &Arc<Self>, id: i64) -> Result<()> {
        let key = self.key()?.ok_or(AimeError::BackupKeyMissing)?;
        let list = self.server.list().await?.backups;
        let backup = list
            .into_iter()
            .find(|it| it.id == id)
            .ok_or(AimeError::BackupGone)?;
        let meta = backup.problem(Some(&key)).map_err(|e| match e {
            BackupProblem::TooNew => AimeError::BackupTooNew,
            _ => AimeError::WrongBackupKey,
        })?;

        let work = WorkDir::new(&self.dir)?;
        let (database, file) = (work.database(), work.blob());
        let size = backup.size_bytes as u64;
        let progress = |done| self.progress(done, size);
        self.server.download(id, &file, &progress).await?;

        self.step(BackupStep::Decrypting);
        let created_at = meta.created_at;
        self.blocking({
            let database = database.clone();
            move |backups| {
                let progress = |done| backups.progress(done, size);
                blob::decrypt(&file, &database, &key, backup.version, &meta, progress)
            }
        })
        .await?;

        self.step(BackupStep::Checking);
        files::prepare(&database).await?;
        files::keep_as_copy(&self.dir, &database, created_at)?;
        info!("downloaded and checked a backup with {size} bytes");
        Ok(())
    }

    /// The app has to be started again afterwards, the database is closed
    pub async fn use_copy(&self, name: &str) -> Result<()> {
        self.run(BackupStep::Checking, async {
            let copy = self.copy(name)?;
            files::keep_settings(&self.db, &self.dir.join(&copy.name)).await?;
            files::use_next(&self.dir, &copy)?;
            // the next start could not move it otherwise, at least not on windows
            if timeout(CLOSE_TIMEOUT, files::close(&self.db))
                .await
                .is_err()
            {
                warn!("the database is still in use");
            }
            Ok(())
        })
        .await
    }

    pub fn delete_copy(&self, name: &str) -> Result<()> {
        files::delete_copy(&self.dir.join(self.copy(name)?.name))
    }

    /// The name comes from the webview, so it must not lead to any other file
    fn copy(&self, name: &str) -> Result<LocalCopy> {
        files::copies(&self.dir)?
            .into_iter()
            .find(|it| it.name == name)
            .ok_or(AimeError::BackupGone)
    }

    /// One at a time
    async fn run(&self, step: BackupStep, work: impl Future<Output = Result<()>>) -> Result<()> {
        if !self.change(|it| {
            let idle = !matches!(it, BackupActivity::Running { .. });
            if idle {
                *it = BackupActivity::Running { step, percent: 0 };
            }
            idle
        }) {
            return Err(AimeError::BackupRunning);
        }
        let result = work.await;
        self.change(|it| {
            *it = match result.clone() {
                Ok(()) => BackupActivity::Idle,
                Err(error) => BackupActivity::Failed { error },
            }
        });
        result
    }

    fn step(&self, step: BackupStep) {
        self.change(|it| *it = BackupActivity::Running { step, percent: 0 });
    }

    fn progress(&self, done: u64, size: u64) {
        self.change(|it| {
            if let BackupActivity::Running { percent, .. } = it {
                *percent = (done * 100 / size.max(1)).min(100) as u8;
            }
        });
    }

    fn change<T>(&self, change: impl FnOnce(&mut BackupActivity) -> T) -> T {
        let (result, changed) = {
            let mut activity = self.activity.lock().unwrap();
            let before = activity.clone();
            let result = change(&mut activity);
            (result, (*activity != before).then(|| activity.clone()))
        };
        if let Some(activity) = changed {
            (self.on_change)(activity);
        }
        result
    }

    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let backups = self.clone();
        async_runtime::spawn_blocking(move || work(&backups))
            .await
            .map_err(|e| {
                error!("a backup or restore crashed: {e}");
                AimeError::Disk
            })?
    }
}

/// Run on setup, after the aime client
/// Instantiates: State<'_, Arc<Backups>>
pub fn setup(app: &App, dir: PathBuf, failed: Option<AimeError>) {
    let handle = app.handle().clone();
    let on_change = move |activity: BackupActivity| {
        activity
            .emit(&handle)
            .inspect_err(|e| warn!("failed to emit the state of the backup: {e:?}"))
            .ok();
    };
    let store = aime::KeyringSecret {
        app: app.handle().clone(),
        keyring_key: secret_store::fmt_aime_backup_keyring_user(&aime::api_url()),
    };
    app.manage(Arc::new(Backups::new(
        app.state::<DbPool>().inner().clone(),
        dir,
        Box::new(AimeServer(app.handle().clone())),
        Box::new(store),
        Box::new(on_change),
        failed,
    )));
}

#[tauri::command]
#[specta::specta]
/// what is known on this device, does not need the server
pub async fn backup_status(backups: State<'_, Arc<Backups>>) -> Result<BackupStatus> {
    backups.status()
}

#[tauri::command]
#[specta::specta]
/// a new key to write down, it is not used before `backup_keep_new_key`
pub async fn backup_new_key(backups: State<'_, Arc<Backups>>) -> Result<NewBackupKey> {
    backups.new_key()
}

#[tauri::command]
#[specta::specta]
/// turns the backup on with the key that was shown last
pub async fn backup_keep_new_key(backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.keep_new_key()
}

#[tauri::command]
#[specta::specta]
/// turns the backup on with the words of a key from another device
pub async fn backup_enter_key(words: String, backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.enter_key(&Zeroizing::new(words)).await
}

#[tauri::command]
#[specta::specta]
/// turns the backup off, without the words nobody can open the backups after that
pub async fn backup_forget_key(backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.forget_key()
}

#[tauri::command]
#[specta::specta]
/// deletes the key and all copies on this device, the backups on the server stay
pub async fn backup_remove_local(backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.remove_local()
}

#[tauri::command]
#[specta::specta]
pub async fn backup_list(backups: State<'_, Arc<Backups>>) -> Result<BackupList> {
    backups.list().await
}

#[tauri::command]
#[specta::specta]
/// returns when it is uploaded, see `BackupActivity` for the progress
pub async fn backup_create(backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.create().await
}

#[tauri::command]
#[specta::specta]
/// downloads and checks a backup, the mail on this device is not touched
pub async fn backup_restore(id: BackupId, backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.restore(id.0).await
}

#[tauri::command]
#[specta::specta]
pub async fn backup_delete(id: BackupId, backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.delete(id.0).await
}

#[tauri::command]
#[specta::specta]
/// Restarts the app with this copy of the database. The current one becomes a copy too.
pub async fn backup_use_copy(
    name: String,
    backups: State<'_, Arc<Backups>>,
    app: AppHandle,
) -> Result<()> {
    backups.use_copy(&name).await?;
    app.restart()
}

#[tauri::command]
#[specta::specta]
pub async fn backup_delete_copy(name: String, backups: State<'_, Arc<Backups>>) -> Result<()> {
    backups.delete_copy(&name)
}
