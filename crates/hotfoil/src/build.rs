//! `hotfoil build`: write the site to a directory.

use std::path::{Path, PathBuf};
use std::time::Instant;
use std::{fs, io};

use crate::project::{Builder, PUBLIC, Project, count};
use crate::say;

/// Marks a directory as output, so that replacing it cannot delete anything
/// that someone made by hand.
const MARKER: &str = ".hotfoil-build";

pub(crate) fn run(dir: &Path, out: &Path) -> Result<(), String> {
    let started = Instant::now();
    let source = dir
        .canonicalize()
        .map_err(|error| format!("error: cannot read {}: {error}", dir.display()))?;
    let target = resolve(out)
        .map_err(|error| format!("error: cannot use {} as output: {error}", out.display()))?;
    check(&source, &target).map_err(|why| format!("error: {} {why}", out.display()))?;

    let project = Builder::new(source).build(&[], &mut Vec::new())?;
    write(&project, &target)
        .map_err(|error| format!("error: cannot write {}: {error}", out.display()))?;
    say(&format!(
        "Built {} and {} to {} in {:.1} ms",
        count(project.pages.len(), "page"),
        count(project.files.len(), "public file"),
        out.display(),
        started.elapsed().as_secs_f64() * 1000.0
    ));
    Ok(())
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
fn write(project: &Project, target: &Path) -> io::Result<()> {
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

fn put(path: &Path, write: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write(path)
}

/// A directory that is deleted when it goes out of scope, if it still exists.
struct Temporary(PathBuf);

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
