//! Results of slow work, by what they were made from.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fmt, fs, io};

use crate::encode;

/// Identifies a result by everything that it depends on. Equal keys mean equal
/// results, so a key can also be the name that the result is published under.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(String);

impl Key {
    /// The contents of a file, unchanged.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self::new(&blake3::hash(bytes))
    }

    /// The AVIF that [`crate::avif`] makes of the file with this key.
    #[must_use]
    pub fn avif(&self, width: u32) -> Self {
        self.derive(&format!("{} {width}", encode::VERSION))
    }

    fn derive(&self, how: &str) -> Self {
        Self::new(&blake3::hash(format!("{} {how}", self.0).as_bytes()))
    }

    /// Half of the hash. That is 128 bits, and keeps URLs readable.
    fn new(hash: &blake3::Hash) -> Self {
        Self(hash.to_hex()[..32].to_owned())
    }
}

/// 32 hexadecimal digits.
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A directory of results. Everything in it can be made again, so deleting it
/// is always safe.
#[derive(Debug)]
pub struct Cache {
    directory: PathBuf,
}

impl Cache {
    /// Uses `directory`, which is created when there is something to keep.
    #[must_use]
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Where the result is, if there is one.
    #[must_use]
    pub fn get(&self, key: &Key) -> Option<PathBuf> {
        let path = self.path(key);
        path.is_file().then_some(path)
    }

    /// Keeps a result and returns where it is.
    ///
    /// # Errors
    ///
    /// Fails if it cannot be written.
    pub fn put(&self, key: &Key, bytes: &[u8]) -> io::Result<PathBuf> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        self.create()?;
        // Under its own name only once it is complete, because a build can be
        // interrupted and two can run at once.
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let temporary = self
            .directory
            .join(format!("tmp-{}-{number}", std::process::id()));
        let path = self.path(key);
        let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, &path));
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(path)
    }

    fn create(&self) -> io::Result<()> {
        if self.directory.is_dir() {
            return Ok(());
        }
        fs::create_dir_all(&self.directory)?;
        // Git then ignores the directory without being told to.
        fs::write(self.directory.join(".gitignore"), "*\n")
    }

    fn path(&self, key: &Key) -> PathBuf {
        self.directory.join(Path::new(&key.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_depend_on_everything() {
        let (a, b) = (Key::of(b"a"), Key::of(b"b"));
        let keys = [a.avif(480), a.avif(960), b.avif(480), a.clone(), b];
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(key.to_string().len(), 32);
            assert!(!keys[..i].contains(key));
        }
        assert_eq!(a, Key::of(b"a"));
    }

    #[test]
    fn keeps_results() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cache-test");
        let _ = fs::remove_dir_all(&directory);
        let cache = Cache::new(directory.clone());
        let key = Key::of(b"in");
        assert_eq!(cache.get(&key), None);
        let path = cache.put(&key, b"out").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"out");
        assert_eq!(cache.get(&key), Some(path));
        // Only the result and `.gitignore`, nothing temporary.
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);
    }
}
