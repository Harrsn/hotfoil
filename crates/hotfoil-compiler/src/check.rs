//! Checks on markup that need to know HTML, props or other files.

use hotfoil_syntax::{
    Attr, Call, Children, Element, Node, NodeKind, Part, PropType, Span, Str, closest, is_element,
};

use std::collections::HashMap;

use crate::data::{Kinds, Shape};
use crate::library::{File, Imports, Role};
use crate::report::Reporter;

/// How many props a component can have. Every call is compared with all of
/// them, so without a limit a hostile file could make that very slow.
pub(crate) const MAX_PROPS: usize = 100;

pub(crate) const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Attributes that can be there without a value. Any other word on its own is
/// far more likely to be text that lacks its quotes, which would not show up
/// on the page.
const FLAGS: [&str; 33] = [
    "allowfullscreen",
    "alt",
    "async",
    "autofocus",
    "autoplay",
    "checked",
    "contenteditable",
    "controls",
    "crossorigin",
    "default",
    "defer",
    "disabled",
    "download",
    "formnovalidate",
    "hidden",
    "inert",
    "ismap",
    "itemscope",
    "loop",
    "multiple",
    "muted",
    "nomodule",
    "novalidate",
    "open",
    "playsinline",
    "popover",
    "readonly",
    "required",
    "reversed",
    "selected",
    "spellcheck",
    "translate",
    "value",
];

/// Attributes that a browser navigates to or loads.
const URL_ATTRIBUTES: [&str; 5] = ["action", "data", "formaction", "href", "src"];

pub(crate) fn is_url_attribute(name: &str) -> bool {
    URL_ATTRIBUTES
        .iter()
        .any(|url| name.eq_ignore_ascii_case(url))
}

/// Reports every problem in the markup and directives of `file`.
pub(crate) fn file<'s>(
    file: &File<'s>,
    imports: &Imports<'s>,
    data: &Shapes<'_, 's>,
    files: &[File<'s>],
    has_markdown: &dyn Fn(&str) -> Result<(), String>,
    report: &mut Reporter,
) {
    let mut checker = Checker {
        file,
        imports,
        data,
        files,
        has_markdown,
        report,
        items: Vec::new(),
        in_head: false,
    };
    checker.role();
    checker.data_names();
    checker.props();
    checker.in_head = true;
    checker.nodes(file.ast.head());
    checker.in_head = false;
    checker.nodes(file.ast.body());
}

/// The shapes of the names from `@data`, or `None` if something is wrong with
/// them, which has been reported.
pub(crate) type Shapes<'a, 's> = HashMap<&'s str, Option<&'a Shape<'s>>>;

/// What is known about a value.
#[derive(Clone, Copy)]
enum Known<'a, 's> {
    Prop(PropType),
    Data(&'a Shape<'s>),
}

impl Known<'_, '_> {
    fn kinds(self) -> Kinds {
        match self {
            Self::Prop(kind) => kinds(kind),
            Self::Data(shape) => shape.kinds,
        }
    }
}

const fn kinds(kind: PropType) -> Kinds {
    match kind {
        PropType::String => Kinds::STRING,
        PropType::Url => Kinds::URL,
        PropType::Number => Kinds::NUMBER,
        PropType::Bool => Kinds::BOOL,
    }
}

/// The kinds of value that a prop takes.
pub(crate) const fn accepted(want: PropType) -> Kinds {
    match want {
        PropType::String => Kinds::TEXT,
        _ => kinds(want),
    }
}

struct Checker<'a, 's> {
    file: &'a File<'s>,
    imports: &'a Imports<'s>,
    data: &'a Shapes<'a, 's>,
    files: &'a [File<'s>],
    /// Why a Markdown file cannot be used, if it cannot.
    has_markdown: &'a dyn Fn(&str) -> Result<(), String>,
    report: &'a mut Reporter,
    /// The names from each `@for` around the current node, innermost last.
    items: Vec<(&'s str, Option<&'a Shape<'s>>)>,
    in_head: bool,
}

