//! `hotfoil dev`: watch, rebuild and serve.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use hotfoil_server::{DevServer, Publisher, Site};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::project::{Builder, PAGES, PUBLIC, count};
use crate::{complain, say};

/// One save causes several events. Rebuild once none has come for this long.
const QUIET: Duration = Duration::from_millis(5);
/// But do not let a steady stream of events put it off longer than this.
const LONGEST_WAIT: Duration = Duration::from_millis(50);

type Events = Receiver<notify::Result<Event>>;

pub(crate) fn run(dir: &Path, port: u16) -> Result<(), String> {
    // Event paths are compared with this one, so it has to be the real path.
    let root = dir
        .canonicalize()
        .map_err(|error| format!("error: cannot read {}: {error}", dir.display()))?;
    // Watching starts first, so that a save during the first build counts.
    let mut watch = Watch::start(&root)
        .map_err(|error| format!("error: cannot watch {}: {error}", dir.display()))?;

    let (site, summary) = watch.build(&[]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("error: cannot start: {error}"))?;
    runtime.block_on(async {
        let server = DevServer::bind(port, site).await.map_err(|error| {
            format!("error: cannot listen on 127.0.0.1:{port}: {error}\n  = help: choose another port with `--port`, or let the system pick a free one with `--port 0`")
        })?;
        say(&format!(
            "Serving {} at http://{}/",
            dir.display(),
            server.address()
        ));
        summary.print();
        let publisher = server.publisher();
        std::thread::spawn(move || {
            watch.rebuild(&publisher);
            complain("error: stopped watching for changes; restart to pick them up");
        });
        match server.run().await {}
    })
}

/// What to print about a build.
enum Summary {
    Compiled(String),
    Failed(String),
}

impl Summary {
    fn print(&self) {
        match self {
            Self::Compiled(line) => say(line),
            Self::Failed(report) => complain(&format!("\n{report}\n")),
        }
    }
}

/// Builds the site. Prints nothing itself, because what is worth saying
/// depends on whether anything changed.
fn build(builder: &mut Builder, changed: &[PathBuf], used: &mut Vec<PathBuf>) -> (Site, Summary) {
    let started = Instant::now();
    match builder.build(changed, used) {
        Ok(project) => {
            let took = started.elapsed().as_secs_f64() * 1000.0;
            let mut pages = count(project.pages.len(), "page");
            if project.compiled < project.pages.len() {
                pages = format!("{} of {pages}", project.compiled);
            }
            let mut site = Site::default();
            for page in project.pages {
                site.add_page(page.url, page.html);
            }
            for file in project.files {
                site.add_file(file);
            }
            let summary = Summary::Compiled(format!("Compiled {pages} in {took:.1} ms"));
            (site, summary)
        }
        Err(problems) => {
            let report = problems.to_string();
            (Site::failed(report.clone()), Summary::Failed(report))
        }
    }
}

/// What happened since the last build.
#[derive(Default)]
struct Changes {
    /// Files that changed in any way, or the root if that is not known.
    paths: Vec<PathBuf>,
    /// Paths that were created, removed or renamed.
    replaced: Vec<PathBuf>,
}

struct Watch {
    root: PathBuf,
    builder: Builder,
    /// The directories being watched besides the root.
    directories: BTreeSet<PathBuf>,
    watcher: RecommendedWatcher,
    events: Events,
}

