//! The files of a site: how they refer to each other, and checking them all.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hotfoil_syntax::{Ast, Prop, Span, closest, is_source_path, parse};

use crate::assets::Assets;
use crate::check;
use crate::css::{Sheet, Suffix};
use crate::data::{Data, DataFile, Shape, Table};
use crate::html;
use crate::markdown::MarkdownFile;
use crate::report::{Problem, Reporter};
use crate::{Page, page_url};

/// Front matter that describes the page rather than being passed on. A layout
/// can still declare a prop of the same name.
const PAGE_KEYS: [&str; 4] = ["title", "description", "lang", "layout"];

/// The files of a site, before they are checked.
#[derive(Default)]
pub struct Library<'s> {
    files: Vec<File<'s>>,
    markdown: Vec<MarkdownFile<'s>>,
    data: Vec<DataFile<'s>>,
    index: HashMap<&'s str, Index>,
    unreadable: HashMap<&'s str, String>,
    /// The pages to compile, in the order they were added.
    pages: Vec<Index>,
    /// The paths of the pages in each directory that `@pages` names.
    listings: HashMap<&'s str, Vec<&'s str>>,
    assets: Option<&'s Assets>,
}

/// Where a file is in the library.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Index {
    Foil(usize),
    Markdown(usize),
    Data(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Page,
    Component,
    /// A page that is only here because a listing mentions it.
    Listed,
}

/// One `.foil` file.
pub(crate) struct File<'s> {
    pub(crate) path: &'s str,
    pub(crate) source: &'s str,
    pub(crate) role: Role,
    pub(crate) ast: Ast<'s>,
    /// Whether it parsed cleanly. If not, something that looks missing may
    /// only be unreadable, so reporting it would be noise.
    pub(crate) parsed: bool,
    report: Reporter,
}

/// What the names from `@use` stand for: an index into the files, or `None`
/// if the file is missing, which has been reported.
pub(crate) type Imports<'s> = HashMap<&'s str, Option<usize>>;

/// What the names from `@data` and `@pages` stand for, or `None` if there is
/// no such thing, which has been reported.
type Sources<'s> = HashMap<&'s str, Option<Source>>;

#[derive(Clone, Copy)]
enum Source {
    /// The key of the same name in this data file.
    Data(usize),
    Listing(usize),
}

/// The value of an `@pages`.
struct Listing<'s> {
    value: Data<'s>,
    shape: Shape<'s>,
}

/// A `.foil` file that has been checked.
pub(crate) struct Checked<'s> {
    pub(crate) file: File<'s>,
    pub(crate) imports: Imports<'s>,
    sources: Sources<'s>,
    /// The targets of `@use`, in source order.
    uses: Vec<usize>,
    pub(crate) sheet: Sheet<'s>,
    /// What is added to this component's own class names.
    pub(crate) suffix: Suffix,
}

/// What a page was made from.
#[derive(Clone, Debug, Default)]
pub struct Dependencies<'s> {
    /// The paths of every file, the page itself included.
    pub files: Vec<&'s str>,
    /// The directories whose pages it lists. The files in them are in `files`,
    /// but another one could be added.
    pub directories: Vec<&'s str>,
}

/// A site without errors in any file.
pub struct Site<'s> {
    pub(crate) files: Vec<Checked<'s>>,
    pub(crate) markdown: Vec<MarkdownFile<'s>>,
    data: Vec<DataFile<'s>>,
    listings: Vec<Listing<'s>>,
    /// The paths of the pages in each listed directory.
    listed: HashMap<&'s str, Vec<&'s str>>,
    index: HashMap<&'s str, Index>,
    pages: Vec<Index>,
    pub(crate) assets: Option<&'s Assets>,
}

impl<'s> Library<'s> {
    /// Starts a library whose images and fonts are known. They are then checked
    /// and optimized. Otherwise, everything is written as it is in the source.
    #[must_use]
    pub fn with_assets(assets: &'s Assets) -> Self {
        Self {
            assets: Some(assets),
            ..Self::default()
        }
    }

