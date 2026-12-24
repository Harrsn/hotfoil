//! Reading a site's directory and compiling its pages, on every core and only
//! as far as something changed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::catalog::{Asset, Catalog};
use crate::parallel;
use hotfoil_assets::Cache;
use hotfoil_compiler::{Assets, Library, page_url};
use hotfoil_server::{PublicFile, public_files};
use hotfoil_syntax::{MAX_DEPTH, MAX_SOURCE_BYTES, is_source_path};

/// The directory whose files are published unchanged.
pub(crate) const PUBLIC: &str = "public";
/// The directory whose `.foil` and `.md` files are pages at any depth.
pub(crate) const PAGES: &str = "pages";

/// Below this many pages, starting another thread costs more than it saves.
const PAGES_PER_THREAD: usize = 8;

/// Everything a site publishes.
pub(crate) struct Project {
    pub(crate) pages: Vec<Page>,
    pub(crate) files: Vec<PublicFile>,
    /// Made from the images and fonts that pages use. Empty in development.
    pub(crate) assets: Vec<Asset>,
    /// How many pages were compiled. The others had not changed.
    pub(crate) compiled: usize,
}

/// A compiled page.
pub(crate) struct Page {
    /// `/` or `/about`.
    pub(crate) url: String,
    pub(crate) html: Arc<str>,
}

impl Page {
    /// `index.html` or `about/index.html`.
    pub(crate) fn output(&self) -> String {
        match self.url.trim_start_matches('/') {
            "" => "index.html".to_owned(),
            path => format!("{path}/index.html"),
        }
    }
}

/// Something that is wrong with a site.
pub(crate) enum Problem {
    /// At a place in a source file.
    Source(Box<hotfoil_compiler::Problem>),
    /// Ready to print.
    Other(String),
}

impl Problem {
    fn report(&self) -> &str {
        match self {
            Self::Source(problem) => &problem.report,
            Self::Other(report) => report,
        }
    }
}

/// Everything that is wrong. Prints as a report.
pub(crate) struct Problems(pub(crate) Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reports: Vec<_> = self.0.iter().map(Problem::report).collect();
        f.write_str(&printable(&reports.join("\n\n")))
    }
}

/// Where the sources of a site are.
struct Sources<'a> {
    /// A real path, with no symlinks in it.
    root: &'a Path,
    /// Files that are open in an editor, by their path in the site. They win
    /// over those on disk.
    open: &'a HashMap<String, String>,
}

/// Builds a site, and remembers enough to build it again quickly.
pub(crate) struct Builder {
    /// A real path, with no symlinks in it.
    root: PathBuf,
    /// Pages that compiled, by path.
    pages: HashMap<String, Cached>,
    /// What each file that a cached page depends on was like at the time.
    stamps: HashMap<String, Option<Stamp>>,
    /// The members of each listed directory at the time.
    listings: HashMap<String, Vec<String>>,
    catalog: Catalog,
    /// See [`Sources::open`].
    open: HashMap<String, String>,
}

struct Cached {
    html: Arc<str>,
    /// The addresses of the images and fonts in it.
    assets: Vec<String>,
    dependencies: Dependencies,
}

#[derive(Default)]
struct Dependencies {
    /// Every file that went into the page, itself included.
    files: Vec<String>,
    /// The directories whose pages it lists.
    directories: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

/// What one thread made of its share of the pages.
#[derive(Default)]
struct Share {
    pages: Vec<(String, Cached)>,
    problems: Vec<Problem>,
    /// Every file it looked for, and what it was like just before reading.
    stamps: HashMap<String, Option<Stamp>>,
    listings: HashMap<String, Vec<String>>,
}

impl Builder {
    /// With a cache, offers smaller versions of images from there, and gives
    /// what never changes an address that says so. That means reading every
    /// image, so it is not for development.
    pub(crate) fn new(root: PathBuf, cache: Option<Arc<Cache>>) -> Self {
        Self {
            root,
            catalog: Catalog::new(cache),
            pages: HashMap::new(),
            stamps: HashMap::new(),
            listings: HashMap::new(),
            open: HashMap::new(),
        }
    }

    /// Uses `text` for a file instead of what is on disk, or stops doing so.
    pub(crate) fn set_open(&mut self, path: &str, text: Option<String>) {
        self.pages
            .retain(|_, page| !page.dependencies.files.iter().any(|file| file == path));
        match text {
            Some(text) => self.open.insert(path.to_owned(), text),
            None => self.open.remove(path),
        };
    }

