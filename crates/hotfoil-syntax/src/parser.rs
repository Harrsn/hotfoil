//! The line-level parser: indentation, directives, elements and attributes.
//! Quoted text is in `inline.rs`, style and theme lines in `css.rs`.

use crate::ast::{
    Ast, Attr, Call, Data, Element, Font, Listing, Node, NodeId, NodeKind, Page, Prop, PropType,
    Str, ThemeToken, Use,
};
use crate::{Diagnostic, Span, tags};

/// The largest source file accepted, in bytes.
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

/// How deep elements, and separately style rules, can nest.
pub const MAX_DEPTH: usize = 256;

/// How many problems are reported before giving up on a file.
///
/// A hostile 4 MiB file can hold millions of errors. Nobody reads past the
/// first few, and finding the line of each one costs a scan of the file.
pub const MAX_DIAGNOSTICS: usize = 100;

const DIRECTIVES: [&str; 14] = [
    "data", "else", "font", "for", "head", "if", "markdown", "page", "pages", "props", "slot",
    "style", "theme", "use",
];
/// The directives that are part of the markup.
const INNER_DIRECTIVES: [&str; 5] = ["else", "for", "if", "markdown", "slot"];
const PROP_TYPES: [PropType; 4] = [
    PropType::String,
    PropType::Url,
    PropType::Number,
    PropType::Bool,
];
const PAGE_KEYS: [&str; 3] = ["description", "lang", "title"];

/// What [`parse`] found.
#[derive(Clone, Debug)]
pub struct ParseResult<'s> {
    /// The tree. Incomplete if there are any diagnostics.
    pub ast: Ast<'s>,
    /// Every problem found, in source order. After 100 the parser adds a final
    /// "too many errors" and stops.
    pub diagnostics: Vec<Diagnostic>,
}

/// Parses `.foil` source. Never panics, whatever the input.
#[must_use]
pub fn parse(source: &str) -> ParseResult<'_> {
    let mut parser = Parser::new(source);
    if source.len() > MAX_SOURCE_BYTES {
        parser.report(0, 0, "source is larger than 4 MiB");
    } else {
        parser.run();
    }
    parser.finish()
}

/// What an open block or inline form can contain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameKind {
    Root,
    Element,
    Page,
    Head,
    Theme,
    Props,
    Style,
    GlobalStyle,
    Rule,
    Emphasis,
    Strong,
    Link,
}

/// A container that is still being filled.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub(crate) kind: FrameKind,
    /// The container's node. The root and the directives have none.
    pub(crate) node: Option<NodeId>,
    pub(crate) last_child: Option<NodeId>,
}

/// One source line. All fields but `width` are byte offsets.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    start: usize,
    /// The first byte after the indentation.
    pub(crate) content: usize,
    /// The end, without trailing whitespace or the line break.
    pub(crate) end: usize,
    /// The start of the next line.
    next: usize,
    /// Indentation in spaces. A tab counts as one level, which only matters
    /// for finding where to resume after reporting it.
    pub(crate) width: usize,
    first_tab: Option<usize>,
}

pub(crate) struct Parser<'s> {
    pub(crate) src: &'s str,
    /// The next unread byte of the current line.
    pub(crate) pos: usize,
    /// The end of the current line.
    pub(crate) end: usize,
    pub(crate) ast: Ast<'s>,
    /// Open containers. The line parser keeps one per indentation level, so a
    /// line at depth `d` belongs to `frames[d]`.
    pub(crate) frames: Vec<Frame>,
    /// Set after an unreadable line: skip lines indented further than this.
    skip_deeper_than: Option<usize>,
    /// The last line, if it was one that cannot hold a block.
    leaf: Option<(usize, &'static str)>,
    /// Whether the last indented line used tabs. One report covers the run.
    in_tab_run: bool,
    /// The end of the style tree, so a later `@style` continues it.
    last_style: Option<NodeId>,
    /// The same for `@style global`.
    last_global: Option<NodeId>,
    /// Page keys seen so far, valid or not.
    page_keys: Vec<&'s str>,
    /// Whether something in `@page` was unreadable, so a key may be missing
    /// only because of an error already reported.
    page_is_damaged: bool,
    /// The indentation of the last line, if it was an unreadable `@if`. An
    /// `@else` after it is not a problem of its own.
    broken_if: Option<usize>,
    diagnostics: Vec<Diagnostic>,
    stopped: bool,
}

impl<'s> Parser<'s> {
    fn new(src: &'s str) -> Self {
        Self {
            src,
            pos: 0,
            end: 0,
            ast: Ast::default(),
            frames: vec![Frame {
                kind: FrameKind::Root,
                node: None,
                last_child: None,
            }],
            skip_deeper_than: None,
            leaf: None,
            in_tab_run: false,
            last_style: None,
            last_global: None,
            page_keys: Vec::new(),
            page_is_damaged: false,
            broken_if: None,
            diagnostics: Vec::new(),
            stopped: false,
        }
    }