    /// Adds a page, a `.foil` or `.md` file. `path` is relative to the site
    /// directory.
    pub fn add_page(&mut self, path: &'s str, source: &'s str) {
        let index = self.add(path, source, Role::Page);
        self.pages.push(index);
    }

    /// Adds a file that [`Library::missing`] asked for.
    pub fn add_file(&mut self, path: &'s str, source: &'s str) {
        self.add(path, source, Role::Component);
    }

    /// Adds a page that a listing mentions. Only what it says about itself is
    /// used. Does nothing if it has been added as a page.
    pub fn add_listed(&mut self, path: &'s str, source: &'s str) {
        if !self.index.contains_key(path) {
            self.add(path, source, Role::Listed);
        }
    }

    /// Says which pages are directly in a directory that
    /// [`Library::missing_listings`] asked for. Each of them has to be added
    /// as a page or with [`Library::add_listed`].
    pub fn add_listing(&mut self, directory: &'s str, paths: Vec<&'s str>) {
        self.listings.insert(directory, paths);
    }

    /// Records why a file could not be read. It is reported wherever the file
    /// is used.
    pub fn add_unreadable(&mut self, path: &'s str, reason: String) {
        self.unreadable.insert(path, reason);
    }

    fn add(&mut self, path: &'s str, source: &'s str, role: Role) -> Index {
        let index = if path.ends_with(".toml") {
            self.data.push(DataFile::new(path, source));
            Index::Data(self.data.len() - 1)
        } else if path.ends_with(".md") {
            let render_text = role != Role::Listed;
            self.markdown
                .push(MarkdownFile::new(path, source, render_text, self.assets));
            Index::Markdown(self.markdown.len() - 1)
        } else {
            let result = parse(source);
            self.files.push(File {
                path,
                source,
                role,
                ast: result.ast,
                parsed: result.diagnostics.is_empty(),
                report: Reporter::new(result.diagnostics),
            });
            Index::Foil(self.files.len() - 1)
        };
        self.index.insert(path, index);
        index
    }