impl Watch {
    fn start(root: &Path) -> notify::Result<Self> {
        let (sender, events) = channel();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // Linux reports reads as well, and a build reads every file.
            if !event.as_ref().is_ok_and(|e| e.kind.is_access()) {
                // Fails only once nothing is listening any more.
                let _ = sender.send(event);
            }
        })?;
        watcher.watch(root, RecursiveMode::NonRecursive)?;
        Ok(Self {
            root: root.to_owned(),
            builder: Builder::new(root.to_owned(), None),
            directories: BTreeSet::new(),
            watcher,
            events,
        })
    }

    /// Builds, and watches the directories that the result depends on.
    fn build(&mut self, changed: &[PathBuf]) -> (Site, Summary) {
        let mut used = Vec::new();
        let result = build(&mut self.builder, changed, &mut used);
        if !self.watch_directories(&used) {
            return result;
        }
        // A file in a directory that was not watched yet could have changed
        // after it was read. Its timestamp shows that. The directories are
        // watched now, so this happens at most once.
        let mut used = Vec::new();
        let (site, summary) = build(&mut self.builder, &[], &mut used);
        self.watch_directories(&used);
        match (&result.1, &summary) {
            // Say how much was compiled, not that nothing was left to do.
            (Summary::Compiled(_), Summary::Compiled(_)) => (site, result.1),
            _ => (site, summary),
        }
    }

    /// Rebuilds after every change. Returns only if watching stops.
    fn rebuild(&mut self, publisher: &Publisher) {
        while let Some(changes) = self.wait() {
            self.forget(&changes.replaced);
            let (site, summary) = self.build(&changes.paths);
            // Saving a file unchanged causes events too.
            if publisher.publish(site) {
                summary.print();
            }
        }
    }

    /// Waits for a change and for the events after it to settle. Returns
    /// `None` at the end.
    fn wait(&self) -> Option<Changes> {
        let mut changes = Changes::default();
        self.note(self.events.recv().ok()?, &mut changes);
        let deadline = Instant::now() + LONGEST_WAIT;
        while Instant::now() < deadline {
            match self.events.recv_timeout(QUIET) {
                Ok(event) => self.note(event, &mut changes),
                Err(_) => break,
            }
        }
        Some(changes)
    }

    fn note(&self, event: notify::Result<Event>, changes: &mut Changes) {
        match event {
            Ok(event) => {
                // Windows reports a directory as modified when something in it
                // changes, or even when it starts being watched. Watching it
                // again for that would never end.
                let replaced = match event.kind {
                    EventKind::Modify(kind) => matches!(kind, ModifyKind::Name(_)),
                    _ => true,
                };
                if replaced {
                    changes.replaced.extend(event.paths.iter().cloned());
                }
                // For the same reason, a directory says nothing about files.
                let files = event.paths.into_iter().filter(|path| !path.is_dir());
                changes.paths.extend(files);
            }
            // Events may have been lost, so assume that everything changed.
            Err(_) => {
                changes.replaced.push(self.root.clone());
                changes.paths.push(self.root.clone());
            }
        }
    }

    /// Stops watching directories that were replaced. The system would go on
    /// watching the old one.
    fn forget(&mut self, replaced: &[PathBuf]) {
        let stale: Vec<_> = self
            .directories
            .iter()
            .filter(|directory| replaced.iter().any(|path| directory.starts_with(path)))
            .cloned()
            .collect();
        for directory in stale {
            let _ = self.watcher.unwatch(&directory);
            self.directories.remove(&directory);
        }
    }

    /// Watches `public/`, `pages/` and every directory that has files in use,
    /// as far as they exist. Returns whether any of them is new.
    ///
    /// Each is watched as a whole from the top. Windows does not let anyone
    /// rename a directory while one inside it is watched on its own.
    fn watch_directories(&mut self, used: &[PathBuf]) -> bool {
        let tops = used.iter().filter_map(|path| {
            let inside = path.strip_prefix(&self.root).ok()?;
            Some(self.root.join(inside.components().next()?))
        });
        let wanted: BTreeSet<_> = tops
            .chain([PUBLIC, PAGES].map(|name| self.root.join(name)))
            .filter(|directory| directory.is_dir())
            .collect();

        let unwanted: Vec<_> = self.directories.difference(&wanted).cloned().collect();
        for directory in unwanted {
            let _ = self.watcher.unwatch(&directory);
            self.directories.remove(&directory);
        }
        let mut any_new = false;
        for directory in wanted {
            if self.directories.contains(&directory) {
                continue;
            }
            match self.watcher.watch(&directory, RecursiveMode::Recursive) {
                Ok(()) => {
                    self.directories.insert(directory);
                    any_new = true;
                }
                Err(error) => complain(&format!(
                    "warning: cannot watch {}: {error}",
                    directory.display()
                )),
            }
        }
        any_new
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// On Linux, reading a watched file is an event as well, and on Windows so
    /// is starting to watch a directory. Reacting to either would never end.
    #[test]
    fn building_does_not_cause_builds_forever() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/watch-test");
        fs::create_dir_all(root.join(PUBLIC)).unwrap();
        fs::write(root.join(PUBLIC).join("a.txt"), "a").unwrap();
        fs::write(root.join("index.foil"), "@page\n  title: T\n").unwrap();
        let mut watch = Watch::start(&root.canonicalize().unwrap()).unwrap();
        assert!(matches!(watch.build(&[]).1, Summary::Compiled(_)));

        // Events from the writes above can arrive late, but they have to end.
        let mut builds = 0;
        while let Ok(event) = watch.events.recv_timeout(Duration::from_millis(500)) {
            builds += 1;
            assert!(builds < 20, "still building because of {event:?}");
            let mut changes = Changes::default();
            watch.note(event, &mut changes);
            watch.forget(&changes.replaced);
            watch.build(&changes.paths);
        }

        let index = watch.root.join("index.foil");
        fs::write(&index, "@page\n  title: U\n").unwrap();
        assert!(watch.wait().unwrap().paths.contains(&index));
    }

    #[test]
    fn only_replacing_a_directory_means_watching_it_again() {
        use notify::event::{CreateKind, DataChange, MetadataKind, RemoveKind, RenameMode};

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let watch = Watch::start(root).unwrap();
        let count = |kind| {
            let event = Event::new(kind).add_path(root.join(PUBLIC));
            let mut changes = Changes::default();
            watch.note(Ok(event), &mut changes);
            changes.replaced.len()
        };
        for kind in [
            EventKind::Any,
            EventKind::Create(CreateKind::Any),
            EventKind::Remove(RemoveKind::Any),
            EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
        ] {
            assert_eq!(count(kind), 1, "{kind:?}");
        }
        for kind in [
            ModifyKind::Any,
            ModifyKind::Data(DataChange::Any),
            ModifyKind::Metadata(MetadataKind::Any),
        ] {
            assert_eq!(count(EventKind::Modify(kind)), 0, "{kind:?}");
        }
    }
}
