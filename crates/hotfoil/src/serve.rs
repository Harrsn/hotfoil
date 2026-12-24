//! `hotfoil serve`: run the production server.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

use hotfoil_server::{Host, Level, Log, Server, ServerConfig, ServerHandle};

use crate::config;
use crate::say;

/// How long requests can take to finish after the server was told to stop.
const GRACE: Duration = Duration::from_secs(30);

/// How long the last lines of the log can take.
const LOG_PATIENCE: Duration = Duration::from_secs(5);

/// Serves one built site on this machine only, to see it as visitors would.
pub(crate) fn preview(dir: &Path, port: u16) -> Result<(), String> {
    if !dir.exists() {
        return Err(format!(
            "error: there is no {}; write a site there with `hotfoil build`",
            dir.display()
        ));
    }
    let site = config::Site::preview(dir);
    let server = ServerConfig {
        http: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, port))),
        ..ServerConfig::default()
    };
    let hosts = vec![site.load(false)?];
    // The log would hide the address, and nobody asked for it.
    run(server, hosts, Log::new(io::sink()), |[http, ..]| {
        if let Some(address) = http {
            say(&format!("Serving {} at http://{address}/", dir.display()));
        }
        None
    })
}

/// Serves the sites in a configuration file.
pub(crate) fn configured(path: &Path) -> Result<(), String> {
    let config = config::read(path)?;
    let hosts = config.hosts()?;
    let log = Log::new(io::stdout());
    let count = hosts.len();
    let path = path.to_owned();
    run(config.server(), hosts, log.clone(), move |addresses| {
        let names = ["http", "https", "metrics"];
        let listening: Vec<_> = names
            .iter()
            .zip(addresses)
            .filter_map(|(name, address)| Some(format!("{name} on {}", address?)))
            .collect();
        log.event(
            Level::Info,
            &format!("serving {count} sites: {}", listening.join(", ")),
        );
        Some(Reload { path, log })
    })
}

/// What is needed to load the sites again.
struct Reload {
    path: std::path::PathBuf,
    log: Log,
}

// Only a signal starts this, and Windows has none for it.
#[cfg(unix)]
impl Reload {
    fn run(&self, handle: &ServerHandle) {
        let result = config::read(&self.path)
            .and_then(|config| config.hosts())
            .and_then(|hosts| {
                handle
                    .replace(hosts)
                    .map_err(|error| format!("error: {error}"))
            });
        match result {
            Ok(()) => self.log.event(Level::Info, "loaded the sites again"),
            Err(error) => {
                let message = format!("still serving the old sites: {error}");
                self.log.event(Level::Error, &message);
            }
        }
    }
}

fn run(
    config: ServerConfig,
    hosts: Vec<Host>,
    log: Log,
    started: impl FnOnce([Option<SocketAddr>; 3]) -> Option<Reload>,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("error: cannot start: {error}"))?;
    let ending = log.clone();
    let result = runtime
        .block_on(async {
            let server = Server::bind(config, hosts, log).await?;
            let handle = server.handle();
            // Before saying that it is ready, so that no signal is missed.
            let signals = Signals::new()?;
            let reload = started(server.addresses());
            server.run(signals.stop(handle, reload), GRACE).await;
            Ok::<_, io::Error>(())
        })
        .map_err(|error| format!("error: {error}"));
    ending.flush(LOG_PATIENCE);
    result
}

#[cfg(unix)]
struct Signals {
    terminate: tokio::signal::unix::Signal,
    interrupt: tokio::signal::unix::Signal,
    hang_up: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
            hang_up: signal(SignalKind::hangup())?,
        })
    }

    /// Completes when the server should stop. Loads the sites again on the way
    /// whenever it gets SIGHUP.
    async fn stop(mut self, handle: ServerHandle, reload: Option<Reload>) {
        let reload = reload.map(std::sync::Arc::new);
        loop {
            tokio::select! {
                _ = self.terminate.recv() => return,
                _ = self.interrupt.recv() => return,
                _ = self.hang_up.recv() => {
                    if let Some(reload) = &reload {
                        let (reload, handle) = (std::sync::Arc::clone(reload), handle.clone());
                        // Reads every file, so not on a thread that serves.
                        let _ = tokio::task::spawn_blocking(move || reload.run(&handle)).await;
                    }
                }
            }
        }
    }
}

#[cfg(not(unix))]
struct Signals;

#[cfg(not(unix))]
impl Signals {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    async fn stop(self, handle: ServerHandle, reload: Option<Reload>) {
        // There is no signal for loading the sites again.
        drop((handle, reload.map(|reload| (reload.path, reload.log))));
        let _ = tokio::signal::ctrl_c().await;
    }
}
