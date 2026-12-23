//! Lexer, parser, AST and diagnostics for `.foil` source.
//!
//! This crate does no I/O and knows nothing about HTML. The grammar lives in
//! `docs/LANGUAGE.md`; the parser lands in Phase 1.

mod diagnostic;
mod span;

pub use diagnostic::Diagnostic;
pub use span::{LineCol, Span};
