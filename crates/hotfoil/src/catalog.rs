//! The images and fonts in `public/`.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use hotfoil_assets::{Cache, ImageInfo, Key, MAX_IMAGE_BYTES, avif_widths, read_info};
use hotfoil_compiler::{Assets, Image};
use hotfoil_server::PublicFile;

use crate::parallel;

/// Where everything is published whose address is made from its contents.
/// Files there never change, so browsers can keep them forever.
pub(crate) const HASHED: &str = "/_hotfoil/";

/// A file to publish under [`HASHED`].
pub(crate) struct Asset {
    pub(crate) url: String,
    /// The file in `public/` that it is made from.
    pub(crate) from: PathBuf,
    pub(crate) kind: AssetKind,
}

pub(crate) enum AssetKind {
    Copy,
    /// Under this key in the cache, and this many pixels wide.
    Avif(Key, u32),
}

/// What is known about the files, kept until they change.
pub(crate) struct Catalog {
    /// Holds the smaller versions of images. `None` in development, where
    /// there are none.
    cache: Option<Arc<Cache>>,
    entries: HashMap<String, Entry>,
}

struct Entry {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    kind: Kind,
}

enum Kind {
    /// With the key of its contents, if it is to be published.
    Image(Result<ImageInfo, String>, Option<Key>),
    Font(Option<Key>),
}

impl Catalog {
    pub(crate) fn new(cache: Option<Arc<Cache>>) -> Self {
        Self {
            cache,
            entries: HashMap::new(),
        }
    }

    /// Looks at every file that is new or not as it was.
    pub(crate) fn update(&mut self, files: &[PublicFile], changed: &[PathBuf]) -> Assets {
        let mut old = std::mem::take(&mut self.entries);
        let mut unknown = Vec::new();
        for file in files.iter().filter(|f| is_image(&f.url) || is_font(&f.url)) {
            let known = old.remove(&file.url).filter(|entry| {
                entry.path == file.path
                    && entry.len == file.len
                    && entry.modified == file.modified
                    && !file
                        .path
                        .ancestors()
                        .any(|p| changed.iter().any(|c| c == p))
            });
            match known {
                Some(entry) => {
                    self.entries.insert(file.url.clone(), entry);
                }
                None => unknown.push(file),
            }
        }
        let publish = self.cache.is_some();
        let kinds = parallel::map(&unknown, |file| Kind::of(file, publish));
        for (file, kind) in unknown.into_iter().zip(kinds) {
            let kind = kind.unwrap_or_else(|| Kind::Image(Err("reading it failed".into()), None));
            let entry = Entry {
                path: file.path.clone(),
                len: file.len,
                modified: file.modified,
                kind,
            };
            self.entries.insert(file.url.clone(), entry);
        }

        let mut assets = Assets::default();
        for (url, entry) in &self.entries {
            match &entry.kind {
                Kind::Font(key) => {
                    let published = key.as_ref().map_or(url.clone(), font_url);
                    assets.add_font(url.clone(), published);
                }
                Kind::Image(Err(reason), _) => {
                    assets.add_unreadable_image(url.clone(), reason.clone());
                }
                Kind::Image(Ok(info), _) => {
                    let avif = self.versions(entry).map(|(w, key)| (w, avif_url(&key)));
                    let image = Image {
                        width: info.width,
                        height: info.height,
                        avif: avif.collect(),
                    };
                    assets.add_image(url.clone(), image);
                }
            }
        }
        assets
    }

    /// What to publish for the images and fonts at these addresses.
    pub(crate) fn published(&self, urls: &BTreeSet<&str>) -> Vec<Asset> {
        let mut assets: Vec<Asset> = Vec::new();
        for entry in urls.iter().filter_map(|url| self.entries.get(*url)) {
            let from = &entry.path;
            if let Kind::Font(Some(key)) = &entry.kind {
                assets.push(Asset {
                    url: font_url(key),
                    from: from.clone(),
                    kind: AssetKind::Copy,
                });
            }
            assets.extend(self.versions(entry).map(|(width, key)| Asset {
                url: avif_url(&key),
                from: from.clone(),
                kind: AssetKind::Avif(key, width),
            }));
        }
        // Two copies of a file have the same address.
        assets.sort_by(|a, b| a.url.cmp(&b.url));
        assets.dedup_by(|a, b| a.url == b.url);
        assets
    }

