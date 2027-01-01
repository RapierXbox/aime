//! Devices with real databases and a server that keeps the rules of the backend, until told otherwise

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering::SeqCst},
        Arc, Mutex, Once,
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

use super::{
    files::{self, CopyKind},
    schema, BackupActivity, BackupProblem, BackupServer, Backups, KeyStore, NewBackup, OnProgress,
    ServerBackup, ServerBackups,
};
use crate::{
    aime::{
        client::{AimeClient, SecretStore},
        AimeError, LoginMethod,
    },
    AppError, DbPool, MIGRATOR,
};

pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        static SWEEP: Once = Once::new();
        SWEEP.call_once(remove_leftovers);
        let name = format!(
            "aime-backup-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, SeqCst)
        );
        let dir = std::env::temp_dir().join(name);
        // a process id comes back, and its folder can still be there
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Windows keeps a database that is open, and a test cannot wait for every connection to be closed
/// before its folder is dropped. So a later run deletes what is left. Not at once, another run can
/// be going on.
fn remove_leftovers() {
    let old = |it: &fs::DirEntry| {
        let changed = it.metadata().and_then(|meta| meta.modified());
        changed.is_ok_and(|at| {
            at.elapsed()
                .is_ok_and(|age| age > Duration::from_secs(3600))
        })
    };
    for entry in fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        // only names as made above, a process id and a count
        let ours = name
            .to_str()
            .and_then(|name| name.strip_prefix("aime-backup-"))
            .and_then(|rest| rest.split_once('-'))
            .is_some_and(|(id, count)| id.parse::<u32>().is_ok() && count.parse::<u32>().is_ok());
        if ours && old(&entry) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[derive(Default)]
struct Stored {
    /// who is logged in
    account: i64,
    logged_out: bool,
    backups: Vec<(ServerBackup, Vec<u8>)>,
    versions: i64,
    downloads: u32,
    /// in bytes, for all backups together
    limit: Option<i64>,
    /// answers the next upload or download with this instead
    fail_next: Option<AimeError>,
}

impl Stored {
    fn used(&self) -> i64 {
        self.backups.iter().map(|it| it.0.size_bytes).sum()
    }
}

#[derive(Clone, Default)]
struct Server(Arc<Mutex<Stored>>);

#[async_trait]
impl BackupServer for Server {
    async fn account(&self) -> Result<Option<i64>, AimeError> {
        let stored = self.0.lock().unwrap();
        Ok((!stored.logged_out).then_some(stored.account))
    }

    async fn list(&self) -> Result<ServerBackups, AimeError> {
        let stored = self.0.lock().unwrap();
        Ok(ServerBackups {
            backups: stored.backups.iter().rev().map(|it| it.0.clone()).collect(),
            next_version: stored.versions + 1,
            storage_used_bytes: stored.used(),
            storage_limit_bytes: stored.limit,
        })
    }

    async fn upload(&self, backup: &NewBackup, progress: OnProgress<'_>) -> Result<(), AimeError> {
        let mut stored = self.0.lock().unwrap();
        if let Some(e) = stored.fail_next.take() {
            return Err(e);
        }
        if backup.version != stored.versions + 1 {
            return Err(AimeError::BackupConflict);
        }
        let blob = fs::read(&backup.file).unwrap();
        let used = stored.used() + blob.len() as i64;
        if stored.limit.is_some_and(|limit| used > limit) {
            return Err(AimeError::AccountFull);
        }
        progress(blob.len() as u64);
        stored.versions += 1;
        let backup = ServerBackup {
            // not the version, to notice when they are mixed up
            id: 100 + backup.version,
            version: backup.version,
            kind: "full".into(),
            size_bytes: blob.len() as i64,
            meta: serde_json::from_str(&backup.meta).unwrap(),
            created_at: chrono::Utc::now(),
        };
        stored.backups.push((backup, blob));
        Ok(())
    }

    async fn download(
        &self,
        id: i64,
        to: &Path,
        progress: OnProgress<'_>,
    ) -> Result<(), AimeError> {
        let mut stored = self.0.lock().unwrap();
        stored.downloads += 1;
        let blob = &stored.backups.iter().find(|it| it.0.id == id).unwrap().1;
        let failure = stored.fail_next.clone();
        // what arrived before the connection was lost stays there
        let part = if failure.is_some() { 1000 } else { blob.len() };
        fs::write(to, &blob[..part]).unwrap();
        progress(part as u64);
        stored.fail_next = None;
        failure.map_or(Ok(()), Err)
    }

    async fn delete(&self, id: i64) -> Result<(), AimeError> {
        self.0.lock().unwrap().backups.retain(|it| it.0.id != id);
        Ok(())
    }
}

/// The entries by account, `None` is the one of older versions of the app
#[derive(Clone, Default)]
struct Keyring(
    Arc<Mutex<HashMap<Option<i64>, String>>>,
    Arc<Mutex<Option<Broken>>>,
);

/// The one thing that does not work in the keyring
#[derive(Clone, Copy, PartialEq, Debug)]
enum Broken {
    Load(Option<i64>),
    Save(Option<i64>),
    Delete(Option<i64>),
    /// the next save works, but the entry cannot be read afterwards
    ReadBack(Option<i64>),
}

impl Keyring {
    fn check(&self, what: Broken) -> Result<(), AppError> {
        match *self.1.lock().unwrap() == Some(what) {
            true => Err(AppError::KeyringLoadError),
            false => Ok(()),
        }
    }
}

impl KeyStore for Keyring {
    fn load(&self, account: Option<i64>) -> Result<Option<String>, AppError> {
        self.check(Broken::Load(account))?;
        Ok(self.0.lock().unwrap().get(&account).cloned())
    }
    fn save(&self, account: Option<i64>, words: &str) -> Result<(), AppError> {
        self.check(Broken::Save(account))?;
        self.0.lock().unwrap().insert(account, words.to_owned());
        let mut broken = self.1.lock().unwrap();
        if *broken == Some(Broken::ReadBack(account)) {
            *broken = Some(Broken::Load(account));
        }
        Ok(())
    }
    fn delete(&self, account: Option<i64>) -> Result<(), AppError> {
        self.check(Broken::Delete(account))?;
        self.0.lock().unwrap().remove(&account);
        Ok(())
    }
}

/// The files, the keyring and the running app of one device
struct Device<S = Server> {
    dir: TestDir,
    keyring: Keyring,
    server: S,
    db: DbPool,
    backups: Arc<Backups>,
    activities: Arc<Mutex<Vec<BackupActivity>>>,
}

async fn open(path: &Path) -> DbPool {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal);
    SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .unwrap()
}

