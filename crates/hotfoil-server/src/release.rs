//! Everything that one site serves, ready to send.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fmt, fs, io};

use hotfoil_deploy::{Hash, Manifest, PublicFileError, ReleaseId, Store, StoreError, content_type};
use hyper::body::Bytes;
use hyper::header::HeaderValue;

use crate::site::percent_decode;

/// Files up to this size are kept in memory. Larger ones are read when they
/// are requested.
const IN_MEMORY: u64 = 1024 * 1024;
/// What starts the address of a file that is named by a hash of its contents.
const HASHED: &str = "/_hotfoil/";
/// The page to show for an address that does not exist, if the site has one.
const NOT_FOUND: &str = "/404";

/// An immutable site. The addresses are a table, so no request is ever turned
/// into a path in the file system.
#[derive(Debug, Default)]
pub struct Release {
    entries: HashMap<String, Entry>,
    /// What the entries consist of, so that the next release can share it.
    contents: HashMap<Hash, Content>,
}

/// Why a release could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    /// A directory could not be read.
    Directory(PublicFileError),
    /// A file could not be read.
    File(PathBuf, io::Error),
    /// The store could not be read, or is damaged.
    Store(StoreError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory(error) => error.fmt(f),
            Self::File(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<StoreError> for LoadError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// What is at one address.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) content_type: HeaderValue,
    /// Whether the address changes whenever the content does.
    pub(crate) is_immutable: bool,
    pub(crate) plain: Variant,
    pub(crate) brotli: Option<Variant>,
    pub(crate) gzip: Option<Variant>,
}

/// One encoding of the content.
#[derive(Debug)]
pub(crate) struct Variant {
    pub(crate) etag: HeaderValue,
    pub(crate) content: Content,
}

#[derive(Clone, Debug)]
pub(crate) enum Content {
    Memory(Bytes),
    File(FileContent),
}

/// A file as it was when the site was loaded.
#[derive(Clone, Debug)]
pub(crate) struct FileContent {
    pub(crate) path: PathBuf,
    pub(crate) len: u64,
    /// `None` for one in a store, which never changes.
    pub(crate) modified: Option<SystemTime>,
}

impl Content {
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::File(file) => file.len,
        }
    }
}

impl Release {
    /// Loads a directory that `hotfoil build` wrote. `about/index.html` is
    /// served at `/about`, and any other file under its own name. Hidden files
    /// are left out, and so are links to outside the directory.
    ///
    /// # Errors
    ///
    /// Fails if something in the directory cannot be read.
    pub fn load(root: &Path) -> Result<Self, LoadError> {
        let (manifest, paths) = Manifest::of_directory(root).map_err(LoadError::Directory)?;
        let mut release = Self::default();
        release.add(&manifest, false, &mut |hash| {
            let path = paths.get(&hash).ok_or(StoreError::NoRelease)?;
            let failed = |error| LoadError::File(path.clone(), error);
            let metadata = fs::metadata(path).map_err(failed)?;
            if metadata.len() <= IN_MEMORY {
                let bytes = fs::read(path).map_err(failed)?;
                return Ok(Content::Memory(bytes.into()));
            }
            Ok(Content::File(FileContent {
                path: path.clone(),
                len: metadata.len(),
                modified: metadata.modified().ok(),
            }))
        })?;
        Ok(release)
    }

