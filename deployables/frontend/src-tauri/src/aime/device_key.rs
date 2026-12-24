//! The ML-DSA-65 key that identifies this device to the aime backend

use base64::{prelude::BASE64_STANDARD, Engine};
use ml_dsa::{Generate, Keypair, MlDsa65, SigningKey};
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

/// FIPS 204 context string, has to match `ChallengeContext` in the backend
pub const CHALLENGE_CONTEXT: &[u8] = b"aime-auth-v1";

/// Only the 32 byte seed is kept, the full key (4 kB) would not even fit into the windows
/// credential store. Serializes as base64 for the secret store and never prints itself.
#[derive(Clone)]
pub struct DeviceKey(Zeroizing<[u8; 32]>);

impl DeviceKey {
    pub fn generate() -> Self {
        let seed = SigningKey::<MlDsa65>::generate().to_seed();
        Self(Zeroizing::new(seed.into()))
    }

    fn signing_key(&self) -> SigningKey<MlDsa65> {
        SigningKey::from_seed(&(*self.0).into())
    }

    pub fn public_key(&self) -> Vec<u8> {
        self.signing_key().verifying_key().encode().to_vec()
    }

    pub fn sign_challenge(&self, nonce: &[u8]) -> Vec<u8> {
        self.signing_key()
            .expanded_key()
            .sign_deterministic(nonce, CHALLENGE_CONTEXT)
            .expect("only fails for a context over 255 bytes")
            .encode()
            .to_vec()
    }
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKey(..)")
    }
}

impl Serialize for DeviceKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&Zeroizing::new(BASE64_STANDARD.encode(*self.0)))
    }
}

impl<'de> Deserialize<'de> for DeviceKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = Zeroizing::new(String::deserialize(deserializer)?);
        let mut seed = Zeroizing::new([0; 32]);
        match BASE64_STANDARD.decode_slice(encoded.as_bytes(), &mut *seed) {
            Ok(32) => Ok(Self(seed)),
            // the value stays out of the message, it would end up in a log
            _ => Err(D::Error::custom("not a device key")),
        }
    }
}