impl<'a, 's> Checker<'a, 's> {
    /// Checks that the directives fit the kind of file.
    fn role(&mut self) {
        let ast = &self.file.ast;
        match self.file.role {
            Role::Page => {
                if ast.page.is_none() && self.file.parsed {
                    self.report
                        .report(Span::new(0, 0), "the file has no `@page`")
                        .help("add `@page` with `title: …` indented below it");
                }
                for (span, name) in [(ast.props_span, "props"), (ast.slot_span, "slot")] {
                    if let Some(span) = span {
                        self.report
                            .report(span, format!("a page cannot have `@{name}`"))
                            .help("it is for components, which other files include with `@use`");
                    }
                }
            }
            Role::Component | Role::Listed => {
                if let Some(page) = ast.page {
                    self.report
                        .report(page.span, "a component cannot have `@page`")
                        .help("it belongs in the pages that use the component");
                }
            }
        }
    }

    fn data_names(&mut self) {
        let ast = &self.file.ast;
        let data = ast.data.iter().map(|data| (data.name, data.span));
        let listings = ast.listings.iter().map(|pages| (pages.name, pages.span));
        for (name, span) in data.chain(listings) {
            if self.file.props().iter().any(|prop| prop.name == name) {
                self.name_taken(name, span);
            }
        }
    }

    fn name_taken(&mut self, name: &str, span: Span) {
        self.report.report(
            span,
            format!("`{name}` is already the name of another value"),
        );
    }

    fn props(&mut self) {
        if let Some(extra) = self.file.ast.props.get(MAX_PROPS) {
            self.report.report(
                extra.span,
                format!("a component can have at most {MAX_PROPS} props"),
            );
        }
        let props = self.file.props();
        for (i, prop) in props.iter().enumerate() {
            if props[..i].iter().any(|earlier| earlier.name == prop.name) {
                self.report
                    .report(prop.span, format!("`{}` is already declared", prop.name));
            }
            let Some(default) = &prop.default else {
                continue;
            };
            if default.value.is_some_and(Str::has_values) {
                self.report
                    .report(default.span, "a default cannot contain `{…}`");
            } else {
                self.arg(default, prop.kind);
            }
        }
    }

    /// Recursion is bounded: the parser limits how deep elements nest.
    fn nodes(&mut self, nodes: Children<'a, 's>) {
        for node in nodes {
            if self.report.is_stopped() {
                return;
            }
            if self.in_head && !self.belongs_in_head(node) {
                continue;
            }
            match &node.kind {
                NodeKind::Element(element) => {
                    self.element(node, element);
                    if self.in_head {
                        // Content would be an error, which has been reported.
                        continue;
                    }
                }
                NodeKind::Call(call) => self.call(node, call),
                NodeKind::Text(text) | NodeKind::Code(text) => {
                    self.text(*text);
                    continue;
                }
                NodeKind::Link { url } => self.url(*url, node.span),
                NodeKind::For { item, list } => {
                    self.repeat(node, item, list);
                    continue;
                }
                NodeKind::Markdown { path } => {
                    if let Err(reason) = (self.has_markdown)(path) {
                        self.report
                            .report(node.span, format!("cannot read `{path}`: {reason}"));
                    }
                }
                NodeKind::If { condition } => {
                    // Every kind of value can be empty or missing.
                    self.lookup(condition, end_of(node.span, condition));
                }
                _ => {}
            }
            self.nodes(self.file.ast.children(node));
        }
    }

    /// Reports anything in `@head` that is not a tag for it, or a condition or
    /// loop around some.
    fn belongs_in_head(&mut self, node: &Node<'s>) -> bool {
        let what = match &node.kind {
            NodeKind::For { .. } | NodeKind::If { .. } | NodeKind::Else => return true,
            NodeKind::Element(element) => {
                if let "meta" | "link" = element.tag {
                    return self.head_element(node, element);
                }
                format!("`{}`", element.tag)
            }
            NodeKind::Call(call) => format!("`{}`", call.name),
            NodeKind::Slot => "`@slot`".to_owned(),
            NodeKind::Markdown { .. } => "`@markdown`".to_owned(),
            _ => "text".to_owned(),
        };
        self.report
            .report(node.span, format!("{what} cannot be in `@head`"))
            .help("it holds only `meta` and `link`, and `@if` and `@for` around them");
        false
    }