    fn run(&mut self) {
        let mut at = if self.src.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        };
        while at < self.src.len() && !self.stopped {
            let line = self.read_line(at);
            self.line(line);
            at = line.next;
        }
    }

    fn finish(mut self) -> ParseResult<'s> {
        // These checks are about the whole file, not the last open block.
        self.frames.truncate(1);
        if !self.stopped {
            self.check_theme_duplicates();
            if let Some(page) = self.ast.page
                && !self.page_is_damaged
                && !self.page_keys.contains(&"title")
            {
                self.report(
                    page.span.start as usize,
                    page.span.end as usize,
                    "`@page` needs a `title`",
                )
                .help("add `title: …` indented below it");
            }
        }
        // Some checks run after the lines they refer to.
        self.diagnostics.sort_by_key(|d| d.span.start);
        ParseResult {
            ast: self.ast,
            diagnostics: self.diagnostics,
        }
    }

    fn read_line(&self, start: usize) -> Line {
        let bytes = self.src.as_bytes();
        let len = bytes[start..].iter().position(|b| *b == b'\n');
        let mut end = len.map_or(bytes.len(), |n| start + n);
        let next = end + 1;
        if len.is_some() && end > start && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        while end > start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        let mut content = start;
        let mut width = 0;
        let mut first_tab = None;
        while content < end {
            match bytes[content] {
                b' ' => width += 1,
                b'\t' => {
                    width += 2;
                    first_tab = first_tab.or(Some(content));
                }
                _ => break,
            }
            content += 1;
        }
        Line {
            start,
            content,
            end,
            next,
            width,
            first_tab,
        }
    }

    fn is_blank(&self, line: &Line) -> bool {
        line.content == line.end
    }

    fn is_comment(&self, line: &Line) -> bool {
        self.src.as_bytes()[line.content..line.end].starts_with(b"//")
    }

    /// Whether the next line that is not blank or a comment is indented
    /// further than `line`.
    pub(crate) fn has_block(&self, line: &Line) -> bool {
        let mut at = line.next;
        while at < self.src.len() {
            let next = self.read_line(at);
            if !self.is_blank(&next) && !self.is_comment(&next) {
                return next.width > line.width;
            }
            at = next.next;
        }
        false
    }

    /// Handles one line: checks its indentation, finds the container it belongs
    /// to and parses it. If the line is unreadable, its block is skipped too.
    fn line(&mut self, line: Line) {
        if self.is_blank(&line) || (self.is_comment(&line) && line.first_tab.is_none()) {
            return;
        }
        if self.skip_deeper_than.is_some_and(|w| line.width > w) {
            return;
        }
        self.skip_deeper_than = None;
        if !self.indentation(&line) || !self.statement(&line) {
            self.skip_deeper_than = Some(line.width);
        }
    }

    /// Checks the indentation and closes the containers that `line` ends.
    fn indentation(&mut self, line: &Line) -> bool {
        if let Some(tab) = line.first_tab {
            if !self.in_tab_run {
                self.report(tab, tab + 1, "tabs cannot be used for indentation")
                    .help("use two spaces per level");
            }
            self.in_tab_run = true;
            return false;
        }
        self.in_tab_run = false;

        if line.width % 2 == 1 {
            self.report(
                line.start,
                line.content,
                format!(
                    "indentation must be a multiple of two spaces, found {}",
                    line.width
                ),
            );
            return false;
        }
        let depth = line.width / 2;
        if depth >= self.frames.len() {
            match self.leaf {
                Some((leaf_depth, what)) if leaf_depth + 1 == depth => {
                    self.report(
                        line.start,
                        line.content,
                        format!("{what} cannot have an indented block"),
                    );
                }
                _ => {
                    let expected = 2 * (self.frames.len() - 1);
                    self.report(
                        line.start,
                        line.content,
                        format!(
                            "indented too far: expected at most {expected} spaces, found {}",
                            line.width
                        ),
                    )
                    .help("indent children by exactly two more spaces than their parent");
                }
            }
            return false;
        }
        self.frames.truncate(depth + 1);
        self.leaf = None;
        true
    }

    /// Parses the content of a line whose indentation is valid.
    fn statement(&mut self, line: &Line) -> bool {
        self.pos = line.content;
        self.end = line.end;
        match self.frames.last().map(|f| f.kind) {
            Some(FrameKind::Page) => self.page_entry(line),
            Some(FrameKind::Theme) => self.theme_entry(line),
            Some(FrameKind::Props) => self.prop_entry(line),
            Some(FrameKind::Style | FrameKind::GlobalStyle | FrameKind::Rule) => {
                self.style_line(line)
            }
            _ => self.markup(line),
        }
    }

    fn markup(&mut self, line: &Line) -> bool {
        match self.peek() {
            Some(b'"') => {
                self.set_leaf(line, "text");
                self.string();
                true
            }
            Some(b'@') => self.directive(line),
            Some(b'{') => {
                self.value_outside_text();
                false
            }
            Some(b'A'..=b'Z') => self.call(line),
            Some(b'a'..=b'z' | b'.' | b'#') => self.element(line),
            _ => {
                let help = match self.peek() {
                    Some(b'<') => "write an element without `<` and `>`, such as `p \"text\"`",
                    _ => "put text in double quotes",
                };
                self.report_char("expected an element, a directive or quoted text")
                    .help(help);
                false
            }
        }
    }

    fn directive(&mut self, line: &Line) -> bool {
        let start = self.pos;
        self.pos += 1;
        let name = self.take_while(is_name_byte);
        let end = self.pos;
        if !DIRECTIVES.contains(&name) {
            let report = self.report(start, end, format!("unknown directive `@{name}`"));
            match tags::closest(name, &DIRECTIVES) {
                // Habits from other languages.
                _ if matches!(name, "elseif" | "elif") => {
                    report.help("put an `@if` inside `@else`")
                }
                _ if matches!(name, "import" | "include") => {
                    report.help("include a component with `@use`");
                }
                Some(close) => report.help(format!("did you mean `@{close}`?")),
                None => report.help(format!(
                    "the directives are `@{}`",
                    DIRECTIVES.join("`, `@")
                )),
            }
            return false;
        }
        let broken_if = self.broken_if.take();
        if line.width > 0 && !INNER_DIRECTIVES.contains(&name) {
            self.report(
                start,
                end,
                format!("`@{name}` is allowed only at the top level"),
            );
            return false;
        }
        match name {
            "use" => return self.use_directive(line),
            "data" => return self.data_directive(line),
            "pages" => return self.pages_directive(line),
            "markdown" => return self.markdown_directive(line),
            "font" => return self.font_directive(line),
            "for" => return self.for_directive(line),
            "if" => {
                let ok = self.if_directive(line);
                if !ok {
                    self.broken_if = Some(line.width);
                }
                return ok;
            }
            _ => {}
        }
        let is_global = name == "style" && self.words() == [Some("global"), None, None, None];
        if self.pos < self.end && !is_global {
            self.report(
                self.pos,
                self.end,
                format!("nothing can follow `@{name}` on its line"),
            );
            return false;
        }
        let kind = match name {
            "page" => {
                if self.ast.page.is_some() {
                    self.report(start, end, "a file can have only one `@page`");
                    return false;
                }
                self.ast.page = Some(Page {
                    span: span(start, end),
                    title: None,
                    description: None,
                    lang: None,
                });
                FrameKind::Page
            }
            "theme" => {
                if self.ast.theme_span.is_some() {
                    self.report(start, end, "a file can have only one `@theme`");
                    return false;
                }
                self.ast.theme_span = Some(span(start, end));
                FrameKind::Theme
            }
            "props" => {
                if self.ast.props_span.is_some() {
                    self.report(start, end, "a file can have only one `@props`");
                    return false;
                }
                self.ast.props_span = Some(span(start, end));
                FrameKind::Props
            }
            "head" => {
                if self.ast.head_span.is_some() {
                    self.report(start, end, "a file can have only one `@head`");
                    return false;
                }
                self.ast.head_span = Some(span(start, end));
                FrameKind::Head
            }
            "slot" => {
                if self.ast.slot_span.is_some() {
                    self.report(start, end, "a file can have only one `@slot`");
                    return false;
                }
                if !self.check_depth(line, start, end) {
                    return false;
                }
                self.ast.slot_span = Some(span(start, end));
                self.open(FrameKind::Element, NodeKind::Slot, start, end);
                return true;
            }
            "else" => {
                let previous = self.frames.last().and_then(|f| f.last_child);
                let follows_if = previous
                    .and_then(|id| self.node_mut(id))
                    .is_some_and(|node| matches!(node.kind, NodeKind::If { .. }));
                if !follows_if {
                    if broken_if != Some(line.width) {
                        self.report(start, end, "`@else` has to come right after an `@if` block")
                            .help("give it the same indentation as the `@if`");
                    }
                    return false;
                }
                self.open(FrameKind::Element, NodeKind::Else, start, end);
                return true;
            }
            _ if is_global => {
                self.ast.global_span.get_or_insert(span(start, self.end));
                FrameKind::GlobalStyle
            }
            _ => FrameKind::Style,
        };
        self.frames.push(Frame {
            kind,
            node: None,
            last_child: match kind {
                FrameKind::Style => self.last_style,
                FrameKind::GlobalStyle => self.last_global,
                _ => None,
            },
        });
        true
    }

    /// Reads the rest of `@use "path" as Name`.
    fn use_directive(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "`@use`");
        let rest = self.slice(self.pos, self.end);
        let parts = rest
            .strip_prefix(" \"")
            .and_then(|rest| rest.split_once("\" as "));
        let Some((path, name)) = parts else {
            self.report(line.content, self.end, "expected `@use \"path\" as Name`")
                .help("for example `@use \"components/card.foil\" as Card`");
            return false;
        };
        let path_start = self.pos + 2;
        if !self.check_path(path_start, path, "component", ".foil") {
            return false;
        }
        let valid = name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.bytes().all(|b| b.is_ascii_alphanumeric());
        if !valid {
            self.report(self.end - name.len(), self.end, "invalid component name")
                .help("start with a capital letter, then use letters and digits");
            return false;
        }
        self.ast.uses.push(Use {
            span: span(line.content, self.end),
            path,
            name,
        });
        true
    }

    /// Reads the rest of `@data name from "path"`.
    fn data_directive(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "`@data`");
        let [Some(name), Some("from"), Some(quoted), None] = self.words() else {
            return self.data_form(line);
        };
        let path = quoted.strip_prefix('"').and_then(|p| p.strip_suffix('"'));
        let Some(path) = path.filter(|_| is_value_name(name)) else {
            return self.data_form(line);
        };
        if !self.check_path(self.end - 1 - path.len(), path, "data", ".toml") {
            return false;
        }
        self.ast.data.push(Data {
            span: span(line.content, self.end),
            name,
            path,
        });
        true
    }

    /// Reads the rest of `@pages name from "directory"`.
    fn pages_directive(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "`@pages`");
        let [Some(name), Some("from"), Some(quoted), None] = self.words() else {
            return self.pages_form(line);
        };
        let path = quoted.strip_prefix('"').and_then(|p| p.strip_suffix('"'));
        let Some(directory) = path.filter(|_| is_value_name(name)) else {
            return self.pages_form(line);
        };
        if !is_source_path(directory, "")
            || !(directory == "pages" || directory.starts_with("pages/"))
        {
            self.report(
                self.end - 1 - directory.len(),
                self.end - 1,
                "invalid directory",
            )
            .help("name a directory in `pages`, such as `pages/blog`, without a `/` at the end");
            return false;
        }
        self.ast.listings.push(Listing {
            span: span(line.content, self.end),
            name,
            directory,
        });
        true
    }

    fn pages_form(&mut self, line: &Line) -> bool {
        self.report(
            line.content,
            self.end,
            "expected `@pages name from \"directory\"`",
        )
        .help("for example `@pages posts from \"pages/blog\"`");
        false
    }

    /// Reads the rest of `@markdown "path"`.
    fn markdown_directive(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "`@markdown`");
        let path = match self.words() {
            [Some(quoted), None, None, None] => {
                quoted.strip_prefix('"').and_then(|p| p.strip_suffix('"'))
            }
            _ => None,
        };
        let Some(path) = path else {
            self.report(line.content, self.end, "expected `@markdown \"path\"`")
                .help("for example `@markdown \"text/about.md\"`");
            return false;
        };
        if !self.check_path(self.end - 1 - path.len(), path, "Markdown", ".md") {
            return false;
        }
        self.push(NodeKind::Markdown { path }, line.content, self.end);
        true
    }

    /// Reads the rest of `@font "Name" weight italic from "/file.woff2"`.
    fn font_directive(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "`@font`");
        let rest = self.slice(self.pos, self.end);
        let parts = rest
            .strip_prefix(" \"")
            .and_then(|rest| rest.strip_suffix('"'))
            .and_then(|rest| rest.split_once('"'))
            .and_then(|(family, rest)| Some((family, rest.split_once(" from \"")?)));
        let Some((family, (how, url))) = parts else {
            self.report(
                line.content,
                self.end,
                "expected `@font \"Name\" from \"/file.woff2\"`",
            )
            .help("for example `@font \"Inter\" 100-900 from \"/fonts/inter.woff2\"`");
            return false;
        };
        let family_start = self.pos + 2;
        let is_name = !family.trim().is_empty()
            && family
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'));
        if !is_name {
            let family_end = family_start + family.len();
            self.report(family_start, family_end, "invalid font name")
                .help("use letters, digits, spaces and `-`");
            return false;
        }
        let how_start = family_start + family.len() + 1;
        let mut words = how.split(' ').filter(|word| !word.is_empty()).peekable();
        let weight = words.peek().and_then(|word| font_weight(word));
        if weight.is_some() {
            words.next();
        }
        let italic = words.next_if_eq(&"italic").is_some();
        if words.next().is_some() {
            self.report(how_start, how_start + how.len(), "invalid font style")
                .help("write a weight such as `400` or `100-900`, then `italic` if it is");
            return false;
        }
        let is_url = url
            .strip_prefix('/')
            .is_some_and(|path| is_source_path(path, ".woff2"));
        if !is_url {
            self.report(self.end - 1 - url.len(), self.end - 1, "invalid font address")
                .help("put a `.woff2` file in `public` and write its path there, such as `/fonts/inter.woff2`");
            return false;
        }
        self.ast.fonts.push(Font {
            span: span(line.content, self.end),
            family,
            weight,
            italic,
            url,
        });
        true
    }

    fn data_form(&mut self, line: &Line) -> bool {
        self.report(
            line.content,
            self.end,
            "expected `@data name from \"path\"`",
        )
        .help("for example `@data coffees from \"data/coffees.toml\"`");
        false
    }

    /// Reads the rest of `@for item in list`.
    fn for_directive(&mut self, line: &Line) -> bool {
        match self.words() {
            [Some(item), Some("in"), Some(list), None]
                if is_value_name(item) && is_value_path(list) =>
            {
                self.block(line, NodeKind::For { item, list })
            }
            _ => {
                self.report(line.content, self.end, "expected `@for name in list`")
                    .help("for example `@for coffee in coffees`");
                false
            }
        }
    }

    /// Reads the rest of `@if value`.
    fn if_directive(&mut self, line: &Line) -> bool {
        match self.words() {
            [Some(condition), None, None, None] if is_value_path(condition) => {
                self.block(line, NodeKind::If { condition })
            }
            _ => {
                self.report(line.content, self.end, "expected `@if value`")
                    .help("a condition is a single value, such as `@if coffee.sold_out`; use `@else` for the opposite");
                false
            }
        }
    }

    /// Opens the block of a directive that fills its line.
    fn block(&mut self, line: &Line, kind: NodeKind<'s>) -> bool {
        if !self.check_depth(line, line.content, self.end) {
            return false;
        }
        self.open(FrameKind::Element, kind, line.content, self.end);
        true
    }

    /// The rest of the line as words, as many as any directive has and one
    /// more. Runs of spaces count as one.
    fn words(&self) -> [Option<&'s str>; 4] {
        let rest = self.slice(self.pos, self.end);
        let mut words = rest.split(' ').filter(|word| !word.is_empty());
        std::array::from_fn(|_| words.next())
    }

    fn check_path(&mut self, start: usize, path: &str, what: &str, extension: &str) -> bool {
        let ok = is_source_path(path, extension);
        if !ok {
            self.report(start, start + path.len(), format!("invalid {what} path"))
                .help(format!("write it from the site directory with `/`, using letters, digits, `-`, `_` and `.`, and end it with `{extension}`"));
        }
        ok
    }

    /// `name: type` or `name: type = default`.
    fn prop_entry(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "a `@props` entry");
        let start = line.content;
        let name = self.take_while(is_value_byte);
        let name_end = self.pos;
        if !name.starts_with(|c: char| c.is_ascii_lowercase()) || self.peek() != Some(b':') {
            self.report(start, self.end, "expected `name: type`").help(
                "names start with a lowercase letter, then use lowercase letters, digits and `_`",
            );
            return false;
        }
        self.pos += 1;
        self.take_while(|b| b == b' ');
        let kind_start = self.pos;
        let word = self.take_while(|b| b != b' ' && b != b'\t');
        let Some(kind) = PROP_TYPES.into_iter().find(|kind| kind.name() == word) else {
            let end = self.pos.max(kind_start);
            self.report(kind_start, end, format!("unknown type `{word}`"))
                .help("the types are `string`, `url`, `number` and `bool`");
            return false;
        };
        self.take_while(|b| b == b' ');
        let mut default = None;
        if self.pos < self.end {
            let equals = self.pos;
            if self.peek() != Some(b'=') {
                self.report_char("expected `=` and a default");
                return false;
            }
            self.pos += 1;
            self.take_while(|b| b == b' ');
            let value = match self.peek() {
                None => {
                    self.report(equals, equals + 1, "expected a default after `=`");
                    return false;
                }
                Some(b'"') => self.attribute_string(),
                Some(_) => self.bare_value(),
            };
            let Some(value) = value else {
                return false;
            };
            if self.pos < self.end {
                self.report(self.pos, self.end, "nothing can follow the default")
                    .help("quote a default that has spaces");
                return false;
            }
            default = Some(Attr {
                span: span(equals, self.end),
                name,
                value: Some(value),
            });
        }
        self.ast.props.push(Prop {
            span: span(start, name_end),
            name,
            kind,
            default,
        });
        true
    }

    /// `Card title="x"`, like an element but without shorthand.
    fn call(&mut self, line: &Line) -> bool {
        let start = self.pos;
        let name = self.take_while(|b| b.is_ascii_alphanumeric());
        let end = self.pos;
        if let Some(b'.' | b'#') = self.peek() {
            self.report(end, end + 1, "components do not take `.class` or `#id`")
                .help("put the call inside an element that has them");
            return false;
        }
        if end < self.end && self.peek() != Some(b' ') {
            self.report_char("expected a space after the component name");
            return false;
        }
        if !self.check_depth(line, start, end) {
            return false;
        }
        let first = self.ast.attrs.len();
        let Some(has_text) = self.attributes() else {
            return false;
        };
        self.check_attributes(first, "");
        let call = Call {
            name,
            args: (first as u32, self.ast.attrs.len() as u32),
        };
        self.open(FrameKind::Element, NodeKind::Call(call), start, end);
        if has_text {
            self.string();
        }
        true
    }

    fn check_depth(&mut self, line: &Line, start: usize, end: usize) -> bool {
        let fits = line.width / 2 < MAX_DEPTH;
        if !fits {
            self.report(
                start,
                end,
                format!("elements can nest at most {MAX_DEPTH} deep"),
            );
        }
        fits
    }

    fn page_entry(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "a `@page` entry");
        let Some((key, value)) = self.key_value() else {
            return false;
        };
        let (start, end) = (line.content, line.content + key.len());
        if !PAGE_KEYS.contains(&key) {
            let report = self.report(start, end, format!("unknown `@page` key `{key}`"));
            match tags::closest(key, &PAGE_KEYS) {
                Some(close) => report.help(format!("did you mean `{close}`?")),
                None => report.help(
                    "the keys are `title`, `description` and `lang`; anything else goes in `@head`",
                ),
            }
            return true;
        }
        if self.page_keys.contains(&key) {
            self.report(start, end, format!("`{key}` is already set"));
            return true;
        }
        self.page_keys.push(key);
        if value.is_empty() {
            self.report(start, end, format!("`{key}` needs a value"));
            return true;
        }
        if let Some(page) = &mut self.ast.page {
            match key {
                "title" => page.title = Some(value),
                "description" => page.description = Some(value),
                _ => page.lang = Some(value),
            }
        }
        true
    }

    fn theme_entry(&mut self, line: &Line) -> bool {
        self.set_leaf(line, "a `@theme` entry");
        let Some((name, value)) = self.key_value() else {
            return false;
        };
        let (start, end) = (line.content, line.content + name.len());
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
        if !valid {
            self.report(start, end, format!("invalid theme name `{name}`"))
                .help("start with a lowercase letter, then use lowercase letters, digits and `-`");
        } else if value.is_empty() {
            self.report(start, end, format!("`{name}` needs a value"));
        } else if self.check_css(self.end - value.len()) {
            self.ast.theme.push(ThemeToken {
                span: span(start, self.end),
                name,
                value,
            });
        }
        true
    }

    /// Splits the current line at its first `:`.
    pub(crate) fn key_value(&mut self) -> Option<(&'s str, &'s str)> {
        let line = self.slice(self.pos, self.end);
        let Some((key, value)) = line.split_once(':') else {
            self.report(self.pos, self.end, "expected `name: value`");
            return None;
        };
        Some((key, value.trim_start_matches([' ', '\t'])))
    }

    fn element(&mut self, line: &Line) -> bool {
        let start = self.pos;
        let tag = self.take_while(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
        let tag_end = self.pos;
        let mut has_id = false;
        while let Some(sigil @ (b'.' | b'#')) = self.peek() {
            let at = self.pos;
            self.pos += 1;
            let starts_name = self
                .peek()
                .is_some_and(|b| is_name_byte(b) && !b.is_ascii_digit());
            if !starts_name {
                self.report(
                    at,
                    at + 1,
                    format!("expected a name after `{}`", char::from(sigil)),
                )
                .help("names start with a letter, `_` or `-`");
                return false;
            }
            self.take_while(is_name_byte);
            if sigil == b'#' {
                if has_id {
                    self.report(at, self.pos, "an element can have only one id");
                }
                has_id = true;
            }
        }
        let head_end = self.pos;
        if self.pos < self.end && self.peek() != Some(b' ') {
            self.report_char("expected a space after the element name");
            return false;
        }
        if tag_end > start && !tags::is_known(tag) {
            let report = self.report(start, tag_end, format!("unknown tag `{tag}`"));
            if tag == "svg" {
                report.help("save the picture in `public`, and use `img src=/picture.svg`");
            } else if let Some(close) = tags::closest_tag(tag) {
                report.help(format!("did you mean `{close}`?"));
            }
        }
        if !self.check_depth(line, start, head_end) {
            return false;
        }

        let first_attr = self.ast.attrs.len();
        let Some(has_text) = self.attributes() else {
            return false;
        };
        let shorthand = self.slice(tag_end, head_end);
        self.check_attributes(first_attr, shorthand);
        let element = Element {
            tag: if tag.is_empty() { "div" } else { tag },
            shorthand,
            attrs: (first_attr as u32, self.ast.attrs.len() as u32),
        };
        self.open(
            FrameKind::Element,
            NodeKind::Element(element),
            start,
            head_end,
        );
        if has_text {
            self.string();
        }
        true
    }

    /// Reads attributes up to the end of the line or a quoted string. Returns
    /// whether there is a string, or `None` if an attribute was unreadable.
    fn attributes(&mut self) -> Option<bool> {
        while self.pos < self.end {
            if self.peek() != Some(b' ') {
                self.report_char("expected a space before the next attribute or text");
                return None;
            }
            self.take_while(|b| b == b' ');
            match self.peek() {
                Some(b'"') => return Some(true),
                Some(b'a'..=b'z' | b'A'..=b'Z' | b'_') => self.attribute()?,
                Some(b'{') => {
                    self.value_outside_text();
                    return None;
                }
                Some(b'.' | b'#') => {
                    let before = self.slice(0, self.pos);
                    let head = before[before.rfind('\n').map_or(0, |at| at + 1)..].trim();
                    let head = head.split(' ').next().unwrap_or_default();
                    let rest = self.slice(self.pos, self.end);
                    let name = rest.split(' ').next().unwrap_or_default();
                    self.report_char("expected an attribute or quoted text")
                        .help(format!("write it without a space, such as `{head}{name}`"));
                    return None;
                }
                _ => {
                    self.report_char("expected an attribute or quoted text")
                        .help("put text in double quotes");
                    return None;
                }
            }
        }
        Some(false)
    }

    fn attribute(&mut self) -> Option<()> {
        let start = self.pos;
        let name = self.take_while(|b| is_name_byte(b) || b == b':');
        let mut value = None;
        if self.peek() == Some(b'=') {
            self.pos += 1;
            value = Some(match self.peek() {
                Some(b'"') => self.attribute_string()?,
                None | Some(b' ' | b'\t') => {
                    self.report(
                        start,
                        self.pos,
                        format!("expected a value right after `{name}=`"),
                    )
                    .help(format!("for an empty value, write `{name}=\"\"`"));
                    return None;
                }
                _ => self.bare_value()?,
            });
        } else if let Some(name) = name.strip_suffix(':') {
            self.report(
                start,
                self.pos,
                format!("expected a value right after `{name}`"),
            )
            .help(format!("write `{name}=value`, without a space"));
            return None;
        } else if name.bytes().any(|b| b.is_ascii_uppercase()) {
            // Without this, `p Hello world` is a paragraph with two flags.
            self.report(
                start,
                self.pos,
                format!("flags are lowercase, found `{name}`"),
            )
            .help(format!(
                "put text in double quotes; for a flag, write `{}`",
                name.to_ascii_lowercase()
            ));
            return None;
        }
        self.ast.attrs.push(Attr {
            span: span(start, self.pos),
            name,
            value,
        });
        Some(())
    }

    /// A value without quotes, or a single `{name}`.
    fn bare_value(&mut self) -> Option<Str<'s>> {
        let start = self.pos;
        if self.peek() == Some(b'{') {
            if !self.interpolation() {
                return None;
            }
            if self.peek().is_none_or(|b| matches!(b, b' ' | b'\t')) {
                return Some(Str::quoted(self.slice(start, self.pos), start));
            }
            self.report(
                start,
                self.pos,
                "a value without quotes cannot mix `{…}` and text",
            )
            .help("quote the whole value");
            return None;
        }
        let value = self.take_while(|b| !matches!(b, b' ' | b'\t' | b'"' | b'{' | b'}'));
        match self.peek() {
            Some(b @ (b'"' | b'{' | b'}')) => {
                self.report(
                    self.pos,
                    self.pos + 1,
                    format!("a value without quotes cannot contain `{}`", char::from(b)),
                )
                .help("quote the whole value");
                None
            }
            _ => Some(Str::literal(value, start)),
        }
    }

    /// Reads `{name}` or `{name.field}`.
    pub(crate) fn interpolation(&mut self) -> bool {
        let start = self.pos;
        self.pos += 1;
        let path = self.take_while(|b| is_value_byte(b) || b == b'.');
        if is_value_path(path) && self.peek() == Some(b'}') {
            self.pos += 1;
            return true;
        }
        let help = if self.src.as_bytes().get(start + 1) == Some(&b'{') {
            "use one brace on each side; for a literal one, write `\\{`"
        } else {
            "for a literal brace, write `\\{`"
        };
        self.report(start, start + 1, "expected `{name}`")
            .help(help);
        false
    }

    fn value_outside_text(&mut self) {
        self.report(self.pos, self.pos + 1, "`{…}` has to be inside quotes here")
            .help("for example `\"{title}\"`");
    }

    fn attribute_string(&mut self) -> Option<Str<'s>> {
        let open = self.pos;
        self.pos += 1;
        loop {
            match self.peek() {
                None => {
                    self.unclosed_string(open);
                    return None;
                }
                Some(b'"') => {
                    let value = self.slice(open + 1, self.pos);
                    self.pos += 1;
                    return Some(Str::quoted(value, open + 1));
                }
                Some(b'\\') => {
                    if !self.escape(b"\\\"{}") {
                        return None;
                    }
                }
                Some(b'{') => {
                    if !self.interpolation() {
                        return None;
                    }
                }
                Some(b'}') => {
                    self.unescaped_brace();
                    return None;
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    /// Reports repeated attributes and those that repeat the shorthand. HTML
    /// attribute names ignore case, so this does too.
    fn check_attributes(&mut self, first: usize, shorthand: &str) {
        let attrs = self.ast.attrs.get(first..).unwrap_or_default();
        let mut names: Vec<(usize, &'s str)> = attrs
            .iter()
            .map(|a| (a.span.start as usize, a.name))
            .collect();
        for (at, name) in &names {
            for (attr, sigil) in [("class", '.'), ("id", '#')] {
                if name.eq_ignore_ascii_case(attr) && shorthand.contains(sigil) {
                    self.report(
                        *at,
                        at + name.len(),
                        format!("`{attr}=` cannot be combined with `{sigil}{attr}` shorthand"),
                    );
                }
            }
        }
        // Sorting keeps a line with a million attributes from taking
        // quadratic time. It is stable, so the later of two is reported.
        names.sort_by(|(_, a), (_, b)| {
            let lower = |s: &'s str| s.bytes().map(|b| b.to_ascii_lowercase());
            lower(a).cmp(lower(b))
        });
        for pair in names.windows(2) {
            let (at, name) = pair[1];
            if name.eq_ignore_ascii_case(pair[0].1) {
                self.report(at, at + name.len(), format!("duplicate attribute `{name}`"));
            }
        }
    }

    fn check_theme_duplicates(&mut self) {
        let mut names: Vec<(&'s str, usize)> = self
            .ast
            .theme
            .iter()
            .map(|t| (t.name, t.span.start as usize))
            .collect();
        names.sort_unstable();
        for pair in names.windows(2) {
            let (name, at) = pair[1];
            if name == pair[0].0 {
                self.report(at, at + name.len(), format!("`{name}` is already set"));
            }
        }
    }

    // Tree building.

    /// Adds a node to the innermost container.
    pub(crate) fn push(&mut self, kind: NodeKind<'s>, start: usize, end: usize) -> NodeId {
        // The source is at most 4 MiB and every node covers part of it.
        let id = NodeId(self.ast.nodes.len() as u32);
        self.ast.nodes.push(Node {
            span: span(start, end),
            kind,
            first_child: None,
            next: None,
        });
        let Some(frame) = self.frames.last_mut() else {
            return id;
        };
        let (parent, kind) = (frame.node, frame.kind);
        let previous = frame.last_child.replace(id);
        match kind {
            FrameKind::Style => self.last_style = Some(id),
            FrameKind::GlobalStyle => self.last_global = Some(id),
            _ => {}
        }
        if let Some(previous) = previous {
            if let Some(node) = self.node_mut(previous) {
                node.next = Some(id);
            }
        } else if let Some(parent) = parent {
            if let Some(node) = self.node_mut(parent) {
                node.first_child = Some(id);
            }
        } else {
            match kind {
                FrameKind::Style => self.ast.first_style = Some(id),
                FrameKind::GlobalStyle => self.ast.first_global = Some(id),
                FrameKind::Head => self.ast.first_head = Some(id),
                _ => self.ast.first_body = Some(id),
            }
        }
        id
    }

    /// Adds a node and makes it the innermost container.
    pub(crate) fn open(&mut self, frame: FrameKind, kind: NodeKind<'s>, start: usize, end: usize) {
        let node = self.push(kind, start, end);
        self.frames.push(Frame {
            kind: frame,
            node: Some(node),
            last_child: None,
        });
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<'s>> {
        self.ast.nodes.get_mut(id.0 as usize)
    }

    pub(crate) fn set_leaf(&mut self, line: &Line, what: &'static str) {
        self.leaf = Some((line.width / 2, what));
    }

    // Reading the current line.

    pub(crate) fn peek(&self) -> Option<u8> {
        if self.pos < self.end {
            self.src.as_bytes().get(self.pos).copied()
        } else {
            None
        }
    }

    pub(crate) fn take_while(&mut self, accept: impl Fn(u8) -> bool) -> &'s str {
        let start = self.pos;
        while self.peek().is_some_and(&accept) {
            self.pos += 1;
        }
        self.slice(start, self.pos)
    }

    /// `src[start..end]`. Offsets always sit next to an ASCII byte or a line
    /// edge, so they are valid; if that is ever wrong, release builds lose the
    /// text instead of crashing.
    pub(crate) fn slice(&self, start: usize, end: usize) -> &'s str {
        let text = self.src.get(start..end);
        debug_assert!(text.is_some(), "bad slice {start}..{end}");
        text.unwrap_or_default()
    }

    /// Steps over a backslash and the character it escapes.
    pub(crate) fn escape(&mut self, allowed: &[u8]) -> bool {
        let start = self.pos;
        self.pos += 1;
        match self.peek() {
            // The string is unclosed, which the caller is about to notice.
            None => true,
            Some(b) if allowed.contains(&b) => {
                self.pos += 1;
                true
            }
            Some(_) => {
                let end = self.pos + self.char_at(self.pos).map_or(0, char::len_utf8);
                let text = self.slice(start, end);
                self.report(start, end, format!("unknown escape `{text}`"))
                    .help("for a literal backslash, write `\\\\`");
                false
            }
        }
    }

    fn char_at(&self, at: usize) -> Option<char> {
        self.src.get(at..self.end)?.chars().next()
    }

    // Reporting.

    /// Records a problem in `start..end`.
    pub(crate) fn report(
        &mut self,
        start: usize,
        end: usize,
        message: impl Into<String>,
    ) -> Report<'_> {
        if self.frames.last().map(|f| f.kind) == Some(FrameKind::Page) {
            self.page_is_damaged = true;
        }
        if self.stopped {
            return Report(None);
        }
        if self.diagnostics.len() == MAX_DIAGNOSTICS {
            self.stopped = true;
            self.diagnostics.push(Diagnostic::new(
                span(start, end),
                format!("too many errors, stopped after {MAX_DIAGNOSTICS}"),
            ));
            return Report(None);
        }
        self.diagnostics
            .push(Diagnostic::new(span(start, end), message));
        Report(self.diagnostics.last_mut())
    }

    /// Reports the character at the current position.
    pub(crate) fn report_char(&mut self, message: &str) -> Report<'_> {
        let found = self.char_at(self.pos);
        let end = self.pos + found.map_or(0, char::len_utf8);
        let message = match found {
            Some(c) if c.is_control() => format!("{message}, found `{}`", c.escape_debug()),
            Some(c) => format!("{message}, found `{c}`"),
            None => message.to_owned(),
        };
        self.report(self.pos, end, message)
    }

    pub(crate) fn unclosed_string(&mut self, open: usize) {
        self.report(open, open + 1, "unclosed string")
            .help("end it with `\"` on the same line");
    }

    pub(crate) fn unescaped_brace(&mut self) {
        self.report(self.pos, self.pos + 1, "`}` without a matching `{`")
            .help("for a literal brace, write `\\}`");
    }
}