    /// The paths that added files use but that have not been added.
    #[must_use]
    pub fn missing(&self) -> Vec<&'s str> {
        let mut paths = Vec::new();
        for file in self.files.iter().filter(|f| f.role != Role::Listed) {
            paths.extend(file.ast.uses.iter().map(|import| import.path));
            paths.extend(file.ast.data.iter().map(|data| data.path));
            paths.extend(file.ast.markdown());
        }
        for page in &self.pages {
            if let Index::Markdown(i) = page {
                paths.extend(self.layout_path(*i));
            }
        }
        let mut seen = HashSet::new();
        paths.retain(|path| {
            !self.index.contains_key(path)
                && !self.unreadable.contains_key(path)
                && seen.insert(*path)
        });
        paths
    }

    /// The directories that `@pages` names but that have not been added.
    #[must_use]
    pub fn missing_listings(&self) -> Vec<&'s str> {
        let mut seen = HashSet::new();
        self.files
            .iter()
            .filter(|file| file.role != Role::Listed)
            .flat_map(|file| &file.ast.listings)
            .map(|listing| listing.directory)
            .filter(|directory| {
                !self.listings.contains_key(directory)
                    && !self.unreadable.contains_key(directory)
                    && seen.insert(*directory)
            })
            .collect()
    }

    /// The `layout` of a Markdown page, if it has one that could be a path.
    fn layout_path(&self, markdown: usize) -> Option<&'s str> {
        let file = &self.markdown[markdown];
        match file.front.as_ref()?.values.get("layout")? {
            // The library keeps paths for as long as the sources, and only a
            // path without escapes is borrowed from there. A valid path never
            // needs one.
            Data::Text(Cow::Borrowed(path)) if is_source_path(path, ".foil") => Some(path),
            _ => None,
        }
    }

    /// Checks every file.
    ///
    /// # Errors
    ///
    /// Returns every problem, file by file: `.foil` files in the order they
    /// were added, then Markdown, then data.
    pub fn finish(mut self) -> Result<Site<'s>, Vec<Problem>> {
        let mut reports: Vec<Reporter> = self
            .files
            .iter_mut()
            .map(|file| std::mem::take(&mut file.report))
            .collect();
        let mut markdown_reports: Vec<Reporter> = self
            .markdown
            .iter_mut()
            .map(|file| std::mem::take(&mut file.report))
            .collect();
        let data_reports: Vec<_> = self
            .data
            .iter_mut()
            .map(|file| std::mem::take(&mut file.report))
            .collect();

        let mut listings = Vec::new();
        let mut listing_index = HashMap::new();
        for (directory, paths) in &self.listings {
            listing_index.insert(*directory, listings.len());
            listings.push(self.listing(paths));
        }

        let mut resolved = Vec::with_capacity(self.files.len());
        for (file, report) in self.files.iter().zip(&mut reports) {
            if file.role == Role::Listed {
                resolved.push((Imports::new(), Vec::new(), Sources::new()));
                continue;
            }
            let (imports, uses) = self.resolve(file, report);
            self.check_fonts(file, report);
            let sources = self.resolve_data(file, &listing_index, report);
            resolved.push((imports, uses, sources));
        }
        let uses: Vec<_> = resolved
            .iter()
            .map(|(_, uses, _)| uses.as_slice())
            .collect();
        report_cycles(&uses, &self.files, &mut reports);

        let has_markdown = |path: &str| match self.index.get(path) {
            Some(Index::Markdown(_)) => Ok(()),
            _ => Err(self.why_unreadable(path)),
        };
        let mut sheets = Vec::with_capacity(self.files.len());
        for ((file, (imports, _, sources)), report) in
            self.files.iter().zip(&resolved).zip(&mut reports)
        {
            if file.role == Role::Listed {
                sheets.push((Sheet::default(), Suffix::NONE));
                continue;
            }
            let shapes = sources
                .iter()
                .map(|(name, source)| {
                    let shape = source.and_then(|source| match source {
                        Source::Data(i) => self.data[i].shapes.get(*name),
                        Source::Listing(i) => Some(&listings[i].shape),
                    });
                    (*name, shape)
                })
                .collect();
            check::file(file, imports, &shapes, &self.files, &has_markdown, report);
            let suffix = match file.role {
                Role::Component => Suffix::for_path(file.path),
                _ => Suffix::NONE,
            };
            sheets.push((Sheet::new(&file.ast, &suffix, report), suffix));
        }
        for page in &self.pages {
            if let Index::Markdown(i) = *page {
                self.check_markdown_page(i, &mut markdown_reports[i]);
            }
        }

        let files = self
            .files
            .into_iter()
            .zip(resolved)
            .zip(sheets)
            .map(
                |((file, (imports, uses, sources)), (sheet, suffix))| Checked {
                    file,
                    imports,
                    sources,
                    uses: uses.into_iter().map(|(target, _)| target).collect(),
                    sheet,
                    suffix,
                },
            )
            .collect();
        let site = Site {
            files,
            markdown: self.markdown,
            data: self.data,
            listings,
            listed: self.listings,
            index: self.index,
            pages: self.pages,
            assets: self.assets,
        };
        site.check_themes(&mut reports);

        let foil = site.files.iter().map(|f| (f.file.path, f.file.source));
        let markdown = site.markdown.iter().map(|f| (f.path, f.source));
        let data = site.data.iter().map(|f| (f.path, f.source));
        let problems: Vec<_> = foil
            .zip(reports)
            // Whoever compiles these as pages reports what is wrong with them.
            .filter(|((path, _), _)| !site.is_listed(path))
            .chain(markdown.zip(markdown_reports))
            .chain(data.zip(data_reports))
            .flat_map(|((path, source), report)| {
                let found = report.finish().into_iter();
                found.map(move |d| Problem::new(path, source, d))
            })
            .collect();
        if problems.is_empty() {
            Ok(site)
        } else {
            Err(problems)
        }
    }

    fn check_fonts(&self, file: &File<'s>, report: &mut Reporter) {
        let Some(assets) = self.assets else {
            return;
        };
        for font in &file.ast.fonts {
            if assets.font(font.url).is_none() {
                report.report(font.span, format!("there is no font `public{}`", font.url));
            }
        }
    }

    fn why_unreadable(&self, path: &str) -> String {
        let reason = self.unreadable.get(path);
        reason
            .map_or("it was not provided", String::as_str)
            .to_owned()
    }

    /// Looks up the data and listings that a file uses.
    fn resolve_data(
        &self,
        file: &File<'s>,
        listings: &HashMap<&'s str, usize>,
        report: &mut Reporter,
    ) -> Sources<'s> {
        let mut names = Sources::new();
        for data in &file.ast.data {
            let mut found = None;
            if let Some(Index::Data(target)) = self.index.get(data.path) {
                let source = &self.data[*target];
                if source.values.contains_key(data.name) {
                    found = Some(Source::Data(*target));
                } else if source.parsed {
                    let keys: Vec<_> = source.values.keys().map(AsRef::as_ref).collect();
                    let report = report.report(
                        data.span,
                        format!("`{}` has no `{}` at its top level", data.path, data.name),
                    );
                    match closest(data.name, &keys) {
                        Some(close) => report.help(format!("did you mean `{close}`?")),
                        None => report.help(format!(
                            "a list there starts each item with `[[{}]]`",
                            data.name
                        )),
                    }
                }
            } else {
                let reason = self.why_unreadable(data.path);
                report.report(data.span, format!("cannot read `{}`: {reason}", data.path));
            }
            if names.insert(data.name, found).is_some() {
                report_taken(data.name, data.span, report);
            }
        }
        for listing in &file.ast.listings {
            let found = listings.get(listing.directory).copied();
            if found.is_none() {
                let reason = self.why_unreadable(listing.directory);
                report.report(
                    listing.span,
                    format!("cannot read `{}`: {reason}", listing.directory),
                );
            }
            let found = found.map(Source::Listing);
            if names.insert(listing.name, found).is_some() {
                report_taken(listing.name, listing.span, report);
            }
        }
        names
    }

    /// Describes pages, newest first. Those without a date come last.
    fn listing(&self, paths: &[&'s str]) -> Listing<'s> {
        let mut pages: Vec<Table<'s>> = Vec::new();
        for path in paths {
            let mut page = match self.index.get(path) {
                Some(Index::Markdown(i)) => {
                    let Some(front) = &self.markdown[*i].front else {
                        continue;
                    };
                    let mut values = front.values.clone();
                    values.remove("layout");
                    values
                }
                Some(Index::Foil(i)) => {
                    let Some(page) = self.files[*i].ast.page else {
                        continue;
                    };
                    let entry = |key, value: Option<&'s str>| {
                        value.map(|value| (Cow::Borrowed(key), Data::Text(Cow::Borrowed(value))))
                    };
                    [
                        entry("title", page.title),
                        entry("description", page.description),
                        entry("lang", page.lang),
                    ]
                    .into_iter()
                    .flatten()
                    .collect()
                }
                _ => continue,
            };
            page.insert("url".into(), Data::Text(page_url(path).into()));
            pages.push(page);
        }
        let text = |page: &Table<'s>, key: &str| match page.get(key) {
            Some(Data::Text(text)) => text.to_string(),
            _ => String::new(),
        };
        pages.sort_by_cached_key(|page| (std::cmp::Reverse(text(page, "date")), text(page, "url")));
        let value = Data::List(pages.into_iter().map(Data::Table).collect());
        Listing {
            shape: Shape::of(&value),
            value,
        }
    }

    /// Checks front matter against the layout it is for.
    fn check_markdown_page(&self, markdown: usize, report: &mut Reporter) {
        let file = &self.markdown[markdown];
        if !file.parsed {
            return;
        }
        let empty = BTreeMap::new();
        let none = Table::new();
        let (values, keys) = file
            .front
            .as_ref()
            .map_or((&none, &empty), |front| (&front.values, &front.keys));
        let at = |key: &str| keys.get(key).copied().unwrap_or(Span::new(0, 0));

        if !values.contains_key("title") {
            report
                .report(Span::new(0, 0), "the page has no `title`")
                .help("start the file with `+++`, then `title = \"…\"`, then `+++`");
        }
        for key in ["title", "description", "lang"] {
            match values.get(key) {
                None => {}
                Some(Data::Text(text)) if !text.is_empty() => {}
                Some(_) => {
                    report
                        .report(at(key), format!("`{key}` has to be text"))
                        .help("put it in quotes");
                }
            }
        }
        if !values.contains_key("layout") {
            return;
        }
        let Some(path) = self.layout_path(markdown) else {
            report
                .report(at("layout"), "invalid component path")
                .help("name a component from the site directory, such as `layout = \"components/post.foil\"`");
            return;
        };
        let layout = match self.index.get(path) {
            Some(Index::Foil(i)) if self.files[*i].role == Role::Component => &self.files[*i],
            Some(_) => {
                report.report(at("layout"), format!("`{path}` is a page"));
                return;
            }
            None => {
                let reason = self.why_unreadable(path);
                report.report(at("layout"), format!("cannot read `{path}`: {reason}"));
                return;
            }
        };
        if !layout.parsed {
            return;
        }
        if layout.ast.slot_span.is_none() {
            report
                .report(at("layout"), format!("`{path}` has no `@slot`"))
                .help("the text of the page goes there");
        }
        let props = layout.props();
        for prop in props {
            let takes = check::accepted(prop.kind);
            match values.get(prop.name) {
                Some(value) if value.kind().overlaps(takes) => {}
                Some(value) => {
                    let kind = value.kind().name();
                    let wants = prop.kind.name();
                    report.report(
                        at(prop.name),
                        format!("`{}` is a {kind}, but `{path}` takes a {wants}", prop.name),
                    );
                }
                None if prop.default.is_none() => {
                    report
                        .report(at("layout"), format!("`{path}` needs `{}`", prop.name))
                        .help(format!("its type is `{}`", prop.kind.name()));
                }
                None => {}
            }
        }
        // Anything else is there for listings. But if it is nearly the name of
        // a prop, it was probably meant to be one.
        let names: Vec<_> = props.iter().map(|prop| prop.name).collect();
        for key in values.keys() {
            let key: &str = key;
            if names.contains(&key) || PAGE_KEYS.contains(&key) {
                continue;
            }
            if let Some(close) = closest(key, &names)
                && !values.contains_key(close)
            {
                report
                    .report(at(key), format!("`{path}` has no prop `{key}`"))
                    .help(format!("did you mean `{close}`?"));
            }
        }
    }

    /// Looks up what a file uses.
    fn resolve(&self, file: &File<'s>, report: &mut Reporter) -> (Imports<'s>, Vec<(usize, Span)>) {
        let mut names = Imports::new();
        let mut targets = Vec::new();
        for import in &file.ast.uses {
            let target = match self.index.get(import.path) {
                Some(Index::Foil(target)) if self.files[*target].role == Role::Component => {
                    targets.push((*target, import.span));
                    Some(*target)
                }
                Some(_) => {
                    report
                        .report(import.span, format!("`{}` is a page", import.path))
                        .help("only components can be used; keep them in a directory other than `pages`");
                    None
                }
                None => {
                    let reason = self.why_unreadable(import.path);
                    report.report(
                        import.span,
                        format!("cannot read `{}`: {reason}", import.path),
                    );
                    None
                }
            };
            if names.insert(import.name, target).is_some() {
                report.report(
                    import.span,
                    format!("`{}` is already the name of another component", import.name),
                );
            }
        }
        (names, targets)
    }
}

