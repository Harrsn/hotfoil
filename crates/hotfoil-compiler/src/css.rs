//! Styles.
//!
//! The parser has already rejected CSS text that could leave its place in the
//! output, so what is left is joining the pieces, resolving `$name` and, for a
//! component, renaming its classes so that they cannot meet anyone else's.

use std::collections::HashSet;

use hotfoil_syntax::{Ast, Children, NodeKind, Span};

use crate::report::Reporter;

/// The CSS of one file.
#[derive(Default)]
pub(crate) struct Sheet<'s> {
    /// The entries of `@theme`: names and compiled values.
    pub(crate) theme: Vec<(&'s str, String)>,
    /// The rules of `@style global`, which are not scoped.
    pub(crate) globals: String,
    pub(crate) rules: String,
    /// Every `$name`, to be checked against the page's `@theme`.
    pub(crate) tokens: Vec<(&'s str, Span)>,
    /// The classes that the rules of a component name. Those are its own, and
    /// get its suffix. Any other class it uses belongs to the page.
    pub(crate) classes: HashSet<&'s str>,
}

/// What is added to the class names of a component, such as `-k3x9qa`.
pub(crate) struct Suffix(String);

impl Suffix {
    pub(crate) const NONE: Self = Self(String::new());

    /// Hashes the path rather than the contents, so that editing a component
    /// does not rename its classes in the browser's developer tools.
    pub(crate) fn for_path(path: &str) -> Self {
        // FNV-1a. It only has to spread out names, not resist anyone: whoever
        // could cause a collision can already edit the site.
        let mut hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, b| {
            (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        let mut suffix = String::from("-");
        for _ in 0..6 {
            let digit = (hash % 36) as u8;
            suffix.push(char::from(match digit {
                0..10 => b'0' + digit,
                _ => b'a' + digit - 10,
            }));
            hash /= 36;
        }
        Self(suffix)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn is_none(&self) -> bool {
        self.0.is_empty()
    }
}

/// Where a piece of CSS text is used, which decides what `$name` means there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Value,
    Theme,
    Prelude,
}

/// What encloses a rule, which decides what its selector needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Inside {
    /// Only at-rules, if anything.
    Nothing,
    /// A rule that already limits what this one can reach.
    Rule,
    /// `@keyframes`, where `from` and `50%` stand in place of selectors.
    Keyframes,
}

struct Writer<'a, 's> {
    ast: &'a Ast<'s>,
    suffix: &'a Suffix,
    report: &'a mut Reporter,
    sheet: Sheet<'s>,
    out: String,
}

impl<'s> Sheet<'s> {
    pub(crate) fn new(ast: &Ast<'s>, suffix: &Suffix, report: &mut Reporter) -> Self {
        let mut writer = Writer {
            ast,
            suffix,
            report,
            sheet: Self::default(),
            out: String::new(),
        };
        for token in &ast.theme {
            writer.text(token.value, token.span, Place::Theme);
            let value = std::mem::take(&mut writer.out);
            writer.sheet.theme.push((token.name, value));
        }
        let unscoped = Suffix::NONE;
        writer.suffix = &unscoped;
        writer.rules(ast.global_style(), Inside::Nothing);
        writer.sheet.globals = std::mem::take(&mut writer.out);
        writer.suffix = suffix;
        writer.rules(ast.style(), Inside::Nothing);
        writer.sheet.rules = writer.out;
        writer.sheet
    }
}

impl<'a, 's> Writer<'a, 's> {
    /// Recursion is bounded: the parser limits how deep rules nest.
    fn rules(&mut self, nodes: Children<'a, 's>, inside: Inside) {
        let mut after_declaration = false;
        for node in nodes {
            if self.report.is_stopped() {
                return;
            }
            if after_declaration {
                self.out.push(';');
            }
            after_declaration = false;
            match node.kind {
                NodeKind::Rule { prelude } => {
                    let inside = self.prelude(prelude, node.span, inside);
                    self.out.push('{');
                    self.rules(self.ast.children(node), inside);
                    self.out.push('}');
                }
                NodeKind::Declaration { property, value } => {
                    self.out.push_str(property);
                    self.out.push(':');
                    self.text(value, node.span, Place::Value);
                    after_declaration = true;
                }
                // The rest appear only in the body.
                _ => {}
            }
        }
    }

    /// Appends a selector or at-rule. Returns what its block is inside.
    fn prelude(&mut self, prelude: &'s str, span: Span, inside: Inside) -> Inside {
        let start = self.out.len();
        self.text(prelude, span, Place::Prelude);
        let at_rule = prelude
            .strip_prefix('@')
            .map(|rest| rest.split([' ', '(']).next().unwrap_or(rest));
        let inner = match at_rule {
            Some(name) if name.ends_with("keyframes") => Inside::Keyframes,
            Some(_) => inside,
            None => Inside::Rule,
        };
        let has_classes = at_rule.is_none_or(|name| name == "scope");
        if !self.suffix.is_none() && has_classes && inside != Inside::Keyframes {
            self.out.truncate(start);
            let needs_class = at_rule.is_none() && inside == Inside::Nothing;
            self.scoped(prelude, span.start, needs_class);
        }
        inner
    }

    /// Appends selectors with the suffix after every class name.
    fn scoped(&mut self, text: &'s str, base: u32, needs_class: bool) {
        let bytes = text.as_bytes();
        let mut from = 0;
        let mut i = 0;
        let mut depth = 0_usize;
        // The selector since the last comma: where it starts, and whether it
        // has a class that every match must have. One inside brackets does not
        // count, because `:not(.a)` matches everything else on the page.
        let mut start = 0;
        let mut has_class = false;
        loop {
            let b = bytes.get(i).copied();
            if b.is_none() || (b == Some(b',') && depth == 0) {
                let selector = &text[start..i];
                if needs_class && !has_class {
                    let trimmed = selector.trim_start();
                    let at = base + (start + selector.len() - trimmed.len()) as u32;
                    self.report
                        .report(
                            Span::new(at, base + i as u32),
                            "a component's selector needs a class outside any brackets",
                        )
                        .help(
                            "otherwise it reaches the rest of the page; write `.card a`, not `a`",
                        );
                }
                start = i + 1;
                has_class = false;
            }
            let Some(b) = b else {
                break;
            };
            i += 1;
            match b {
                b'\\' => i += 1,
                b'"' | b'\'' => i = after_string(bytes, i, b),
                b'/' if bytes.get(i) == Some(&b'*') => i = after_comment(text, i),
                // `[href$=".pdf"]` has no classes, and neither has `[a=b.c]`.
                b'[' => {
                    while bytes.get(i).is_some_and(|b| *b != b']') {
                        i = match bytes[i] {
                            q @ (b'"' | b'\'') => after_string(bytes, i + 1, q),
                            b'\\' => i + 2,
                            _ => i + 1,
                        };
                    }
                }
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'.' => {
                    let end = name_end(bytes, i);
                    // `text` was split at ASCII characters only.
                    let name = text.get(i..end).unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    self.sheet.classes.insert(name);
                    has_class |= depth == 0;
                    self.out.push_str(&text[from..end]);
                    self.out.push_str(&self.suffix.0);
                    from = end;
                    i = end;
                }
                _ => {}
            }
        }
        self.out.push_str(&text[from..]);
    }

    /// Appends CSS, turning each `$name` outside strings and comments into
    /// `var(--name)`. `text` is the end of `span`.
    fn text(&mut self, text: &'s str, span: Span, place: Place) {
        let bytes = text.as_bytes();
        let base = span.end as usize - text.len();
        let mut from = 0;
        let mut i = 0;
        while let Some(&b) = bytes.get(i) {
            i += 1;
            match b {
                b'\\' => i += 1,
                b'"' | b'\'' => i = after_string(bytes, i, b),
                b'/' if bytes.get(i) == Some(&b'*') => i = after_comment(text, i),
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

    fn token(&mut self, name: &'s str, at: Span, place: Place) {
        if place == Place::Prelude {
            self.report
                .report(at, format!("`${name}` works only in values"))
                .help("browsers do not read custom properties in selectors or at-rules");
        } else if name.is_empty() {
            self.report
                .report(at, "expected a theme name after `$`")
                .help("for a literal `$`, put the text in a CSS string");
        } else if place == Place::Theme {
            self.report
                .report(at, format!("`${name}` cannot be used inside `@theme`"))
                .help(format!("write `var(--{name})`"));
        } else {
            self.sheet.tokens.push((name, at));
        }
        self.out.push_str("var(--");
        self.out.push_str(name);
        self.out.push(')');
    }
}

/// The index after a string whose opening quote is before `i`.
fn after_string(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while let Some(&b) = bytes.get(i) {
        i += 1;
        if b == b'\\' {
            i += 1;
        } else if b == quote {
            break;
        }
    }
    i
}

/// The index after a comment whose `*` is at `i`.
fn after_comment(text: &str, i: usize) -> usize {
    let comment = text.get(i + 1..).unwrap_or_default();
    comment.find("*/").map_or(text.len(), |n| i + n + 3)
}

/// The end of the CSS name that starts at `i`, or `i` if none does.
fn name_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while let Some(&b) = bytes.get(i) {
        let is_name = b.is_ascii_alphabetic()
            || matches!(b, b'_' | b'-')
            || !b.is_ascii()
            || (i > start && b.is_ascii_digit());
        if b == b'\\' {
            // The escaped character may be several bytes; the rest of them are
            // not ASCII, so they count as part of the name.
            i += 2;
        } else if is_name {
            i += 1;
        } else {
            break;
        }
    }
    i.min(bytes.len())
}
