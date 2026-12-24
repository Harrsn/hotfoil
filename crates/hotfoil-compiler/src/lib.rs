//! Lowers parsed `.foil` files to optimized HTML and CSS.
//!
//! The compiler is a pure function of its inputs: no I/O, clocks or globals.
//! That is what makes output cacheable and builds safe to run in parallel.
//! Whoever calls it reads the files: add the pages to a [`Library`], then keep
//! adding what [`Library::missing`] asks for.
//!
//! Each file is parsed and checked once, however many pages use it. Writing a
//! page is a second walk that starts from files known to be correct.

mod assets;
mod check;
mod css;
mod data;
mod escape;
mod html;
mod library;
mod markdown;
mod report;

use hotfoil_syntax::Diagnostic;

pub use assets::{Assets, Image};
pub use library::{Dependencies, Library, Site};
pub use report::Problem;

/// The most HTML that one page can expand to. Components that call each other
/// twice double the output at every level, so a small source can ask for more
/// than any machine has.
pub const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// A compiled page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The complete HTML document, styles included.
    pub html: String,
    /// The addresses of its images and fonts, as they are in [`Assets`]. The
    /// page has to be compiled again when one of them changes.
    pub assets: Vec<String>,
}

/// The address of a page, from its path in the site directory.
///
/// Pages are `.foil` files directly in the site directory, and `.foil` and
/// `.md` files anywhere in `pages/`. An `index` stands for its directory.
#[must_use]
pub fn page_url(path: &str) -> String {
    let path = path.strip_prefix("pages/").unwrap_or(path);
    let stem = path
        .strip_suffix(".foil")
        .or_else(|| path.strip_suffix(".md"))
        .unwrap_or(path);
    let stem = match stem.strip_suffix("index") {
        Some("") => "",
        Some(directory) => directory.strip_suffix('/').unwrap_or(stem),
        None => stem,
    };
    format!("/{stem}")
}

/// Compiles one page that uses no other files.
///
/// # Errors
///
/// Returns every problem found, in source order. After
/// [`hotfoil_syntax::MAX_DIAGNOSTICS`] a last "too many errors" is added.
pub fn compile(source: &str) -> Result<Page, Vec<Diagnostic>> {
    let mut library = Library::default();
    library.add_page("page.foil", source);
    library
        .finish()
        .and_then(|site| {
            site.pages()
                .map(|(_, page)| page)
                .collect::<Result<Vec<_>, _>>()
        })
        .map(|mut pages| {
            // There is exactly one.
            pages.pop().unwrap_or(Page {
                html: String::new(),
                assets: Vec::new(),
            })
        })
        .map_err(|problems| problems.into_iter().map(|p| p.diagnostic).collect())
}

#[cfg(test)]
mod tests {
    use super::page_url;

    #[test]
    fn page_urls() {
        for (path, url) in [
            ("index.foil", "/"),
            ("about.foil", "/about"),
            ("pages/index.md", "/"),
            ("pages/blog/index.foil", "/blog"),
            ("pages/blog/first.md", "/blog/first"),
            ("pages/blog/v1.2.md", "/blog/v1.2"),
            ("pages/reindex.md", "/reindex"),
        ] {
            assert_eq!(page_url(path), url);
        }
    }
}