fn report_taken(name: &str, span: Span, report: &mut Reporter) {
    report.report(span, format!("`{name}` is already the name of other data"));
}

/// Reports each `@use` that leads back to the file it is in. Keeps its own
/// stack, because a chain of files can be longer than the thread's stack.
fn report_cycles(uses: &[&[(usize, Span)]], files: &[File<'_>], reports: &mut [Reporter]) {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        New,
        Open,
        Done,
    }
    let mut states = vec![State::New; uses.len()];
    for root in 0..uses.len() {
        if states[root] != State::New {
            continue;
        }
        states[root] = State::Open;
        let mut stack = vec![(root, uses[root].iter())];
        while let Some((file, rest)) = stack.last_mut() {
            let Some(&(target, span)) = rest.next() else {
                states[*file] = State::Done;
                stack.pop();
                continue;
            };
            match states[target] {
                State::New => {
                    states[target] = State::Open;
                    stack.push((target, uses[target].iter()));
                }
                State::Open => {
                    let path = files[target].path;
                    reports[*file].report(span, format!("`{path}` would end up inside itself"));
                }
                State::Done => {}
            }
        }
    }
}

impl<'s> Site<'s> {
    /// Compiles each page, in the order they were added. A page fails only if
    /// it is too large or too deep once its components are filled in, if a
    /// value turns out to make a `javascript:` URL, or if an item in a list
    /// lacks something that the page needs.
    pub fn pages(&self) -> impl Iterator<Item = (&'s str, Result<Page, Vec<Problem>>)> {
        self.pages.iter().map(|page| {
            let html = html::page(self, *page, &self.components(*page));
            let result = html.map_err(|failure| {
                let (path, source) = match failure.file {
                    Index::Markdown(i) => (self.markdown[i].path, self.markdown[i].source),
                    Index::Foil(i) => (self.files[i].file.path, self.files[i].file.source),
                    Index::Data(i) => (self.data[i].path, self.data[i].source),
                };
                vec![Problem::new(path, source, failure.diagnostic)]
            });
            (self.path(*page), result)
        })
    }

