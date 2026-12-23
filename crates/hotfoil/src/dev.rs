//! `hotfoil dev`: watch, rebuild and serve.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use hotfoil_server::{DevServer, Publisher, Site};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use crate::project::{PUBLIC, Project, count};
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

    let (site, summary) = watch.build();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("error: cannot start: {error}"))?;
    runtime.block_on(async {
        let server = DevServer::bind(port, site).await.map_err(|error| {
            format!("error: cannot listen on 127.0.0.1:{port}: {error}\n  = help: choose another port with `--port`")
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

fn build(root: &Path, components: &mut Vec<PathBuf>) -> (Site, Summary) {
    let started = Instant::now();
    match Project::load(root, components) {
        Ok(project) => {
            let took = started.elapsed().as_secs_f64() * 1000.0;
            let pages = count(project.pages.len(), "page");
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
        Err(report) => (Site::failed(report.clone()), Summary::Failed(report)),
    }
}

struct Watch {
    root: PathBuf,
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
            directories: BTreeSet::new(),
            watcher,
            events,
        })
    }

    /// Builds, and watches the directories that the result depends on.
    fn build(&mut self) -> (Site, Summary) {
        loop {
            let mut components = Vec::new();
            let result = build(&self.root, &mut components);
            // A file in a directory that was not watched yet could have changed
            // after it was read, so read everything again.
            if !self.watch_directories(&components) {
                return result;
            }
        }
    }

    /// Rebuilds after every change. Returns only if watching stops.
    fn rebuild(&mut self, publisher: &Publisher) {
        while let Some(changed) = self.wait() {
            self.forget(&changed);
            let (site, summary) = self.build();
            // Saving a file unchanged causes events too.
            if publisher.publish(site) {
                summary.print();
            }
        }
    }

    /// Waits for a change and for the events after it to settle. Returns the
    /// paths in them, or `None` at the end.
    fn wait(&self) -> Option<Vec<PathBuf>> {
        let mut changed = self.paths(self.events.recv().ok()?);
        let deadline = Instant::now() + LONGEST_WAIT;
        while Instant::now() < deadline {
            match self.events.recv_timeout(QUIET) {
                Ok(event) => changed.extend(self.paths(event)),
                Err(_) => break,
            }
        }
        Some(changed)
    }

    fn paths(&self, event: notify::Result<Event>) -> Vec<PathBuf> {
        match event {
            Ok(event) => event.paths,
            // Events may have been lost, so assume that everything changed.
            Err(_) => vec![self.root.clone()],
        }
    }

    /// Stops watching directories that were replaced, or are inside one that
    /// was. The system would go on watching the old one.
    fn forget(&mut self, changed: &[PathBuf]) {
        let replaced: Vec<_> = self
            .directories
            .iter()
            .filter(|directory| changed.iter().any(|path| directory.starts_with(path)))
            .cloned()
            .collect();
        for directory in replaced {
            let _ = self.watcher.unwatch(&directory);
            self.directories.remove(&directory);
        }
    }

    /// Watches `public/` and every directory on the way to a component that
    /// exists. Returns whether any of them is new.
    fn watch_directories(&mut self, components: &[PathBuf]) -> bool {
        let public = self.root.join(PUBLIC);
        let mut wanted: BTreeSet<_> = components
            .iter()
            .flat_map(|path| path.ancestors().skip(1))
            .filter(|directory| {
                directory.starts_with(&self.root)
                    && *directory != self.root
                    && !directory.starts_with(&public)
            })
            .map(Path::to_owned)
            .collect();
        wanted.insert(public.clone());
        wanted.retain(|directory| directory.is_dir());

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
            let mode = if directory == public {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            if let Err(error) = self.watcher.watch(&directory, mode) {
                complain(&format!(
                    "warning: cannot watch {}: {error}",
                    directory.display()
                ));
                continue;
            }
            self.directories.insert(directory);
            any_new = true;
        }
        any_new
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// On Linux, reading a watched file is an event as well. Rebuilding reads
    /// every file, so reacting to those would rebuild forever.
    #[test]
    fn building_does_not_cause_another_build() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/watch-test");
        fs::create_dir_all(root.join(PUBLIC)).unwrap();
        fs::write(root.join(PUBLIC).join("a.txt"), "a").unwrap();
        fs::write(root.join("index.foil"), "@page\n  title: T\n").unwrap();
        let mut watch = Watch::start(&root.canonicalize().unwrap()).unwrap();
        // Let events from the writes above arrive, where the system delays them.
        while watch
            .events
            .recv_timeout(Duration::from_millis(500))
            .is_ok()
        {}

        assert!(matches!(watch.build().1, Summary::Compiled(_)));
        let event = watch.events.recv_timeout(Duration::from_millis(500));
        assert!(event.is_err(), "{event:?}");

        let index = watch.root.join("index.foil");
        fs::write(&index, "@page\n  title: U\n").unwrap();
        assert!(watch.wait().unwrap().contains(&index));
    }
}