impl<S: BackupServer + Clone + 'static> Device<S> {
    async fn new(server: &S) -> Self {
        Self::start(TestDir::new(), Keyring::default(), server.clone()).await
    }

    /// What setup() of the app does
    async fn start(dir: TestDir, keyring: Keyring, server: S) -> Self {
        let (path, copies) = (dir.0.join("aime.sqlite"), dir.0.join("backup"));
        let changed = files::change_database(&path, &copies).await;
        let db = open(&path).await;
        MIGRATOR.run(&db).await.unwrap();
        let activities = Arc::new(Mutex::new(Vec::new()));
        let seen = activities.clone();
        let backups = Arc::new(Backups::new(
            db.clone(),
            copies,
            Box::new(server.clone()),
            Box::new(keyring.clone()),
            Box::new(move |activity| seen.lock().unwrap().push(activity)),
            changed.err(),
        ));
        Self {
            dir,
            keyring,
            server,
            db,
            backups,
            activities,
        }
    }

    async fn restart(self) -> Self {
        files::close(&self.db).await;
        Self::start(self.dir, self.keyring, self.server).await
    }

    async fn turn_on(&self) -> String {
        let key = self.backups.new_key().unwrap();
        self.backups.keep_new_key().await.unwrap();
        key.words.join(" ")
    }

    async fn write(&self, subject: &str) {
        sqlx::query(
            "INSERT OR IGNORE INTO email_accounts (id, email, account_name, account_config)
             VALUES (1, 'me@example.com', 'me', '{}');
             INSERT INTO messages (account_id, provider_msg_id, subject) VALUES (1, $1, $1);
             INSERT INTO message_contents (account_id, provider_msg_id, mime_type, body)
             VALUES (1, $1, 'text/plain', 'the body');
             INSERT INTO message_embeddings (account_id, provider_msg_id, model, dim, vector)
             VALUES (1, $1, 'model', 1, x'0000803f');",
        )
        .bind(subject)
        .execute(&self.db)
        .await
        .unwrap();
    }

    /// The mails that are there with everything that belongs to them
    async fn mails(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT subject FROM messages
             JOIN message_contents USING (account_id, provider_msg_id)
             JOIN message_embeddings USING (account_id, provider_msg_id)
             ORDER BY subject",
        )
        .fetch_all(&self.db)
        .await
        .unwrap()
    }

    async fn set_search(&self, value: &str) {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('mail_search', ?)")
            .bind(value)
            .execute(&self.db)
            .await
            .unwrap();
    }

    async fn set_model_server(&self, url: &str) {
        sqlx::query("INSERT OR REPLACE INTO ai_providers VALUES ('a', 'Custom', 'Mine', ?, 0)")
            .bind(url)
            .execute(&self.db)
            .await
            .unwrap();
    }

    async fn search(&self) -> Option<String> {
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'mail_search'")
            .fetch_optional(&self.db)
            .await
            .unwrap()
    }

    /// kind and name, newest first
    async fn copies(&self) -> Vec<(CopyKind, String)> {
        let copies = self.backups.status().await.unwrap().copies;
        copies.into_iter().map(|it| (it.kind, it.name)).collect()
    }

    fn work_dir(&self) -> PathBuf {
        self.dir.0.join("backup/tmp")
    }

    async fn newest(&self) -> i64 {
        self.backups.list().await.unwrap().backups[0].id
    }

    /// A restore that has to fail with this error and change nothing
    async fn cannot_restore(&self, id: i64, error: AimeError) {
        let (mails, copies) = (self.mails().await, self.copies().await);
        assert_eq!(self.backups.restore(id).await, Err(error.clone()));
        assert_eq!(
            self.backups.status().await.unwrap().activity,
            BackupActivity::Failed { error }
        );
        assert_eq!(self.mails().await, mails);
        assert_eq!(self.copies().await, copies);
        assert!(!self.work_dir().exists());
    }
}