    /// Checks a `meta` or `link` for what the compiler or server writes, and
    /// for what makes it do nothing.
    fn head_element(&mut self, node: &Node<'s>, element: &Element<'s>) -> bool {
        let attrs = self.file.ast.attrs(element);
        let named = |name: &str| attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name));
        let mut fail = |span, message: String, help: &str| {
            self.report.report(span, message).help(help);
            false
        };
        if element.tag == "link" {
            for name in ["rel", "href"] {
                if named(name).is_none_or(|attr| attr.value.is_none()) {
                    let help = "for example `link rel=icon href=/favicon.svg`";
                    return fail(node.span, format!("`link` needs `{name}`"), help);
                }
            }
            return true;
        }
        if let Some(attr) = named("charset") {
            let help = "every page is UTF-8, and says so";
            return fail(attr.span, "`charset` cannot be set".to_owned(), help);
        }
        if let Some(attr) = named("http-equiv") {
            let help = "set headers and redirects in the configuration of the server";
            return fail(attr.span, "`http-equiv` cannot be set".to_owned(), help);
        }
        let Some(attr) = named("name").or_else(|| named("property")) else {
            let help = "for example `meta property=og:type content=website`";
            return fail(
                node.span,
                "`meta` needs `name` or `property`".to_owned(),
                help,
            );
        };
        let name = attr
            .value
            .map(literal)
            .into_iter()
            .flatten()
            .collect::<String>();
        let help = match name.to_ascii_lowercase().as_str() {
            "description" => "set `description` in `@page`, or at the top of a Markdown page",
            "viewport" => "the compiler writes one that fits every screen",
            _ if named("content").is_none_or(|attr| attr.value.is_none()) => {
                let help = "for example `meta property=og:type content=website`";
                return fail(node.span, "`meta` needs `content`".to_owned(), help);
            }
            _ => return true,
        };
        fail(attr.span, format!("`{name}` is already there"), help)
    }

    fn repeat(&mut self, node: &'a Node<'s>, item: &'s str, list: &'s str) {
        let taken = self.items.iter().any(|(name, _)| *name == item)
            || self.data.contains_key(item)
            || self.file.props().iter().any(|prop| prop.name == item);
        if taken {
            self.name_taken(item, node.span);
        }
        let at = end_of(node.span, list);
        let known = self.lookup(list, at);
        if let Some(known) = known.filter(|k| !k.kinds().overlaps(Kinds::LIST)) {
            let name = known.kinds().name();
            self.report
                .report(at, format!("`{list}` is a {name}, but `@for` takes a list"));
        }
        let shape = match known {
            Some(Known::Data(shape)) => shape.items.as_deref(),
            _ => None,
        };
        self.items.push((item, shape));
        self.nodes(self.file.ast.children(node));
        self.items.pop();
    }

    fn element(&mut self, node: &'a Node<'s>, element: &Element<'s>) {
        let tag = element.tag;
        if !self.in_head
            && let Some(help) = reserved(tag)
        {
            self.report
                .report(node.span, format!("`{tag}` cannot be used as an element"))
                .help(help);
        }
        if VOID.contains(&tag) && self.file.ast.children(node).next().is_some() {
            self.report
                .report(node.span, format!("`{tag}` cannot have content"))
                .help("HTML has no closing tag for it; put the content next to it");
        }
        // A sentence is one mistake, however many words it has.
        let mut has_text_as_flags = false;
        for attr in self.file.ast.attrs(element) {
            if let Some(help) = runs_scripts(attr.name) {
                let start = attr.span.start;
                let span = Span::new(start, start + attr.name.len() as u32);
                self.report
                    .report(span, format!("`{}` cannot be used", attr.name))
                    .help(help);
            }
            let Some(value) = attr.value else {
                // Those with a `-` are the author's own, and so is everything
                // on a custom element.
                let is_flag = attr.name.contains('-')
                    || tag.contains('-')
                    || runs_scripts(attr.name).is_some()
                    || FLAGS.contains(&attr.name);
                if !is_flag && !has_text_as_flags {
                    has_text_as_flags = true;
                    let name = attr.name;
                    self.report
                        .report(attr.span, format!("`{name}` is not a flag"))
                        .help(format!(
                            "put text in double quotes; for an attribute without a value, write `{name}=\"\"`"
                        ));
                }
                continue;
            };
            if is_url_attribute(attr.name) {
                self.url(value, attr.span);
            } else if let Some((name, span)) = value.single_value() {
                // A bool decides whether the attribute is there, and anything
                // else is written out.
                if let Some(known) = self.lookup(name, span)
                    && !known.kinds().overlaps(Kinds::TEXT.or(Kinds::BOOL))
                {
                    self.no_text(name, known, span);
                }
            } else {
                self.text(value);
            }
        }
    }

    /// Checks text that values are written into.
    fn text(&mut self, text: Str<'s>) {
        if !text.has_values() {
            return;
        }
        for part in text.parts() {
            if let Part::Value(name, span) = part
                && let Some(known) = self.lookup(name, span)
                && !known.kinds().overlaps(Kinds::TEXT)
            {
                self.no_text(name, known, span);
            }
        }
    }

    fn no_text(&mut self, name: &str, known: Known<'a, 's>, span: Span) {
        let kinds = known.kinds();
        let message = format!("`{name}` is a {}, which has no text", kinds.name());
        let report = self.report.report(span, message);
        if kinds.overlaps(Kinds::BOOL) {
            report.help(format!(
                "use it as a whole attribute, such as `hidden={{{name}}}`, or in `@if {name}`"
            ));
        } else if kinds.overlaps(Kinds::LIST) {
            report.help(format!("go through it with `@for item in {name}`"));
        } else if let Known::Data(shape) = known
            && let Some(field) = shape.fields.keys().next()
        {
            report.help(format!(
                "use one of its fields, such as `{{{name}.{field}}}`"
            ));
        }
    }

    /// Checks a URL as far as it is known. One that contains values is checked
    /// again when they are filled in.
    fn url(&mut self, url: Str<'s>, span: Span) {
        if let Some((name, at)) = url.single_value() {
            let known = self.lookup(name, at);
            if let Some(known) = known.filter(|k| !k.kinds().overlaps(Kinds::URL)) {
                let kind = known.kinds().name();
                let report = self
                    .report
                    .report(at, format!("`{name}` is a {kind}, but this takes a url"));
                if matches!(known, Known::Prop(_)) {
                    report.help(format!("declare it as `{name}: url`"));
                }
            }
            return;
        }
        self.text(url);
        if is_javascript(literal(url)) {
            self.report
                .report(span, "`javascript:` URLs are not allowed");
        }
    }

    /// What is known about the value at `path`, or `None` if nothing is. If it
    /// cannot exist, that has been reported.
    fn lookup(&mut self, path: &str, span: Span) -> Option<Known<'a, 's>> {
        let (name, fields) = match path.split_once('.') {
            Some((name, fields)) => (name, Some(fields)),
            None => (path, None),
        };
        let mut known = self.lookup_name(name, span)?;
        // The part of the path that `known` is about.
        let mut end = name.len();
        for field in fields.into_iter().flat_map(|fields| fields.split('.')) {
            let parent = &path[..end];
            end += 1 + field.len();
            let kinds = known.kinds();
            if !kinds.overlaps(Kinds::TABLE) {
                self.report.report(
                    span,
                    format!("`{parent}` is a {}, so it has no fields", kinds.name()),
                );
                return None;
            }
            let Known::Data(shape) = known else {
                return None;
            };
            let Some(inner) = shape.fields.get(field) else {
                let names: Vec<_> = shape.fields.keys().map(AsRef::as_ref).collect();
                let report = self
                    .report
                    .report(span, format!("`{parent}` has no field `{field}`"));
                if let Some(close) = closest(field, &names) {
                    report.help(format!("did you mean `{close}`?"));
                } else if !names.is_empty() {
                    // Enough to recognize the data, however much there is.
                    let shown = &names[..names.len().min(10)];
                    report.help(format!("it has `{}`", shown.join("`, `")));
                }
                return None;
            };
            known = Known::Data(inner);
        }
        Some(known)
    }

    fn lookup_name(&mut self, name: &str, span: Span) -> Option<Known<'a, 's>> {
        if let Some((_, shape)) = self.items.iter().rev().find(|(item, _)| *item == name) {
            return shape.map(Known::Data);
        }
        let props = self.file.props();
        if let Some(prop) = props.iter().find(|prop| prop.name == name) {
            return Some(Known::Prop(prop.kind));
        }
        if let Some(shape) = self.data.get(name) {
            return shape.map(Known::Data);
        }
        if self.file.parsed {
            let names: Vec<_> = self
                .items
                .iter()
                .map(|(item, _)| *item)
                .chain(props.iter().map(|prop| prop.name))
                .chain(self.data.keys().copied())
                .collect();
            let report = self.report.report(span, format!("unknown value `{name}`"));
            match closest(name, &names) {
                Some(close) => report.help(format!("did you mean `{close}`?")),
                None if self.file.role == Role::Page => {
                    report.help(
                        "values come from `@data` and `@for`; for a literal brace, write `\\{`",
                    );
                }
                None => report.help("values come from `@props`, `@data` and `@for`; for a literal brace, write `\\{`"),
            }
        }
        None
    }

    fn call(&mut self, node: &'a Node<'s>, call: &Call<'s>) {
        let name = call.name;
        let args = self.file.ast.args(call);
        let Some(target) = self.imports.get(name) else {
            // Values in the arguments can be wrong as well.
            args.iter()
                .filter_map(|a| a.value)
                .for_each(|v| self.text(v));
            let known: Vec<_> = self.imports.keys().copied().collect();
            let lower = name.to_ascii_lowercase();
            let report = self
                .report
                .report(node.span, format!("unknown component `{name}`"));
            if let Some(close) = closest(name, &known) {
                report.help(format!("did you mean `{close}`?"));
            } else if is_element(&lower) {
                report.help(format!("for the HTML element, write `{lower}`"));
            } else {
                report.help(format!("add `@use \"components/{lower}.foil\" as {name}`"));
            }
            return;
        };
        let Some(target) = target.map(|i| &self.files[i]) else {
            return;
        };
        let props = target.props();
        for arg in args {
            if let Some(prop) = props.iter().find(|prop| prop.name == arg.name) {
                self.arg(arg, prop.kind);
            } else if target.parsed {
                let names: Vec<_> = props.iter().map(|prop| prop.name).collect();
                let start = arg.span.start;
                let span = Span::new(start, start + arg.name.len() as u32);
                let report = self
                    .report
                    .report(span, format!("`{name}` has no prop `{}`", arg.name));
                if let Some(close) = closest(arg.name, &names) {
                    report.help(format!("did you mean `{close}`?"));
                } else if names.is_empty() {
                    report.help(format!("add `@props` to `{}`", target.path));
                } else {
                    report.help(format!("it has `{}`", names.join("`, `")));
                }
            }
        }
        for prop in props {
            if prop.default.is_none() && !args.iter().any(|arg| arg.name == prop.name) {
                self.report
                    .report(node.span, format!("`{name}` needs `{}`", prop.name))
                    .help(format!("its type is `{}`", prop.kind.name()));
            }
        }
        let has_content = self.file.ast.children(node).next().is_some();
        if has_content && target.ast.slot_span.is_none() && target.parsed {
            self.report
                .report(node.span, format!("`{name}` cannot have content"))
                .help(format!(
                    "add `@slot` to `{}` where it should go",
                    target.path
                ));
        }
    }

    /// Checks a value for a prop of type `want`.
    fn arg(&mut self, arg: &Attr<'s>, want: PropType) {
        let name = arg.name;
        let Some(value) = arg.value else {
            if want != PropType::Bool {
                self.report
                    .report(arg.span, format!("`{name}` needs a value"))
                    .help(format!("its type is `{}`", want.name()));
            }
            return;
        };
        if let Some((from, span)) = value.single_value() {
            let Some(have) = self.lookup(from, span) else {
                return;
            };
            let have = have.kinds();
            if !have.overlaps(accepted(want)) {
                self.report.report(
                    span,
                    format!(
                        "`{from}` is a {}, but `{name}` takes a {}",
                        have.name(),
                        want.name()
                    ),
                );
            }
            return;
        }
        let is_literal = !value.has_values();
        match want {
            PropType::String => self.text(value),
            PropType::Url => self.url(value, arg.span),
            PropType::Number if !(is_literal && is_number(&literal(value).collect::<String>())) => {
                self.report
                    .report(arg.span, format!("`{name}` takes a number"))
                    .help("write digits, with an optional `-` before and fraction after");
            }
            PropType::Bool if !(is_literal && as_bool(value).is_some()) => {
                self.report
                    .report(arg.span, format!("`{name}` takes a bool"))
                    .help(format!(
                        "write `{name}` alone, or `{name}=true` or `{name}=false`"
                    ));
            }
            PropType::Number | PropType::Bool => {}
        }
    }
}

