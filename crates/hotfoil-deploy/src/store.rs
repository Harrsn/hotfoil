//! Releases on disk.
//!
//! ```text
//! blobs/<2 digits>/<62 digits>   contents, by hash, never changed
//! releases/<id>.json             a manifest and where it came from
//! previews/<token>               the id of a release
//! current                        the id of the active release
//! lock                           held during any change
//! tmp/                           files that are still being written
//! ```
//!
//! Everything is written to `tmp/`, synced and then renamed. At every moment,
//! `current` therefore names a release that is complete. A process that is
//! killed leaves nothing worse than a file in `tmp/`.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File as DiskFile};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fmt, io::ErrorKind};

use serde::{Deserialize, Serialize};

use crate::{Hash, Manifest};

/// The largest file that a release can contain.
pub const MAX_BLOB_BYTES: u64 = 1024 * 1024 * 1024;
/// How long a content stays that no release uses. It may belong to a deploy
/// that is still uploading.
const UPLOAD_TIME: Duration = Duration::from_secs(24 * 60 * 60);

/// How long every release stays, however many follow it. Someone may still be
/// loading the images of a page that was live a moment ago.
const GRACE: Duration = Duration::from_secs(60 * 60);

/// What the garbage collector keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    /// How many releases, the active one included. There can be more of them
    /// for an hour.
    pub releases: usize,
    /// How long a preview lasts.
    pub previews: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            releases: 10,
            previews: Duration::from_secs(14 * 24 * 60 * 60),
        }
    }
}

/// Names a release. Ids of later releases sort after those of earlier ones.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseId(String);

impl ReleaseId {
    /// Eight digits of a number that goes up, and the start of the hash.
    fn new(number: u64, manifest: &Manifest) -> Self {
        let hash = manifest.hash().to_string();
        Self(format!("{number:08}-{}", &hash[..8]))
    }

    fn number(&self) -> u64 {
        self.0[..8].parse().unwrap_or(0)
    }
}

impl fmt::Display for ReleaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ReleaseId {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // It is also a file name, so nothing else is let through.
        let valid = text.len() == 17
            && text.bytes().enumerate().all(|(i, b)| match i {
                0..8 => b.is_ascii_digit(),
                8 => b == b'-',
                _ => b.is_ascii_digit() || matches!(b, b'a'..=b'f'),
            });
        valid
            .then(|| Self(text.to_owned()))
            .ok_or("invalid release")
    }
}

impl TryFrom<String> for ReleaseId {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<ReleaseId> for String {
    fn from(id: ReleaseId) -> Self {
        id.0
    }
}

/// A release as it is on disk.
#[derive(Serialize, Deserialize)]
struct Saved {
    /// Seconds since 1970.
    created: u64,
    /// Who deployed it.
    by: String,
    manifest: Manifest,
}

/// A line in the list of releases.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    /// The release.
    pub id: ReleaseId,
    /// Seconds since 1970.
    pub created: u64,
    /// Who deployed it.
    pub by: String,
    /// Whether visitors see it.
    pub is_current: bool,
}

/// A release that only those with the token can see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// 32 hexadecimal digits that nobody can guess.
    pub token: String,
    /// What it shows.
    pub release: ReleaseId,
}

/// Why something could not be done.
#[derive(Debug)]
pub enum StoreError {
    /// A file could not be read or written.
    Io(PathBuf, io::Error),
    /// Contents that a release needs were not uploaded.
    Missing(Vec<Hash>),
    /// What was uploaded has another hash than was announced.
    WrongHash,
    /// It is larger than [`MAX_BLOB_BYTES`].
    TooLarge,
    /// There is no such release.
    NoRelease,
    /// A file in the store is not what it should be.
    Damaged(PathBuf),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Self::Missing(hashes) => {
                write!(f, "{} files of the release are missing", hashes.len())
            }
            Self::WrongHash => f.write_str("the file arrived damaged"),
            Self::TooLarge => f.write_str("the file is too large"),
            Self::NoRelease => f.write_str("there is no such release"),
            Self::Damaged(path) => write!(f, "{} is damaged", path.display()),
        }
    }
}

impl std::error::Error for StoreError {}

type Result<T, E = StoreError> = std::result::Result<T, E>;

