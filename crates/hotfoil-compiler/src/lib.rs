//! Lowers a parsed `.foil` file to optimized HTML and CSS.
//!
//! The compiler is a pure function of its inputs: no I/O, clocks or globals.
//! That is what makes output cacheable and builds safe to run in parallel.
//! The Phase 1 contract is pinned by the golden files in `tests/fixtures`.
