use crate::Span;

/// A parsed `.foil` file. All text is borrowed from the source.
///
/// Nodes live in one `Vec` and are linked by index. Indices stay private:
/// callers walk the tree with [`Ast::body`], [`Ast::style`] and
/// [`Ast::children`], so there is no way to look up a node that is not there.
#[derive(Clone, Debug, Default)]
pub struct Ast<'s> {
    pub(crate) nodes: Vec<Node<'s>>,
    pub(crate) attrs: Vec<Attr<'s>>,
    pub(crate) first_body: Option<NodeId>,
    pub(crate) first_style: Option<NodeId>,
    pub(crate) first_global: Option<NodeId>,
    pub(crate) first_head: Option<NodeId>,
    /// The `@page` block, if there is one.
    pub page: Option<Page<'s>>,
    /// Every `@theme` entry, in source order.
    pub theme: Vec<ThemeToken<'s>>,
    /// The `@theme` directive itself, if there is one.
    pub theme_span: Option<Span>,
    /// Every `@use`, in source order.
    pub uses: Vec<Use<'s>>,
    /// Every `@data`, in source order.
    pub data: Vec<Data<'s>>,
    /// Every `@pages`, in source order.
    pub listings: Vec<Listing<'s>>,
    /// Every `@font`, in source order.
    pub fonts: Vec<Font<'s>>,
    /// The first `@style global` directive, if there is one.
    pub global_span: Option<Span>,
    /// The `@head` directive, if there is one.
    pub head_span: Option<Span>,
    /// Every `@props` entry, in source order.
    pub props: Vec<Prop<'s>>,
    /// The `@props` directive itself, if there is one.
    pub props_span: Option<Span>,
    /// The `@slot`, if there is one.
    pub slot_span: Option<Span>,
}

impl<'s> Ast<'s> {
    /// The top-level elements and text, in source order.
    #[must_use]
    pub fn body(&self) -> Children<'_, 's> {
        self.siblings(self.first_body)
    }

    /// What is directly in `@head`, in source order.
    #[must_use]
    pub fn head(&self) -> Children<'_, 's> {
        self.siblings(self.first_head)
    }

    /// The top-level rules of every `@style global` block, joined in source
    /// order.
    #[must_use]
    pub fn global_style(&self) -> Children<'_, 's> {
        self.siblings(self.first_global)
    }

    /// The top-level rules of every `@style` block, joined in source order.
    #[must_use]
    pub fn style(&self) -> Children<'_, 's> {
        self.siblings(self.first_style)
    }

    /// The paths that `@markdown` names, wherever they are.
    pub fn markdown(&self) -> impl Iterator<Item = &'s str> {
        self.nodes.iter().filter_map(|node| match node.kind {
            NodeKind::Markdown { path } => Some(path),
            _ => None,
        })
    }

    /// The children of `node`. An element's own text comes before its block.
    #[must_use]
    pub fn children(&self, node: &Node<'s>) -> Children<'_, 's> {
        self.siblings(node.first_child)
    }

    /// The attributes of `element`, in source order and without shorthand.
    #[must_use]
    pub fn attrs(&self, element: &Element<'s>) -> &[Attr<'s>] {
        self.attr_range(element.attrs)
    }

    /// The props passed by `call`, in source order.
    #[must_use]
    pub fn args(&self, call: &Call<'s>) -> &[Attr<'s>] {
        self.attr_range(call.args)
    }

    fn attr_range(&self, (start, end): (u32, u32)) -> &[Attr<'s>] {
        self.attrs
            .get(start as usize..end as usize)
            .unwrap_or_default()
    }

    fn siblings(&self, next: Option<NodeId>) -> Children<'_, 's> {
        Children {
            nodes: &self.nodes,
            next,
        }
    }
}

/// An index into `Ast::nodes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NodeId(pub(crate) u32);

/// One node of the tree.
#[derive(Clone, Debug)]
pub struct Node<'s> {
    /// Where the node is. For an element this is the tag with its shorthand;
    /// for a rule or declaration, the line without surrounding whitespace.
    pub span: Span,
    /// What the node is.
    pub kind: NodeKind<'s>,
    pub(crate) first_child: Option<NodeId>,
    pub(crate) next: Option<NodeId>,
}