/// The position of `text`, which ends where `span` does.
fn end_of(span: Span, text: &str) -> Span {
    Span::new(span.end - text.len() as u32, span.end)
}

/// Why `tag` is reserved, if it is.
fn reserved(tag: &str) -> Option<&'static str> {
    match tag {
        "html" | "head" | "body" | "base" => {
            Some("the compiler writes the document around your elements")
        }
        "title" => Some("set `title` in `@page`"),
        "meta" => Some("set `title` and `description` in `@page`, and put others in `@head`"),
        "style" => Some("use `@style`"),
        "script" => Some("scripts are not supported yet"),
        _ => None,
    }
}

/// What to do instead of using the attribute `name`, if its value would run as
/// a script or be read as a document. A value from a data file would then do
/// more than show up as text.
fn runs_scripts(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("srcdoc") {
        return Some("write the document as a page of its own, and use `src`");
    }
    // Browsers keep adding events, so there is no list of them.
    let event = name
        .get(2..)
        .filter(|_| name[..2].eq_ignore_ascii_case("on"))?;
    let is_event = !event.is_empty() && event.bytes().all(|b| b.is_ascii_alphabetic());
    is_event.then_some("scripts are not supported yet")
}

/// The text up to the first value.
fn literal<'s>(value: Str<'s>) -> impl Iterator<Item = &'s str> {
    value.parts().map_while(|part| match part {
        Part::Text(text) => Some(text),
        Part::Value(..) => None,
    })
}

/// Reads `true` or `false`.
pub(crate) fn as_bool(value: Str<'_>) -> Option<bool> {
    match literal(value).collect::<String>().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn is_number(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    match text.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(text),
    }
}

/// Whether a browser would run this URL as a script. Browsers skip control
/// characters and spaces at the start, and tabs and line breaks anywhere.
pub(crate) fn is_javascript<'u>(url: impl IntoIterator<Item = &'u str>) -> bool {
    let mut url = url
        .into_iter()
        .flat_map(str::bytes)
        .skip_while(|b| *b <= b' ')
        .filter(|b| !matches!(b, b'\t' | b'\n' | b'\r'));
    b"javascript:"
        .iter()
        .all(|expected| url.next().is_some_and(|b| b.eq_ignore_ascii_case(expected)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for good in ["0", "12", "-3", "1.50", "-0.5"] {
            assert!(is_number(good), "{good}");
        }
        for bad in ["", "-", "1.", ".5", "1.2.3", "1e3", "+1", " 1", "--1", "١"] {
            assert!(!is_number(bad), "{bad}");
        }
    }
}
