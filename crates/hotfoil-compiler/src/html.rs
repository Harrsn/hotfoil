//! Writing a page. Every file has been checked, so all that can go wrong is
//! what only shows once components are filled in.

use std::borrow::Cow;

use hotfoil_syntax::{
    Attr, Call, Children, Diagnostic, Element, MAX_DEPTH, Node, NodeKind, Part, Span, Str,
};

use crate::MAX_PAGE_BYTES;
use crate::check::{VOID, as_bool, is_javascript, is_url_attribute};
use crate::library::Checked;

/// What a call costs against [`MAX_PAGE_BYTES`], even if it writes nothing.
const CALL_COST: usize = 64;

/// Why a page could not be written.
pub(crate) struct Failure {
    /// The index of the file.
    pub(crate) file: usize,
    pub(crate) diagnostic: Diagnostic,
}

/// Writes the page at index `page`, which needs the styles of `components`.
pub(crate) fn page(
    files: &[Checked<'_>],
    page: usize,
    components: &[usize],
) -> Result<String, Failure> {
    let source = files[page].file.source.len();
    let mut writer = Writer {
        files,
        // Tags and escapes add to the source, indentation is dropped.
        out: String::with_capacity(source + source / 2 + 256),
        depth: 0,
        cost: 0,
        failure: None,
    };
    writer.document(page, components);
    match writer.failure {
        Some(failure) => Err(failure),
        None => Ok(writer.out),
    }
}

struct Writer<'a, 's> {
    files: &'a [Checked<'s>],
    out: String,
    /// How many elements, calls and slots enclose the current node.
    depth: usize,
    /// Work that does not show in `out`.
    cost: usize,
    failure: Option<Failure>,
}

/// What the names in a file mean while it is being written.
struct Scope<'x, 's> {
    file: usize,
    values: Vec<(&'s str, Value<'x>)>,
    /// What goes into `@slot`: the children of a call, and their own scope.
    content: Option<(&'x Node<'s>, &'x Scope<'x, 's>)>,
}

#[derive(Clone)]
enum Value<'x> {
    Text(Cow<'x, str>),
    Bool(bool),
}

impl<'x> Scope<'x, '_> {
    fn text(&self, name: &str) -> &str {
        match self.value(name) {
            Some(Value::Text(text)) => text,
            _ => "",
        }
    }

    fn value(&self, name: &str) -> Option<&Value<'x>> {
        self.values.iter().find(|v| v.0 == name).map(|v| &v.1)
    }
}

impl<'a, 's> Writer<'a, 's> {
    fn document(&mut self, page: usize, components: &[usize]) {
        let files = self.files;
        let ast = &files[page].file.ast;
        let head = ast.page;
        self.out.push_str("<!doctype html><html lang=\"");
        self.attribute_text(head.and_then(|p| p.lang).unwrap_or("en"));
        self.out.push_str(
            "\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>",
        );
        self.text(head.and_then(|p| p.title).unwrap_or_default());
        self.out.push_str("</title>");
        if let Some(description) = head.and_then(|p| p.description) {
            self.out.push_str("<meta name=\"description\" content=\"");
            self.attribute_text(description);
            self.out.push_str("\">");
        }

        // The page comes last, so that it wins over its components.
        let own = &files[page].sheet;
        let rules = components
            .iter()
            .map(|component| &files[*component].sheet.rules)
            .chain([&own.rules]);
        let start = self.out.len();
        self.out.push_str("<style>");
        self.out.push_str(&own.theme);
        rules.for_each(|rules| self.out.push_str(rules));
        if self.out.len() == start + "<style>".len() {
            self.out.truncate(start);
        } else {
            self.out.push_str("</style>");
        }

        self.out.push_str("</head><body>");
        let scope = Scope {
            file: page,
            values: Vec::new(),
            content: None,
        };
        self.nodes(ast.body(), &scope);
        self.out.push_str("</body></html>");
    }

    fn fail(&mut self, scope: &Scope<'_, 's>, span: Span, message: impl Into<String>) {
        // The first is the cause. What follows may only be a consequence.
        self.failure.get_or_insert_with(|| Failure {
            file: scope.file,
            diagnostic: Diagnostic::new(span, message),
        });
    }

    fn check_size(&mut self, scope: &Scope<'_, 's>, span: Span) {
        if self.out.len() + self.cost > MAX_PAGE_BYTES {
            let limit = MAX_PAGE_BYTES / (1024 * 1024);
            self.fail(
                scope,
                span,
                format!("the page is larger than {limit} MiB once components are filled in"),
            );
        }
    }