/// The kinds of node. The last two appear in styles, the rest in the
/// body or in `@head`.
#[derive(Clone, Copy, Debug)]
pub enum NodeKind<'s> {
    /// An element. Its children are its inline text, then its block.
    Element(Element<'s>),
    /// `Card title="x"`. Its children are what goes into the slot.
    Call(Call<'s>),
    /// `@slot`. Its children are used if the call has none.
    Slot,
    /// `@for item in list`. The block is the children.
    For {
        /// The name that the block uses for each item.
        item: &'s str,
        /// The path of the list, such as `shop.coffees`. The node's span ends
        /// where this ends.
        list: &'s str,
    },
    /// `@if condition`. The block is the children.
    If {
        /// The path of the value to look at. The node's span ends where this
        /// ends.
        condition: &'s str,
    },
    /// `@else`. Always the next sibling of an [`NodeKind::If`].
    Else,
    /// `@markdown "path"`. The node's span ends after the closing quote.
    Markdown {
        /// The path, with the same guarantees as [`Use::path`].
        path: &'s str,
    },
    /// A run of plain text.
    Text(Str<'s>),
    /// `*emphasis*`
    Emphasis,
    /// `**strong**`
    Strong,
    /// `` `code` ``. Has no children.
    Code(Str<'s>),
    /// `[label](/url)`. The label is the children.
    Link {
        /// The URL.
        url: Str<'s>,
    },
    /// A selector or at-rule. The block is the children.
    Rule {
        /// Everything on the line, for example `a:hover`.
        prelude: &'s str,
    },
    /// `property: value`. The value ends where the node's span ends.
    Declaration {
        /// The property name.
        property: &'s str,
        /// The trimmed value, with any `$name` left in place.
        value: &'s str,
    },
}

/// The tag and shorthand of an element. See [`Ast::attrs`] for attributes.
#[derive(Clone, Copy, Debug)]
pub struct Element<'s> {
    /// The tag, or `div` if the source leaves it out.
    pub tag: &'s str,
    /// `.card#main.wide`, as written.
    pub(crate) shorthand: &'s str,
    pub(crate) attrs: (u32, u32),
}

impl<'s> Element<'s> {
    /// The `#id`, if there is one.
    #[must_use]
    pub fn id(&self) -> Option<&'s str> {
        self.shorthand_names('#').next()
    }

    /// The `.class` names, in source order.
    pub fn classes(&self) -> impl Iterator<Item = &'s str> + use<'s> {
        self.shorthand_names('.')
    }

    fn shorthand_names(&self, sigil: char) -> impl Iterator<Item = &'s str> + use<'s> {
        self.shorthand
            .split_inclusive(['.', '#'])
            .scan(' ', move |before, piece| {
                // Each piece ends with the sigil of the name that follows it.
                let name = piece.trim_end_matches(['.', '#']);
                let own = *before;
                *before = piece.chars().next_back().unwrap_or(' ');
                Some((own == sigil).then_some(name))
            })
            .flatten()
    }
}

/// A use of a component.
#[derive(Clone, Copy, Debug)]
pub struct Call<'s> {
    /// The name given by `@use`.
    pub name: &'s str,
    pub(crate) args: (u32, u32),
}

/// `@use "components/card.foil" as Card`.
#[derive(Clone, Copy, Debug)]
pub struct Use<'s> {
    /// The whole line.
    pub span: Span,
    /// The path, relative to the site directory. It has no `..` or empty
    /// parts, so joining it to that directory cannot lead out of it.
    pub path: &'s str,
    /// The name used for calls.
    pub name: &'s str,
}

/// `@data coffees from "data/coffees.toml"`.
#[derive(Clone, Copy, Debug)]
pub struct Data<'s> {
    /// The whole line.
    pub span: Span,
    /// The top-level key to take from the file, and the name it gets here.
    pub name: &'s str,
    /// The path, with the same guarantees as [`Use::path`].
    pub path: &'s str,
}

/// `@pages posts from "pages/blog"`.
#[derive(Clone, Copy, Debug)]
pub struct Listing<'s> {
    /// The whole line.
    pub span: Span,
    /// The name that the list gets.
    pub name: &'s str,
    /// The directory, relative to the site directory, without a `/` at either
    /// end. It has the same guarantees as [`Use::path`].
    pub directory: &'s str,
}