/// Turns an I/O error into one that says where it happened.
fn at(path: &Path) -> impl FnOnce(io::Error) -> StoreError {
    let path = path.to_owned();
    move |error| StoreError::Io(path, error)
}

/// The releases of one site.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

/// Contents that are being received.
#[derive(Debug)]
pub struct Upload {
    file: Temporary,
    hasher: blake3::Hasher,
    expected: Hash,
    target: PathBuf,
}

impl Store {
    /// Opens a store, or makes a new one.
    ///
    /// # Errors
    ///
    /// Fails if the directories cannot be made.
    pub fn open(root: PathBuf) -> Result<Self> {
        for name in ["blobs", "releases", "previews", "tmp"] {
            let path = root.join(name);
            fs::create_dir_all(&path).map_err(at(&path))?;
        }
        Ok(Self { root })
    }

    /// The contents of `manifest` that are not here yet, each once.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be read.
    pub fn missing(&self, manifest: &Manifest) -> Result<Vec<Hash>> {
        let mut missing = BTreeSet::new();
        for (_, file) in manifest.files() {
            let path = self.blob(file.hash);
            // This also puts off its removal, because it is about to be used.
            match DiskFile::options().append(true).open(&path) {
                Ok(open) => open.set_modified(SystemTime::now()).map_err(at(&path))?,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    missing.insert(file.hash);
                }
                Err(error) => return Err(at(&path)(error)),
            }
        }
        Ok(missing.into_iter().collect())
    }

    /// Starts to receive contents with this hash.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be written.
    pub fn upload(&self, hash: Hash) -> Result<Upload> {
        Ok(Upload {
            file: self.temporary()?,
            hasher: blake3::Hasher::new(),
            expected: hash,
            target: self.blob(hash),
        })
    }

    /// Adds a release whose contents are all here, and makes it the active one.
    /// Then removes what is no longer needed.
    ///
    /// Deploying the active release again changes nothing.
    ///
    /// # Errors
    ///
    /// Fails if contents are missing or the store cannot be written. Then the
    /// active release stays as it was.
    pub fn commit(&self, manifest: &Manifest, by: &str, keep: Retention) -> Result<ReleaseId> {
        let _lock = self.lock()?;
        if let Some(current) = self.current()?
            && self.manifest(&current)? == *manifest
        {
            return Ok(current);
        }
        let id = self.add(manifest, by)?;
        self.activate(&id)?;
        self.collect(keep)?;
        Ok(id)
    }

    /// Adds a release that only those with the token can see.
    ///
    /// # Errors
    ///
    /// Fails if contents are missing or the store cannot be written.
    pub fn preview(
        &self,
        manifest: &Manifest,
        by: &str,
        token: &str,
        keep: Retention,
    ) -> Result<Preview> {
        let _lock = self.lock()?;
        if !is_token(token) {
            return Err(StoreError::NoRelease);
        }
        let release = self.add(manifest, by)?;
        self.write(
            &self.root.join("previews").join(token),
            release.0.as_bytes(),
        )?;
        self.collect(keep)?;
        Ok(Preview {
            token: token.to_owned(),
            release,
        })
    }

    /// Makes an earlier release the active one: `to`, or the last one that was
    /// deployed before the active one.
    ///
    /// # Errors
    ///
    /// Fails if there is no such release or the store cannot be written.
    pub fn roll_back(&self, to: Option<&ReleaseId>) -> Result<ReleaseId> {
        let _lock = self.lock()?;
        let previews: HashSet<_> = self.previews()?.into_iter().map(|p| p.release).collect();
        let current = self.current()?;
        let ids = self.ids()?;
        let found = match to {
            Some(to) => ids.iter().find(|id| *id == to),
            None => ids
                .iter()
                .rev()
                .find(|id| Some(*id) < current.as_ref() && !previews.contains(*id)),
        };
        let id = found.ok_or(StoreError::NoRelease)?.clone();
        // It was complete once. Make sure that it still is.
        self.check(&self.manifest(&id)?)?;
        self.activate(&id)?;
        Ok(id)
    }

    /// The active release, if there is one.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be read.
    pub fn current(&self) -> Result<Option<ReleaseId>> {
        self.pointer(&self.root.join("current"))
    }

    /// The files of a release.
    ///
    /// # Errors
    ///
    /// Fails if there is no such release or it is damaged.
    pub fn manifest(&self, id: &ReleaseId) -> Result<Manifest> {
        Ok(self.saved(id)?.manifest)
    }

    /// Every release, newest first.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be read.
    pub fn releases(&self) -> Result<Vec<ReleaseInfo>> {
        let current = self.current()?;
        let mut releases = Vec::new();
        for id in self.ids()?.into_iter().rev() {
            // One can be removed while this goes on.
            let saved = match self.saved(&id) {
                Err(StoreError::NoRelease) => continue,
                saved => saved?,
            };
            releases.push(ReleaseInfo {
                is_current: current.as_ref() == Some(&id),
                id,
                created: saved.created,
                by: saved.by,
            });
        }
        Ok(releases)
    }

    /// Every preview.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be read.
    pub fn previews(&self) -> Result<Vec<Preview>> {
        let mut previews = Vec::new();
        for token in names(&self.root.join("previews"))? {
            let path = self.root.join("previews").join(&token);
            if let Some(release) = self.pointer(&path)?.filter(|_| is_token(&token)) {
                previews.push(Preview { token, release });
            }
        }
        Ok(previews)
    }

    /// Where contents are.
    #[must_use]
    pub fn blob(&self, hash: Hash) -> PathBuf {
        let hash = hash.to_string();
        let (directory, name) = hash.split_at(2);
        self.root.join("blobs").join(directory).join(name)
    }

    /// Only one process at a time changes the store. The system lets go of the
    /// lock when the process ends, however it does.
    fn lock(&self) -> Result<DiskFile> {
        let path = self.root.join("lock");
        let file = DiskFile::create(&path).map_err(at(&path))?;
        file.lock().map_err(at(&path))?;
        Ok(file)
    }

    fn ids(&self) -> Result<Vec<ReleaseId>> {
        let mut ids: Vec<ReleaseId> = names(&self.root.join("releases"))?
            .iter()
            .filter_map(|name| name.strip_suffix(".json")?.parse().ok())
            .collect();
        ids.sort();
        Ok(ids)
    }

    fn release_path(&self, id: &ReleaseId) -> PathBuf {
        self.root.join("releases").join(format!("{id}.json"))
    }

    fn saved(&self, id: &ReleaseId) -> Result<Saved> {
        let path = self.release_path(id);
        let json = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Err(StoreError::NoRelease),
            read => read.map_err(at(&path))?,
        };
        serde_json::from_slice(&json).map_err(|_| StoreError::Damaged(path))
    }

    /// Reads a file that holds the id of a release.
    fn pointer(&self, path: &Path) -> Result<Option<ReleaseId>> {
        match fs::read_to_string(path) {
            Ok(id) => match id.parse() {
                Ok(id) => Ok(Some(id)),
                Err(_) => Err(StoreError::Damaged(path.to_owned())),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(at(path)(error)),
        }
    }

    /// Checks that all contents are here and have the right size.
    fn check(&self, manifest: &Manifest) -> Result<()> {
        let mut missing = BTreeSet::new();
        for (_, file) in manifest.files() {
            let len = fs::metadata(self.blob(file.hash)).map(|m| m.len());
            if len.ok() != Some(file.size) {
                missing.insert(file.hash);
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(StoreError::Missing(missing.into_iter().collect()))
        }
    }

    fn add(&self, manifest: &Manifest, by: &str) -> Result<ReleaseId> {
        self.check(manifest)?;
        let last = self.ids()?.last().map_or(0, ReleaseId::number);
        let id = ReleaseId::new(last + 1, manifest);
        let saved = Saved {
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_secs()),
            by: by.to_owned(),
            manifest: manifest.clone(),
        };
        let path = self.release_path(&id);
        let json = serde_json::to_vec(&saved).map_err(|e| at(&path)(e.into()))?;
        self.write(&path, &json)?;
        Ok(id)
    }

    fn activate(&self, id: &ReleaseId) -> Result<()> {
        self.write(&self.root.join("current"), id.0.as_bytes())
    }

    /// Removes old releases and previews, then all contents that none of the
    /// remaining releases uses.
    fn collect(&self, keep: Retention) -> Result<()> {
        let now = SystemTime::now();
        let is_older = |path: &Path, limit: Duration| {
            let modified = fs::metadata(path).and_then(|m| m.modified());
            // With an unknown time or one in the future, keep it.
            modified.is_ok_and(|time| now.duration_since(time).is_ok_and(|age| age > limit))
        };
        let mut previewed = HashSet::new();
        for preview in self.previews()? {
            let path = self.root.join("previews").join(&preview.token);
            if is_older(&path, keep.previews) {
                remove(&path)?;
            } else {
                previewed.insert(preview.release);
            }
        }

        let current = self.current()?;
        let ids = self.ids()?;
        let deployed: Vec<_> = ids.iter().filter(|id| !previewed.contains(*id)).collect();
        // The newest, and the active one even if it is an old one.
        let old = deployed.len().saturating_sub(keep.releases.max(1));
        let mut used = HashSet::new();
        for id in &ids {
            let is_old = deployed[..old].contains(&id);
            if is_old && current.as_ref() != Some(id) && is_older(&self.release_path(id), GRACE) {
                remove(&self.release_path(id))?;
                continue;
            }
            // If one cannot be read, this stops before removing any contents.
            used.extend(self.manifest(id)?.files().map(|(_, file)| file.hash));
        }
        sync_directory(&self.root.join("releases"))?;

        let blobs = self.root.join("blobs");
        for directory in names(&blobs)? {
            for name in names(&blobs.join(&directory))? {
                let path = blobs.join(&directory).join(&name);
                let hash = format!("{directory}{name}").parse::<Hash>();
                let is_used = hash.is_ok_and(|hash| used.contains(&hash));
                if !is_used && is_older(&path, UPLOAD_TIME) {
                    remove(&path)?;
                }
            }
        }
        // Left behind by processes that were killed.
        for name in names(&self.root.join("tmp"))? {
            let path = self.root.join("tmp").join(name);
            if is_older(&path, UPLOAD_TIME) {
                remove(&path)?;
            }
        }
        Ok(())
    }

    fn temporary(&self) -> Result<Temporary> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{}-{nanos}-{number}", std::process::id());
        let path = self.root.join("tmp").join(name);
        let file = DiskFile::create_new(&path).map_err(at(&path))?;
        Ok(Temporary {
            file: Some(file),
            path,
        })
    }

    /// Writes a small file, all of it or nothing.
    fn write(&self, target: &Path, contents: &[u8]) -> Result<()> {
        let mut file = self.temporary()?;
        file.write(contents)?;
        file.persist(target)
    }
}