    /// Recursion is bounded by `depth`, which counts across files.
    fn nodes(&mut self, nodes: Children<'_, 's>, scope: &Scope<'_, 's>) {
        let ast = &self.files[scope.file].file.ast;
        for node in nodes {
            self.check_size(scope, node.span);
            if self.failure.is_some() {
                return;
            }
            match &node.kind {
                NodeKind::Element(element) => self.nested(node, scope, |writer| {
                    writer.element(node, element, scope);
                }),
                NodeKind::Call(call) => self.nested(node, scope, |writer| {
                    writer.call(node, call, scope);
                }),
                NodeKind::Slot => self.nested(node, scope, |writer| match scope.content {
                    Some((call, outer)) => {
                        let ast = &writer.files[outer.file].file.ast;
                        writer.nodes(ast.children(call), outer);
                    }
                    None => writer.nodes(ast.children(node), scope),
                }),
                NodeKind::Text(text) => self.str(*text, node.span, scope),
                NodeKind::Emphasis => self.wrapped("em", ast.children(node), scope),
                NodeKind::Strong => self.wrapped("strong", ast.children(node), scope),
                NodeKind::Code(text) => {
                    self.out.push_str("<code>");
                    self.str(*text, node.span, scope);
                    self.out.push_str("</code>");
                }
                NodeKind::Link { url } => {
                    self.out.push_str("<a href=\"");
                    self.url(*url, node.span, scope);
                    self.out.push_str("\">");
                    self.nodes(ast.children(node), scope);
                    self.out.push_str("</a>");
                }
                // These appear only in styles.
                NodeKind::Rule { .. } | NodeKind::Declaration { .. } => {}
            }
        }
    }

    fn nested(&mut self, node: &Node<'s>, scope: &Scope<'_, 's>, write: impl FnOnce(&mut Self)) {
        if self.depth == MAX_DEPTH {
            self.fail(
                scope,
                node.span,
                format!("elements nest more than {MAX_DEPTH} deep once components are filled in"),
            );
            return;
        }
        self.depth += 1;
        write(self);
        self.depth -= 1;
    }

    fn wrapped(&mut self, tag: &str, children: Children<'_, 's>, scope: &Scope<'_, 's>) {
        self.open_tag(tag);
        self.out.push('>');
        self.nodes(children, scope);
        self.close_tag(tag);
    }

    fn open_tag(&mut self, tag: &str) {
        self.out.push('<');
        self.out.push_str(tag);
    }

    fn close_tag(&mut self, tag: &str) {
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push('>');
    }

    fn call(&mut self, node: &Node<'s>, call: &Call<'s>, scope: &Scope<'_, 's>) {
        self.cost += CALL_COST;
        let caller = &self.files[scope.file];
        let Some(&Some(target)) = caller.imports.get(call.name) else {
            return;
        };
        let args = caller.file.ast.args(call);
        let mut values = Vec::new();
        for prop in self.files[target].file.props() {
            let arg = args.iter().find(|arg| arg.name == prop.name);
            let Some(arg) = arg.or(prop.default.as_ref()) else {
                continue;
            };
            values.push((prop.name, self.evaluate(arg, prop.kind, scope)));
        }
        let ast = &self.files[target].file.ast;
        let has_content = caller.file.ast.children(node).next().is_some();
        let inner = Scope {
            file: target,
            values,
            content: has_content.then_some((node, scope)),
        };
        self.nodes(ast.body(), &inner);
    }