    /// Compiles every page that could have changed since the last time, and
    /// lists `public/`. The error is every problem.
    ///
    /// `changed` are files that changed for certain. A file can be written
    /// twice within the resolution of its timestamp, so that is not enough.
    ///
    /// Adds the path of every file it looked for to `used`, found or not,
    /// because each of them appearing or changing can change the result.
    pub(crate) fn build(
        &mut self,
        changed: &[PathBuf],
        used: &mut Vec<PathBuf>,
    ) -> Result<Project, Problems> {
        let mut problems = Vec::new();
        let paths = page_paths(&self.root, &mut problems);
        if paths.is_empty() && problems.is_empty() {
            problems.push(other(format!(
                "error: no pages in {}; write an index.foil there",
                self.root.display()
            )));
        }
        check_addresses(&paths, &mut problems);

        let files = public_files(&self.root.join(PUBLIC)).unwrap_or_else(|error| {
            problems.push(other(format!("error: {error}")));
            Vec::new()
        });
        let assets = self.catalog.update(&files, changed);

        self.forget_changed(changed);
        self.pages
            .retain(|path, _| paths.binary_search(path).is_ok());
        let stale: Vec<&str> = paths
            .iter()
            .filter(|path| !self.pages.contains_key(*path))
            .map(String::as_str)
            .collect();
        let compiled = stale.len();
        let sources = Sources {
            root: &self.root,
            open: &self.open,
        };
        for share in compile_all(&sources, &assets, &stale) {
            self.pages.extend(share.pages);
            self.stamps.extend(share.stamps);
            self.listings.extend(share.listings);
            problems.extend(share.problems);
        }
        // A shared component is checked by every thread that uses it.
        let mut seen = HashSet::new();
        problems.retain(|problem| seen.insert(problem.report().to_owned()));
        used.extend(self.stamps.keys().map(|path| self.root.join(path)));

        let pages: Vec<_> = paths
            .iter()
            .filter_map(|path| {
                let html = Arc::clone(&self.pages.get(path)?.html);
                let url = page_url(path);
                Some(Page { url, html })
            })
            .collect();
        let urls: HashSet<_> = files.iter().map(|file| file.url.as_str()).collect();
        for page in &pages {
            for url in [page.url.clone(), format!("/{}", page.output())] {
                if urls.contains(url.as_str()) {
                    problems.push(other(format!(
                        "error: {PUBLIC}{url} and the page {} have the same address",
                        page.url
                    )));
                }
            }
        }
        if problems.is_empty() {
            let used: BTreeSet<&str> = self
                .pages
                .values()
                .flat_map(|page| page.assets.iter().map(String::as_str))
                .collect();
            Ok(Project {
                pages,
                assets: self.catalog.published(&used),
                files,
                compiled,
            })
        } else {
            Err(Problems(problems))
        }
    }

