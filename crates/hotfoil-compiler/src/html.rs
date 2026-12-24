//! Writing a page. Every file has been checked, so all that can go wrong is
//! what only shows once components and loops are filled in.

use std::borrow::Cow;
use std::collections::HashSet;

use hotfoil_syntax::{
    Attr, Call, Children, Diagnostic, Element, Font, MAX_DEPTH, Node, NodeKind, Part, PropType,
    Span, Str,
};

use crate::MAX_PAGE_BYTES;
use crate::Page;
use crate::assets::{Images, open_picture, proportional};
use crate::check::{VOID, as_bool, is_javascript, is_number, is_url_attribute};
use crate::data::{Data, Kinds};
use crate::escape;
use crate::library::{Checked, Index, Site};
use crate::markdown::MarkdownFile;

/// What a call or one turn of a loop costs against [`MAX_PAGE_BYTES`], even if it writes nothing.
const STEP_COST: usize = 64;

/// Why a page could not be written.
pub(crate) struct Failure {
    pub(crate) file: Index,
    pub(crate) diagnostic: Diagnostic,
}

/// Writes a page, which needs the styles of `components`.
pub(crate) fn page(site: &Site<'_>, page: Index, components: &[usize]) -> Result<Page, Failure> {
    let source = match page {
        Index::Foil(i) => site.files[i].file.source.len(),
        Index::Markdown(i) => site.markdown[i].html.len(),
        Index::Data(_) => 0,
    };
    let mut writer = Writer {
        site,
        files: &site.files,
        // Tags and escapes add to the source, indentation is dropped.
        out: String::with_capacity(source + source / 2 + 256),
        depth: 0,
        cost: 0,
        images: Images::default(),
        in_picture: false,
        head: String::new(),
        in_head: false,
        written: HashSet::new(),
        failure: None,
    };
    let (head_at, styles_at) = writer.document(page, components);
    if let Some(failure) = writer.failure {
        return Err(failure);
    }
    // Only now is it known what the images need.
    let mut html = writer.out;
    let styles = writer.images.styles();
    if !styles.is_empty() {
        let has_styles = html[styles_at..].starts_with(STYLE);
        if has_styles {
            html.insert_str(styles_at + STYLE.len(), &styles);
        } else {
            html.insert_str(styles_at, &format!("{STYLE}{styles}</style>"));
        }
    }
    // Last, because it comes before the styles.
    if !writer.head.is_empty() {
        html.insert_str(head_at, &writer.head);
    }
    let mut assets = writer.images.used;
    if site.assets.is_some() {
        let fonts = fonts(site, page, components);
        assets.extend(fonts.iter().map(|font| font.url.to_owned()));
    }
    Ok(Page {
        html,
        assets: assets.into_iter().collect(),
    })
}

const STYLE: &str = "<style>";

/// The fonts of a page and its components, each once.
fn fonts<'a, 's>(site: &'a Site<'s>, page: Index, components: &[usize]) -> Vec<&'a Font<'s>> {
    let own = match page {
        Index::Foil(i) => Some(i),
        _ => None,
    };
    let mut fonts: Vec<&Font<'_>> = Vec::new();
    for font in components
        .iter()
        .chain(&own)
        .flat_map(|i| &site.files[*i].file.ast.fonts)
    {
        let key = |font: &Font<'s>| (font.family, font.weight, font.italic, font.url);
        if !fonts.iter().any(|other| key(other) == key(font)) {
            fonts.push(font);
        }
    }
    fonts
}

struct Writer<'a, 's> {
    site: &'a Site<'s>,
    files: &'a [Checked<'s>],
    out: String,
    /// How many elements, calls and slots enclose the current node.
    depth: usize,
    /// Work that does not show in `out`.
    cost: usize,
    images: Images,
    /// Whether a `picture` from the source is open.
    in_picture: bool,
    /// The tags from `@head`. While one is being written, this is the rest of
    /// the page instead.
    head: String,
    in_head: bool,
    /// Every tag in `head`, so that a component used twice adds them once.
    written: HashSet<String>,
    failure: Option<Failure>,
}