    /// The value of a prop, from what the call passes or from its default.
    fn evaluate<'x>(
        &mut self,
        arg: &Attr<'s>,
        kind: hotfoil_syntax::PropType,
        scope: &'x Scope<'_, 's>,
    ) -> Value<'x>
    where
        's: 'x,
    {
        let Some(value) = arg.value else {
            return Value::Bool(true);
        };
        if let Some((name, _)) = value.single_value() {
            return match scope.value(name) {
                Some(Value::Text(text)) => Value::Text(Cow::Borrowed(text)),
                Some(Value::Bool(on)) => Value::Bool(*on),
                None => Value::Bool(false),
            };
        }
        if kind == hotfoil_syntax::PropType::Bool {
            return Value::Bool(as_bool(value) == Some(true));
        }
        let mut parts = value.parts();
        if let (Some(Part::Text(text)), None) = (parts.next(), parts.next()) {
            return Value::Text(Cow::Borrowed(text));
        }
        let mut text = String::new();
        for piece in pieces(value, scope) {
            text.push_str(piece);
            // Passing `{x}{x}` along doubles the text at every level.
            self.cost += piece.len();
            self.check_size(scope, arg.span);
            if self.failure.is_some() {
                break;
            }
        }
        Value::Text(Cow::Owned(text))
    }

    fn element(&mut self, node: &Node<'s>, element: &Element<'s>, scope: &Scope<'_, 's>) {
        let tag = element.tag;
        self.open_tag(tag);
        self.attributes(element, scope);
        self.out.push('>');
        if !VOID.contains(&tag) {
            let ast = &self.files[scope.file].file.ast;
            self.nodes(ast.children(node), scope);
            self.close_tag(tag);
        }
    }

    /// Writes `id`, then `class`, then the rest in source order. The parser has
    /// made sure that each comes from shorthand or an attribute, not both.
    fn attributes(&mut self, element: &Element<'s>, scope: &Scope<'_, 's>) {
        let checked = &self.files[scope.file];
        let attrs = checked.file.ast.attrs(element);
        let named = |name: &str| attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name));
        let (id, class) = (named("id"), named("class"));

        if let Some(name) = element.id() {
            self.out.push_str(" id=\"");
            self.out.push_str(name);
            self.out.push('"');
        } else if let Some(attr) = id {
            self.attribute(attr, scope);
        }

        let mut separator = " class=\"";
        for name in element.classes() {
            self.out.push_str(separator);
            self.out.push_str(name);
            if checked.sheet.classes.contains(name) {
                self.out.push_str(checked.suffix.as_str());
            }
            separator = " ";
        }
        if separator == " " {
            self.out.push('"');
        } else if let Some(attr) = class {
            self.attribute(attr, scope);
        }

        for attr in attrs {
            let written = [id, class]
                .into_iter()
                .flatten()
                .any(|a| std::ptr::eq(a, attr));
            if !written {
                self.attribute(attr, scope);
            }
        }
    }

    fn attribute(&mut self, attr: &Attr<'s>, scope: &Scope<'_, 's>) {
        let mut value = attr.value;
        if let Some((name, _)) = value.and_then(Str::single_value)
            && let Some(Value::Bool(on)) = scope.value(name)
        {
            if !on {
                return;
            }
            value = None;
        }
        self.out.push(' ');
        self.out.push_str(attr.name);
        let Some(value) = value else {
            return;
        };
        self.out.push_str("=\"");
        if is_url_attribute(attr.name) {
            self.url(value, attr.span, scope);
        } else {
            for piece in pieces(value, scope) {
                self.attribute_text(piece);
                self.check_size(scope, attr.span);
                if self.failure.is_some() {
                    return;
                }
            }
        }
        self.out.push('"');
    }

    /// Writes a URL into an attribute. Its text was checked before, but values
    /// can make `javascript:` out of harmless pieces.
    fn url(&mut self, url: Str<'s>, span: Span, scope: &Scope<'_, 's>) {
        if is_javascript(pieces(url, scope)) {
            self.fail(scope, span, "`javascript:` URLs are not allowed");
        }
        for piece in pieces(url, scope) {
            self.attribute_text(piece);
            self.check_size(scope, span);
            if self.failure.is_some() {
                return;
            }
        }
    }

    fn str(&mut self, text: Str<'s>, span: Span, scope: &Scope<'_, 's>) {
        for piece in pieces(text, scope) {
            self.text(piece);
            self.check_size(scope, span);
            if self.failure.is_some() {
                return;
            }
        }
    }

    // Escaping happens in these two functions, plus the checks on CSS.

    /// Appends text between tags.
    fn text(&mut self, text: &str) {
        self.escaped(text, |b| match b {
            b'&' => Some("&amp;"),
            b'<' => Some("&lt;"),
            _ => None,
        });
    }

    /// Appends text inside a double-quoted attribute value.
    fn attribute_text(&mut self, text: &str) {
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

/// The text of `value` with its values filled in.
fn pieces<'x, 's: 'x>(value: Str<'s>, scope: &'x Scope<'_, 's>) -> impl Iterator<Item = &'x str> {
    value.parts().map(|part| match part {
        Part::Text(text) => text,
        Part::Value(name, _) => scope.text(name),
    })
}