    /// Drops every page that depends on something that is not as it was.
    fn forget_changed(&mut self, changed: &[PathBuf]) {
        let changed: HashSet<&Path> = changed.iter().map(PathBuf::as_path).collect();
        let root = &self.root;
        let mut fresh = HashMap::new();
        self.stamps.retain(|path, stamp| {
            let full = root.join(path);
            // An event for a directory says nothing about what is in it.
            let same =
                !full.ancestors().any(|path| changed.contains(path)) && Stamp::of(&full) == *stamp;
            fresh.insert(path.clone(), same);
            same
        });
        self.listings
            .retain(|directory, members| list(root, directory).is_ok_and(|now| now == *members));
        let listings = &self.listings;
        self.pages.retain(|_, page| {
            let files = &page.dependencies.files;
            files.iter().all(|path| fresh.get(path) == Some(&true))
                && page
                    .dependencies
                    .directories
                    .iter()
                    .all(|directory| listings.contains_key(directory))
        });
    }
}

fn other(report: String) -> Problem {
    Problem::Other(report)
}

fn source_problem(problem: hotfoil_compiler::Problem) -> Problem {
    Problem::Source(Box::new(problem))
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// Compiles pages on as many threads as are worth it.
fn compile_all(sources: &Sources<'_>, assets: &Assets, paths: &[&str]) -> Vec<Share> {
    let threads = parallel::cores()
        .min(paths.len().div_ceil(PAGES_PER_THREAD))
        .max(1);
    if threads == 1 {
        return vec![compile_share(sources, assets, paths)];
    }
    let shares = paths.chunks(paths.len().div_ceil(threads));
    std::thread::scope(|scope| {
        let threads: Vec<_> = shares
            .map(|paths| scope.spawn(move || compile_share(sources, assets, paths)))
            .collect();
        threads
            .into_iter()
            .map(|thread| {
                thread.join().unwrap_or_else(|_| Share {
                    problems: vec![other(
                        "error: the compiler crashed; please report this with the site".to_owned(),
                    )],
                    ..Share::default()
                })
            })
            .collect()
    })
}

fn compile_share(files: &Sources<'_>, assets: &Assets, paths: &[&str]) -> Share {
    let mut share = Share::default();
    let mut sources = Vec::new();
    for path in paths {
        match read_source(files, path, &mut share) {
            Ok(source) => sources.push((*path, source)),
            Err(error) => {
                let report = format!("{path}: error: {error}");
                share.problems.push(other(report));
            }
        }
    }
    let mut library = Library::with_assets(assets);
    for (path, source) in &sources {
        library.add_page(path, source);
    }
    compile(files, library, &mut share, MAX_DEPTH);
    share
}

/// Reads the files that `library` still needs, then those that they need, and
/// compiles the pages once there are none left.
///
/// This is recursive because the library borrows the sources: each call keeps
/// the ones it read alive for the calls below it. A page cannot nest deeper than
/// `MAX_DEPTH`, so a longer chain could not compile anyway.
fn compile(files: &Sources<'_>, library: Library<'_>, share: &mut Share, levels_left: usize) {
    let missing = library.missing();
    let directories = library.missing_listings();
    if missing.is_empty() && directories.is_empty() {
        return finish(files.root, library, share);
    }
    if levels_left == 0 {
        share.problems.push(other(format!(
            "error: components use each other more than {MAX_DEPTH} levels deep, at {}",
            missing.join(", ")
        )));
        return;
    }
    let read: Vec<_> = missing
        .into_iter()
        .map(|path| (path, read_source(files, path, share)))
        .collect();
    let listed: Vec<_> = directories
        .into_iter()
        .map(|directory| {
            let pages = list(files.root, directory).map(|paths| {
                share.listings.insert(directory.to_owned(), paths.clone());
                paths
                    .into_iter()
                    .map(|path| {
                        let source = read_source(files, &path, share);
                        (path, source)
                    })
                    .collect::<Vec<_>>()
            });
            (directory, pages)
        })
        .collect();

    // From here on the library borrows from what was read as well.
    let mut library: Library<'_> = library;
    for (path, source) in &read {
        match source {
            Ok(source) => library.add_file(path, source),
            Err(error) => library.add_unreadable(path, error.to_string()),
        }
    }
    for (directory, pages) in &listed {
        match pages {
            Ok(pages) => {
                let mut paths = Vec::new();
                for (path, source) in pages {
                    // One that cannot be read is a problem of its own page.
                    if let Ok(source) = source {
                        library.add_listed(path, source);
                        paths.push(path.as_str());
                    }
                }
                library.add_listing(directory, paths);
            }
            Err(error) => library.add_unreadable(directory, error.to_string()),
        }
    }
    compile(files, library, share, levels_left - 1);
}

fn finish(root: &Path, library: Library<'_>, share: &mut Share) {
    let site = match library.finish() {
        Ok(site) => site,
        Err(found) => {
            share.problems.extend(found.into_iter().map(source_problem));
            return;
        }
    };
    for (path, result) in site.pages() {
        match result {
            Ok(page) => {
                let used = site.dependencies(path);
                let owned = |paths: Vec<&str>| paths.into_iter().map(str::to_owned).collect();
                let mut files: Vec<_> = owned(used.files);
                for url in &page.assets {
                    let path = format!("{PUBLIC}{url}");
                    // The catalog looked at it at least as early.
                    let stamp = Stamp::of(&root.join(&path));
                    share.stamps.entry(path.clone()).or_insert(stamp);
                    files.push(path);
                }
                let page = Cached {
                    html: page.html.into(),
                    assets: page.assets,
                    dependencies: Dependencies {
                        files,
                        directories: owned(used.directories),
                    },
                };
                share.pages.push((path.to_owned(), page));
            }
            Err(found) => share.problems.extend(found.into_iter().map(source_problem)),
        }
    }
}

/// Reads a file of the site. The compiler asks only for paths without `..`,
/// and this makes sure that no symlink leads out of the site either.
fn read_source(files: &Sources<'_>, path: &str, share: &mut Share) -> io::Result<String> {
    let root = files.root;
    let full = root.join(path);
    // Before reading, so that a change in between is noticed the next time.
    share
        .stamps
        .entry(path.to_owned())
        .or_insert_with(|| Stamp::of(&full));
    if let Some(text) = files.open.get(path) {
        return Ok(text.clone());
    }
    let file = full.canonicalize()?;
    if !file.starts_with(root) {
        return Err(io::Error::other(
            "it is a link to outside the site directory",
        ));
    }
    read(&file)
}

/// The paths of all pages, sorted. Reports files that cannot be pages.
fn page_paths(root: &Path, problems: &mut Vec<Problem>) -> Vec<String> {
    let mut paths = Vec::new();
    let top = names(root).unwrap_or_else(|error| {
        let report = format!("error: cannot read {}: {error}", root.display());
        problems.push(other(report));
        Vec::new()
    });
    for name in top {
        if name.0.ends_with(".foil") && !name.1 {
            paths.push(name.0);
        }
    }
    let mut directories = vec![PAGES.to_owned()];
    while let Some(directory) = directories.pop() {
        let entries = match names(&root.join(&directory)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                problems.push(other(format!("error: cannot read {directory}: {error}")));
                continue;
            }
        };
        for (name, is_directory) in entries {
            let path = format!("{directory}/{name}");
            if is_directory {
                directories.push(path);
            } else if is_page(&name) {
                paths.push(path);
            }
        }
    }
    paths.retain(|path| {
        let valid = is_source_path(path, "");
        if !valid {
            problems.push(other(format!(
                "{path}: error: page names can use only letters, digits, `-`, `_` and `.`"
            )));
        }
        valid
    });
    paths.sort();
    paths
}

fn is_page(name: &str) -> bool {
    name.ends_with(".foil") || name.ends_with(".md")
}

/// The names in a directory and whether each is a directory itself. Leaves out
/// hidden ones, which include the temporary files that editors make. Symlinks
/// to directories are not followed, which also rules out loops.
fn names(directory: &Path) -> io::Result<Vec<(String, bool)>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        // A name that is not UTF-8 becomes one that is not valid for a page.
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            names.push((name, entry.file_type()?.is_dir()));
        }
    }
    Ok(names)
}