/// What the names in a file mean while it is being written.
struct Scope<'x, 's> {
    file: usize,
    values: &'x [(&'s str, Value<'x, 's>)],
    /// Inside `@for`, where in which list this is.
    item: Option<Item<'s>>,
    /// The scope around an `@for`, in the same file.
    outer: Option<&'x Scope<'x, 's>>,
    content: Option<Content<'x, 's>>,
}

/// What goes into `@slot`.
#[derive(Clone, Copy)]
enum Content<'x, 's> {
    /// The children of a call, and the scope they were written in.
    Children(&'x Node<'s>, &'x Scope<'x, 's>),
    /// The text of a Markdown page.
    Markdown(&'x MarkdownFile<'s>),
}

/// What the document says about itself.
struct Head<'x> {
    title: &'x str,
    description: Option<&'x str>,
    lang: &'x str,
}

#[derive(Clone, Copy)]
struct Item<'s> {
    list: &'s str,
    /// Counted from one, for people.
    number: usize,
}

/// The value of a name.
enum Value<'x, 's> {
    Text(Cow<'x, str>),
    Bool(bool),
    Data(&'x Data<'s>),
}

/// The value at a path.
#[derive(Clone, Copy)]
enum Found<'v, 's> {
    /// Text, and whether it is a number.
    Text(&'v str, bool),
    Bool(bool),
    List(&'v [Data<'s>]),
    Table,
    /// The path is fine, but this item does not have it.
    Missing,
}

impl<'v, 's> From<&'v Data<'s>> for Found<'v, 's> {
    fn from(data: &'v Data<'s>) -> Self {
        match data {
            Data::Text(text) => Self::Text(text, false),
            Data::Number(text) => Self::Text(text, true),
            Data::Bool(on) => Self::Bool(*on),
            Data::List(items) => Self::List(items),
            Data::Table(_) => Self::Table,
        }
    }
}

impl Found<'_, '_> {
    /// Whether there is something to show.
    fn is_there(self) -> bool {
        match self {
            Self::Text(text, _) => !text.is_empty(),
            Self::Bool(on) => on,
            Self::List(items) => !items.is_empty(),
            Self::Table => true,
            Self::Missing => false,
        }
    }
}

impl<'a, 's> Writer<'a, 's> {
    /// Returns where the tags from `@head` go, and where the styles start or
    /// would if there were any.
    fn document(&mut self, page: Index, components: &[usize]) -> (usize, usize) {
        let site = self.site;
        let head = match page {
            Index::Foil(i) => {
                let page = site.files[i].file.ast.page;
                Head {
                    title: page.and_then(|p| p.title).unwrap_or_default(),
                    description: page.and_then(|p| p.description),
                    lang: page.and_then(|p| p.lang).unwrap_or("en"),
                }
            }
            Index::Markdown(i) => {
                let front = site.markdown[i].front.as_ref();
                let get = |key| match front?.values.get(key) {
                    Some(Data::Text(text)) => Some(text.as_ref()),
                    _ => None,
                };
                Head {
                    title: get("title").unwrap_or_default(),
                    description: get("description"),
                    lang: get("lang").unwrap_or("en"),
                }
            }
            Index::Data(_) => return (0, 0),
        };
        self.out.push_str("<!doctype html><html lang=\"");
        escape::attribute(&mut self.out, head.lang);
        self.out.push_str(
            "\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>",
        );
        escape::text(&mut self.out, head.title);
        self.out.push_str("</title>");
        if let Some(description) = head.description {
            self.out.push_str("<meta name=\"description\" content=\"");
            escape::attribute(&mut self.out, description);
            self.out.push_str("\">");
        }
        let head_at = self.out.len();
        let own = match page {
            Index::Foil(i) => Some(i),
            _ => None,
        };
        let fonts = fonts(site, page, components);
        for (i, font) in fonts.iter().enumerate() {
            if fonts[..i].iter().any(|earlier| earlier.url == font.url) {
                continue;
            }
            self.out.push_str("<link rel=\"preload\" href=\"");
            self.out.push_str(self.font_url(font));
            // Browsers load fonts this way even from the same site, and would
            // otherwise load them twice.
            self.out
                .push_str("\" as=\"font\" type=\"font/woff2\" crossorigin>");
        }
        let styles_at = self.out.len();
        self.styles(&fonts, own, components);
        self.out.push_str("</head><body>");
        match page {
            Index::Foil(i) => {
                let scope = Scope::new(i, &[], None);
                self.head(&scope);
                self.nodes(site.files[i].file.ast.body(), &scope);
            }
            Index::Markdown(i) => self.markdown_page(i),
            Index::Data(_) => {}
        }
        self.out.push_str("</body></html>");
        (head_at, styles_at)
    }

