//! Everything that one site serves, ready to send.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use hyper::body::Bytes;
use hyper::header::HeaderValue;

use crate::public::content_type;
use crate::site::percent_decode;
use crate::{PublicFileError, public_files};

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

#[derive(Debug)]
pub(crate) enum Content {
    Memory(Bytes),
    File(FileContent),
}

/// A file as it was when the site was loaded.
#[derive(Clone, Debug)]
pub(crate) struct FileContent {
    pub(crate) path: PathBuf,
    pub(crate) len: u64,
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
    pub fn load(root: &Path) -> Result<Self, PublicFileError> {
        if let Err(error) = fs::read_dir(root) {
            return Err(PublicFileError::Io(root.to_owned(), error));
        }
        let mut entries = HashMap::new();
        let mut compressed = Vec::new();
        for file in public_files(root)? {
            if is_hidden(&file.url) {
                continue;
            }
            let content = read(&FileContent {
                path: file.path.clone(),
                len: file.len,
                modified: file.modified,
            })
            .map_err(|error| PublicFileError::Io(file.path.clone(), error))?;
            if file.url.ends_with(".br") || file.url.ends_with(".gz") {
                compressed.push((file.url, content));
                continue;
            }
            let (url, content_type) = (address(&file.url), content_type(&file.url));
            entries.insert(url, Entry::new(&file.url, content_type, content));
        }
        // Next to the original, these are another form of it. On their own,
        // they are ordinary downloads.
        for (url, content) in compressed {
            let (original, extension) = url.split_at(url.len() - ".br".len());
            match entries.get_mut(&address(original)) {
                Some(entry) if extension == ".br" => entry.brotli = Some(content),
                Some(entry) => entry.gzip = Some(content),
                None => {
                    let entry = Entry::new(&url, "application/octet-stream", content);
                    entries.insert(url, entry);
                }
            }
        }
        Ok(Self { entries })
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

/// Reads a file or, if it is large, only its hash.
fn read(file: &FileContent) -> io::Result<Variant> {
    let (hash, content) = if file.len <= IN_MEMORY {
        let bytes = fs::read(&file.path)?;
        (blake3::hash(&bytes), Content::Memory(bytes.into()))
    } else {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(fs::File::open(&file.path)?)?;
        (hasher.finalize(), Content::File(file.clone()))
    };
    let mut etag = String::with_capacity(34);
    let _ = write!(etag, "\"{}\"", &hash.to_hex()[..32]);
    Ok(Variant {
        etag: HeaderValue::from_str(&etag).map_err(io::Error::other)?,
        content,
    })
}

/// `/about` for `/about/index.html`, and `/` for `/index.html`.
fn address(url: &str) -> String {
    match url.strip_suffix("/index.html") {
        Some("") => "/".to_owned(),
        Some(directory) => directory.to_owned(),
        None => url.to_owned(),
    }
}

/// Whether any part of the path starts with a dot. `.well-known` is the one
/// that is meant to be public.
fn is_hidden(url: &str) -> bool {
    url.split('/')
        .any(|part| part.starts_with('.') && part != ".well-known")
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

    #[test]
    fn hidden_files() {
        for url in ["/.env", "/.git/config", "/a/.b/c"] {
            assert!(is_hidden(url), "{url}");
        }
        for url in ["/", "/a.b", "/.well-known/security.txt"] {
            assert!(!is_hidden(url), "{url}");
        }
    }
}
