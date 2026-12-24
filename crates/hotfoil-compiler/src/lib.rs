//! Lowers parsed `.foil` files to optimized HTML and CSS.
//!
//! The compiler is a pure function of its inputs: no I/O, clocks or globals.
//! That is what makes output cacheable and builds safe to run in parallel.
//! Whoever calls it reads the files: add the pages to a [`Library`], then keep
//! adding what [`Library::missing`] asks for.
//!
//! Each file is parsed and checked once, however many pages use it. Writing a
//! page is a second walk that starts from files known to be correct.

mod check;
mod css;
mod data;
mod html;
mod library;
mod report;

use hotfoil_syntax::Diagnostic;

pub use library::{Library, Site};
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
}

/// Compiles one page that uses no components or data files.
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
        .map(|pages| Page {
            html: pages.into_iter().map(|page| page.html).collect(),
        })
        .map_err(|problems| problems.into_iter().map(|p| p.diagnostic).collect())
}