    /// Writes the `@head` of a file, with the values it has there.
    fn head(&mut self, scope: &Scope<'_, 's>) {
        let ast = &self.files[scope.file].file.ast;
        if ast.head_span.is_none() {
            return;
        }
        std::mem::swap(&mut self.out, &mut self.head);
        self.in_head = true;
        self.nodes(ast.head(), scope);
        self.in_head = false;
        std::mem::swap(&mut self.out, &mut self.head);
    }

    /// The parser made sure that this needs no escaping.
    fn font_url(&self, font: &Font<'s>) -> &'a str
    where
        's: 'a,
    {
        let assets = self.site.assets;
        assets.and_then(|a| a.font(font.url)).unwrap_or(font.url)
    }

    fn font_face(&mut self, font: &Font<'s>) {
        self.out.push_str("@font-face{font-family:\"");
        self.out.push_str(font.family);
        self.out.push_str("\";src:url(\"");
        self.out.push_str(self.font_url(font));
        self.out.push_str("\") format(\"woff2\")");
        if let Some((light, heavy)) = font.weight {
            self.out.push_str(&format!(";font-weight:{light}"));
            if heavy > light {
                self.out.push_str(&format!(" {heavy}"));
            }
        }
        if font.italic {
            self.out.push_str(";font-style:italic");
        }
        // Text shows in another font until this one is there.
        self.out.push_str(";font-display:swap}");
    }

    /// Writes the `<style>` element, if there is any CSS. The page comes last,
    /// so that it wins over its components.
    fn styles(&mut self, fonts: &[&Font<'s>], own: Option<usize>, components: &[usize]) {
        let files = self.files;
        let sheets = || components.iter().chain(&own).map(|i| &files[*i].sheet);
        let start = self.out.len();
        self.out.push_str(STYLE);
        fonts.iter().for_each(|font| self.font_face(font));

        let own_theme = own.map_or(&[][..], |i| &files[i].sheet.theme);
        let mut open = ":root{--";
        for (name, value) in sheets().flat_map(|sheet| &sheet.theme) {
            let is_own = own_theme.iter().any(|entry| std::ptr::eq(&entry.0, name));
            if !is_own && own_theme.iter().any(|entry| entry.0 == *name) {
                // The page has its own value for this one.
                continue;
            }
            self.out.push_str(open);
            self.out.push_str(name);
            self.out.push(':');
            self.out.push_str(value);
            open = ";--";
        }
        if open == ";--" {
            self.out.push('}');
        }
        sheets().for_each(|sheet| self.out.push_str(&sheet.globals));
        sheets().for_each(|sheet| self.out.push_str(&sheet.rules));
        if self.out.len() == start + STYLE.len() {
            self.out.truncate(start);
        } else {
            self.out.push_str("</style>");
        }
    }

    /// Writes a Markdown page into its layout. The front matter has been
    /// checked against the props.
    fn markdown_page(&mut self, page: usize) {
        let site = self.site;
        let file = &site.markdown[page];
        let Some(layout) = site.layout(page) else {
            self.markdown(file);
            return;
        };
        let nothing = Scope::new(layout, &[], None);
        let mut values = Vec::new();
        for prop in site.files[layout].file.props() {
            let given = file.front.as_ref().and_then(|f| f.values.get(prop.name));
            if let Some(value) = given {
                if let Data::Text(text) = value
                    && prop.kind == PropType::Url
                    && is_javascript([text.as_ref()])
                {
                    let front = file.front.as_ref();
                    let at = front.and_then(|f| f.keys.get(prop.name)).copied();
                    self.failure.get_or_insert_with(|| Failure {
                        file: Index::Markdown(page),
                        diagnostic: Diagnostic::new(
                            at.unwrap_or(Span::new(0, 0)),
                            "`javascript:` URLs are not allowed",
                        ),
                    });
                    return;
                }
                values.push((prop.name, Value::Data(value)));
            } else if let Some(default) = &prop.default {
                values.push((prop.name, self.evaluate(default, prop.kind, &nothing)));
            }
        }
        let scope = Scope::new(layout, &values, Some(Content::Markdown(file)));
        self.head(&scope);
        self.nodes(site.files[layout].file.ast.body(), &scope);
    }

    fn markdown(&mut self, file: &MarkdownFile<'s>) {
        self.out.push_str(&file.html);
        self.images.merge(&file.images);
    }

    fn fail(&mut self, scope: &Scope<'_, 's>, span: Span, message: impl Into<String>) {
        // The first is the cause. What follows may only be a consequence.
        self.failure.get_or_insert_with(|| Failure {
            file: Index::Foil(scope.file),
            diagnostic: Diagnostic::new(span, message),
        });
    }

    fn check_size(&mut self, scope: &Scope<'_, 's>, span: Span) {
        if self.out.len() + self.head.len() + self.cost > MAX_PAGE_BYTES {
            let limit = MAX_PAGE_BYTES / (1024 * 1024);
            self.fail(
                scope,
                span,
                format!(
                    "the page is larger than {limit} MiB once components and loops are filled in"
                ),
            );
        }
    }

    /// Recursion is bounded by `depth`, which counts across files.
    fn nodes(&mut self, nodes: Children<'_, 's>, scope: &Scope<'_, 's>) {
        let ast = &self.files[scope.file].file.ast;
        // Whether the last `@if` was false. The parser allows an `@else` only
        // right after one.
        let mut skipped = false;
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
                    Some(Content::Markdown(file)) => writer.markdown(file),
                    Some(Content::Children(call, outer)) => {
                        let ast = &writer.files[outer.file].file.ast;
                        writer.nodes(ast.children(call), outer);
                    }
                    None => writer.nodes(ast.children(node), scope),
                }),
                NodeKind::For { item, list } => self.nested(node, scope, |writer| {
                    writer.repeat(node, item, list, scope);
                }),
                NodeKind::If { condition } => {
                    skipped = !self.find(condition, scope).is_there();
                    if !skipped {
                        self.nested(node, scope, |writer| {
                            writer.nodes(ast.children(node), scope);
                        });
                    }
                }
                NodeKind::Else => {
                    if skipped {
                        self.nested(node, scope, |writer| {
                            writer.nodes(ast.children(node), scope);
                        });
                    }
                }
                NodeKind::Markdown { path } => {
                    if let Some(file) = self.site.markdown_file(path) {
                        self.markdown(file);
                    }
                }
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
                format!("elements nest more than {MAX_DEPTH} deep once components and loops are filled in"),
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

    fn repeat(&mut self, node: &Node<'s>, name: &'s str, list: &'s str, scope: &Scope<'_, 's>) {
        let site = self.site;
        let items = match find(site, list, scope) {
            Found::List(items) => items,
            // As in `@if`, missing is the same as empty.
            Found::Missing => return,
            found => {
                let at = Span::new(node.span.end - list.len() as u32, node.span.end);
                return self.unusable(list, found, "a list", at, scope);
            }
        };
        let ast = &self.files[scope.file].file.ast;
        for (i, item) in items.iter().enumerate() {
            self.cost += STEP_COST;
            self.check_size(scope, node.span);
            if self.failure.is_some() {
                return;
            }
            let inner = Scope {
                file: scope.file,
                values: &[(name, Value::Data(item))],
                item: Some(Item {
                    list,
                    number: i + 1,
                }),
                outer: Some(scope),
                content: scope.content,
            };
            self.nodes(ast.children(node), &inner);
        }
    }

    fn find<'v>(&self, path: &str, scope: &'v Scope<'_, 's>) -> Found<'v, 's>
    where
        'a: 'v,
    {
        find(self.site, path, scope)
    }

