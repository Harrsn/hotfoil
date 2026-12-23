//! Checks on markup that need to know HTML, props or other files.

use hotfoil_syntax::{
    Attr, Call, Children, Element, Node, NodeKind, Part, PropType, Span, Str, closest, is_element,
};

use crate::library::{File, Imports, Role};
use crate::report::Reporter;

/// How many props a component can have. Every call is compared with all of
/// them, so without a limit a hostile file could make that very slow.
pub(crate) const MAX_PROPS: usize = 100;

pub(crate) const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Attributes that a browser navigates to or loads.
const URL_ATTRIBUTES: [&str; 4] = ["action", "formaction", "href", "src"];

pub(crate) fn is_url_attribute(name: &str) -> bool {
    URL_ATTRIBUTES
        .iter()
        .any(|url| name.eq_ignore_ascii_case(url))
}

/// Reports every problem in the markup and directives of `file`.
pub(crate) fn file<'s>(
    file: &File<'s>,
    imports: &Imports<'s>,
    files: &[File<'s>],
    report: &mut Reporter,
) {
    let mut checker = Checker {
        file,
        imports,
        files,
        report,
    };
    checker.role();
    checker.props();
    checker.nodes(file.ast.body());
}

struct Checker<'a, 's> {
    file: &'a File<'s>,
    imports: &'a Imports<'s>,
    files: &'a [File<'s>],
    report: &'a mut Reporter,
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
            Role::Component => {
                let page = ast.page.map(|p| p.span);
                for (span, name) in [(page, "page"), (ast.theme_span, "theme")] {
                    if let Some(span) = span {
                        self.report
                            .report(span, format!("a component cannot have `@{name}`"))
                            .help("it belongs in the pages that use the component");
                    }
                }
            }
        }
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
            match &node.kind {
                NodeKind::Element(element) => self.element(node, element),
                NodeKind::Call(call) => self.call(node, call),
                NodeKind::Text(text) | NodeKind::Code(text) => {
                    self.text(*text);
                    continue;
                }
                NodeKind::Link { url } => self.url(*url, node.span),
                _ => {}
            }
            self.nodes(self.file.ast.children(node));
        }
    }

    fn element(&mut self, node: &'a Node<'s>, element: &Element<'s>) {
        let tag = element.tag;
        if let Some(help) = reserved(tag) {
            self.report
                .report(node.span, format!("`{tag}` cannot be used as an element"))
                .help(help);
        }
        if VOID.contains(&tag) && self.file.ast.children(node).next().is_some() {
            self.report
                .report(node.span, format!("`{tag}` cannot have content"))
                .help("HTML has no closing tag for it; put the content next to it");
        }
        for attr in self.file.ast.attrs(element) {
            let Some(value) = attr.value else {
                continue;
            };
            if is_url_attribute(attr.name) {
                self.url(value, attr.span);
            } else if let Some((name, span)) = value.single_value() {
                // Any type will do: a bool decides whether the attribute is
                // there, and the others are written out.
                self.lookup(name, span);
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
                && self.lookup(name, span) == Some(PropType::Bool)
            {
                self.report
                    .report(span, format!("`{name}` is a bool, which has no text"))
                    .help(format!(
                        "use it as a whole attribute, such as `hidden={{{name}}}`"
                    ));
            }
        }
    }

    /// Checks a URL as far as it is known. One that contains values is checked
    /// again when they are filled in.
    fn url(&mut self, url: Str<'s>, span: Span) {
        if let Some((name, at)) = url.single_value() {
            let kind = self.lookup(name, at);
            if let Some(kind) = kind.filter(|kind| *kind != PropType::Url) {
                self.report
                    .report(
                        at,
                        format!("`{name}` is a {}, but this takes a url", kind.name()),
                    )
                    .help(format!("declare it as `{name}: url`"));
            }
            return;
        }
        self.text(url);
        if is_javascript(literal(url)) {
            self.report
                .report(span, "`javascript:` URLs are not allowed");
        }
    }

    /// The type of `{name}`, or `None` after reporting that there is no such
    /// value.
    fn lookup(&mut self, name: &str, span: Span) -> Option<PropType> {
        let props = self.file.props();
        if let Some(prop) = props.iter().find(|prop| prop.name == name) {
            return Some(prop.kind);
        }
        if self.file.role == Role::Page {
            self.report
                .report(span, format!("unknown value `{name}`"))
                .help("only components have values; for a literal brace, write `\\{`");
        } else if self.file.parsed {
            let names: Vec<_> = props.iter().map(|prop| prop.name).collect();
            let report = self.report.report(span, format!("unknown value `{name}`"));
            match closest(name, &names) {
                Some(close) => report.help(format!("did you mean `{close}`?")),
                None => report.help("declare it in `@props`"),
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
            let fits = have == want || (want == PropType::String && have != PropType::Bool);
            if !fits {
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

/// Why `tag` is reserved, if it is.
fn reserved(tag: &str) -> Option<&'static str> {
    match tag {
        "html" | "head" | "body" | "base" => {
            Some("the compiler writes the document around your elements")
        }
        "title" | "meta" => Some("set `title` and `description` in `@page`"),
        "style" => Some("use `@style`"),
        "script" => Some("scripts are not supported yet"),
        _ => None,
    }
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

fn is_number(text: &str) -> bool {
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