/// A server with one backup, and the device it is from
async fn one_backup() -> (Server, Device, String) {
    let server = Server::default();
    let laptop = Device::new(&server).await;
    laptop.write("hello").await;
    let words = laptop.turn_on().await;
    laptop.backups.create().await.unwrap();
    (server, laptop, words)
}

#[tokio::test]
async fn a_new_device_gets_the_mail_of_another_one() {
    let server = Server::default();
    let laptop = Device::new(&server).await;
    laptop.write("hello").await;
    laptop.set_search("on").await;

    assert!(!laptop.backups.status().await.unwrap().enabled);
    assert_eq!(
        laptop.backups.create().await,
        Err(AimeError::BackupKeyMissing)
    );
    let words = laptop.turn_on().await;
    laptop.backups.create().await.unwrap();
    laptop.write("not in the backup").await;
    assert!(!laptop.work_dir().exists());

    let desktop = Device::new(&server).await;
    desktop.write("own mail").await;
    desktop.backups.enter_key(&words).await.unwrap();
    let id = desktop.newest().await;
    desktop.backups.restore(id).await.unwrap();
    assert!(!desktop.work_dir().exists());

    // only downloaded so far, a restart alone does not change that
    let desktop = desktop.restart().await;
    assert_eq!(desktop.mails().await, ["own mail"]);
    let copies = desktop.copies().await;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].0, CopyKind::Downloaded);

    desktop.backups.use_copy(&copies[0].1).await.unwrap();
    let desktop = desktop.restart().await;
    assert_eq!(desktop.mails().await, ["hello"]);
    // the other device sends mail to the server for the search, this one was not asked
    assert_eq!(desktop.search().await, None);
    assert_eq!(
        desktop.backups.status().await.unwrap().activity,
        BackupActivity::Idle
    );

    // and back, nothing is lost on the way
    desktop.write("after the restore").await;
    let copies = desktop.copies().await;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].0, CopyKind::Replaced);
    desktop.backups.use_copy(&copies[0].1).await.unwrap();
    let desktop = desktop.restart().await;
    assert_eq!(desktop.mails().await, ["own mail"]);
    let copies = desktop.copies().await;
    assert_eq!(copies.len(), 1);

    desktop.backups.delete_copy(&copies[0].1).unwrap();
    assert!(desktop.copies().await.is_empty());
}

#[tokio::test]
async fn a_restore_keeps_the_settings_of_the_device() {
    let (_server, laptop, _) = one_backup().await;
    laptop.set_search("on").await;
    laptop.set_model_server("https://old.example").await;
    laptop.backups.create().await.unwrap();
    laptop.set_search("off").await;
    laptop.set_model_server("https://new.example").await;
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    laptop
        .backups
        .use_copy(&laptop.copies().await[0].1)
        .await
        .unwrap();
    let laptop = laptop.restart().await;
    assert_eq!(laptop.search().await.as_deref(), Some("off"));
    let servers: Vec<String> = sqlx::query_scalar("SELECT base_url FROM ai_providers")
        .fetch_all(&laptop.db)
        .await
        .unwrap();
    assert_eq!(servers, ["https://new.example"]);
}

#[tokio::test]
async fn the_steps_of_a_backup_and_a_restore_are_reported() {
    let (_server, laptop, _) = one_backup().await;
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    let steps: Vec<String> = laptop
        .activities
        .lock()
        .unwrap()
        .iter()
        .map(|it| match it {
            BackupActivity::Running { step, percent } => format!("{step:?} {percent}"),
            it => format!("{it:?}"),
        })
        .collect();
    let expected = [
        "Copying 0",
        "Encrypting 0",
        "Encrypting 100",
        "Uploading 0",
        "Uploading 100",
        "Idle",
        "Downloading 0",
        "Downloading 100",
        "Decrypting 0",
        "Decrypting 100",
        "Checking 0",
        "Idle",
    ];
    assert_eq!(steps, expected);
}

