//! Listing the files in a directory, and what kind each one is.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fmt, fs, io};

/// A static file that may be served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicFile {
    /// The path it is served at, for example `/img/logo.svg`. Not encoded.
    pub url: String,
    /// Where it is, with every symlink resolved.
    pub path: PathBuf,
    /// Its size in bytes when it was listed.
    pub len: u64,
    /// When it was last changed, if the file system keeps track.
    pub modified: Option<SystemTime>,
}

/// Why [`public_files`] failed.
#[derive(Debug)]
pub enum PublicFileError {
    /// A file or directory could not be read.
    Io(PathBuf, io::Error),
    /// A name is not UTF-8, so it has no URL.
    Name(PathBuf),
}

impl fmt::Display for PublicFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(path, error) => write!(f, "cannot read {}: {error}", path.display()),
            Self::Name(path) => write!(f, "file name is not UTF-8: {}", path.display()),
        }
    }
}

impl std::error::Error for PublicFileError {}

/// Lists every file under `root`, sorted by URL. A missing `root` is empty.
///
/// A symlink to a file is listed only if the file is also under `root`.
/// Symlinks to directories are skipped, which also rules out loops.
///
/// # Errors
///
/// Fails if a directory cannot be read or a name is not UTF-8.
pub fn public_files(root: &Path) -> Result<Vec<PublicFile>, PublicFileError> {
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(PublicFileError::Io(root.to_owned(), error)),
    };
    let mut files = Vec::new();
    let mut directories = vec![(root.clone(), String::from("/"))];
    while let Some((directory, prefix)) = directories.pop() {
        let Some(entries) = present(&directory, fs::read_dir(&directory))? else {
            continue;
        };
        for entry in entries {
            let entry = entry.map_err(|e| PublicFileError::Io(directory.clone(), e))?;
            let path = entry.path();
            let Some(kind) = present(&path, entry.file_type())? else {
                continue;
            };
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| PublicFileError::Name(path.clone()))?;
            if kind.is_dir() {
                directories.push((path, format!("{prefix}{name}/")));
                continue;
            }
            // For a plain file this changes nothing. For a symlink it finds
            // the target, and a broken one is skipped.
            let Some(target) = present(&path, path.canonicalize())? else {
                continue;
            };
            let Some(metadata) = present(&path, fs::metadata(&target))? else {
                continue;
            };
            if metadata.is_file() && target.starts_with(&root) {
                files.push(PublicFile {
                    url: format!("{prefix}{name}"),
                    path: target,
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                });
            }
        }
    }
    files.sort_by(|a, b| a.url.cmp(&b.url));
    Ok(files)
}

/// Treats something deleted during the walk as never having been there.
fn present<T>(path: &Path, result: io::Result<T>) -> Result<Option<T>, PublicFileError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(PublicFileError::Io(path.to_owned(), error)),
    }
}

/// The `Content-Type` for a path, by extension.
#[must_use]
pub fn content_type(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}