    /// Reports a value that is missing or of the wrong kind in this item. For
    /// everything that no item has, the checks before this were enough.
    fn unusable(
        &mut self,
        path: &str,
        found: Found<'_, 's>,
        needs: &str,
        span: Span,
        scope: &Scope<'_, 's>,
    ) {
        let place = scope.item_of(path).map_or(String::new(), |item| {
            format!(" in item {} of `{}`", item.number, item.list)
        });
        let kind = match found {
            Found::Missing => {
                let message = format!("`{path}` is missing{place}");
                self.fail(scope, span, message);
                let help = format!("add it to the data, or put this inside `@if {path}`");
                if let Some(failure) = &mut self.failure {
                    failure.diagnostic.help.get_or_insert(help);
                }
                return;
            }
            Found::Text(_, true) => Kinds::NUMBER,
            Found::Text(..) => Kinds::STRING,
            Found::Bool(_) => Kinds::BOOL,
            Found::List(_) => Kinds::LIST,
            Found::Table => Kinds::TABLE,
        };
        let kind = kind.name();
        self.fail(
            scope,
            span,
            format!("`{path}` is a {kind}{place}, but this needs {needs}"),
        );
    }

    /// The text of `part`, or `None` after reporting that it has none.
    fn piece<'v>(&mut self, part: Part<'s>, scope: &'v Scope<'_, 's>) -> Option<&'v str>
    where
        'a: 'v,
    {
        match part {
            Part::Text(text) => Some(text),
            Part::Value(path, span) => match self.find(path, scope) {
                Found::Text(text, _) => Some(text),
                found => {
                    self.unusable(path, found, "text", span, scope);
                    None
                }
            },
        }
    }

