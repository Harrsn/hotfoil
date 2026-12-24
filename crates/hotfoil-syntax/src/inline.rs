//! Quoted text and its inline forms: emphasis, strong, code and links.

use crate::ast::{NodeKind, Str};
use crate::parser::{FrameKind, Parser};

const TEXT_ESCAPES: &[u8] = b"\\\"*[]{}`";
const CODE_ESCAPES: &[u8] = b"\\\"`{}";

impl<'s> Parser<'s> {
    /// Parses a quoted string that ends the line, adding its contents to the
    /// innermost container. Reports at most one problem per string.
    pub(crate) fn string(&mut self) {
        let open = self.pos;
        if self.slice(open, self.end).starts_with("\"\"\"") {
            self.report(open, open + 3, "text cannot span lines")
                .help("put longer text in a `.md` file and include it with `@markdown`");
            return;
        }
        self.pos += 1;
        let outer = self.frames.len();
        let closed = self.inline(open, outer);
        self.frames.truncate(outer);
        if closed && self.pos < self.end {
            self.take_while(|b| matches!(b, b' ' | b'\t'));
            self.report(self.pos, self.end, "nothing can follow the text")
                .help("attributes go before the text; write a quote inside it as `\\\"`");
        }
    }

    /// Reads up to and including the closing quote. `outer` is the number of
    /// frames outside this string.
    fn inline(&mut self, open: usize, outer: usize) -> bool {
        let mut run = self.pos;
        loop {
            let Some(b) = self.peek() else {
                self.unclosed_string(open);
                return false;
            };
            match b {
                b'\\' => {
                    if !self.escape(TEXT_ESCAPES) {
                        return false;
                    }
                    continue;
                }
                b'{' => {
                    if !self.interpolation() {
                        return false;
                    }
                    continue;
                }
                b'"' | b'*' | b'`' | b'[' | b']' | b'}' => {}
                _ => {
                    self.pos += 1;
                    continue;
                }
            }
            if run < self.pos {
                let text = Str::quoted(self.slice(run, self.pos), run);
                self.push(NodeKind::Text(text), run, self.pos);
            }
            let ok = match b {
                b'"' => {
                    if self.frames.len() > outer {
                        self.unclosed_form();
                        return false;
                    }
                    self.pos += 1;
                    return true;
                }
                b'*' => self.stars(outer),
                b'`' => self.code(),
                b'[' => self.open_link(outer),
                b']' => self.close_link(outer),
                _ => {
                    self.unescaped_brace();
                    false
                }
            };
            if !ok {
                return false;
            }
            run = self.pos;
        }
    }

    /// Opens or closes emphasis or strong. Two stars mean strong, except where
    /// only closing emphasis makes sense, as in the end of `***both***`.
    fn stars(&mut self, outer: usize) -> bool {
        let double = self.slice(self.pos, self.end).starts_with("**");
        let innermost = self.innermost(outer);
        let strong_is_open = self.is_open(FrameKind::Strong, outer);
        let (form, len) = if double && !(innermost == Some(FrameKind::Emphasis) && strong_is_open) {
            (FrameKind::Strong, 2)
        } else {
            (FrameKind::Emphasis, 1)
        };
        if innermost == Some(form) {
            return self.close(len);
        }
        if self.is_open(form, outer) {
            // This would close a form around the innermost one.
            self.unclosed_form();
            return false;
        }
        let kind = if form == FrameKind::Strong {
            NodeKind::Strong
        } else {
            NodeKind::Emphasis
        };
        self.open(form, kind, self.pos, self.pos + len);
        self.pos += len;
        true
    }

    fn code(&mut self) -> bool {
        let open = self.pos;
        self.pos += 1;
        loop {
            match self.peek() {
                None | Some(b'"') => {
                    self.unclosed(open, "`");
                    return false;
                }
                Some(b'`') => break,
                Some(b'\\') => {
                    if !self.escape(CODE_ESCAPES) {
                        return false;
                    }
                }
                Some(b'{') => {
                    if !self.interpolation() {
                        return false;
                    }
                }
                Some(b'}') => {
                    self.unescaped_brace();
                    return false;
                }
                Some(_) => self.pos += 1,
            }
        }
        let text = self.slice(open + 1, self.pos);
        self.pos += 1;
        if text.is_empty() {
            self.report(open, self.pos, "empty inline code");
            return false;
        }
        self.push(NodeKind::Code(Str::quoted(text, open + 1)), open, self.pos);
        true
    }