/// A recorded problem, for attaching help. Empty once the parser has stopped.
pub(crate) struct Report<'a>(Option<&'a mut Diagnostic>);

impl Report<'_> {
    pub(crate) fn help(self, help: impl Into<String>) {
        if let Some(diagnostic) = self.0 {
            diagnostic.help = Some(help.into());
        }
    }
}

/// Offsets fit in `u32` because larger sources are rejected before parsing.
pub(crate) fn span(start: usize, end: usize) -> Span {
    Span::new(start as u32, end as u32)
}

pub(crate) fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

/// Bytes of a prop name.
pub(crate) fn is_value_byte(b: u8) -> bool {
    matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')
}

/// Whether `name` can name a prop, data or an item.
fn is_value_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) && name.bytes().all(is_value_byte)
}

/// `400`, or `100-900` for a variable font.
fn font_weight(word: &str) -> Option<(u16, u16)> {
    let one = |text: &str| {
        let weight = text.parse().ok()?;
        (1..=1000).contains(&weight).then_some(weight)
    };
    let (light, heavy) = word.split_once('-').unwrap_or((word, word));
    let (light, heavy) = (one(light)?, one(heavy)?);
    (light <= heavy).then_some((light, heavy))
}

/// Whether `path` is a name with any number of fields, such as `shop.coffees`.
fn is_value_path(path: &str) -> bool {
    path.split('.').all(is_value_name)
}

/// Whether `path` is a relative path with this extension that cannot lead out
/// of the directory it is joined to, on any platform.
#[must_use]
pub fn is_source_path(path: &str, extension: &str) -> bool {
    path.ends_with(extension)
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part.bytes().all(|b| is_name_byte(b) || b == b'.')
        })
}
