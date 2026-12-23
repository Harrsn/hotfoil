//! Lowers a parsed `.foil` file to optimized HTML and CSS.
//!
//! The compiler is a pure function of its inputs: no I/O, clocks or globals.
//! That is what makes output cacheable and builds safe to run in parallel.
//! The Phase 1 contract is pinned by the golden files in `tests/fixtures`.

mod css;
mod emit;
mod html;

use hotfoil_syntax::Diagnostic;

/// A compiled page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The complete HTML document, styles included.
    pub html: String,
}

/// Compiles one `.foil` source file.
///
/// # Errors
///
/// Returns every problem found, in source order. After
/// [`hotfoil_syntax::MAX_DIAGNOSTICS`] a last "too many errors" is added.
pub fn compile(source: &str) -> Result<Page, Vec<Diagnostic>> {
    emit::compile(source)
}
