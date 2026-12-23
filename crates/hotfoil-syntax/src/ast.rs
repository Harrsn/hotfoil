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
    /// The `@page` block, if there is one.
    pub page: Option<Page<'s>>,
    /// Every `@theme` entry, in source order.
    pub theme: Vec<ThemeToken<'s>>,
}

impl<'s> Ast<'s> {
    /// The top-level elements and text, in source order.
    #[must_use]
    pub fn body(&self) -> Children<'_, 's> {
        self.siblings(self.first_body)
    }

    /// The top-level rules of every `@style` block, joined in source order.
    #[must_use]
    pub fn style(&self) -> Children<'_, 's> {
        self.siblings(self.first_style)
    }

    /// The children of `node`. An element's own text comes before its block.
    #[must_use]
    pub fn children(&self, node: &Node<'s>) -> Children<'_, 's> {
        self.siblings(node.first_child)
    }

    /// The attributes of `element`, in source order and without shorthand.
    #[must_use]
    pub fn attrs(&self, element: &Element<'s>) -> &[Attr<'s>] {
        let (start, end) = element.attrs;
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

/// The kinds of node. The first six appear in the body, the rest in styles.
#[derive(Clone, Copy, Debug)]
pub enum NodeKind<'s> {
    /// An element. Its children are its inline text, then its block.
    Element(Element<'s>),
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
        /// The URL exactly as written.
        url: &'s str,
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

/// Source text that may contain backslash escapes.
///
/// Resolving escapes would mean copying, so output code writes the pieces from
/// [`Str::parts`] one after another instead.
#[derive(Clone, Copy, Debug)]
pub struct Str<'s> {
    raw: &'s str,
    escaped: bool,
}

impl<'s> Str<'s> {
    /// Text in which a backslash escapes the next character.
    pub(crate) fn quoted(raw: &'s str) -> Self {
        Self { raw, escaped: true }
    }

    /// Text in which a backslash is an ordinary character.
    pub(crate) fn literal(raw: &'s str) -> Self {
        Self {
            raw,
            escaped: false,
        }
    }

    /// The text without its escaping backslashes, in borrowed pieces.
    #[must_use]
    pub fn parts(self) -> Parts<'s> {
        Parts {
            rest: self.raw,
            escaped: self.escaped,
        }
    }
}

/// Iterator over the pieces of a [`Str`].
#[derive(Clone, Debug)]
pub struct Parts<'s> {
    rest: &'s str,
    escaped: bool,
}

impl<'s> Iterator for Parts<'s> {
    type Item = &'s str;

    fn next(&mut self) -> Option<&'s str> {
        if self.rest.is_empty() {
            return None;
        }
        if !self.escaped {
            return Some(std::mem::take(&mut self.rest));
        }
        let text = self.rest.strip_prefix('\\').unwrap_or(self.rest);
        // The first character is never an escape: either it was just escaped,
        // or it is not a backslash.
        let first = text.chars().next().map_or(0, char::len_utf8);
        let end = text[first..].find('\\').map_or(text.len(), |i| first + i);
        let (part, rest) = text.split_at(end);
        self.rest = rest;
        Some(part)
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
    fn parts_drop_only_the_escaping_backslash() {
        let parts = |raw| Str::quoted(raw).parts().collect::<Vec<_>>();
        assert_eq!(parts(""), [""; 0]);
        assert_eq!(parts("plain"), ["plain"]);
        assert_eq!(parts(r"a \*b\* c"), ["a ", "*b", "* c"]);
        assert_eq!(parts(r"\\\\n"), [r"\", r"\n"]);
        assert_eq!(parts(r"\"), [""]);
        assert_eq!(Str::literal(r"a\*b").parts().collect::<Vec<_>>(), [r"a\*b"]);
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