    fn call(&mut self, node: &Node<'s>, call: &Call<'s>, scope: &Scope<'_, 's>) {
        self.cost += STEP_COST;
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
        if self.failure.is_some() {
            return;
        }
        let ast = &self.files[target].file.ast;
        let has_content = caller.file.ast.children(node).next().is_some();
        let content = has_content.then_some(Content::Children(node, scope));
        let inner = Scope::new(target, &values, content);
        self.head(&inner);
        self.nodes(ast.body(), &inner);
    }

    /// The value of a prop, from what the call passes or from its default.
    fn evaluate<'x>(
        &mut self,
        arg: &Attr<'s>,
        kind: PropType,
        scope: &'x Scope<'_, 's>,
    ) -> Value<'x, 's>
    where
        'a: 'x,
    {
        let Some(value) = arg.value else {
            return Value::Bool(true);
        };
        if let Some((path, span)) = value.single_value() {
            let found = self.find(path, scope);
            return match (found, kind) {
                (Found::Bool(on), PropType::Bool) => Value::Bool(on),
                (Found::Text(text, _), PropType::Number) if !is_number(text) => {
                    self.unusable(path, found, "a number", span, scope);
                    Value::Bool(false)
                }
                (Found::Text(text, _), PropType::String | PropType::Url | PropType::Number) => {
                    Value::Text(Cow::Borrowed(text))
                }
                _ => {
                    let needs = format!("a {}", kind.name());
                    self.unusable(path, found, &needs, span, scope);
                    Value::Bool(false)
                }
            };
        }
        if kind == PropType::Bool {
            return Value::Bool(as_bool(value) == Some(true));
        }
        let mut parts = value.parts();
        if let (Some(Part::Text(text)), None) = (parts.next(), parts.next()) {
            return Value::Text(Cow::Borrowed(text));
        }
        let mut text = String::new();
        for part in value.parts() {
            let Some(piece) = self.piece(part, scope) else {
                break;
            };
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
        if tag == "img" && self.site.assets.is_some() {
            return self.image(node, element, scope);
        }
        let start = self.out.len();
        self.open_tag(tag);
        self.attributes(element, None, scope);
        self.out.push('>');
        if self.in_head {
            let tag = self.out[start..].to_owned();
            self.cost += tag.len();
            if !self.written.insert(tag) {
                self.out.truncate(start);
            }
        }
        if !VOID.contains(&tag) {
            let ast = &self.files[scope.file].file.ast;
            let was_in_picture = self.in_picture;
            self.in_picture |= tag == "picture";
            self.nodes(ast.children(node), scope);
            self.in_picture = was_in_picture;
            self.close_tag(tag);
        }
    }

    /// Writes an `img` with its size and, if there are any, smaller versions.
    fn image(&mut self, node: &Node<'s>, element: &Element<'s>, scope: &Scope<'_, 's>) {
        let ast = &self.files[scope.file].file.ast;
        let mut text = |name: &str| {
            let attrs = ast.attrs(element);
            let attr = attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name))?;
            let mut text = String::new();
            for part in attr.value?.parts() {
                text.push_str(self.piece(part, scope)?);
            }
            Some((text, attr.span))
        };
        let src = text("src");
        let (width, height) = (text("width"), text("height"));
        let (sizes, srcset) = (text("sizes"), text("srcset"));
        let is_lazy = text("loading").is_some_and(|(how, _)| how.eq_ignore_ascii_case("lazy"));
        if self.failure.is_some() {
            return;
        }

