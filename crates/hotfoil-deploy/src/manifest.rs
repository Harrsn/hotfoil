//! The list of files in a release.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{PublicFileError, public_files};

/// The largest manifest that is accepted, as JSON.
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const MAX_PATH_BYTES: usize = 1024;

/// The BLAKE3 hash of some contents, as 64 hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hash([u8; 32]);

impl Hash {
    /// Hashes contents that are in memory.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(blake3::hash(bytes).into())
    }

    pub(crate) fn finish(hasher: &blake3::Hasher) -> Self {
        Self(hasher.finalize().into())
    }
}

impl fmt::Display for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&blake3::Hash::from(self.0).to_hex())
    }
}

impl fmt::Debug for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Hash {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // Only one way to write each hash, because it is also a file name.
        let is_lowercase = !text.bytes().any(|b| b.is_ascii_uppercase());
        let hash = blake3::Hash::from_hex(text).ok().filter(|_| is_lowercase);
        hash.map(|hash| Self(hash.into())).ok_or("invalid hash")
    }
}

impl TryFrom<String> for Hash {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Hash> for String {
    fn from(hash: Hash) -> Self {
        hash.to_string()
    }
}

/// A file in a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Of its contents.
    pub hash: Hash,
    /// In bytes.
    pub size: u64,
}

/// The files of a release, by their path in the directory that
/// `hotfoil build` wrote. A path starts with `/`. It is only ever a name to
/// look up, never one in the file system of the server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    files: BTreeMap<String, File>,
}

/// Why a manifest cannot be used.
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// It is not in the right format.
    Format(String),
    /// It has no files at all, or too many.
    Count(usize),
    /// A path that no build would produce.
    Path(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(error) => write!(f, "invalid manifest: {error}"),
            Self::Count(0) => f.write_str("the release has no files"),
            Self::Count(n) => write!(f, "the release has {n} files, and {MAX_FILES} are allowed"),
            Self::Path(path) => write!(f, "invalid path in the release: {path:?}"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Lists a directory. Also returns where each content can be read, once
    /// for files that are the same. Hidden files are left out.
    ///
    /// # Errors
    ///
    /// Fails if something in the directory cannot be read.
    pub fn of_directory(root: &Path) -> Result<(Self, BTreeMap<Hash, PathBuf>), PublicFileError> {
        // A missing directory would otherwise look like an empty one.
        fs::read_dir(root).map_err(|e| PublicFileError::Io(root.to_owned(), e))?;
        let mut manifest = Self::default();
        let mut contents = BTreeMap::new();
        for file in public_files(root)? {
            if is_hidden(&file.url) {
                continue;
            }
            let mut hasher = blake3::Hasher::new();
            fs::File::open(&file.path)
                .and_then(|open| hasher.update_reader(open).map(drop))
                .map_err(|error| PublicFileError::Io(file.path.clone(), error))?;
            let hash = Hash::finish(&hasher);
            let size = hasher.count();
            manifest.files.insert(file.url, File { hash, size });
            contents.insert(hash, file.path);
        }
        Ok((manifest, contents))
    }

    /// Reads and checks a manifest that someone else made.
    ///
    /// # Errors
    ///
    /// Fails if it is damaged or could not have come from a build.
    pub fn from_json(json: &[u8]) -> Result<Self, ManifestError> {
        let manifest: Self =
            serde_json::from_slice(json).map_err(|e| ManifestError::Format(e.to_string()))?;
        let count = manifest.files.len();
        if count == 0 || count > MAX_FILES {
            return Err(ManifestError::Count(count));
        }
        for path in manifest.files.keys() {
            let valid = path.len() <= MAX_PATH_BYTES
                && path.starts_with('/')
                && !path.contains(char::is_control)
                && path[1..].split('/').all(|part| !part.is_empty())
                && !is_hidden(path);
            if !valid {
                return Err(ManifestError::Path(path.clone()));
            }
        }
        Ok(manifest)
    }

    /// The manifest as JSON.
    ///
    /// # Errors
    ///
    /// Never fails in practice, because it only writes to memory.
    pub fn to_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Every file, sorted by path.
    pub fn files(&self) -> impl Iterator<Item = (&str, File)> {
        self.files.iter().map(|(path, file)| (path.as_str(), *file))
    }

    /// Identifies the whole release.
    pub(crate) fn hash(&self) -> Hash {
        let mut hasher = blake3::Hasher::new();
        for (path, file) in &self.files {
            // A path cannot contain a line break.
            hasher.update(path.as_bytes()).update(b"\n");
            hasher.update(&file.hash.0);
        }
        Hash::finish(&hasher)
    }
}

/// Whether any part of the path starts with a dot, which includes `..`.
/// `.well-known` is the one that is meant to be public.
fn is_hidden(path: &str) -> bool {
    path.split('/')
        .any(|part| part.starts_with('.') && part != ".well-known")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_files() {
        for path in ["/.env", "/.git/config", "/a/.b/c", "/a/../b"] {
            assert!(is_hidden(path), "{path}");
        }
        for path in ["/", "/a.b", "/.well-known/security.txt"] {
            assert!(!is_hidden(path), "{path}");
        }
    }

    #[test]
    fn checks_what_others_send() {
        let hash = Hash::of(b"x").to_string();
        let one = |path: &str, hash: &str| {
            let files = serde_json::json!({ "files": { path: { "hash": hash, "size": 1 } } });
            Manifest::from_json(files.to_string().as_bytes())
        };
        let good = one("/a/index.html", &hash).unwrap();
        assert_eq!(Manifest::from_json(&good.to_json().unwrap()), Ok(good));
        for path in [
            "", "a", "/", "//a", "/a/", "/../a", "/a/./b", "/.env", "/a\nb", "/a\0",
        ] {
            assert_eq!(
                one(path, &hash),
                Err(ManifestError::Path(path.into())),
                "{path:?}"
            );
        }
        for hash in ["", "../../etc/passwd", &hash[1..], &hash.to_uppercase()] {
            assert!(
                matches!(one("/a", hash), Err(ManifestError::Format(_))),
                "{hash}"
            );
        }
        assert_eq!(
            Manifest::from_json(b"{\"files\":{}}"),
            Err(ManifestError::Count(0))
        );
        for bad in [&b""[..], b"[]", b"{}", b"{\"files\":{},\"x\":1}"] {
            assert!(matches!(
                Manifest::from_json(bad),
                Err(ManifestError::Format(_))
            ));
        }
    }
}
