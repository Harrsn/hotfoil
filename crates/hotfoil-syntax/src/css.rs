//! Lines of `@style`, and the checks that keep CSS text inside its place.
//!
//! Selectors and values are written to the page unchanged, so anything that
//! could end the declaration, the block or the `<style>` element is an error.

use crate::ast::NodeKind;
use crate::parser::{FrameKind, Line, MAX_DEPTH, Parser, is_name_byte};

impl<'s> Parser<'s> {
    /// A line with an indented block opens a rule. Any other is a declaration.
    pub(crate) fn style_line(&mut self, line: &Line) -> bool {
        let (start, end) = (line.content, line.end);
        if !self.check_css(start) {
            return false;
        }
        if self.has_block(line) {
            if line.width / 2 > MAX_DEPTH {
                self.report(
                    start,
                    end,
                    format!("style rules can nest at most {MAX_DEPTH} deep"),
                );
                return false;
            }
            let prelude = self.slice(start, end);
            self.open(FrameKind::Rule, NodeKind::Rule { prelude }, start, end);
            return true;
        }

        if matches!(
            self.frames.last().map(|f| f.kind),
            Some(FrameKind::Style | FrameKind::GlobalStyle)
        ) {
            self.report(start, end, "expected a rule with an indented block")
                .help("declarations go inside a rule, indented below its selector");
            return true;
        }
        let Some((property, value)) = self.key_value() else {
            return true;
        };
        let name_end = start + property.len();
        let valid = property.bytes().all(is_name_byte)
            && property.starts_with(|c: char| !c.is_ascii_digit());
        if !valid {
            self.report(
                start,
                name_end,
                format!("invalid property name `{property}`"),
            )
            .help("if this is a selector, indent its declarations below it");
        } else if value.is_empty() {
            self.report(start, name_end, format!("`{property}` needs a value"));
        } else {
            self.push(NodeKind::Declaration { property, value }, start, end);
        }
        true
    }

    /// Checks the CSS from `start` to the end of the line.
    pub(crate) fn check_css(&mut self, start: usize) -> bool {
        let text = self.slice(start, self.end);
        if let Some(i) = text.find("</") {
            self.report(start + i, start + i + 2, "`</` is not allowed in CSS")
                .help("it could end the `<style>` element; in a string, write `<\\/`");
            return false;
        }
        let bytes = text.as_bytes();
        let mut quote: Option<(usize, u8)> = None;
        // The outermost open bracket, and how many are open.
        let mut bracket = 0;
        let mut brackets = 0_usize;
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            let at = start + i;
            i += 1;
            if b == b'\\' {
                if i == bytes.len() {
                    self.report(at, at + 1, "a CSS line cannot end with a backslash");
                    return false;
                }
                i += 1;
                continue;
            }
            if let Some((_, q)) = quote {
                if b == q {
                    quote = None;
                }
                continue;
            }
            match b {
                b'"' | b'\'' => quote = Some((at, b)),
                b'/' if bytes.get(i) == Some(&b'*') => {
                    let Some(len) = text.get(i + 1..).and_then(|t| t.find("*/")) else {
                        self.report(at, at + 2, "unclosed CSS comment")
                            .help("for a comment on its own line, use `//`");
                        return false;
                    };
                    i += len + 3;
                }
                b'{' | b'}' => {
                    self.report(at, at + 1, "braces are not used in CSS here")
                        .help("indent the block by two spaces instead");
                    return false;
                }
                b';' => {
                    self.report(at, at + 1, "semicolons are not used in CSS here")
                        .help(
                            "put each declaration on its own line, and quote URLs that contain `;`",
                        );
                    return false;
                }
                b'(' | b'[' => {
                    if brackets == 0 {
                        bracket = at;
                    }
                    brackets += 1;
                }
                b')' | b']' => {
                    if brackets == 0 {
                        self.report(at, at + 1, format!("unmatched `{}` in CSS", char::from(b)));
                        return false;
                    }
                    brackets -= 1;
                }
                _ => {}
            }
        }
        if let Some((at, _)) = quote {
            self.report(at, at + 1, "unclosed CSS string");
            return false;
        }
        if brackets > 0 {
            self.report(bracket, bracket + 1, "unclosed bracket in CSS");
            return false;
        }
        true
    }
}