#[tokio::test]
async fn a_wrong_key_is_noticed_before_anything_happens() {
    let (server, laptop, words) = one_backup().await;
    let desktop = Device::new(&server).await;
    let other = super::key::BackupKey::generate();

    for (words, error) in [
        ("not a key", AimeError::InvalidBackupKey),
        (&*other.words(), AimeError::WrongBackupKey),
    ] {
        assert_eq!(desktop.backups.enter_key(words).await, Err(error));
        assert!(!desktop.backups.status().await.unwrap().enabled);
        assert!(desktop.keyring.0.lock().unwrap().is_empty());
    }

    // a new key although there are backups already: they are listed, but only for their own key
    let list = desktop.backups.list().await.unwrap();
    assert_eq!(list.backups[0].problem, Some(BackupProblem::NoKey));
    desktop.turn_on().await;
    let list = desktop.backups.list().await.unwrap();
    assert_eq!(list.backups[0].problem, Some(BackupProblem::OtherKey));
    let id = list.backups[0].id;
    desktop.cannot_restore(id, AimeError::WrongBackupKey).await;
    assert_eq!(server.0.lock().unwrap().downloads, 0);

    // the key in use is never replaced by accident
    assert_eq!(
        desktop.backups.enter_key(&words).await,
        Err(AimeError::BackupKeyExists)
    );
    desktop.backups.new_key().unwrap();
    assert_eq!(
        desktop.backups.keep_new_key().await,
        Err(AimeError::BackupKeyExists)
    );
    desktop.backups.forget_key().await.unwrap();
    desktop.backups.enter_key(&words).await.unwrap();
    let desktop = desktop.restart().await;
    assert_eq!(
        desktop.backups.list().await.unwrap().backups[0].problem,
        None
    );
    drop(laptop);
}

/// The server as another account sees it, with no backups yet
fn account(id: i64) -> Server {
    let server = Server::default();
    server.0.lock().unwrap().account = id;
    server
}

#[tokio::test]
async fn the_key_of_one_account_is_not_used_by_the_next_one() {
    let (server, laptop, words) = one_backup().await;
    let Device {
        dir, keyring, db, ..
    } = laptop;
    files::close(&db).await;

    let other = Device::start(dir, keyring, account(2)).await;
    let status = other.backups.status().await.unwrap();
    assert!(!status.enabled && !status.unclaimed);
    assert_eq!(
        other.backups.create().await,
        Err(AimeError::BackupKeyMissing)
    );
    assert_ne!(other.turn_on().await, words);
    // removes its own key only
    other.backups.remove_local().await.unwrap();

    let Device {
        dir, keyring, db, ..
    } = other;
    files::close(&db).await;
    let laptop = Device::start(dir, keyring, server).await;
    assert!(laptop.backups.status().await.unwrap().enabled);
    laptop.backups.create().await.unwrap();
}

#[tokio::test]
async fn a_key_of_an_older_version_goes_to_the_account_whose_backups_it_opens() {
    let (server, laptop, words) = one_backup().await;
    let Device {
        dir, keyring, db, ..
    } = laptop;
    files::close(&db).await;
    // as an older version stored it, without an account
    *keyring.0.lock().unwrap() = HashMap::from([(None, words.clone())]);

    // another account cannot tell that it is its own, so it is neither used nor lost
    let other = Device::start(dir, keyring, account(2)).await;
    let status = other.backups.status().await.unwrap();
    assert!(!status.enabled && status.unclaimed);
    other.backups.remove_local().await.unwrap();
    assert_eq!(
        *other.keyring.0.lock().unwrap(),
        HashMap::from([(None, words.clone())])
    );

    let Device {
        dir, keyring, db, ..
    } = other;
    files::close(&db).await;
    let laptop = Device::start(dir, keyring, server).await;
    let status = laptop.backups.status().await.unwrap();
    assert!(status.enabled && !status.unclaimed);
    assert_eq!(
        *laptop.keyring.0.lock().unwrap(),
        HashMap::from([(Some(0), words)])
    );
}

#[tokio::test]
async fn a_key_of_an_older_version_without_backups_waits_for_the_user() {
    let device = Device::new(&Server::default()).await;
    let words = super::key::BackupKey::generate().words().to_string();
    device.keyring.0.lock().unwrap().insert(None, words.clone());
    assert!(device.backups.status().await.unwrap().unclaimed);

    device.backups.claim_key().await.unwrap();
    let status = device.backups.status().await.unwrap();
    assert!(status.enabled && !status.unclaimed);
    assert_eq!(
        *device.keyring.0.lock().unwrap(),
        HashMap::from([(Some(0), words)])
    );
}