        let mut found = None;
        if let (Some(assets), Some((src, span))) = (self.site.assets, &src) {
            match assets.image(src) {
                Ok(image) => found = image,
                Err((message, help)) => {
                    self.fail(scope, *span, message);
                    if let (Some(help), Some(failure)) = (help, &mut self.failure) {
                        failure.diagnostic.help = Some(help);
                    }
                    return;
                }
            }
        }
        let is_sized = width.is_some() && height.is_some();
        let Some((url, image)) = found else {
            if !is_sized
                && let Some((src, span)) = &src
                && !src.is_empty()
                && !src.starts_with('/')
                && !src.contains(':')
            {
                let message = format!("`{src}` depends on the address of the page");
                self.fail(scope, *span, message);
                if let Some(failure) = &mut self.failure {
                    failure.diagnostic.help = Some(format!(
                        "start it with `/`, so that `/{src}` is `public/{src}`"
                    ));
                }
                return;
            }
            if !is_sized && src.is_some() {
                self.fail(
                    scope,
                    node.span,
                    "this image needs a `width` and a `height`",
                );
                if let Some(failure) = &mut self.failure {
                    failure.diagnostic.help = Some(
                        "without them the page jumps when it loads; images in `public` get theirs from the file"
                            .to_owned(),
                    );
                }
                return;
            }
            self.open_tag(element.tag);
            self.attributes(element, None, scope);
            self.out.push('>');
            return;
        };
        self.images.used.insert(url.to_owned());

