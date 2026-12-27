//! The databases on this device: the one in use and complete copies of it next to it
//!
//! A database that is in use is never written over. A backup becomes a copy first, and changing to a
//! copy only moves files, before the app opens any of them. The old database is a copy then.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use log::{info, warn};
use serde::Serialize;
use sha2::{Digest, Sha384};
use specta::Type;
use specta_typescript::Number;
use sqlx::{
    migrate::MigrateError,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::{aime::AimeError, DbPool, MIGRATOR};

type Result<T> = std::result::Result<T, AimeError>;

const WORK_DIR: &str = "tmp";
/// Added to the name of the copy that the next start changes to
const NEXT: &str = "next";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
pub enum CopyKind {
    /// a backup from the server, downloaded and checked
    Downloaded,
    /// was in use on this device until another one took its place
    Replaced,
}

impl CopyKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Downloaded => "downloaded-",
            Self::Replaced => "replaced-",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct LocalCopy {
    pub name: String,
    pub kind: CopyKind,
    /// unix seconds, the mail is as old as this
    #[specta(type = Number)]
    pub created_at: i64,
    #[specta(type = Number)]
    size_bytes: u64,
}

/// What a backup or restore needs while it runs, there is only one at a time. Deleted when dropped,
/// or at the next start if the app does not get that far.
pub struct WorkDir(PathBuf);

impl WorkDir {
    pub fn new(dir: &Path) -> Result<Self> {
        let work = Self(dir.join(WORK_DIR));
        clear(&work.0)?;
        fs::create_dir_all(&work.0)?;
        Ok(work)
    }

    pub fn database(&self) -> PathBuf {
        self.0.join("database.sqlite")
    }

    pub fn blob(&self) -> PathBuf {
        self.0.join("blob")
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if let Err(e) = clear(&self.0) {
            warn!("could not delete temporary files of a backup: {e}");
        }
    }
}

fn clear(dir: &Path) -> io::Result<()> {
    found(fs::remove_dir_all(dir)).map(|_| ())
}

fn found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

/// Files that sqlite finds by the name of the database. It would apply one to whatever database has
/// that name now, so none may be left when a file moves there.
fn side_files(db: &Path) -> [PathBuf; 2] {
    ["-wal", "-journal"].map(|suffix| {
        let mut path = db.as_os_str().to_owned();
        path.push(suffix);
        path.into()
    })
}

/// Newest first
pub fn copies(dir: &Path) -> Result<Vec<LocalCopy>> {
    let Some(entries) = found(fs::read_dir(dir))? else {
        return Ok(Vec::new());
    };
    let mut copies = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let parsed = [CopyKind::Downloaded, CopyKind::Replaced]
            .into_iter()
            .find_map(|kind| {
                let created_at = name.strip_prefix(kind.prefix())?.strip_suffix(".sqlite")?;
                Some((kind, created_at.parse().ok()?))
            });
        if let Some((kind, created_at)) = parsed {
            copies.push(LocalCopy {
                size_bytes: entry.metadata()?.len(),
                name,
                kind,
                created_at,
            });
        }
    }
    copies.sort_by_key(|it| std::cmp::Reverse(it.created_at));
    Ok(copies)
}

pub fn delete_copy(copy: &Path) -> Result<()> {
    found(fs::remove_file(copy))?;
    for file in side_files(copy) {
        found(fs::remove_file(file))?;
    }
    Ok(())
}

/// From here on the database counts as a copy
pub fn keep_as_copy(dir: &Path, database: &Path, created_at: i64) -> Result<()> {
    let copy = dir.join(copy_name(CopyKind::Downloaded, created_at));
    // the same backup from an earlier download
    delete_copy(&copy)?;
    Ok(fs::rename(database, copy)?)
}

fn copy_name(kind: CopyKind, created_at: i64) -> String {
    format!("{}{created_at}.sqlite", kind.prefix())
}

/// Everything in one file without gaps, while the app goes on writing to the database
pub async fn snapshot(db: &DbPool, to: &Path) -> Result<()> {
    let to = to
        .to_str()
        .ok_or_else(|| io::Error::other("the path is not utf-8"))?;
    sqlx::query("VACUUM INTO ?").bind(to).execute(db).await?;
    Ok(())
}

/// Makes a downloaded database fit for this version of the app, or says that it never will be.
/// Whatever would stop the app at its next start has to come up here.
pub async fn prepare(file: &Path) -> Result<()> {
    let db = open(file).await?;
    let prepared = check_and_migrate(&db).await;
    close(&db).await;
    prepared
}

async fn check_and_migrate(db: &DbPool) -> Result<()> {
    let check: String = sqlx::query_scalar("PRAGMA quick_check(1)")
        .fetch_one(db)
        .await?;
    if check != "ok" {
        warn!("the database in the backup is broken: {check}");
        return Err(AimeError::BackupDamaged);
    }
    accept_other_line_ends(db).await?;
    MIGRATOR.run(db).await.map_err(|e| match e {
        MigrateError::VersionMissing(_) => AimeError::BackupTooNew,
        e => {
            warn!("the database in the backup cannot be used: {e}");
            AimeError::BackupDamaged
        }
    })
}