    /// What went into the page at `path`. Compiling it again gives the same
    /// result as long as all of this stays the same.
    #[must_use]
    pub fn dependencies(&self, path: &str) -> Dependencies<'s> {
        let mut files = BTreeSet::new();
        let mut directories = BTreeSet::new();
        let Some(&page) = self.index.get(path) else {
            return Dependencies::default();
        };
        files.insert(self.path(page));
        let own = match page {
            Index::Foil(i) => Some(i),
            _ => None,
        };
        for i in own.into_iter().chain(self.components(page)) {
            let file = &self.files[i].file;
            files.insert(file.path);
            files.extend(file.ast.data.iter().map(|data| data.path));
            files.extend(file.ast.markdown());
            directories.extend(file.ast.listings.iter().map(|listing| listing.directory));
        }
        for directory in &directories {
            files.extend(self.listed.get(directory).into_iter().flatten());
        }
        Dependencies {
            files: files.into_iter().collect(),
            directories: directories.into_iter().collect(),
        }
    }

    fn path(&self, index: Index) -> &'s str {
        match index {
            Index::Foil(i) => self.files[i].file.path,
            Index::Markdown(i) => self.markdown[i].path,
            Index::Data(i) => self.data[i].path,
        }
    }

    fn is_listed(&self, path: &str) -> bool {
        matches!(self.index.get(path), Some(Index::Foil(i)) if self.files[*i].file.role == Role::Listed)
    }

    /// The layout of a Markdown page.
    pub(crate) fn layout(&self, markdown: usize) -> Option<usize> {
        let front = self.markdown[markdown].front.as_ref()?;
        let Some(Data::Text(path)) = front.values.get("layout") else {
            return None;
        };
        match self.index.get(path.as_ref()) {
            Some(Index::Foil(i)) => Some(*i),
            _ => None,
        }
    }

    /// The value that `name` has in a file because of `@data` or `@pages`.
    pub(crate) fn data(&self, file: usize, name: &str) -> Option<&Data<'s>> {
        match (*self.files[file].sources.get(name)?)? {
            Source::Data(i) => self.data[i].values.get(name),
            Source::Listing(i) => Some(&self.listings[i].value),
        }
    }

    pub(crate) fn markdown_file(&self, path: &str) -> Option<&MarkdownFile<'s>> {
        match self.index.get(path) {
            Some(Index::Markdown(i)) => Some(&self.markdown[*i]),
            _ => None,
        }
    }

    /// The components that a page needs, each once and after those it uses.
    fn components(&self, page: Index) -> Vec<usize> {
        let (root, include_root) = match page {
            Index::Foil(i) => (i, false),
            Index::Markdown(i) => match self.layout(i) {
                Some(layout) => (layout, true),
                None => return Vec::new(),
            },
            Index::Data(_) => return Vec::new(),
        };
        let mut seen = HashSet::from([root]);
        let mut order = Vec::new();
        let mut stack = vec![(root, self.files[root].uses.iter())];
        while let Some((file, rest)) = stack.last_mut() {
            match rest.next() {
                Some(&target) if seen.insert(target) => {
                    stack.push((target, self.files[target].uses.iter()));
                }
                Some(_) => {}
                None => {
                    order.push(*file);
                    stack.pop();
                }
            }
        }
        if !include_root {
            order.pop();
        }
        order
    }

    /// Checks that each page ends up with one theme that has every `$name`.
    fn check_themes(&self, reports: &mut [Reporter]) {
        // A component is reported once, not for every page that uses it.
        let mut reported = HashSet::new();
        for page in &self.pages {
            let components = self.components(*page);
            let own = match page {
                Index::Foil(i) => Some(*i),
                _ => None,
            };
            let parsed = |i: &usize| self.files[*i].file.parsed;
            if !own.iter().chain(&components).all(parsed) {
                continue;
            }
            let mut themed = components
                .iter()
                .filter(|i| self.files[**i].file.ast.theme_span.is_some());
            let first = themed.next();
            for second in themed {
                if let Some(span) = self.files[*second].file.ast.theme_span
                    && let Some(first) = first
                    && reported.insert((*second, "@theme"))
                {
                    let first = self.files[*first].file.path;
                    let page = self.path(*page);
                    reports[*second]
                        .report(
                            span,
                            format!("`{page}` uses `{first}` as well, which has a `@theme` too"),
                        )
                        .help("keep the theme in one component, such as the layout");
                }
            }

            let theme: HashSet<_> = own
                .iter()
                .chain(&components)
                .flat_map(|i| &self.files[*i].sheet.theme)
                .map(|(name, _)| *name)
                .collect();
            for file in own.iter().chain(&components) {
                for &(name, span) in &self.files[*file].sheet.tokens {
                    if theme.contains(name) {
                        continue;
                    }
                    if own == Some(*file) {
                        reports[*file]
                            .report(span, format!("`@theme` does not define `{name}`"))
                            .help(format!("add `{name}: …` to `@theme`"));
                    } else if reported.insert((*file, name)) {
                        let page = self.path(*page);
                        reports[*file]
                            .report(
                                span,
                                format!("`{page}` has no `@theme` that defines `{name}`"),
                            )
                            .help(format!(
                                "add `{name}: …` to the page or to one component that it uses"
                            ));
                    }
                }
            }
        }
    }
}

impl<'s> File<'s> {
    /// The props that callers see. The rest are over the limit and reported.
    pub(crate) fn props(&self) -> &[Prop<'s>] {
        let props = &self.ast.props;
        &props[..props.len().min(check::MAX_PROPS)]
    }
}
