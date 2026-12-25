//! What the server stores: an encrypted database, and next to it what is needed to decrypt it
//!
//! XChaCha20-Poly1305 in the STREAM construction. Every megabyte has its own tag that also covers
//! its position and whether it is the last one, so nothing can be cut off, moved or left out.

use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

use aead_stream::{NewStream, StreamBE32, StreamPrimitive};
use base64::{prelude::BASE64_STANDARD, Engine};
use chacha20poly1305::{aead::Payload, XChaCha20Poly1305};
use rand::{rngs::OsRng, TryRngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::key::BackupKey;
use crate::aime::AimeError;

const FORMAT: u32 = 1;
const CHUNK: usize = 1 << 20;
const TAG: usize = 16;

/// Stored by the server and readable for it. Changing any of it makes the blob undecryptable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    format: u32,
    pub key_id: String,
    nonce: String,
    /// unix seconds on the clock of the device that made it
    pub created_at: i64,
    /// the newest migration of the database inside
    pub schema: i64,
}

impl Meta {
    pub fn is_known_format(&self) -> bool {
        self.format == FORMAT
    }

    /// The nonce and the key do not need to be in here, a wrong one fails anyway
    fn associated_data(&self, version: i64) -> Vec<u8> {
        let Self {
            format,
            created_at,
            schema,
            ..
        } = self;
        format!("aime backup {format}, full, no parent, version {version}, created {created_at}, schema {schema}")
            .into_bytes()
    }
}

/// Returns the meta and the sha256 of the blob. The key works for no other `version`: a server
/// that hands out one backup as another one is noticed.
pub fn encrypt(
    from: &Path,
    to: &Path,
    key: &BackupKey,
    version: i64,
    schema: i64,
    progress: impl Fn(u64),
) -> Result<(Meta, String), AimeError> {
    let mut nonce = [0; 19];
    OsRng
        .try_fill_bytes(&mut nonce)
        .expect("the system has a random generator");
    let meta = Meta {
        format: FORMAT,
        key_id: key.id(),
        nonce: BASE64_STANDARD.encode(nonce),
        created_at: chrono::Utc::now().timestamp(),
        schema,
    };
    let aad = meta.associated_data(version);
    let stream = StreamBE32::<XChaCha20Poly1305>::from_aead(key.cipher(), &nonce.into());

    let mut blob = File::create(to)?;
    let mut hash = Sha256::new();
    for_each_chunk(from, CHUNK, progress, |position, last, msg| {
        let payload = Payload { msg, aad: &aad };
        let chunk = stream
            .encrypt(position, last, payload)
            .map_err(|_| AimeError::BackupDamaged)?;
        hash.update(&chunk);
        Ok(blob.write_all(&chunk)?)
    })?;
    Ok((meta, format!("{:x}", hash.finalize())))
}

/// Every error means that `to` is of no use
pub fn decrypt(
    from: &Path,
    to: &Path,
    key: &BackupKey,
    version: i64,
    meta: &Meta,
    progress: impl Fn(u64),
) -> Result<(), AimeError> {
    let nonce: [u8; 19] = BASE64_STANDARD
        .decode(&meta.nonce)
        .ok()
        .and_then(|it| it.try_into().ok())
        .ok_or(AimeError::BackupDamaged)?;
    let aad = meta.associated_data(version);
    let stream = StreamBE32::<XChaCha20Poly1305>::from_aead(key.cipher(), &nonce.into());

    let mut database = File::create(to)?;
    for_each_chunk(from, CHUNK + TAG, progress, |position, last, msg| {
        let payload = Payload { msg, aad: &aad };
        let chunk = stream
            .decrypt(position, last, payload)
            .map_err(|_| AimeError::BackupDamaged)?;
        Ok(database.write_all(&chunk)?)
    })?;
    Ok(database.sync_all()?)
}

