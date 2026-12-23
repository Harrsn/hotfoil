//! The `<style>` element.
//!
//! The parser has already rejected CSS text that could leave its place in the
//! output, so what is left is joining the pieces and resolving `$name`.

use hotfoil_syntax::{Children, NodeKind, Span};

use crate::emit::Emitter;

/// Where a piece of CSS text is used, which decides what `$name` means there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Value,
    Theme,
    Prelude,
}

impl<'a, 's> Emitter<'a, 's> {
    pub(crate) fn styles(&mut self) {
        let ast = self.ast;
        if ast.theme.is_empty() && ast.style().next().is_none() {
            return;
        }
        self.out.push_str("<style>");
        let mut open = ":root{--";
        for token in &ast.theme {
            self.out.push_str(open);
            self.out.push_str(token.name);
            self.out.push(':');
            self.css_text(token.value, token.span, Place::Theme);
            open = ";--";
        }
        if !ast.theme.is_empty() {
            self.out.push('}');
        }
        self.rules(ast.style());
        self.out.push_str("</style>");
    }

    /// Recursion is bounded: the parser limits how deep rules nest.
    fn rules(&mut self, nodes: Children<'a, 's>) {
        let mut after_declaration = false;
        for node in nodes {
            if self.is_stopped() {
                return;
            }
            if after_declaration {
                self.out.push(';');
            }
            after_declaration = false;
            match node.kind {
                NodeKind::Rule { prelude } => {
                    self.css_text(prelude, node.span, Place::Prelude);
                    self.out.push('{');
                    self.rules(self.ast.children(node));
                    self.out.push('}');
                }
                NodeKind::Declaration { property, value } => {
                    self.out.push_str(property);
                    self.out.push(':');
                    self.css_text(value, node.span, Place::Value);
                    after_declaration = true;
                }
                // The rest appear only in the body.
                _ => {}
            }
        }
    }

    /// Appends CSS, turning each `$name` outside strings and comments into
    /// `var(--name)`. `text` is the end of `span`.
    fn css_text(&mut self, text: &str, span: Span, place: Place) {
        let bytes = text.as_bytes();
        let base = span.end as usize - text.len();
        let mut from = 0;
        let mut quote = None;
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            i += 1;
            match b {
                b'\\' => i += 1,
                _ if quote.is_some() => {
                    if quote == Some(b) {
                        quote = None;
                    }
                }
                b'"' | b'\'' => quote = Some(b),
                b'/' if bytes.get(i) == Some(&b'*') => {
                    let comment = text.get(i + 1..).unwrap_or_default();
                    i += comment.find("*/").map_or(comment.len(), |n| n + 3);
                }
                b'$' => {
                    let rest = text.get(i..).unwrap_or_default();
                    let len = rest
                        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                        .unwrap_or(rest.len());
                    let name = &rest[..len];
                    // `[href$=".pdf"]` is ordinary CSS.
                    if place == Place::Prelude && name.is_empty() {
                        continue;
                    }
                    let start = base + i - 1;
                    let at = Span::new(start as u32, (start + 1 + len) as u32);
                    self.out.push_str(&text[from..i - 1]);
                    self.token(name, at, place);
                    i += len;
                    from = i;
                }
                _ => {}
            }
        }
        self.out.push_str(&text[from..]);
    }

    fn token(&mut self, name: &str, at: Span, place: Place) {
        if place == Place::Prelude {
            self.report(at, format!("`${name}` works only in values"))
                .help("browsers do not read custom properties in selectors or at-rules");
        } else if name.is_empty() {
            self.report(at, "expected a theme name after `$`")
                .help("for a literal `$`, put the text in a CSS string");
        } else if place == Place::Theme {
            self.report(at, format!("`${name}` cannot be used inside `@theme`"))
                .help(format!("write `var(--{name})`"));
        } else if !self.tokens.contains(name) && self.parsed {
            self.report(at, format!("`@theme` does not define `{name}`"))
                .help(format!("add `{name}: …` to `@theme`"));
        }
        self.out.push_str("var(--");
        self.out.push_str(name);
        self.out.push(')');
    }
}
