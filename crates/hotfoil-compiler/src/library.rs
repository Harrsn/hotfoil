//! The files of a site: how they refer to each other, and checking them all.

use std::collections::{HashMap, HashSet};

use hotfoil_syntax::{Ast, Prop, Span, closest, parse};

use crate::Page;
use crate::check;
use crate::css::{Sheet, Suffix};
use crate::data::{Data, DataFile};
use crate::html;
use crate::report::{Problem, Reporter};

/// Pages and components, before they are checked.
#[derive(Default)]
pub struct Library<'s> {
    files: Vec<File<'s>>,
    index: HashMap<&'s str, usize>,
    data: Vec<DataFile<'s>>,
    data_index: HashMap<&'s str, usize>,
    unreadable: HashMap<&'s str, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Page,
    Component,
}

/// One source file.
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

/// What the names from `@data` stand for: a data file and a key in it, or
/// `None` if there is no such thing, which has been reported.
pub(crate) type DataNames<'s> = HashMap<&'s str, Option<usize>>;

/// A file that has been checked.
pub(crate) struct Checked<'s> {
    pub(crate) file: File<'s>,
    pub(crate) imports: Imports<'s>,
    data_names: DataNames<'s>,
    /// The targets of `@use`, in source order.
    uses: Vec<usize>,
    pub(crate) sheet: Sheet<'s>,
    /// What is added to this component's own class names.
    pub(crate) suffix: Suffix,
}

/// A site without errors in any file.
pub struct Site<'s> {
    pub(crate) files: Vec<Checked<'s>>,
    data: Vec<DataFile<'s>>,
}

impl<'s> Library<'s> {
    /// Adds a page. `path` is relative to the site directory and is only used
    /// to identify the file.
    pub fn add_page(&mut self, path: &'s str, source: &'s str) {
        self.add(path, source, Role::Page);
    }

    /// Adds a component or data file that [`Library::missing`] asked for.
    pub fn add_file(&mut self, path: &'s str, source: &'s str) {
        // The parser lets `@data` ask for nothing else, and `@use` not at all.
        if path.ends_with(".toml") {
            self.data_index.insert(path, self.data.len());
            self.data.push(DataFile::new(path, source));
        } else {
            self.add(path, source, Role::Component);
        }
    }

    /// Records why a component or data file could not be read. It is reported
    /// wherever the file is used.
    pub fn add_unreadable(&mut self, path: &'s str, reason: String) {
        self.unreadable.insert(path, reason);
    }

    fn add(&mut self, path: &'s str, source: &'s str, role: Role) {
        let result = parse(source);
        self.index.insert(path, self.files.len());
        self.files.push(File {
            path,
            source,
            role,
            ast: result.ast,
            parsed: result.diagnostics.is_empty(),
            report: Reporter::new(result.diagnostics),
        });
    }