impl Upload {
    /// Adds the next part.
    ///
    /// # Errors
    ///
    /// Fails if it cannot be written, or if there is too much of it.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.hasher.count() + bytes.len() as u64 > MAX_BLOB_BYTES {
            return Err(StoreError::TooLarge);
        }
        self.hasher.update(bytes);
        self.file.write(bytes)
    }

    /// Puts the contents into the store, if they are what was announced.
    ///
    /// # Errors
    ///
    /// Fails if they are not, or if they cannot be written.
    pub fn finish(self) -> Result<()> {
        if Hash::finish(&self.hasher) != self.expected {
            return Err(StoreError::WrongHash);
        }
        if let Some(directory) = self.target.parent() {
            fs::create_dir_all(directory).map_err(at(directory))?;
        }
        self.file.persist(&self.target)
    }
}

/// A file that is deleted unless it is put in its place.
#[derive(Debug)]
struct Temporary {
    file: Option<DiskFile>,
    path: PathBuf,
}

impl Temporary {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        match &mut self.file {
            Some(file) => file.write_all(bytes).map_err(at(&self.path)),
            None => Ok(()),
        }
    }

    fn persist(mut self, target: &Path) -> Result<()> {
        if let Some(file) = self.file.take() {
            file.sync_all().map_err(at(&self.path))?;
        }
        fs::rename(&self.path, target).map_err(at(target))?;
        // The rename is only safe from a power failure once the directory is.
        target.parent().map_or(Ok(()), sync_directory)
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // Windows cannot delete an open file.
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<()> {
    DiskFile::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(at(path))
}

/// Windows has no such call, and does this on its own.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps, reason = "the other one can fail")]
fn sync_directory(_: &Path) -> Result<()> {
    Ok(())
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(at(path)(error)),
        _ => Ok(()),
    }
}

/// The names in a directory. Those that are not UTF-8 are not ours.
fn names(directory: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(at(directory))? {
        let entry = entry.map_err(at(directory))?;
        names.extend(entry.file_name().into_string());
    }
    Ok(names)
}

fn is_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
