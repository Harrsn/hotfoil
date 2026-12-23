//! Collecting problems.

use hotfoil_syntax::{Diagnostic, MAX_DIAGNOSTICS, Span};

/// A problem in one of the files of a site.
#[derive(Clone, Debug)]
pub struct Problem {
    /// The path of the file, as it was added to the library.
    pub path: String,
    /// What is wrong, and where in that file.
    pub diagnostic: Diagnostic,
    /// The problem with its source line, ready to print.
    pub report: String,
}

impl Problem {
    pub(crate) fn new(path: &str, source: &str, diagnostic: Diagnostic) -> Self {
        Self {
            path: path.to_owned(),
            report: diagnostic.render(path, source),
            diagnostic,
        }
    }
}

/// The problems of one file, up to a limit.
#[derive(Default)]
pub(crate) struct Reporter {
    diagnostics: Vec<Diagnostic>,
    /// The last problem, once there are too many to keep going.
    stopped: Option<Diagnostic>,
}

impl Reporter {
    /// Continues from what the parser found.
    pub(crate) fn new(mut diagnostics: Vec<Diagnostic>) -> Self {
        let stopped = if diagnostics.len() > MAX_DIAGNOSTICS {
            diagnostics.pop()
        } else {
            None
        };
        Self {
            diagnostics,
            stopped,
        }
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

    /// Everything found, in source order.
    pub(crate) fn finish(mut self) -> Vec<Diagnostic> {
        self.diagnostics.sort_by_key(|d| d.span.start);
        self.diagnostics.extend(self.stopped);
        self.diagnostics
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