    /// Loads a release from a store. Contents that `previous` has as well are
    /// shared with it.
    ///
    /// A visitor can load a page just before a deploy, and the images in it
    /// just after. Files named by a hash from the other releases in the store
    /// are therefore served as well.
    ///
    /// # Errors
    ///
    /// Fails if the release is not there or damaged.
    pub fn from_store(store: &Store, id: &ReleaseId, previous: &Self) -> Result<Self, LoadError> {
        let mut release = Self::default();
        let mut read = |hash: Hash| {
            if let Some(content) = previous.contents.get(&hash) {
                return Ok(content.clone());
            }
            let path = store.blob(hash);
            let failed = |error| LoadError::File(path.clone(), error);
            let len = fs::metadata(&path).map_err(failed)?.len();
            if len > IN_MEMORY {
                return Ok(Content::File(FileContent {
                    path,
                    len,
                    modified: None,
                }));
            }
            let bytes = fs::read(&path).map_err(failed)?;
            // Better the old release than a broken new one.
            if Hash::of(&bytes) != hash {
                return Err(StoreError::Damaged(path).into());
            }
            Ok(Content::Memory(bytes.into()))
        };
        release.add(&store.manifest(id)?, false, &mut read)?;
        for other in store.releases()? {
            // One can be removed while this goes on.
            if other.id != *id
                && let Ok(manifest) = store.manifest(&other.id)
            {
                release.add(&manifest, true, &mut read)?;
            }
        }
        Ok(release)
    }

    /// Adds the files of a manifest, or only those named by a hash. Does not
    /// replace anything.
    fn add(
        &mut self,
        manifest: &Manifest,
        only_hashed: bool,
        read: &mut impl FnMut(Hash) -> Result<Content, LoadError>,
    ) -> Result<(), LoadError> {
        let mut compressed = Vec::new();
        for (path, file) in manifest.files() {
            let address = address(path);
            if (only_hashed && !path.starts_with(HASHED)) || self.entries.contains_key(address) {
                continue;
            }
            let content = match self.contents.get(&file.hash) {
                Some(content) => content.clone(),
                None => match read(file.hash) {
                    Ok(content) => content,
                    // From another release, which may just have been removed.
                    Err(_) if only_hashed => continue,
                    Err(error) => return Err(error),
                },
            };
            self.contents.insert(file.hash, content.clone());
            let variant = Variant::new(file.hash, content);
            if path.ends_with(".br") || path.ends_with(".gz") {
                compressed.push((path, variant));
                continue;
            }
            let entry = Entry::new(path, content_type(path), variant);
            self.entries.insert(address.to_owned(), entry);
        }
        // Next to the original, these are another form of it. On their own,
        // they are ordinary downloads.
        for (path, variant) in compressed {
            let (original, extension) = path.split_at(path.len() - ".br".len());
            match self.entries.get_mut(address(original)) {
                Some(entry) if extension == ".br" => entry.brotli = Some(variant),
                Some(entry) => entry.gzip = Some(variant),
                None => {
                    let entry = Entry::new(path, "application/octet-stream", variant);
                    self.entries.insert(path.to_owned(), entry);
                }
            }
        }
        Ok(())
    }

    /// How many addresses there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there is nothing at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up the path of a request.
    pub(crate) fn find(&self, path: &str) -> Option<&Entry> {
        self.entries.get(&percent_decode(path)?)
    }

    pub(crate) fn not_found(&self) -> Option<&Entry> {
        self.entries.get(NOT_FOUND)
    }
}

impl Entry {
    fn new(url: &str, content_type: &'static str, plain: Variant) -> Self {
        Self {
            content_type: HeaderValue::from_static(content_type),
            is_immutable: url.starts_with(HASHED),
            plain,
            brotli: None,
            gzip: None,
        }
    }
}

impl Variant {
    fn new(hash: Hash, content: Content) -> Self {
        // Half of the hash is more than enough, and hexadecimal digits are
        // always a valid header.
        let etag = format!("\"{}\"", &hash.to_string()[..32]);
        let etag = HeaderValue::from_str(&etag);
        Self {
            etag: etag.unwrap_or(HeaderValue::from_static("\"\"")),
            content,
        }
    }
}

/// `/about` for `/about/index.html`, and `/` for `/index.html`.
fn address(path: &str) -> &str {
    match path.strip_suffix("/index.html") {
        Some("") => "/",
        Some(directory) => directory,
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (file, url) in [
            ("/index.html", "/"),
            ("/about/index.html", "/about"),
            ("/old.html", "/old.html"),
            ("/xindex.html", "/xindex.html"),
        ] {
            assert_eq!(address(file), url);
        }
    }
}