/// `@font "Inter" 100-900 italic from "/inter.woff2"`.
#[derive(Clone, Copy, Debug)]
pub struct Font<'s> {
    /// The whole line.
    pub span: Span,
    /// The name for `font-family`: letters, digits, spaces and `-`.
    pub family: &'s str,
    /// The weight, or the lightest and heaviest of a variable font.
    pub weight: Option<(u16, u16)>,
    /// Whether it is for italics.
    pub italic: bool,
    /// Its address, which starts with `/` and ends with `.woff2`. After the
    /// `/` it has the same guarantees as [`Use::path`].
    pub url: &'s str,
}

/// `name: type` or `name: type = default` in `@props`.
#[derive(Clone, Copy, Debug)]
pub struct Prop<'s> {
    /// The name.
    pub span: Span,
    /// The name.
    pub name: &'s str,
    /// The type.
    pub kind: PropType,
    /// The default. A prop without one is required.
    pub default: Option<Attr<'s>>,
}

/// The type of a prop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropType {
    /// Any text.
    String,
    /// A URL that does not run a script.
    Url,
    /// A decimal number, written out as it was given.
    Number,
    /// On or off.
    Bool,
}

impl PropType {
    /// The name used in source.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Url => "url",
            Self::Number => "number",
            Self::Bool => "bool",
        }
    }
}

/// An attribute.
#[derive(Clone, Copy, Debug)]
pub struct Attr<'s> {
    /// The name and value.
    pub span: Span,
    /// The name as written.
    pub name: &'s str,
    /// The value, or `None` for a flag.
    pub value: Option<Str<'s>>,
}

/// Source text that may contain backslash escapes and `{name}` values.
///
/// Resolving escapes would mean copying, so output code writes the pieces from
/// [`Str::parts`] one after another instead.
#[derive(Clone, Copy, Debug)]
pub struct Str<'s> {
    raw: &'s str,
    start: u32,
    literal: bool,
}

/// A piece of a [`Str`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part<'s> {
    /// Text, without its escaping backslash.
    Text(&'s str),
    /// `{name}` or a field of it, as in `{coffee.name}`: the path without the
    /// braces, and the position of the whole.
    Value(&'s str, Span),
}

impl<'s> Str<'s> {
    /// Text in which a backslash escapes the next character and `{name}` is a
    /// value. The parser has checked both.
    pub(crate) fn quoted(raw: &'s str, start: usize) -> Self {
        let bytes = raw.as_bytes();
        Self {
            raw,
            start: start as u32,
            // Text is walked more than once, and most has nothing to resolve.
            literal: !bytes.contains(&b'\\') && !bytes.contains(&b'{'),
        }
    }

    /// Text in which every character is ordinary.
    pub(crate) fn literal(raw: &'s str, start: usize) -> Self {
        Self {
            raw,
            start: start as u32,
            literal: true,
        }
    }

    /// The pieces, borrowed from the source.
    #[must_use]
    pub fn parts(self) -> Parts<'s> {
        Parts(self)
    }

    /// Whether there is any `{name}` in it. Cheap for text without one.
    #[must_use]
    pub fn has_values(self) -> bool {
        !self.literal && self.parts().any(|part| matches!(part, Part::Value(..)))
    }

    /// The name and position in `{name}`, if there is nothing else.
    #[must_use]
    pub fn single_value(self) -> Option<(&'s str, Span)> {
        if self.literal || !self.raw.starts_with('{') {
            return None;
        }
        let mut parts = self.parts();
        match (parts.next(), parts.next()) {
            (Some(Part::Value(name, span)), None) => Some((name, span)),
            _ => None,
        }
    }
}

/// Iterator over the pieces of a [`Str`].
#[derive(Clone, Debug)]
pub struct Parts<'s>(Str<'s>);

impl<'s> Parts<'s> {
    /// Splits off the first `len` bytes.
    fn take(&mut self, len: usize) -> &'s str {
        let (taken, rest) = self.0.raw.split_at(len);
        self.0.raw = rest;
        self.0.start += len as u32;
        taken
    }
}

impl<'s> Iterator for Parts<'s> {
    type Item = Part<'s>;

