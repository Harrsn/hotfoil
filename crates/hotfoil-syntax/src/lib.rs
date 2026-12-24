//! Lexer, parser, AST and diagnostics for `.foil` source.
//!
//! This crate does no I/O. The grammar lives in `docs/LANGUAGE.md`. Of HTML it
//! knows only the element names, so that it can catch misspelled tags.

mod ast;
mod css;
mod diagnostic;
mod inline;
mod parser;
mod span;
mod tags;

pub use ast::{
    Ast, Attr, Call, Children, Data, Element, Font, Listing, Node, NodeKind, Page, Part, Parts,
    Prop, PropType, Str, ThemeToken, Use,
};
pub use diagnostic::Diagnostic;
pub use parser::{
    MAX_DEPTH, MAX_DIAGNOSTICS, MAX_SOURCE_BYTES, ParseResult, is_source_path, parse,
};
pub use span::{LineCol, Span};
pub use tags::{closest, elements, is_element};
