//! The files of a site: how they refer to each other, and checking them all.

use std::collections::{HashMap, HashSet};

use hotfoil_syntax::{Ast, Prop, Span, parse};

use crate::Page;
use crate::check;
use crate::css::{Sheet, Suffix};
use crate::html;
use crate::report::{Problem, Reporter};

/// Pages and components, before they are checked.
#[derive(Default)]
pub struct Library<'s> {
    files: Vec<File<'s>>,
    index: HashMap<&'s str, usize>,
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

/// A file that has been checked.
pub(crate) struct Checked<'s> {
    pub(crate) file: File<'s>,
    pub(crate) imports: Imports<'s>,
    /// The targets of `@use`, in source order.
    uses: Vec<usize>,
    pub(crate) sheet: Sheet<'s>,
    /// What is added to this component's own class names.
    pub(crate) suffix: Suffix,
}

/// A site without errors in any file.
pub struct Site<'s> {
    files: Vec<Checked<'s>>,
}

impl<'s> Library<'s> {
    /// Adds a page. `path` is relative to the site directory and is only used
    /// to identify the file.
    pub fn add_page(&mut self, path: &'s str, source: &'s str) {
        self.add(path, source, Role::Page);
    }

    /// Adds a component that [`Library::missing`] asked for.
    pub fn add_component(&mut self, path: &'s str, source: &'s str) {
        self.add(path, source, Role::Component);
    }

    /// Records why a component could not be read. It is reported wherever the
    /// component is used.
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
            .flat_map(|file| &file.ast.uses)
            .map(|import| import.path)
            .filter(|path| !self.index.contains_key(path) && !self.unreadable.contains_key(path))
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
        for (file, report) in self.files.iter().zip(&mut reports) {
            let (names, targets) = self.resolve(file, report);
            imports.push(names);
            uses.push(targets);
        }
        report_cycles(&uses, &self.files, &mut reports);

        let mut files = Vec::with_capacity(self.files.len());
        let mut sheets = Vec::with_capacity(self.files.len());
        for ((file, names), report) in self.files.iter().zip(&imports).zip(&mut reports) {
            check::file(file, names, &self.files, report);
            let suffix = match file.role {
                Role::Page => Suffix::none(),
                Role::Component => Suffix::for_path(file.path),
            };
            sheets.push((Sheet::new(&file.ast, &suffix, report), suffix));
        }
        for ((file, imports), ((sheet, suffix), uses)) in self
            .files
            .into_iter()
            .zip(imports)
            .zip(sheets.into_iter().zip(uses))
        {
            files.push(Checked {
                file,
                imports,
                uses: uses.into_iter().map(|(target, _)| target).collect(),
                sheet,
                suffix,
            });
        }
        let site = Site { files };
        site.check_tokens(&mut reports);

        let problems: Vec<_> = site
            .files
            .iter()
            .zip(reports)
            .flat_map(|(checked, report)| {
                let file = &checked.file;
                report
                    .finish()
                    .into_iter()
                    .map(|d| Problem::new(file.path, file.source, d))
            })
            .collect();
        if problems.is_empty() {
            Ok(site)
        } else {
            Err(problems)
        }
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
    /// it is too large or too deep once its components are filled in, or if a
    /// value turns out to make a `javascript:` URL.
    pub fn pages(&self) -> impl Iterator<Item = (&'s str, Result<Page, Vec<Problem>>)> {
        self.page_indices().map(|page| {
            let html = html::page(&self.files, page, &self.used_by(page));
            let result = html.map(|html| Page { html }).map_err(|failure| {
                let file = &self.files[failure.file].file;
                vec![Problem::new(file.path, file.source, failure.diagnostic)]
            });
            (self.files[page].file.path, result)
        })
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