    /// The paths that added files use but that have not been added.
    #[must_use]
    pub fn missing(&self) -> Vec<&'s str> {
        let mut seen = HashSet::new();
        self.files
            .iter()
            .flat_map(|file| {
                let uses = file.ast.uses.iter().map(|import| import.path);
                uses.chain(file.ast.data.iter().map(|data| data.path))
            })
            .filter(|path| {
                !self.index.contains_key(path)
                    && !self.data_index.contains_key(path)
                    && !self.unreadable.contains_key(path)
            })
            .filter(|path| seen.insert(*path))
            .collect()
    }

    /// Checks every file.
    ///
    /// # Errors
    ///
    /// Returns every problem, file by file in the order they were added.
    pub fn finish(mut self) -> Result<Site<'s>, Vec<Problem>> {
        let mut reports: Vec<Reporter> = self
            .files
            .iter_mut()
            .map(|file| std::mem::take(&mut file.report))
            .collect();

        let mut imports = Vec::with_capacity(self.files.len());
        let mut uses = Vec::with_capacity(self.files.len());
        let mut data_names = Vec::with_capacity(self.files.len());
        for (file, report) in self.files.iter().zip(&mut reports) {
            let (names, targets) = self.resolve(file, report);
            imports.push(names);
            uses.push(targets);
            data_names.push(self.resolve_data(file, report));
        }
        report_cycles(&uses, &self.files, &mut reports);

        let mut files = Vec::with_capacity(self.files.len());
        let mut sheets = Vec::with_capacity(self.files.len());
        let inputs = imports.iter().zip(&data_names);
        for ((file, (names, data_names)), report) in self.files.iter().zip(inputs).zip(&mut reports)
        {
            let shapes = data_names
                .iter()
                .map(|(name, target)| (*name, target.and_then(|i| self.data[i].shapes.get(*name))))
                .collect();
            check::file(file, names, &shapes, &self.files, report);
            let suffix = match file.role {
                Role::Page => Suffix::none(),
                Role::Component => Suffix::for_path(file.path),
            };
            sheets.push((Sheet::new(&file.ast, &suffix, report), suffix));
        }
        for ((file, (imports, data_names)), ((sheet, suffix), uses)) in self
            .files
            .into_iter()
            .zip(imports.into_iter().zip(data_names))
            .zip(sheets.into_iter().zip(uses))
        {
            files.push(Checked {
                file,
                imports,
                data_names,
                uses: uses.into_iter().map(|(target, _)| target).collect(),
                sheet,
                suffix,
            });
        }
        let data_reports: Vec<_> = self
            .data
            .iter_mut()
            .map(|file| std::mem::take(&mut file.report))
            .collect();
        let site = Site {
            files,
            data: self.data,
        };
        site.check_tokens(&mut reports);

        let sources = site.files.iter().map(|f| (f.file.path, f.file.source));
        let data_sources = site.data.iter().map(|f| (f.path, f.source));
        let problems: Vec<_> = sources
            .chain(data_sources)
            .zip(reports.into_iter().chain(data_reports))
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

    /// Looks up the data that a file uses.
    fn resolve_data(&self, file: &File<'s>, report: &mut Reporter) -> DataNames<'s> {
        let mut names = DataNames::new();
        for data in &file.ast.data {
            let target = self.data_index.get(data.path).copied();
            let mut found = None;
            if let Some(target) = target {
                let source = &self.data[target];
                if source.values.contains_key(data.name) {
                    found = Some(target);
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
                let reason = self.unreadable.get(data.path);
                let reason = reason.map_or("it was not provided", String::as_str);
                report.report(data.span, format!("cannot read `{}`: {reason}", data.path));
            }
            if names.insert(data.name, found).is_some() {
                report.report(
                    data.span,
                    format!("`{}` is already the name of other data", data.name),
                );
            }
        }
        names
    }

    /// Looks up what a file uses.
    fn resolve(&self, file: &File<'s>, report: &mut Reporter) -> (Imports<'s>, Vec<(usize, Span)>) {
        let mut names = Imports::new();
        let mut targets = Vec::new();
        for import in &file.ast.uses {
            let target = self.index.get(import.path).copied();
            match target {
                None => {
                    let reason = self.unreadable.get(import.path);
                    let reason = reason.map_or("it was not provided", String::as_str);
                    report.report(
                        import.span,
                        format!("cannot read `{}`: {reason}", import.path),
                    );
                }
                Some(target) if self.files[target].role == Role::Page => {
                    report
                        .report(import.span, format!("`{}` is a page", import.path))
                        .help("only components can be used; keep them in a subdirectory");
                }
                Some(target) => targets.push((target, import.span)),
            }
            let target = target.filter(|t| self.files[*t].role == Role::Component);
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

/// Reports each `@use` that leads back to the file it is in. Keeps its own
/// stack, because a chain of files can be longer than the thread's stack.
fn report_cycles(uses: &[Vec<(usize, Span)>], files: &[File<'_>], reports: &mut [Reporter]) {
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
        self.page_indices().map(|page| {
            let html = html::page(self, page, &self.used_by(page));
            let result = html.map(|html| Page { html }).map_err(|failure| {
                let file = &self.files[failure.file].file;
                vec![Problem::new(file.path, file.source, failure.diagnostic)]
            });
            (self.files[page].file.path, result)
        })
    }

    /// The value that `name` has in a file because of `@data`.
    pub(crate) fn data(&self, file: usize, name: &str) -> Option<&Data<'s>> {
        let target = (*self.files[file].data_names.get(name)?)?;
        self.data[target].values.get(name)
    }

    fn page_indices(&self) -> impl Iterator<Item = usize> {
        (0..self.files.len()).filter(|i| self.files[*i].file.role == Role::Page)
    }

    /// The components that a page needs, each once and after those it uses.
    fn used_by(&self, page: usize) -> Vec<usize> {
        let mut seen = HashSet::from([page]);
        let mut order = Vec::new();
        let mut stack = vec![(page, self.files[page].uses.iter())];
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
        order.pop();
        order
    }

    /// Checks every `$name` against the `@theme` of each page it ends up in.
    fn check_tokens(&self, reports: &mut [Reporter]) {
        for page in self.page_indices() {
            let file = &self.files[page].file;
            if !file.parsed {
                continue;
            }
            let theme: HashSet<_> = file.ast.theme.iter().map(|t| t.name).collect();
            for &(name, span) in &self.files[page].sheet.tokens {
                if !theme.contains(name) {
                    reports[page]
                        .report(span, format!("`@theme` does not define `{name}`"))
                        .help(format!("add `{name}: …` to `@theme`"));
                }
            }
            for component in self.used_by(page) {
                for &(name, span) in &self.files[component].sheet.tokens {
                    if !theme.contains(name) {
                        let page = file.path;
                        reports[component]
                            .report(
                                span,
                                format!("`@theme` in `{page}` does not define `{name}`"),
                            )
                            .help(format!(
                                "add `{name}: …` to every page that uses this component"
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