#[tokio::test]
async fn an_old_key_that_does_not_open_the_backups_can_only_be_deleted() {
    let (_server, laptop, _) = one_backup().await;
    let words = super::key::BackupKey::generate().words().to_string();
    *laptop.keyring.0.lock().unwrap() = HashMap::from([(None, words.clone())]);
    let laptop = laptop.restart().await;

    assert_eq!(
        laptop.backups.claim_key().await,
        Err(AimeError::WrongBackupKey)
    );
    assert_eq!(laptop.keyring.0.lock().unwrap().get(&None), Some(&words));
    laptop.backups.forget_old_key().unwrap();
    assert!(laptop.keyring.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_old_key_is_kept_however_the_keyring_fails_while_it_moves() {
    for broken in [
        Broken::Load(None),
        Broken::Load(Some(0)),
        Broken::Save(Some(0)),
        Broken::ReadBack(Some(0)),
        Broken::Delete(None),
    ] {
        let (_server, laptop, words) = one_backup().await;
        *laptop.keyring.0.lock().unwrap() = HashMap::from([(None, words.clone())]);
        let laptop = laptop.restart().await;
        *laptop.keyring.1.lock().unwrap() = Some(broken);

        // whatever is tried, the key stays somewhere and no other one takes its place
        let _ = laptop.backups.status().await;
        laptop.backups.new_key().unwrap();
        assert!(laptop.backups.keep_new_key().await.is_err(), "{broken:?}");
        let entries = laptop.keyring.0.lock().unwrap().clone();
        assert!(!entries.is_empty(), "{broken:?}");
        assert!(entries.values().all(|it| *it == words), "{broken:?}");

        *laptop.keyring.1.lock().unwrap() = None;
        let laptop = laptop.restart().await;
        assert!(laptop.backups.status().await.unwrap().enabled);
        laptop.backups.create().await.unwrap();
    }
}

#[tokio::test]
async fn a_key_that_cannot_be_read_is_not_overwritten() {
    let (server, laptop, words) = one_backup().await;
    let other = super::key::BackupKey::generate().words().to_string();
    // the account has a key of its own, and an old one that opens its backups is here too
    let entries = HashMap::from([(Some(0), other), (None, words.clone())]);
    *laptop.keyring.0.lock().unwrap() = entries.clone();
    let laptop = laptop.restart().await;
    *laptop.keyring.1.lock().unwrap() = Some(Broken::Load(Some(0)));

    assert_eq!(
        laptop.backups.status().await.err(),
        Some(AimeError::Keyring)
    );
    assert_eq!(
        laptop.backups.enter_key(&words).await,
        Err(AimeError::Keyring)
    );
    laptop.backups.new_key().unwrap();
    assert_eq!(laptop.backups.keep_new_key().await, Err(AimeError::Keyring));
    assert_eq!(*laptop.keyring.0.lock().unwrap(), entries);
    drop(server);
}

#[tokio::test]
async fn turning_off_also_forgets_a_key_that_could_not_be_moved() {
    let (_server, laptop, words) = one_backup().await;
    *laptop.keyring.0.lock().unwrap() = HashMap::from([(None, words)]);
    let laptop = laptop.restart().await;
    *laptop.keyring.1.lock().unwrap() = Some(Broken::Delete(None));
    assert!(laptop.backups.status().await.unwrap().enabled);
    assert_eq!(laptop.keyring.0.lock().unwrap().len(), 2);
    assert_eq!(laptop.backups.forget_key().await, Err(AimeError::Keyring));

    *laptop.keyring.1.lock().unwrap() = None;
    laptop.backups.forget_key().await.unwrap();
    assert!(laptop.keyring.0.lock().unwrap().is_empty());
    let status = laptop.backups.status().await.unwrap();
    assert!(!status.enabled && !status.unclaimed);
}

#[tokio::test]
async fn a_server_that_changes_a_backup_is_noticed() {
    let (server, laptop, _) = one_backup().await;
    laptop.write("second").await;
    laptop.backups.create().await.unwrap();
    let id = laptop.newest().await;
    let (old, new) = {
        let stored = server.0.lock().unwrap();
        (stored.backups[0].clone(), stored.backups[1].clone())
    };

    let mut one_bit = new.clone();
    one_bit.1[5000] ^= 1;
    let mut cut = new.clone();
    cut.1.truncate(4096);
    let mut other_blob = new.clone();
    other_blob.1 = old.1.clone();
    // the old backup with everything that belongs to it, as if it was the new one
    let mut replayed = old.clone();
    (replayed.0.id, replayed.0.version) = (new.0.id, new.0.version);
    let mut other_date = new.clone();
    other_date.0.meta["created_at"] = json!(4_000_000_000_i64);

    for changed in [one_bit, cut, other_blob, replayed, other_date] {
        server.0.lock().unwrap().backups[1] = changed;
        laptop.cannot_restore(id, AimeError::BackupDamaged).await;
    }

    let mut delta = new.clone();
    delta.0.kind = "delta".into();
    let mut newer = new.clone();
    newer.0.meta["format"] = json!(2);
    let mut newer_schema = new.clone();
    newer_schema.0.meta["schema"] = json!(schema() + 1);
    let mut unreadable = new.clone();
    unreadable.0.meta = json!({});
    for changed in [delta, newer, newer_schema, unreadable] {
        server.0.lock().unwrap().backups[1] = changed;
        laptop.cannot_restore(id, AimeError::BackupTooNew).await;
    }

    server.0.lock().unwrap().backups[1] = new;
    laptop.backups.restore(id).await.unwrap();
    assert_eq!(
        laptop.backups.status().await.unwrap().activity,
        BackupActivity::Idle
    );
}

#[tokio::test]
async fn an_interrupted_transfer_leaves_nothing_behind() {
    let (server, laptop, _) = one_backup().await;
    server.0.lock().unwrap().fail_next = Some(AimeError::Unreachable);
    assert_eq!(laptop.backups.create().await, Err(AimeError::Unreachable));
    assert!(!laptop.work_dir().exists());
    assert_eq!(laptop.backups.list().await.unwrap().backups.len(), 1);

    server.0.lock().unwrap().fail_next = Some(AimeError::Unreachable);
    let id = laptop.newest().await;
    laptop.cannot_restore(id, AimeError::Unreachable).await;

    // the app was closed in the middle of it
    fs::create_dir_all(laptop.work_dir()).unwrap();
    fs::write(laptop.work_dir().join("blob"), "half").unwrap();
    let laptop = laptop.restart().await;
    assert!(!laptop.work_dir().exists());
    assert_eq!(laptop.mails().await, ["hello"]);
    laptop.backups.create().await.unwrap();
    laptop.backups.restore(laptop.newest().await).await.unwrap();
}

/// The app never makes room on its own, the old backup may be the only good one
#[tokio::test]
async fn a_full_account_goes_on_once_the_user_deletes_a_backup() {
    let (server, laptop, _) = one_backup().await;
    let limit = {
        let mut stored = server.0.lock().unwrap();
        let limit = stored.used() * 3 / 2;
        stored.limit = Some(limit);
        limit
    };
    let old = laptop.newest().await;
    assert_eq!(laptop.backups.create().await, Err(AimeError::AccountFull));
    let list = laptop.backups.list().await.unwrap();
    assert_eq!(list.storage_limit_bytes, Some(limit));
    assert_eq!(list.backups.len(), 1);
    laptop.backups.restore(old).await.unwrap();

    laptop.backups.delete(old).await.unwrap();
    laptop.backups.create().await.unwrap();
    assert_ne!(laptop.newest().await, old);
}

#[tokio::test]
async fn leaving_a_computer_removes_the_key_and_every_copy() {
    let (_server, laptop, _) = one_backup().await;
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    assert!(!laptop.copies().await.is_empty());

    laptop.backups.remove_local().await.unwrap();
    assert!(laptop.copies().await.is_empty());
    assert!(!laptop.backups.status().await.unwrap().enabled);
    assert!(laptop.keyring.0.lock().unwrap().is_empty());
    // the mail in use is not a copy
    assert_eq!(laptop.mails().await, ["hello"]);
}

#[tokio::test]
async fn only_one_backup_or_restore_runs() {
    let (_server, laptop, _) = one_backup().await;
    let id = laptop.newest().await;
    let (first, second) = tokio::join!(laptop.backups.create(), laptop.backups.restore(id));
    assert_eq!((first, second), (Ok(()), Err(AimeError::BackupRunning)));
    assert_eq!(
        laptop.backups.status().await.unwrap().activity,
        BackupActivity::Idle
    );
}

#[tokio::test]
async fn a_change_of_the_database_goes_on_after_a_crash() {
    let (_server, laptop, _) = one_backup().await;
    laptop.write("second").await;
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    laptop
        .backups
        .use_copy(&laptop.copies().await[0].1)
        .await
        .unwrap();
    // the old database was moved away, then the power went out
    files::close(&laptop.db).await;
    let backup = laptop.dir.0.join("backup");
    fs::rename(
        laptop.dir.0.join("aime.sqlite"),
        backup.join("replaced-1.sqlite"),
    )
    .unwrap();

    let laptop = laptop.restart().await;
    assert_eq!(laptop.mails().await, ["hello"]);
    laptop.backups.use_copy("replaced-1.sqlite").await.unwrap();
    assert_eq!(laptop.restart().await.mails().await, ["hello", "second"]);
}

#[tokio::test]
async fn a_database_in_use_is_not_replaced() {
    let (_server, laptop, _) = one_backup().await;
    laptop.write("second").await;
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    let copies = laptop.copies().await;
    laptop.backups.use_copy(&copies[0].1).await.unwrap();

    // another instance of the app still has it open
    let other = open(&laptop.dir.0.join("aime.sqlite")).await;
    let mut transaction = other.begin().await.unwrap();
    sqlx::query("DELETE FROM drafts")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let laptop = laptop.restart().await;
    transaction.commit().await.unwrap();
    assert_eq!(
        laptop.backups.status().await.unwrap().activity,
        BackupActivity::Failed {
            error: AimeError::Database
        }
    );
    assert_eq!(laptop.mails().await, ["hello", "second"]);
    assert_eq!(laptop.copies().await, copies);
    files::close(&other).await;

    // not at the next start either, only when asked again
    let laptop = laptop.restart().await;
    assert_eq!(laptop.mails().await, ["hello", "second"]);
    laptop.backups.use_copy(&copies[0].1).await.unwrap();
    assert_eq!(laptop.restart().await.mails().await, ["hello"]);
}

#[tokio::test]
async fn closing_also_closes_what_is_just_given_back() {
    let dir = TestDir::new();
    let options = SqliteConnectOptions::new()
        .filename(dir.0.join("aime.sqlite"))
        .create_if_missing(true);
    let db = SqlitePoolOptions::new()
        .after_release(|_, _| {
            Box::pin(async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                Ok(true)
            })
        })
        .connect_with(options)
        .await
        .unwrap();
    sqlx::query("SELECT 1").execute(&db).await.unwrap();
    // now the connection is on its way, and did not see yet that the pool gets closed
    tokio::task::yield_now().await;
    files::close(&db).await;
    assert_eq!(db.size(), 0);
}

#[tokio::test]
async fn a_copy_is_found_by_its_name_only() {
    let (_server, laptop, _) = one_backup().await;
    for name in ["../aime.sqlite", "aime.sqlite", "", "replaced-x.sqlite"] {
        assert_eq!(laptop.backups.delete_copy(name), Err(AimeError::BackupGone));
        assert_eq!(
            laptop.backups.use_copy(name).await,
            Err(AimeError::BackupGone)
        );
    }
    assert_eq!(laptop.mails().await, ["hello"]);
}

#[tokio::test]
async fn backups_of_other_versions_and_systems() {
    let device = Device::new(&Server::default()).await;
    device.write("hello").await;
    let copy = device.dir.0.join("copy.sqlite");
    let mut changes = 0;
    let mut change = async |sql: &str| {
        changes += 1;
        let _ = fs::remove_file(&copy);
        files::snapshot(&device.db, &copy).await.unwrap();
        let db = open(&copy).await;
        sqlx::raw_sql(sql).execute(&db).await.unwrap();
        files::close(&db).await;
        files::prepare(&copy).await
    };

    assert_eq!(change("").await, Ok(()));
    // before there was a search
    let older = "DROP TRIGGER message_subject_changed;
                 DROP TRIGGER message_body_changed;
                 DROP TRIGGER message_body_added;
                 DROP TABLE message_embeddings;
                 DROP TABLE settings;
                 DROP TABLE message_refetch;
                 DROP TABLE ai_providers;
                 DROP TABLE chat_messages;
                 DROP TABLE chat_mails;
                 DROP TABLE chat_drafts;
                 DROP TABLE chats;
                 DROP INDEX idx_messages_list;
                 DROP INDEX idx_message_has_label_label;
                 DELETE FROM _sqlx_migrations WHERE version >= 6;";
    assert_eq!(change(older).await, Ok(()));
    // before failed tries of the search were counted
    let older = "ALTER TABLE message_embeddings DROP COLUMN retry_at;
                 ALTER TABLE message_embeddings DROP COLUMN tries;
                 DROP TABLE message_refetch;
                 DROP TABLE ai_providers;
                 DROP TABLE chat_messages;
                 DROP TABLE chat_mails;
                 DROP TABLE chat_drafts;
                 DROP TABLE chats;
                 DROP INDEX idx_messages_list;
                 DROP INDEX idx_message_has_label_label;
                 DELETE FROM _sqlx_migrations WHERE version >= 7;";
    assert_eq!(change(older).await, Ok(()));

    // from a system with other line ends
    use sha2::{Digest, Sha384};
    let first = MIGRATOR.iter().next().unwrap();
    let lf = first.sql.replace("\r\n", "\n");
    for sql in [lf.replace('\n', "\r\n"), lf] {
        let checksum = format!("{:x}", Sha384::digest(sql));
        let sql = format!(
            "UPDATE _sqlx_migrations SET checksum = x'{checksum}' WHERE version = {}",
            first.version
        );
        assert_eq!(change(&sql).await, Ok(()));
    }

    let newer =
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (9999, 'from the future', 1, x'00', 0)";
    assert_eq!(change(newer).await, Err(AimeError::BackupTooNew));
    let other = "UPDATE _sqlx_migrations SET checksum = x'00' WHERE version = 1";
    assert_eq!(change(other).await, Err(AimeError::BackupDamaged));
    assert_eq!(changes, 7);
}

/// Everything in the database is in the backup. A new table that keeps something this device is
/// identified by, or a login, must not get in there: it belongs into the keyring.
#[tokio::test]
async fn no_table_with_secrets_of_the_device() {
    let device = Device::new(&Server::default()).await;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         ORDER BY name",
    )
    .fetch_all(&device.db)
    .await
    .unwrap();
    let known = [
        "_sqlx_migrations",
        "ai_providers",
        "chat_drafts",
        "chat_mails",
        "chat_messages",
        "chats",
        "draft_attempts",
        "drafts",
        "email_accounts",
        "labels",
        "message_contents",
        "message_embeddings",
        "message_has_label",
        "message_refetch",
        "messages",
        "settings",
    ];
    assert_eq!(tables, known);
}