/// The checksum of a migration covers its line ends, which git turns into crlf on windows. So the
/// same migration has another checksum there, and sqlx would refuse a backup from another system.
async fn accept_other_line_ends(db: &DbPool) -> Result<()> {
    for migration in MIGRATOR.iter() {
        let lf = migration.sql.replace("\r\n", "\n");
        for sql in [lf.replace('\n', "\r\n"), lf] {
            sqlx::query(
                "UPDATE _sqlx_migrations SET checksum = ? WHERE version = ? AND checksum = ?",
            )
            .bind(&*migration.checksum)
            .bind(migration.version)
            .bind(Sha384::digest(sql).as_slice())
            .execute(db)
            .await?;
        }
    }
    Ok(())
}

/// The settings belong to the device, not to the mail, and so do the places models are served from.
/// Above all nothing must be turned on that sends mail somewhere.
pub async fn keep_settings(db: &DbPool, file: &Path) -> Result<()> {
    let settings: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM settings")
        .fetch_all(db)
        .await?;
    type Provider = (String, String, String, Option<String>, i64);
    let providers: Vec<Provider> =
        sqlx::query_as("SELECT id, kind, name, base_url, created_at FROM ai_providers")
            .fetch_all(db)
            .await?;

    let copy = open(file).await?;
    let mut tx = copy.begin().await?;
    for table in ["DELETE FROM settings", "DELETE FROM ai_providers"] {
        sqlx::query(table).execute(&mut *tx).await?;
    }
    for (key, value) in settings {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&mut *tx)
            .await?;
    }
    for (id, kind, name, base_url, created_at) in providers {
        sqlx::query("INSERT INTO ai_providers VALUES (?, ?, ?, ?, ?)")
            .bind(id)
            .bind(kind)
            .bind(name)
            .bind(base_url)
            .bind(created_at)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    close(&copy).await;
    Ok(())
}

/// The next start changes to this copy
pub fn use_next(dir: &Path, copy: &LocalCopy) -> Result<()> {
    Ok(fs::rename(
        dir.join(&copy.name),
        dir.join(format!("{}.{NEXT}", copy.name)),
    )?)
}

/// Changes to the copy that `use_next` has chosen. Runs before the database is opened, and can be
/// cut off at any point: then the next start does the rest. After an error everything is as before.
pub async fn change_database(db: &Path, dir: &Path) -> Result<()> {
    // leftovers must not keep the chosen copy waiting for a later start, a WorkDir clears them again
    if let Err(e) = clear(&dir.join(WORK_DIR)) {
        warn!("could not delete temporary files of a backup: {e}");
    }
    let mut chosen = None;
    for entry in found(fs::read_dir(dir))?.into_iter().flatten() {
        let path = entry?.path();
        if path.extension().is_some_and(|it| it == NEXT) {
            chosen = Some(path);
        }
    }
    let Some(chosen) = chosen else {
        return Ok(());
    };

    let changed = move_in(db, dir, &chosen).await;
    if changed.is_err() {
        // not again at some later start, when nobody expects it anymore
        fs::rename(&chosen, chosen.with_extension(""))?;
    }
    changed
}

async fn move_in(db: &Path, dir: &Path, chosen: &Path) -> Result<()> {
    let mut now = chrono::Utc::now().timestamp();
    let mut replaced = dir.join(copy_name(CopyKind::Replaced, now));
    while replaced.try_exists()? {
        now += 1;
        replaced = dir.join(copy_name(CopyKind::Replaced, now));
    }
    let has_db = db.try_exists()?;
    if has_db {
        close(&open(db).await?).await;
    }
    for file in side_files(db) {
        if file.try_exists()? {
            warn!("{file:?} is still in use, the database cannot be replaced now");
            return Err(AimeError::Database);
        }
    }
    if has_db {
        fs::rename(db, &replaced)?;
    }
    if let Err(e) = fs::rename(chosen, db) {
        if has_db {
            fs::rename(&replaced, db)?;
        }
        return Err(e.into());
    }
    info!("changed the database to {chosen:?}, the old one is {replaced:?}");
    Ok(())
}

/// Closes all connections, so that the files can be moved. One `close` of sqlx only waits for a
/// connection that is just given back to the pool, and leaves it open. The next one closes it.
pub async fn close(db: &DbPool) {
    db.close().await;
    db.close().await;
}

/// One connection, and not in wal mode, so that everything is in this one file after closing it
async fn open(file: &Path) -> Result<DbPool> {
    let options = SqliteConnectOptions::new()
        .filename(file)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .journal_mode(SqliteJournalMode::Delete);
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?)
}
