//! The master key of the backups, the only thing that opens them

use bip39::{Language, Mnemonic};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use hkdf::Hkdf;
use rand::{rngs::OsRng, TryRngCore};
use sha2::Sha256;
use zeroize::Zeroizing;

/// 128 random bit, written down as 12 words (24 words would be a key with 256 bit). It never leaves
/// this device except as the words the user carries to another one, and never prints itself.
#[derive(Clone, PartialEq)]
pub struct BackupKey(Zeroizing<[u8; 16]>);

impl BackupKey {
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0; 16]);
        OsRng
            .try_fill_bytes(&mut *key)
            .expect("the system has a random generator");
        Self(key)
    }

    pub fn words(&self) -> Zeroizing<String> {
        let mnemonic = Mnemonic::from_entropy(&*self.0).expect("128 bit are 12 words");
        Zeroizing::new(mnemonic.to_string())
    }

    /// The last word has a checksum, so a typo is noticed. Numbers between the words do not matter.
    pub fn from_words(words: &str) -> Option<Self> {
        let words = Zeroizing::new(words.to_lowercase());
        let words = words
            .split(|c: char| !c.is_alphabetic())
            .filter(|word| !word.is_empty());
        let words = Zeroizing::new(words.collect::<Vec<_>>().join(" "));

        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &words).ok()?;
        let entropy = Zeroizing::new(mnemonic.to_entropy());
        Some(Self(Zeroizing::new(entropy.as_slice().try_into().ok()?)))
    }

    /// Tells keys apart without telling anything about them
    pub fn id(&self) -> String {
        format!("{:016x}", u64::from_be_bytes(*self.derive("key id")))
    }

    pub fn cipher(&self) -> XChaCha20Poly1305 {
        let key: Zeroizing<[u8; 32]> = self.derive("xchacha20poly1305");
        XChaCha20Poly1305::new((&*key).into())
    }

    fn derive<const N: usize>(&self, purpose: &str) -> Zeroizing<[u8; N]> {
        let mut out = Zeroizing::new([0; N]);
        Hkdf::<Sha256>::new(Some(b"aime backup"), &*self.0)
            .expand(purpose.as_bytes(), &mut *out)
            .expect("far below the limit of 8160 bytes");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::BackupKey;

    #[test]
    fn a_key_is_12_words_and_back() {
        let key = BackupKey::generate();
        let words = key.words();
        assert_eq!(words.split(' ').count(), 12);
        assert!(BackupKey::from_words(&words) == Some(key.clone()));
        assert!(key != BackupKey::generate());
    }

    #[test]
    fn words_are_read_the_way_people_type_them() {
        // first test vector of bip39: 16 zero bytes
        let words = format!("{}about", "abandon ".repeat(11));
        let key = BackupKey::from_words(&words).unwrap();
        assert_eq!(*key.words(), words);

        let numbered: String = words
            .split(' ')
            .enumerate()
            .map(|(i, word)| format!("{}. {}\n", i + 1, word.to_uppercase()))
            .collect();
        assert!(BackupKey::from_words(&numbered) == Some(key.clone()));
        // must never change, or old backups count as made with another key
        assert_eq!(key.id(), "9e3ecadd428303b7");
    }

    #[test]
    fn wrong_words_are_no_key() {
        let abandon = |n| "abandon ".repeat(n);
        for words in [
            String::new(),
            abandon(12),                     // checksum
            format!("{}abuot", abandon(11)), // not in the list
            format!("{}about", abandon(10)), // too few
            format!("{}art", abandon(23)),   // a valid key of 256 bit
        ] {
            assert!(BackupKey::from_words(&words).is_none(), "{words}");
        }
    }
}