/// The stored login of a client
#[derive(Default)]
struct DeviceStore(Mutex<Option<String>>);

impl SecretStore for DeviceStore {
    fn load(&self) -> Result<Option<String>, AppError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: &str) -> Result<(), AppError> {
        *self.0.lock().unwrap() = Some(secret.to_owned());
        Ok(())
    }
    fn delete(&self) -> Result<(), AppError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// One device of an account on a real backend
#[derive(Clone)]
struct RealServer(Arc<AimeClient>);

impl RealServer {
    async fn log_in(url: &str, email: &str, password: &str) -> Self {
        let client = AimeClient::new(url, Box::new(DeviceStore::default()), Box::new(|_| {}));
        // fails for the second device, the account exists then
        let _ = client.sign_up(email, password).await;
        let method = LoginMethod::Password {
            email: email.to_owned(),
            password: password.to_owned(),
        };
        client.log_in(method, "e2e").await.unwrap();
        Self(Arc::new(client))
    }
}

#[async_trait]
impl BackupServer for RealServer {
    async fn account(&self) -> Result<Option<i64>, AimeError> {
        self.0.account_id().await
    }
    async fn list(&self) -> Result<ServerBackups, AimeError> {
        self.0.backups().await
    }
    async fn upload(&self, backup: &NewBackup, progress: OnProgress<'_>) -> Result<(), AimeError> {
        self.0.upload_backup(backup, progress).await
    }
    async fn download(
        &self,
        id: i64,
        to: &Path,
        progress: OnProgress<'_>,
    ) -> Result<(), AimeError> {
        self.0.download_backup(id, to, progress).await
    }
    async fn delete(&self, id: i64) -> Result<(), AimeError> {
        self.0.delete_backup(id).await
    }
}

