//! `hotfoil build`: write the site to a directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use std::{fs, io};

use hotfoil_assets::{Cache, avif, brotli, gzip};

use crate::catalog::{Asset, AssetKind, contents};
use crate::parallel;
use crate::project::{Builder, PUBLIC, Project, count};
use crate::say;

/// Marks a directory as output, so that replacing it cannot delete anything
/// that someone made by hand.
const MARKER: &str = ".hotfoil-build";
/// Where encoded images are kept, in the site directory.
const CACHE: &str = ".hotfoil/cache";

/// Smaller files fit into one packet anyway.
const WORTH_COMPRESSING: usize = 1024;
const COMPRESSIBLE: [&str; 12] = [
    "css",
    "csv",
    "html",
    "ico",
    "js",
    "json",
    "map",
    "mjs",
    "svg",
    "txt",
    "webmanifest",
    "xml",
];

pub(crate) fn run(dir: &Path, out: &Path, compress: bool) -> Result<(), String> {
    let started = Instant::now();
    let source = dir
        .canonicalize()
        .map_err(|error| format!("error: cannot read {}: {error}", dir.display()))?;
    let target = resolve(out)
        .map_err(|error| format!("error: cannot use {} as output: {error}", out.display()))?;
    check(&source, &target).map_err(|why| format!("error: {} {why}", out.display()))?;

    let (project, cache, encoded) = compile(source)?;
    write(&project, &cache, compress, &target)
        .map_err(|error| format!("error: cannot write {}: {error}", out.display()))?;
    let encoded = match encoded {
        0 => String::new(),
        n => format!("encoded {}, ", count(n, "image")),
    };
    say(&format!(
        "Built {} and {} to {}, {encoded}in {:.1} ms",
        count(project.pages.len(), "page"),
        count(project.files.len(), "public file"),
        out.display(),
        started.elapsed().as_secs_f64() * 1000.0
    ));
    Ok(())
}

/// Compiles the site and encodes its images. Returns how many images were
/// encoded as well.
fn compile(source: PathBuf) -> Result<(Project, Arc<Cache>, usize), String> {
    let cache = Arc::new(Cache::new(source.join(CACHE)));
    let build = || {
        let mut builder = Builder::new(source.clone(), Some(Arc::clone(&cache)));
        let built = builder.build(&[], &mut Vec::new());
        built.map_err(|problems| problems.to_string())
    };
    let mut project = build()?;
    let encoded = encode(&project.assets, &cache)?;
    if encoded > 0 {
        // Some may have come out larger than the original. Only now is it
        // known which, and pages must not offer those.
        project = build()?;
    }
    Ok((project, cache, encoded))
}

/// A build that is deleted when it goes out of scope.
pub(crate) struct Built(Temporary);

impl Built {
    pub(crate) fn path(&self) -> &Path {
        &self.0.0
    }
}

/// Builds the site for uploading, compressed.
pub(crate) fn for_deploy(dir: &Path) -> Result<Built, String> {
    let source = dir
        .canonicalize()
        .map_err(|error| format!("error: cannot read {}: {error}", dir.display()))?;
    let out = source.join(format!(".hotfoil/deploy-{}", std::process::id()));
    let (project, cache, _) = compile(source)?;
    // Before writing, so that a failure there cleans up as well.
    let built = Built(Temporary(out.clone()));
    write(&project, &cache, true, &out)
        .map_err(|error| format!("error: cannot write {}: {error}", out.display()))?;
    Ok(built)
}

/// Encodes every image that is not in the cache, and returns how many.
fn encode(assets: &[Asset], cache: &Cache) -> Result<usize, String> {
    let missing: Vec<_> = assets
        .iter()
        .filter_map(|asset| match &asset.kind {
            AssetKind::Avif(key, width) if cache.get(key).is_none() => {
                Some((&asset.from, key, *width))
            }
            _ => None,
        })
        .collect();
    let results = parallel::map(&missing, |(from, key, width)| {
        let bytes = contents(from).map_err(|error| error.to_string())?;
        let encoded = avif(&bytes, *width).map_err(|error| error.to_string())?;
        cache
            .put(key, &encoded)
            .map_err(|error| format!("cannot write to {CACHE}: {error}"))
    });
    let mut problems = Vec::new();
    for ((from, ..), result) in missing.iter().zip(results) {
        let result = result.unwrap_or_else(|| Err("the encoder crashed".to_owned()));
        if let Err(reason) = result {
            problems.push(format!("error: cannot encode {}: {reason}", from.display()));
        }
    }
    problems.dedup();
    if problems.is_empty() {
        Ok(missing.len())
    } else {
        Err(problems.join("\n"))
    }
}