    /// The AVIF versions to offer of an image, including those that nobody has
    /// made yet. There are none if the largest is known to be larger than the
    /// file itself. Offering only the others would not do, because a browser
    /// would then take one that is too small.
    fn versions(&self, entry: &Entry) -> impl Iterator<Item = (u32, Key)> {
        let mut versions: Vec<_> = match &entry.kind {
            Kind::Image(Ok(info), Some(key)) => avif_widths(info, entry.len)
                .into_iter()
                .map(|width| (width, key.avif(width)))
                .collect(),
            _ => Vec::new(),
        };
        if let (Some(cache), Some((_, largest))) = (&self.cache, versions.last()) {
            let made = cache.get(largest).and_then(|path| fs::metadata(path).ok());
            if made.is_some_and(|made| made.len() >= entry.len) {
                versions.clear();
            }
        }
        versions.into_iter()
    }
}

impl Kind {
    fn of(file: &PublicFile, publish: bool) -> Self {
        let key = |wanted: bool| {
            if !wanted || !publish {
                return Ok(None);
            }
            contents(&file.path).map(|bytes| Some(Key::of(&bytes)))
        };
        if is_font(&file.url) {
            // A font that cannot be hashed is still served as it is.
            return Self::Font(key(true).ok().flatten());
        }
        let info = File::open(&file.path)
            .map_err(|error| error.to_string())
            .and_then(|file| read_info(BufReader::new(file)).map_err(|error| error.to_string()));
        match info {
            Err(reason) => Self::Image(Err(reason), None),
            Ok(info) => match key(!avif_widths(&info, file.len).is_empty()) {
                Ok(key) => Self::Image(Ok(info), key),
                Err(error) => Self::Image(Err(error.to_string()), None),
            },
        }
    }
}

/// Reads an image or font, unless it is far too large to be one.
pub(crate) fn contents(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        let limit = MAX_IMAGE_BYTES / (1024 * 1024);
        return Err(io::Error::other(format!("it is larger than {limit} MiB")));
    }
    Ok(bytes)
}

fn avif_url(key: &Key) -> String {
    format!("{HASHED}{key}.avif")
}

fn font_url(key: &Key) -> String {
    format!("{HASHED}{key}.woff2")
}

fn is_image(url: &str) -> bool {
    let extensions = ["avif", "gif", "jpeg", "jpg", "png", "svg", "webp"];
    has_extension(url, &extensions)
}

fn is_font(url: &str) -> bool {
    has_extension(url, &["woff2"])
}

fn has_extension(url: &str, extensions: &[&str]) -> bool {
    url.rsplit_once('.')
        .is_some_and(|(_, e)| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

#[cfg(test)]
mod tests {
    use hotfoil_server::public_files;

    use super::*;

    #[test]
    fn an_image_that_would_grow_is_left_alone() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/catalog-test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("public")).unwrap();
        // Only the header is read.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x03\x20\0\0\0\xc8".to_vec();
        png.resize(20_000, 0);
        fs::write(root.join("public/a.png"), &png).unwrap();
        let files = public_files(&root.join("public")).unwrap();
        let cache = Arc::new(Cache::new(root.join("cache")));

        let published = || {
            let mut catalog = Catalog::new(Some(Arc::clone(&cache)));
            catalog.update(&files, &[]);
            catalog.published(&BTreeSet::from(["/a.png"])).len()
        };
        assert_eq!(published(), 2);
        let key = Key::of(&png);
        // A smaller version can grow as long as the largest does not.
        cache.put(&key.avif(480), &[0; 20_000]).unwrap();
        cache.put(&key.avif(800), &[0; 19_999]).unwrap();
        assert_eq!(published(), 2);
        cache.put(&key.avif(800), &[0; 20_000]).unwrap();
        assert_eq!(published(), 0);
    }
}