    fn next(&mut self) -> Option<Part<'s>> {
        let raw = self.0.raw;
        if raw.is_empty() {
            return None;
        }
        if self.0.literal {
            return Some(Part::Text(self.take(raw.len())));
        }
        if raw.starts_with('{') {
            let start = self.0.start;
            let whole = self.take(raw.find('}').map_or(raw.len(), |i| i + 1));
            let name = whole.trim_start_matches('{').trim_end_matches('}');
            return Some(Part::Value(name, Span::new(start, self.0.start)));
        }
        if raw.starts_with('\\') {
            self.take(1);
        }
        let text = self.0.raw;
        // The first character is ordinary: either it was just escaped, or it
        // is neither a backslash nor a brace.
        let first = text.chars().next().map_or(0, char::len_utf8);
        let end = text[first..]
            .find(['\\', '{'])
            .map_or(text.len(), |i| first + i);
        Some(Part::Text(self.take(end)))
    }
}

/// The contents of `@page`. Values are literal, with no escapes.
#[derive(Clone, Copy, Debug)]
pub struct Page<'s> {
    /// The `@page` directive itself.
    pub span: Span,
    /// The title. `None` only if the source has an error.
    pub title: Option<&'s str>,
    /// The meta description.
    pub description: Option<&'s str>,
    /// The document language, if set.
    pub lang: Option<&'s str>,
}

/// One `name: value` line of `@theme`.
#[derive(Clone, Copy, Debug)]
pub struct ThemeToken<'s> {
    /// The whole entry. The value ends where the span ends.
    pub span: Span,
    /// The name, without `--`.
    pub name: &'s str,
    /// The trimmed CSS value.
    pub value: &'s str,
}

/// Iterator over sibling nodes.
#[derive(Clone, Debug)]
pub struct Children<'a, 's> {
    nodes: &'a [Node<'s>],
    next: Option<NodeId>,
}

impl<'a, 's> Iterator for Children<'a, 's> {
    type Item = &'a Node<'s>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.nodes.get(self.next?.0 as usize)?;
        self.next = node.next;
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_resolve_escapes_and_find_values() {
        let parts = |raw| Str::quoted(raw, 10).parts().collect::<Vec<_>>();
        let text = |texts: &[&'static str]| -> Vec<_> {
            texts.iter().map(|text| Part::Text(text)).collect()
        };
        assert_eq!(parts(""), []);
        assert_eq!(parts("plain"), text(&["plain"]));
        assert_eq!(parts(r"a \*b\* c"), text(&["a ", "*b", "* c"]));
        assert_eq!(parts(r"\\\\n"), text(&[r"\", r"\n"]));
        assert_eq!(parts(r"\{x\}"), text(&["{x", "}"]));
        let value = |name, start, end| Part::Value(name, Span::new(start, end));
        assert_eq!(
            parts("é{a}{bc}d"),
            [
                Part::Text("é"),
                value("a", 12, 15),
                value("bc", 15, 19),
                Part::Text("d")
            ]
        );
        // Not something the parser produces, but it must not panic.
        assert_eq!(parts(r"\"), text(&[""]));
        assert_eq!(parts("{x"), [value("x", 10, 12)]);
        assert_eq!(
            Str::literal(r"a\*{b}", 0).parts().collect::<Vec<_>>(),
            text(&[r"a\*{b}"])
        );
    }

    #[test]
    fn a_single_value_stands_alone() {
        let single = |raw| Str::quoted(raw, 0).single_value().map(|(name, _)| name);
        assert_eq!(single("{a}"), Some("a"));
        for raw in ["", "a", "{a} ", "{a}{b}", r"\{a\}"] {
            assert_eq!(single(raw), None, "{raw}");
        }
    }

    #[test]
    fn shorthand_splits_into_id_and_classes() {
        let element = |shorthand| Element {
            tag: "p",
            shorthand,
            attrs: (0, 0),
        };
        let mixed = element(".a#x.b-c");
        assert_eq!(mixed.id(), Some("x"));
        assert_eq!(mixed.classes().collect::<Vec<_>>(), ["a", "b-c"]);
        assert_eq!(element("").id(), None);
        assert_eq!(element("").classes().count(), 0);
    }
}
