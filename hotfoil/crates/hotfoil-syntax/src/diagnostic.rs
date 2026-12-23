use crate::Span;

/// A problem found in source, with an optional suggestion for fixing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Where the problem is.
    pub span: Span,
    /// What is wrong, in one sentence.
    pub message: String,
    /// How to fix it, when we know.
    pub help: Option<String>,
}

impl Diagnostic {
    /// Creates a diagnostic without help text.
    #[must_use]
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            help: None,
        }
    }

    /// Adds a suggested fix.
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Renders `path:line:col: error: message`, the source line and a caret.
    #[must_use]
    pub fn render(&self, path: &str, source: &str) -> String {
        let pos = self.span.line_col(source);
        let text = source.lines().nth(pos.line as usize - 1).unwrap_or("");
        let caret = pos.col as usize;
        let mut out = format!(
            "{path}:{}:{}: error: {}\n  | {text}\n  | {:>caret$}",
            pos.line, pos.col, self.message, '^'
        );
        if let Some(help) = &self.help {
            out.push_str("\n  = help: ");
            out.push_str(help);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_location_source_and_help() {
        let src = "main\n\tp \"x\"\n";
        let d = Diagnostic::new(Span::new(5, 6), "tabs cannot be used for indentation")
            .with_help("use two spaces per level");
        assert_eq!(
            d.render("index.foil", src),
            "index.foil:2:1: error: tabs cannot be used for indentation\n  | \tp \"x\"\n  | ^\n  = help: use two spaces per level"
        );
    }
}