/// The pages directly in a directory, sorted, without the `index` that is
/// probably where they are listed.
fn list(root: &Path, directory: &str) -> io::Result<Vec<String>> {
    let mut paths: Vec<_> = names(&root.join(directory))?
        .into_iter()
        .filter(|(name, is_directory)| {
            !is_directory && is_page(name) && !matches!(name.as_str(), "index.foil" | "index.md")
        })
        .map(|(name, _)| format!("{directory}/{name}"))
        // Those with other names are reported as pages.
        .filter(|path| is_source_path(path, ""))
        .collect();
    paths.sort();
    Ok(paths)
}

/// Reports pages that would end up at the same address.
fn check_addresses(paths: &[String], problems: &mut Vec<Problem>) {
    let mut by_url: BTreeMap<String, &str> = BTreeMap::new();
    for path in paths {
        let url = page_url(path);
        if let Some(other) = by_url.get(&url) {
            problems.push(Problem::Other(format!(
                "error: {other} and {path} have the same address, {url}"
            )));
        } else {
            by_url.insert(url, path);
        }
    }
}

/// Reads a source file, but no more of it than it takes to see that it is too
/// large. The compiler reports that.
fn read(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        // The cut may be inside a character, which is not the real problem.
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to();
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("it is not UTF-8 (at byte {at})"),
        )
    })
}

/// Reports quote source text, which could contain terminal escape sequences.
fn printable(report: &str) -> String {
    report.replace(
        |c: char| c.is_control() && c != '\n' && c != '\t',
        "\u{fffd}",
    )
}

