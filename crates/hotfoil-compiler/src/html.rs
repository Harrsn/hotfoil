//! Elements, attributes and text.

use hotfoil_syntax::{Attr, Children, Element, Node, NodeKind, Str};

use crate::emit::Emitter;

const VOID: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Attributes that a browser navigates to or loads.
const URL_ATTRIBUTES: [&str; 4] = ["action", "formaction", "href", "src"];

impl<'a, 's> Emitter<'a, 's> {
    /// Recursion is bounded: the parser limits how deep elements nest.
    pub(crate) fn body(&mut self, nodes: Children<'a, 's>) {
        for node in nodes {
            if self.is_stopped() {
                return;
            }
            match node.kind {
                NodeKind::Element(element) => self.element(node, &element),
                NodeKind::Text(text) => self.str(text),
                NodeKind::Emphasis => self.wrapped("em", node),
                NodeKind::Strong => self.wrapped("strong", node),
                NodeKind::Code(text) => {
                    self.out.push_str("<code>");
                    self.str(text);
                    self.out.push_str("</code>");
                }
                NodeKind::Link { url } => {
                    if is_javascript([url]) {
                        self.report(node.span, "`javascript:` URLs are not allowed");
                    }
                    self.out.push_str("<a href=\"");
                    self.attribute_text(url);
                    self.out.push_str("\">");
                    self.body(self.ast.children(node));
                    self.out.push_str("</a>");
                }
                // These appear only in styles.
                NodeKind::Rule { .. } | NodeKind::Declaration { .. } => {}
            }
        }
    }

    fn wrapped(&mut self, tag: &str, node: &'a Node<'s>) {
        self.open_tag(tag);
        self.out.push('>');
        self.body(self.ast.children(node));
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

    fn str(&mut self, text: Str<'s>) {
        for part in text.parts() {
            self.text(part);
        }
    }

    fn element(&mut self, node: &'a Node<'s>, element: &Element<'s>) {
        let tag = element.tag;
        if let Some(help) = reserved(tag) {
            self.report(node.span, format!("`{tag}` cannot be used as an element"))
                .help(help);
        }
        self.open_tag(tag);
        self.attributes(element);
        self.out.push('>');

        let mut children = self.ast.children(node);
        if VOID.contains(&tag) {
            if children.next().is_some() {
                self.report(node.span, format!("`{tag}` cannot have content"))
                    .help("HTML has no closing tag for it; put the content next to it");
            }
            return;
        }
        self.body(children);
        self.close_tag(tag);
    }

    /// Writes `id`, then `class`, then the rest in source order. The parser has
    /// made sure that each comes from shorthand or an attribute, not both.
    fn attributes(&mut self, element: &Element<'s>) {
        let attrs = self.ast.attrs(element);
        let named = |name: &str| attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name));
        let (id, class) = (named("id"), named("class"));

        if let Some(name) = element.id() {
            self.out.push_str(" id=\"");
            self.out.push_str(name);
            self.out.push('"');
        } else if let Some(attr) = id {
            self.attribute(attr);
        }

        let mut separator = " class=\"";
        for name in element.classes() {
            self.out.push_str(separator);
            self.out.push_str(name);
            separator = " ";
        }
        if separator == " " {
            self.out.push('"');
        } else if let Some(attr) = class {
            self.attribute(attr);
        }

        for attr in attrs {
            let written = [id, class]
                .into_iter()
                .flatten()
                .any(|a| std::ptr::eq(a, attr));
            if !written {
                self.attribute(attr);
            }
        }
    }

    fn attribute(&mut self, attr: &Attr<'s>) {
        self.out.push(' ');
        self.out.push_str(attr.name);
        let Some(value) = attr.value else {
            return;
        };
        let is_url = URL_ATTRIBUTES
            .iter()
            .any(|name| attr.name.eq_ignore_ascii_case(name));
        if is_url && is_javascript(value.parts()) {
            self.report(attr.span, "`javascript:` URLs are not allowed");
        }
        self.out.push_str("=\"");
        for part in value.parts() {
            self.attribute_text(part);
        }
        self.out.push('"');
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
        "script" => Some("scripts are not part of Phase 1"),
        _ => None,
    }
}

/// Whether a browser would run this URL as a script. Browsers skip control
/// characters and spaces at the start, and tabs and line breaks anywhere.
fn is_javascript<'u>(url: impl IntoIterator<Item = &'u str>) -> bool {
    let mut url = url
        .into_iter()
        .flat_map(str::bytes)
        .skip_while(|b| *b <= b' ')
        .filter(|b| !matches!(b, b'\t' | b'\n' | b'\r'));
    b"javascript:"
        .iter()
        .all(|expected| url.next().is_some_and(|b| b.eq_ignore_ascii_case(expected)))
}
