//! Who sent a request. Each is signed with an Ed25519 key.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::Hash;

/// How far the clocks of both sides can be apart. A signature is of no use to
/// anyone after that, and within that time the server remembers it.
pub const MAX_CLOCK_SKEW: Duration = Duration::from_secs(5 * 60);

const PUBLIC: &str = "hotfoil-public-";
const SECRET: &str = "hotfoil-secret-";

/// A key that is allowed to deploy. Written as `hotfoil-public-…`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

/// The other half, which stays with whoever deploys. Written as
/// `hotfoil-secret-…`, so that tools that search for leaked keys can find it.
pub struct SecretKey {
    seed: [u8; 32],
    pair: Ed25519KeyPair,
}

/// Why a key cannot be used.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyError {
    /// It is not written like one.
    Format,
    /// The random number generator of the system failed.
    Random,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Format => "invalid key",
            Self::Random => "cannot get random numbers from the system",
        })
    }
}

impl std::error::Error for KeyError {}

/// What is signed: everything that decides what a request does. `host` keeps
/// a request to one site from being sent to another with the same key.
#[must_use]
pub fn message(method: &str, host: &str, path: &str, time: u64, nonce: &str, body: Hash) -> String {
    format!("hotfoil-deploy-1\n{method}\n{host}\n{path}\n{time}\n{nonce}\n{body}")
}

impl PublicKey {
    /// Whether `signature`, in hexadecimal, is one of `message` by this key.
    #[must_use]
    pub fn verify(&self, message: &str, signature: &str) -> bool {
        let Some(signature) = from_hex::<64>(signature) else {
            return false;
        };
        UnparsedPublicKey::new(&ED25519, self.0)
            .verify(message.as_bytes(), &signature)
            .is_ok()
    }
}

impl SecretKey {
    /// Makes a new key.
    ///
    /// # Errors
    ///
    /// Fails if the system has no random numbers.
    pub fn generate() -> Result<Self, KeyError> {
        let mut seed = [0; 32];
        aws_lc_rs::rand::fill(&mut seed).map_err(|_| KeyError::Random)?;
        Self::from_seed(seed)
    }

    fn from_seed(seed: [u8; 32]) -> Result<Self, KeyError> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed).map_err(|_| KeyError::Format)?;
        Ok(Self { seed, pair })
    }

    /// The key as text, to be kept secret.
    #[must_use]
    pub fn reveal(&self) -> String {
        format!("{SECRET}{}", to_hex(&self.seed))
    }

    /// The half to give to a server.
    #[must_use]
    pub fn public(&self) -> PublicKey {
        let mut key = [0; 32];
        // They have the same length, as Ed25519 has no other.
        for (to, from) in key.iter_mut().zip(self.pair.public_key().as_ref()) {
            *to = *from;
        }
        PublicKey(key)
    }

    /// Signs a [`message`], and returns the signature in hexadecimal.
    #[must_use]
    pub fn sign(&self, message: &str) -> String {
        to_hex(self.pair.sign(message.as_bytes()).as_ref())
    }

    /// A number that is used only once, in hexadecimal.
    ///
    /// # Errors
    ///
    /// Fails if the system has no random numbers.
    pub fn nonce() -> Result<String, KeyError> {
        let mut bytes = [0; 16];
        aws_lc_rs::rand::fill(&mut bytes).map_err(|_| KeyError::Random)?;
        Ok(to_hex(&bytes))
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PUBLIC}{}", to_hex(&self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Without the key itself, so that it cannot end up in a log.
impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey({})", self.public())
    }
}

impl FromStr for PublicKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let digits = text.strip_prefix(PUBLIC).ok_or(KeyError::Format)?;
        from_hex(digits).map(Self).ok_or(KeyError::Format)
    }
}

impl FromStr for SecretKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let digits = text.trim().strip_prefix(SECRET).ok_or(KeyError::Format)?;
        Self::from_seed(from_hex(digits).ok_or(KeyError::Format)?)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (byte, digits) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        let digits = std::str::from_utf8(digits).ok()?;
        *byte = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_cover_everything() {
        let key = SecretKey::generate().unwrap();
        let body = Hash::of(b"body");
        let good = message("PUT", "a.example", "/x", 5, "n", body);
        let signature = key.sign(&good);
        let public: PublicKey = key.public().to_string().parse().unwrap();
        assert!(public.verify(&good, &signature));
        for other in [
            message("POST", "a.example", "/x", 5, "n", body),
            message("PUT", "b.example", "/x", 5, "n", body),
            message("PUT", "a.example", "/y", 5, "n", body),
            message("PUT", "a.example", "/x", 6, "n", body),
            message("PUT", "a.example", "/x", 5, "m", body),
            message("PUT", "a.example", "/x", 5, "n", Hash::of(b"other")),
        ] {
            assert!(!public.verify(&other, &signature), "{other}");
        }
        assert!(!public.verify(&good, ""));
        assert!(!public.verify(&good, &signature[2..]));
        let stranger = SecretKey::generate().unwrap();
        assert!(!stranger.public().verify(&good, &signature));
    }

    #[test]
    fn keys_as_text() {
        let key = SecretKey::generate().unwrap();
        let again: SecretKey = format!("{}\n", key.reveal()).parse().unwrap();
        assert_eq!(again.public(), key.public());
        assert!(!format!("{key:?}").contains(&key.reveal()));
        for bad in [
            "",
            "hotfoil-secret-",
            "hotfoil-secret-é",
            &key.public().to_string(),
        ] {
            assert!(bad.parse::<SecretKey>().is_err(), "{bad}");
        }
        assert_eq!(key.reveal().parse::<PublicKey>(), Err(KeyError::Format));
    }
}