        let mut given = [None, None];
        for (given, side) in given.iter_mut().zip([&width, &height]) {
            let Some((text, span)) = side else {
                continue;
            };
            *given = text.trim().parse::<u32>().ok().filter(|n| *n > 0);
            if given.is_none() && !is_sized {
                return self.fail(scope, *span, "this has to be a whole number of pixels");
            }
        }
        let shown = match given {
            [Some(width), _] => (width, proportional(width, image.width, image.height)),
            [None, Some(height)] => (proportional(height, image.height, image.width), height),
            [None, None] => (image.width, image.height),
        };
        let picture = !image.avif.is_empty() && !self.in_picture && srcset.is_none();
        if picture {
            let sizes = sizes.as_ref().map(|(sizes, _)| sizes.as_str());
            open_picture(&mut self.out, image, sizes, shown.0, is_lazy);
            self.images.pictures = true;
        }
        self.open_tag(element.tag);
        self.attributes(element, picture.then_some("sizes"), scope);
        if width.is_none() {
            self.out.push_str(&format!(" width=\"{}\"", shown.0));
        }
        if height.is_none() {
            self.out.push_str(&format!(" height=\"{}\"", shown.1));
        }
        self.images.sized |= !is_sized;
        self.out.push_str(if picture { "></picture>" } else { ">" });
    }

    /// Writes `id`, then `class`, then the rest in source order, without the
    /// one called `except`. The parser has made sure that each comes from
    /// shorthand or an attribute, not both.
    fn attributes(&mut self, element: &Element<'s>, except: Option<&str>, scope: &Scope<'_, 's>) {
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
            let left_out = except.is_some_and(|name| attr.name.eq_ignore_ascii_case(name));
            if !written && !left_out {
                self.attribute(attr, scope);
            }
        }
    }

    fn attribute(&mut self, attr: &Attr<'s>, scope: &Scope<'_, 's>) {
        let mut value = attr.value;
        if let Some((path, _)) = value.and_then(Str::single_value)
            && let Found::Bool(on) = self.find(path, scope)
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
            if attr.name.eq_ignore_ascii_case("style") {
                self.check_style(value, scope);
            }
            self.attribute_value(value, attr.span, scope);
        }
        self.out.push('"');
    }

    /// Makes sure that a value in the middle of `style` stays the value of its
    /// property. One that is the whole attribute is meant to be more.
    fn check_style(&mut self, style: Str<'s>, scope: &Scope<'_, 's>) {
        if style.single_value().is_some() {
            return;
        }
        for part in style.parts() {
            let Part::Value(path, span) = part else {
                continue;
            };
            let Found::Text(text, _) = self.find(path, scope) else {
                // Reported when it is written.
                continue;
            };
            let ends = |c| matches!(c, ';' | '{' | '}' | '\\' | '"' | '\'');
            let found = text.find(ends).or_else(|| text.find("/*"));
            if let Some(c) = found.and_then(|at| text[at..].chars().next()) {
                let message = format!("`{path}` contains `{c}`, which could end this style");
                self.fail(scope, span, message);
            }
        }
    }

    /// Writes a URL into an attribute. Its text was checked before, but values
    /// can make `javascript:` out of harmless pieces.
    fn url(&mut self, url: Str<'s>, span: Span, scope: &Scope<'_, 's>) {
        if url.has_values() {
            let site = self.site;
            let pieces = url.parts().map(|part| match part {
                Part::Text(text) => text,
                Part::Value(path, _) => match find(site, path, scope) {
                    Found::Text(text, _) => text,
                    // Reported when it is written, below.
                    _ => "",
                },
            });
            if is_javascript(pieces) {
                self.fail(scope, span, "`javascript:` URLs are not allowed");
            }
        }
        self.attribute_value(url, span, scope);
    }

    fn attribute_value(&mut self, value: Str<'s>, span: Span, scope: &Scope<'_, 's>) {
        for part in value.parts() {
            let Some(piece) = self.piece(part, scope) else {
                return;
            };
            escape::attribute(&mut self.out, piece);
            self.check_size(scope, span);
            if self.failure.is_some() {
                return;
            }
        }
    }

    fn str(&mut self, text: Str<'s>, span: Span, scope: &Scope<'_, 's>) {
        for part in text.parts() {
            let Some(piece) = self.piece(part, scope) else {
                return;
            };
            escape::text(&mut self.out, piece);
            self.check_size(scope, span);
            if self.failure.is_some() {
                return;
            }
        }
    }
}

impl<'x, 's> Scope<'x, 's> {
    fn new(
        file: usize,
        values: &'x [(&'s str, Value<'x, 's>)],
        content: Option<Content<'x, 's>>,
    ) -> Self {
        Self {
            file,
            values,
            item: None,
            outer: None,
            content,
        }
    }
}

impl<'s> Scope<'_, 's> {
    /// The item that the first name in `path` stands for.
    fn item_of(&self, path: &str) -> Option<Item<'s>> {
        let name = path.split('.').next()?;
        let mut scope = self;
        loop {
            if scope.values.iter().any(|value| value.0 == name) {
                return scope.item;
            }
            scope = scope.outer?;
        }
    }
}

/// The value at `path`. The checks have made sure that it can exist.
fn find<'v, 's>(site: &'v Site<'s>, path: &str, scope: &'v Scope<'_, 's>) -> Found<'v, 's> {
    let (name, fields) = match path.split_once('.') {
        Some((name, fields)) => (name, Some(fields)),
        None => (path, None),
    };
    let mut around = Some(scope);
    let mut data = None;
    while let Some(scope) = around {
        if let Some((_, value)) = scope.values.iter().find(|value| value.0 == name) {
            match value {
                Value::Text(text) => return Found::Text(text, false),
                Value::Bool(on) => return Found::Bool(*on),
                Value::Data(value) => data = Some(*value),
            }
            break;
        }
        around = scope.outer;
    }
    let mut data = data.or_else(|| site.data(scope.file, name));
    for field in fields.into_iter().flat_map(|fields| fields.split('.')) {
        data = match data {
            Some(Data::Table(table)) => table.get(field),
            _ => None,
        };
    }
    data.map_or(Found::Missing, Found::from)
}