/// Calls `each` with the position, whether it is the last one and the bytes, at least once.
/// `progress` gets the bytes that are done.
fn for_each_chunk(
    file: &Path,
    chunk_size: usize,
    progress: impl Fn(u64),
    mut each: impl FnMut(u32, bool, &[u8]) -> Result<(), AimeError>,
) -> Result<(), AimeError> {
    let mut file = File::open(file)?;
    let size = file.metadata()?.len();
    let mut buffer = vec![0; chunk_size];
    let mut done = 0;
    for position in 0.. {
        let chunk = &mut buffer[..(size - done).min(chunk_size as u64) as usize];
        file.read_exact(chunk)?;
        done += chunk.len() as u64;
        each(position, done == size, chunk)?;
        progress(done);
        if done == size {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::backup::tests::TestDir;

    const VERSION: i64 = 7;

    struct Blob {
        dir: TestDir,
        key: BackupKey,
        meta: Meta,
        bytes: Vec<u8>,
    }

    impl Blob {
        fn of(database: &[u8]) -> Self {
            let (dir, key) = (TestDir::new(), BackupKey::generate());
            let (from, to) = (dir.0.join("database"), dir.0.join("blob"));
            fs::write(&from, database).unwrap();
            let (meta, checksum) = encrypt(&from, &to, &key, VERSION, 6, |_| {}).unwrap();
            let bytes = fs::read(to).unwrap();
            assert_eq!(checksum, format!("{:x}", Sha256::digest(&bytes)));
            Self {
                dir,
                key,
                meta,
                bytes,
            }
        }

        fn decrypt(&self) -> Result<Vec<u8>, AimeError> {
            self.decrypt_as(VERSION)
        }

        fn decrypt_as(&self, version: i64) -> Result<Vec<u8>, AimeError> {
            let (from, to) = (self.dir.0.join("blob"), self.dir.0.join("database"));
            fs::write(&from, &self.bytes).unwrap();
            decrypt(&from, &to, &self.key, version, &self.meta, |_| {})?;
            Ok(fs::read(to).unwrap())
        }
    }

    fn database(size: usize) -> Vec<u8> {
        (0..size).map(|i| (i / 256 + i) as u8).collect()
    }

    #[test]
    fn every_size_comes_back() {
        for size in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 5] {
            let database = database(size);
            let blob = Blob::of(&database);
            assert!(blob.decrypt().unwrap() == database, "{size}");
            assert_eq!(
                blob.bytes.len(),
                size + size.div_ceil(CHUNK).max(1) * TAG,
                "{size}"
            );
        }
    }

    #[test]
    fn the_blob_shows_nothing_and_never_repeats() {
        let database = b"a secret mail ".repeat(1000);
        let blob = Blob::of(&database);
        assert!(!blob.bytes.windows(6).any(|it| it == b"secret"));

        let (from, to) = (blob.dir.0.join("database"), blob.dir.0.join("blob"));
        fs::write(&from, &database).unwrap();
        let (meta, _) = encrypt(&from, &to, &blob.key, VERSION, 6, |_| {}).unwrap();
        assert_ne!(meta.nonce, blob.meta.nonce);
        assert_ne!(fs::read(to).unwrap(), blob.bytes);
    }

    #[test]
    fn any_change_of_the_blob_is_noticed() {
        let mut blob = Blob::of(&database(2 * CHUNK + 5));
        let untouched = blob.bytes.clone();
        let full = CHUNK + TAG;
        let mut changes = Vec::new();
        for position in [0, CHUNK, full, 2 * full, untouched.len() - 1] {
            let mut bytes = untouched.clone();
            bytes[position] ^= 1;
            changes.push((format!("a bit at {position}"), bytes));
        }
        for size in [0, 1, TAG, full - 1, full, 2 * full, untouched.len() - 1] {
            changes.push((format!("cut to {size}"), untouched[..size].to_vec()));
        }
        changes.push(("first chunk left out".into(), untouched[full..].to_vec()));
        changes.push((
            "chunks in another order".into(),
            [
                &untouched[full..2 * full],
                &untouched[..full],
                &untouched[2 * full..],
            ]
            .concat(),
        ));
        changes.push((
            "something added".into(),
            [&untouched[..], &[0; TAG]].concat(),
        ));

        for (change, bytes) in changes {
            blob.bytes = bytes;
            assert_eq!(blob.decrypt(), Err(AimeError::BackupDamaged), "{change}");
        }
        blob.bytes = untouched;
        assert!(blob.decrypt().is_ok());
    }

    #[test]
    fn a_blob_is_bound_to_its_place() {
        let mut blob = Blob::of(b"mail");
        assert!(blob.decrypt().is_ok());
        for version in [0, VERSION - 1, VERSION + 1] {
            assert_eq!(blob.decrypt_as(version), Err(AimeError::BackupDamaged));
        }

        let meta = blob.meta.clone();
        for changed in [
            Meta {
                created_at: meta.created_at + 1,
                ..meta.clone()
            },
            Meta {
                schema: 5,
                ..meta.clone()
            },
            Meta {
                format: 2,
                ..meta.clone()
            },
            Meta {
                nonce: BASE64_STANDARD.encode([0; 19]),
                ..meta.clone()
            },
            Meta {
                nonce: "short".into(),
                ..meta.clone()
            },
        ] {
            blob.meta = changed;
            assert_eq!(
                blob.decrypt(),
                Err(AimeError::BackupDamaged),
                "{:?}",
                blob.meta
            );
        }

        blob.meta = meta;
        blob.key = BackupKey::generate();
        assert_eq!(blob.decrypt(), Err(AimeError::BackupDamaged));
    }
}
