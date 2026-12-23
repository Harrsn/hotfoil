//! The walk over the tree: one pass, one output buffer.

use std::collections::HashSet;

use hotfoil_syntax::{Ast, Diagnostic, MAX_DIAGNOSTICS, Span, parse};

use crate::Page;

pub(crate) struct Emitter<'a, 's> {
    pub(crate) ast: &'a Ast<'s>,
    pub(crate) out: String,
    pub(crate) tokens: HashSet<&'s str>,
    /// Whether the source parsed cleanly. If not, something that looks missing
    /// may only be unreadable, so reporting it would be noise.
    pub(crate) parsed: bool,
    diagnostics: Vec<Diagnostic>,
    /// The last problem, once there are too many to keep going.
    stopped: Option<Diagnostic>,
}

pub(crate) fn compile(source: &str) -> Result<Page, Vec<Diagnostic>> {
    let result = parse(source);
    if result.diagnostics.len() > MAX_DIAGNOSTICS {
        return Err(result.diagnostics);
    }
    let mut emitter = Emitter {
        ast: &result.ast,
        // Tags and escapes add to the source, indentation is dropped.
        out: String::with_capacity(source.len() + source.len() / 2 + 256),
        tokens: result.ast.theme.iter().map(|t| t.name).collect(),
        parsed: result.diagnostics.is_empty(),
        diagnostics: result.diagnostics,
        stopped: None,
    };
    emitter.document();
    emitter.finish()
}

impl Emitter<'_, '_> {
    fn document(&mut self) {
        let page = self.ast.page;
        if page.is_none() && self.parsed {
            self.report(Span::new(0, 0), "the file has no `@page`")
                .help("add `@page` with `title: …` indented below it");
        }
        self.out.push_str("<!doctype html><html lang=\"");
        self.attribute_text(page.and_then(|p| p.lang).unwrap_or("en"));
        self.out.push_str(
            "\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>",
        );
        self.text(page.and_then(|p| p.title).unwrap_or_default());
        self.out.push_str("</title>");
        if let Some(description) = page.and_then(|p| p.description) {
            self.out.push_str("<meta name=\"description\" content=\"");
            self.attribute_text(description);
            self.out.push_str("\">");
        }
        self.styles();
        self.out.push_str("</head><body>");
        self.body(self.ast.body());
        self.out.push_str("</body></html>");
    }

    fn finish(mut self) -> Result<Page, Vec<Diagnostic>> {
        if self.diagnostics.is_empty() {
            return Ok(Page { html: self.out });
        }
        // The parser's problems come first in the list, not in the source.
        self.diagnostics.sort_by_key(|d| d.span.start);
        self.diagnostics.extend(self.stopped);
        Err(self.diagnostics)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.is_some()
    }

    pub(crate) fn report(&mut self, span: Span, message: impl Into<String>) -> Report<'_> {
        if self.is_stopped() {
            return Report(None);
        }
        if self.diagnostics.len() == MAX_DIAGNOSTICS {
            self.stopped = Some(Diagnostic::new(
                span,
                format!("too many errors, stopped after {MAX_DIAGNOSTICS}"),
            ));
            return Report(None);
        }
        self.diagnostics.push(Diagnostic::new(span, message));
        Report(self.diagnostics.last_mut())
    }

    // Escaping happens in these two functions, plus the checks in `css.rs`.

    /// Appends text between tags.
    pub(crate) fn text(&mut self, text: &str) {
        self.escaped(text, |b| match b {
            b'&' => Some("&amp;"),
            b'<' => Some("&lt;"),
            _ => None,
        });
    }

    /// Appends text inside a double-quoted attribute value.
    pub(crate) fn attribute_text(&mut self, text: &str) {
        self.escaped(text, |b| match b {
            b'&' => Some("&amp;"),
            b'<' => Some("&lt;"),
            b'"' => Some("&quot;"),
            _ => None,
        });
    }

    fn escaped(&mut self, text: &str, escape: impl Fn(u8) -> Option<&'static str>) {
        let mut from = 0;
        for (i, b) in text.bytes().enumerate() {
            if let Some(replacement) = escape(b) {
                self.out.push_str(&text[from..i]);
                self.out.push_str(replacement);
                from = i + 1;
            }
        }
        self.out.push_str(&text[from..]);
    }
}

/// A recorded problem, for attaching help. Empty once reporting has stopped.
pub(crate) struct Report<'a>(Option<&'a mut Diagnostic>);

impl Report<'_> {
    pub(crate) fn help(self, help: impl Into<String>) {
        if let Some(diagnostic) = self.0 {
            diagnostic.help = Some(help.into());
        }
    }
}