/// Makes a path absolute and resolves symlinks, although its last parts may
/// not exist yet.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // `..` has no file name, so it is an error after a missing part.
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(error);
            };
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            Ok(resolve(parent)?.join(name))
        }
        result => result,
    }
}

/// Refuses a target whose replacement would delete something else.
fn check(source: &Path, target: &Path) -> Result<(), &'static str> {
    if source.starts_with(target) {
        return Err("contains the source directory, which would be deleted");
    }
    if target.starts_with(source.join(PUBLIC)) {
        return Err("is inside public/, so each build would copy the last one");
    }
    let Ok(metadata) = target.symlink_metadata() else {
        return Ok(());
    };
    if !metadata.is_dir() {
        return Err("exists and is not a directory");
    }
    let is_empty = fs::read_dir(target).is_ok_and(|mut entries| entries.next().is_none());
    if is_empty || target.join(MARKER).is_file() {
        Ok(())
    } else {
        Err("has files that hotfoil did not write; delete it or choose another with `--out`")
    }
}

/// Writes everything next to `target`, then renames it into place. A failure
/// at any point leaves the previous build as it was.
fn write(project: &Project, cache: &Cache, compress: bool, target: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(parent)?;
    let sibling = |suffix: &str| {
        let name = name.to_string_lossy();
        parent.join(format!(".{name}.{suffix}-{}", std::process::id()))
    };
    let new = Temporary::create(sibling("new"))?;
    for page in &project.pages {
        put(&new.0.join(page.output()), |path| {
            fs::write(path, page.html.as_bytes())
        })?;
    }
    for file in &project.files {
        // `url` comes from walking `public/`, so it has no `..` parts.
        put(&new.0.join(file.url.trim_start_matches('/')), |path| {
            fs::copy(&file.path, path).map(drop)
        })?;
    }
    for asset in &project.assets {
        let from = match &asset.kind {
            AssetKind::Copy => asset.from.clone(),
            AssetKind::Avif(key, _) => cache.get(key).ok_or(io::ErrorKind::NotFound)?,
        };
        put(&new.0.join(asset.url.trim_start_matches('/')), |path| {
            fs::copy(&from, path).map(drop)
        })?;
    }
    if compress {
        let pages = project.pages.iter().map(|page| page.output());
        let files = project.files.iter().map(|file| file.url.clone());
        let paths: Vec<_> = pages
            .chain(files)
            .map(|path| new.0.join(path.trim_start_matches('/')))
            .filter(|path| {
                let extension = path.extension().and_then(|e| e.to_str());
                extension.is_some_and(|e| COMPRESSIBLE.iter().any(|c| c.eq_ignore_ascii_case(e)))
            })
            .collect();
        for result in parallel::map(&paths, |path| compress_file(path)) {
            result.unwrap_or_else(|| Err(io::Error::other("compressing failed")))?;
        }
    }
    fs::write(new.0.join(MARKER), "Written by `hotfoil build`.\n")?;

    // No portable call swaps two directories, so for a moment between these
    // two renames there is no `target`.
    let old = Temporary(sibling("old"));
    let had_old = match fs::rename(target, &old.0) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if let Err(error) = fs::rename(&new.0, target) {
        if had_old && fs::rename(&old.0, target).is_err() {
            let kept = old.0.display().to_string();
            // Without this, going out of scope would delete the only copy.
            std::mem::forget(old);
            return Err(io::Error::other(format!(
                "{error}; the previous build is in {kept}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

/// Writes `file.br` and `file.gz` next to a file, each if it is smaller.
fn compress_file(path: &Path) -> io::Result<()> {
    let bytes = fs::read(path)?;
    if bytes.len() < WORTH_COMPRESSING {
        return Ok(());
    }
    for (extension, packed) in [("br", brotli(&bytes)?), ("gz", gzip(&bytes)?)] {
        if packed.len() < bytes.len() {
            let mut name = path.as_os_str().to_owned();
            name.push(".");
            name.push(extension);
            // One from `public/` stays as it is.
            if !Path::new(&name).exists() {
                fs::write(name, packed)?;
            }
        }
    }
    Ok(())
}

fn put(path: &Path, write: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write(path)
}

/// A directory that is deleted when it goes out of scope, if it still exists.
pub(crate) struct Temporary(PathBuf);

impl Temporary {
    fn create(path: PathBuf) -> io::Result<Self> {
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