/// `1 page` or `2 pages`.
pub(crate) fn count(n: usize, what: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {what}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Site {
        root: PathBuf,
        builder: Builder,
    }

    impl Site {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/project-tests")
                .join(name);
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let site = Self {
                builder: Builder::new(root.clone(), None),
                root,
            };
            for (path, source) in files {
                site.write(path, source);
            }
            site
        }

        fn write(&self, path: &str, source: &str) {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }

        /// Builds after changing some files. Returns how many pages were
        /// compiled and checks that the result is the same as from scratch.
        fn build(&mut self, changed: &[&str]) -> Result<usize, String> {
            let changed: Vec<_> = changed.iter().map(|path| self.root.join(path)).collect();
            let project = self.builder.build(&changed, &mut Vec::new());
            let project = project.map_err(|problems| problems.to_string())?;
            let pages = |project: Project| -> Vec<_> {
                let pages = project.pages.into_iter();
                pages.map(|page| (page.url, page.html)).collect()
            };
            let compiled = project.compiled;
            let mut scratch = Builder::new(self.root.clone(), None);
            let expected = scratch.build(&[], &mut Vec::new()).ok().unwrap();
            assert_eq!(pages(project), pages(expected));
            Ok(compiled)
        }
    }

    const PAGE: &str = "@page\n  title: T\n";

    #[test]
    fn a_change_recompiles_only_the_pages_that_depend_on_it() {
        let a = format!("@use \"c/a.foil\" as A\n{PAGE}A\n");
        let b = format!("@use \"c/b.foil\" as B\n@data x from \"d/x.toml\"\n{PAGE}B\n\"{{x}}\"\n");
        let list =
            format!("@pages all from \"pages/blog\"\n{PAGE}@for p in all\n  \"{{p.title}}\"\n");
        let mut site = Site::new(
            "dependents",
            &[
                ("a.foil", &a),
                ("b.foil", &b),
                ("list.foil", &list),
                ("plain.foil", PAGE),
                ("c/a.foil", "@use \"c/shared.foil\" as S\nS\n"),
                ("c/b.foil", "@use \"c/shared.foil\" as S\nS\ni \"b\"\n"),
                ("c/shared.foil", "b \"1\"\n"),
                ("d/x.toml", "x = 1"),
                (
                    "pages/blog/one.md",
                    "+++\ntitle = \"One\"\nlayout = \"c/l.foil\"\n+++\n@",
                ),
                ("c/l.foil", "@slot\n@markdown \"t.md\"\n"),
                ("t.md", "t"),
            ],
        );
        assert_eq!(site.build(&[]), Ok(5));
        assert_eq!(site.build(&[]), Ok(0));
        for (path, source, compiled) in [
            ("c/a.foil", "b \"alone now\"\n", 1),
            ("c/shared.foil", "b \"2\"\n", 1),
            ("d/x.toml", "x = 22", 1),
            // The list shows the title of the post, not its text.
            ("t.md", "changed", 1),
            (
                "pages/blog/one.md",
                "+++\ntitle = \"Uno\"\nlayout = \"c/l.foil\"\n+++\n",
                2,
            ),
            ("pages/blog/two.md", "+++\ntitle = \"Two\"\n+++\n", 2),
            ("pages/blog/index.foil", PAGE, 1),
        ] {
            site.write(path, source);
            assert_eq!(site.build(&[path]), Ok(compiled), "{path}");
        }
        fs::remove_file(site.root.join("pages/blog/two.md")).unwrap();
        assert_eq!(site.build(&[]), Ok(1));
    }

    #[test]
    fn a_change_that_the_timestamp_hides_is_not_missed() {
        let mut site = Site::new("timestamp", &[("a.foil", PAGE), ("b.foil", PAGE)]);
        assert_eq!(site.build(&[]), Ok(2));
        // Nothing changed, but the event says so.
        assert_eq!(site.build(&["a.foil"]), Ok(1));
        // The watcher lost track, and names the whole directory.
        assert_eq!(site.build(&[""]), Ok(2));
    }

    #[test]
    fn errors_do_not_stay_after_a_fix() {
        let page = format!("@use \"c/a.foil\" as A\n{PAGE}A\n");
        let mut site = Site::new("errors", &[("a.foil", &page), ("b.foil", PAGE)]);
        assert!(
            site.build(&[])
                .unwrap_err()
                .contains("cannot read `c/a.foil`")
        );
        site.write("c/a.foil", "mian\n");
        assert!(
            site.build(&["c/a.foil"])
                .unwrap_err()
                .contains("unknown tag")
        );
        site.write("c/a.foil", "main\n");
        assert!(site.build(&["c/a.foil"]).is_ok());
        assert_eq!(site.build(&[]), Ok(0));
    }
}
