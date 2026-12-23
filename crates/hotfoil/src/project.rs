//! Reading a site's directory and compiling its pages.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use hotfoil_compiler::compile;
use hotfoil_server::{PublicFile, public_files};
use hotfoil_syntax::MAX_SOURCE_BYTES;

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
    /// Compiles every `.foil` file directly in `dir` and lists `public/`.
    /// The error is a report of every problem, ready to print.
    pub(crate) fn load(dir: &Path) -> Result<Self, String> {
        let mut problems = Vec::new();
        let mut pages = Vec::new();
        for name in sources(dir)? {
            match page(dir, &name) {
                Ok(page) => pages.push(page),
                Err(problem) => problems.push(problem),
            }
        }
        if pages.is_empty() && problems.is_empty() {
            problems.push(format!("error: no .foil files in {}", dir.display()));
        }
        let files = public_files(&dir.join(PUBLIC)).unwrap_or_else(|error| {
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

/// The names of the `.foil` files directly in `dir`, sorted.
fn sources(dir: &Path) -> Result<Vec<String>, String> {
    let failed = |error: io::Error| format!("error: cannot read {}: {error}", dir.display());
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        // A name that is not UTF-8 becomes one that `page` rejects.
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

fn page(dir: &Path, name: &str) -> Result<Page, String> {
    let stem = name.strip_suffix(".foil").unwrap_or(name);
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!(
            "{name}: error: page names can use only letters, digits, `-`, `_` and `.`"
        ));
    }
    let source = read(&dir.join(name)).map_err(|error| format!("{name}: error: {error}"))?;
    let page = compile(&source).map_err(|problems| {
        let rendered: Vec<_> = problems.iter().map(|p| p.render(name, &source)).collect();
        rendered.join("\n\n")
    })?;
    let (url, output) = if stem == "index" {
        ("/".to_owned(), "index.html".to_owned())
    } else {
        (format!("/{stem}"), format!("{stem}/index.html"))
    };
    Ok(Page {
        url,
        output,
        html: page.html,
    })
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
