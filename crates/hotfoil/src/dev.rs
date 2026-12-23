//! `hotfoil dev`: watch, rebuild and serve.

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

    let (site, summary) = build(&watch.root);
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

fn build(root: &Path) -> (Site, Summary) {
    let started = Instant::now();
    match Project::load(root) {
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
    public: PathBuf,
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
        let mut watch = Self {
            root: root.to_owned(),
            public: root.join(PUBLIC),
            watcher,
            events,
        };
        watch.watch_public();
        Ok(watch)
    }

    /// Rebuilds after every change. Returns only if watching stops.
    fn rebuild(&mut self, publisher: &Publisher) {
        while let Some(public_changed) = self.wait() {
            if public_changed {
                self.watch_public();
            }
            let (site, summary) = build(&self.root);
            // Reading files, or saving one unchanged, can cause events too.
            if publisher.publish(site) {
                summary.print();
            }
        }
    }

    /// Waits for a change and for the events after it to settle. Returns
    /// whether `public/` itself was among them, or `None` at the end.
    fn wait(&self) -> Option<bool> {
        let mut public_changed = self.is_public(&self.events.recv().ok()?);
        let deadline = Instant::now() + LONGEST_WAIT;
        while Instant::now() < deadline {
            match self.events.recv_timeout(QUIET) {
                Ok(event) => public_changed |= self.is_public(&event),
                Err(_) => break,
            }
        }
        Some(public_changed)
    }

    fn is_public(&self, event: &notify::Result<Event>) -> bool {
        match event {
            Ok(event) => event.paths.contains(&self.public),
            // Events may have been lost, so assume the most.
            Err(_) => true,
        }
    }

    /// Starts watching `public/`, or starts over if it was replaced.
    fn watch_public(&mut self) {
        let _ = self.watcher.unwatch(&self.public);
        if !self.public.is_dir() {
            return;
        }
        if let Err(error) = self.watcher.watch(&self.public, RecursiveMode::Recursive) {
            complain(&format!("warning: cannot watch {PUBLIC}/: {error}"));
        }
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

        assert!(matches!(build(&watch.root).1, Summary::Compiled(_)));
        let event = watch.events.recv_timeout(Duration::from_millis(500));
        assert!(event.is_err(), "{event:?}");

        fs::write(watch.root.join("index.foil"), "@page\n  title: U\n").unwrap();
        assert_eq!(watch.wait(), Some(false));
        watch.watch_public();
    }
}