    fn open_link(&mut self, outer: usize) -> bool {
        if self.is_open(FrameKind::Link, outer) {
            self.report(self.pos, self.pos + 1, "links cannot contain links")
                .help("for a literal bracket, write `\\[`");
            return false;
        }
        let url = Str::literal("", self.pos);
        let kind = NodeKind::Link { url };
        self.open(FrameKind::Link, kind, self.pos, self.pos + 1);
        self.pos += 1;
        true
    }

    /// Reads `](url)`.
    fn close_link(&mut self, outer: usize) -> bool {
        if self.innermost(outer) != Some(FrameKind::Link) {
            if self.is_open(FrameKind::Link, outer) {
                self.unclosed_form();
            } else {
                self.report(self.pos, self.pos + 1, "`]` without a matching `[`")
                    .help("for a literal bracket, write `\\]`");
            }
            return false;
        }
        let bracket = self.pos;
        self.pos += 1;
        if self.peek() != Some(b'(') {
            self.report(bracket, bracket + 1, "expected `(url)` right after `]`")
                .help("for literal brackets, write `\\[` and `\\]`");
            return false;
        }
        let open = self.pos;
        self.pos += 1;
        loop {
            self.take_while(|b| !matches!(b, b')' | b'"' | b' ' | b'\t' | b'\\' | b'{' | b'}'));
            if self.peek() != Some(b'{') {
                break;
            }
            if !self.interpolation() {
                return false;
            }
        }
        let url = self.slice(open + 1, self.pos);
        match self.peek() {
            Some(b')') if url.is_empty() => {
                self.report(open, self.pos + 1, "empty link URL");
                false
            }
            Some(b')') => {
                if let Some(id) = self.frames.last().and_then(|f| f.node)
                    && let Some(node) = self.node_mut(id)
                {
                    let url = Str::quoted(url, open + 1);
                    node.kind = NodeKind::Link { url };
                }
                self.close(1)
            }
            None | Some(b'"') => {
                self.unclosed(open, "(");
                false
            }
            Some(_) => {
                self.report_char("invalid character in a link URL")
                    .help("percent-encode it, for example `%20` for a space");
                false
            }
        }
    }

    /// Closes the innermost form, whose closing mark is the next `len` bytes.
    fn close(&mut self, len: usize) -> bool {
        self.pos += len;
        let end = self.pos;
        let Some(frame) = self.frames.pop() else {
            return false;
        };
        let Some(node) = frame.node.and_then(|id| self.node_mut(id)) else {
            return false;
        };
        node.span.end = end as u32;
        let start = node.span.start as usize;
        if frame.last_child.is_none() {
            let what = match frame.kind {
                FrameKind::Emphasis => "empty emphasis",
                FrameKind::Strong => "empty strong text",
                _ => "empty link label",
            };
            self.report(start, end, what)
                .help("escape a literal mark with a backslash");
            return false;
        }
        true
    }

    /// Reports the innermost open form.
    fn unclosed_form(&mut self) {
        let Some(frame) = self.frames.last().copied() else {
            return;
        };
        let Some(node) = frame.node.and_then(|id| self.node_mut(id)) else {
            return;
        };
        let start = node.span.start as usize;
        let mark = match frame.kind {
            FrameKind::Emphasis => "*",
            FrameKind::Strong => "**",
            _ => "[",
        };
        self.unclosed(start, mark);
    }

    fn unclosed(&mut self, start: usize, mark: &str) {
        let message = if mark == "`" {
            "unclosed inline code".to_owned()
        } else {
            format!("unclosed `{mark}`")
        };
        let report = self.report(start, start + mark.len(), message);
        match mark {
            "(" => report.help("end the link URL with `)`"),
            "**" => report.help("close it with `**`, or write `\\*\\*` for literal stars"),
            _ => report.help(format!(
                "close it, or write `\\{mark}` for the character itself"
            )),
        }
    }

    fn innermost(&self, outer: usize) -> Option<FrameKind> {
        self.frames.get(outer..)?.last().map(|f| f.kind)
    }

    fn is_open(&self, kind: FrameKind, outer: usize) -> bool {
        self.frames
            .get(outer..)
            .is_some_and(|open| open.iter().any(|f| f.kind == kind))
    }
}