/// From one device to another over a real backend with BILLING_ENFORCE=false:
/// `AIME_E2E_URL=http://localhost:8080 cargo test --lib backup -- --ignored`
#[tokio::test]
#[ignore = "needs a running backend"]
async fn end_to_end_with_a_real_backend() {
    let url = std::env::var("AIME_E2E_URL").expect("AIME_E2E_URL");
    let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let (email, password) = (
        format!("backup-{unique}@example.com"),
        "even more correct horse",
    );

    let laptop = Device::new(&RealServer::log_in(&url, &email, password).await).await;
    laptop.write("hello").await;
    // more than fits into the buffers between here and the server
    sqlx::query("UPDATE messages SET snippet = hex(randomblob(20000000))")
        .execute(&laptop.db)
        .await
        .unwrap();
    laptop.write("small").await;
    let words = laptop.turn_on().await;
    laptop.backups.create().await.unwrap();
    laptop.write("later").await;
    laptop.backups.create().await.unwrap();

    let desktop = Device::new(&RealServer::log_in(&url, &email, password).await).await;
    desktop.backups.enter_key(&words).await.unwrap();
    let list = desktop.backups.list().await.unwrap().backups;
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|it| it.problem.is_none()));
    desktop.backups.restore(list[1].id).await.unwrap();
    let name = &desktop.copies().await[0].1;
    desktop.backups.use_copy(name).await.unwrap();
    let desktop = desktop.restart().await;
    assert_eq!(desktop.mails().await, ["hello", "small"]);

    // both devices go on with the same account, up to the limit of the server
    let mut made = 2;
    let refused = loop {
        match desktop.backups.create().await {
            Ok(()) => made += 1,
            Err(e) => break e,
        }
        assert!(made < 50, "there is no limit");
    };
    // whichever comes first, BACKUP_MAX_VERSIONS or BACKUP_ACCOUNT_CAP_GB
    let limits = [AimeError::BackupLimit, AimeError::AccountFull];
    assert!(limits.contains(&refused), "{refused:?}");
    laptop.backups.delete(list[1].id).await.unwrap();
    laptop.backups.delete(list[1].id).await.unwrap();
    desktop
        .cannot_restore(list[1].id, AimeError::BackupGone)
        .await;
    laptop.backups.create().await.unwrap();
    laptop.backups.restore(laptop.newest().await).await.unwrap();
    laptop.server.0.delete_account(password).await.unwrap();
}
