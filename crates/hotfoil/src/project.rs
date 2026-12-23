//! Reading a site's directory and compiling its pages.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use hotfoil_compiler::Library;
use hotfoil_server::{PublicFile, public_files};
use hotfoil_syntax::{MAX_DEPTH, MAX_SOURCE_BYTES};

/// The directory whose files are published unchanged.
pub(crate) const PUBLIC: &str = "public";

/// Everything a site publishes.
pub(crate) struct Project {
    pub(crate) pages: Vec<Page>,
    pub(crate) files: Vec<PublicFile>,
}

/// A compiled page.
pub(crate) struct Page {
    /// `/` or `/about`.
    pub(crate) url: String,
    /// `index.html` or `about/index.html`.
    pub(crate) output: String,
    pub(crate) html: String,
}

impl Project {
    /// Compiles every `.foil` file directly in `root`, with the components they
    /// use, and lists `public/`. The error is a report of every problem, ready
    /// to print. `root` has to be a real path, with no symlinks in it.
    ///
    /// Adds the path of every component it looked for to `components`, found or
    /// not, because each of them appearing or changing can change the result.
    pub(crate) fn load(root: &Path, components: &mut Vec<PathBuf>) -> Result<Self, String> {
        let mut problems = Vec::new();
        let mut sources = Vec::new();
        for name in page_names(root)? {
            match page_source(root, &name) {
                Ok(source) => sources.push((name, source)),
                Err(problem) => problems.push(problem),
            }
        }
        if sources.is_empty() && problems.is_empty() {
            problems.push(format!("error: no .foil files in {}", root.display()));
        }
        let mut library = Library::default();
        for (name, source) in &sources {
            library.add_page(name, source);
        }
        let pages = compile(root, library, components, &mut problems, MAX_DEPTH);

        let files = public_files(&root.join(PUBLIC)).unwrap_or_else(|error| {
            problems.push(format!("error: {error}"));
            Vec::new()
        });
        for page in &pages {
            let output = format!("/{}", page.output);
            for file in files
                .iter()
                .filter(|f| f.url == page.url || f.url == output)
            {
                problems.push(format!(
                    "error: {PUBLIC}{} and the page {} have the same address",
                    file.url, page.url
                ));
            }
        }
        if problems.is_empty() {
            Ok(Self { pages, files })
        } else {
            Err(printable(&problems.join("\n\n")))
        }
    }
}

/// Reads the components that `library` still needs, then those that they need,
/// and compiles the pages once there are none left.
///
/// This is recursive because the library borrows the sources: each call keeps
/// the ones it read alive for the calls below it. A page cannot nest deeper than
/// `MAX_DEPTH`, so a longer chain could not compile anyway.
fn compile(
    root: &Path,
    library: Library<'_>,
    components: &mut Vec<PathBuf>,
    problems: &mut Vec<String>,
    levels_left: usize,
) -> Vec<Page> {
    let missing = library.missing();
    if missing.is_empty() {
        return finish(library, problems);
    }
    if levels_left == 0 {
        problems.push(format!(
            "error: components use each other more than {MAX_DEPTH} levels deep, at {}",
            missing.join(", ")
        ));
        return Vec::new();
    }
    let read: Vec<_> = missing
        .into_iter()
        .map(|path| (path, read_component(root, path)))
        .collect();
    components.extend(read.iter().map(|(path, _)| root.join(path)));
    // From here on the library borrows from `read` as well.
    let mut library: Library<'_> = library;
    for (path, source) in &read {
        match source {
            Ok(source) => library.add_component(path, source),
            Err(error) => library.add_unreadable(path, error.to_string()),
        }
    }
    compile(root, library, components, problems, levels_left - 1)
}

fn finish(library: Library<'_>, problems: &mut Vec<String>) -> Vec<Page> {
    let site = match library.finish() {
        Ok(site) => site,
        Err(found) => {
            problems.extend(found.into_iter().map(|p| p.report));
            return Vec::new();
        }
    };
    let mut pages = Vec::new();
    for (name, result) in site.pages() {
        match result {
            Ok(page) => pages.push(Page::new(name, page.html)),
            Err(found) => problems.extend(found.into_iter().map(|p| p.report)),
        }
    }
    pages
}

/// Reads a component. The parser allows no `..` in `path`, and this makes sure
/// that no symlink leads out of the site either.
fn read_component(root: &Path, path: &str) -> io::Result<String> {
    let file = root.join(path).canonicalize()?;
    if !file.starts_with(root) {
        return Err(io::Error::other(
            "it is a link to outside the site directory",
        ));
    }
    read(&file)
}

impl Page {
    fn new(name: &str, html: String) -> Self {
        let stem = name.strip_suffix(".foil").unwrap_or(name);
        let (url, output) = if stem == "index" {
            ("/".to_owned(), "index.html".to_owned())
        } else {
            (format!("/{stem}"), format!("{stem}/index.html"))
        };
        Self { url, output, html }
    }
}

/// The names of the `.foil` files directly in `dir`, sorted.
fn page_names(dir: &Path) -> Result<Vec<String>, String> {
    let failed = |error: io::Error| format!("error: cannot read {}: {error}", dir.display());
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        // A name that is not UTF-8 becomes one that `page_source` rejects.
        let name = entry
            .map_err(failed)?
            .file_name()
            .to_string_lossy()
            .into_owned();
        // Hidden files include the temporary ones that editors make.
        if name.ends_with(".foil") && !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn page_source(root: &Path, name: &str) -> Result<String, String> {
    let stem = name.strip_suffix(".foil").unwrap_or(name);
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!(
            "{name}: error: page names can use only letters, digits, `-`, `_` and `.`"
        ));
    }
    read(&root.join(name)).map_err(|error| format!("{name}: error: {error}"))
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
            format!("source is not UTF-8 (at byte {at})"),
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
