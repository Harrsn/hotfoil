//! The production server: listeners, connections and sites.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use hyper::body::{Body as _, Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, Version};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::{GracefulShutdown, Watcher};
use quinn::Endpoint;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio_rustls::TlsAcceptor;

use crate::acme::{self, Acme, CHALLENGE, Challenges};
use crate::deploy::{self, DEPLOY, Deployable, Live, Nonces, PREVIEW, Stage};
use crate::dynamic::{BODY_TIMEOUT, DynamicRequest, DynamicRoute, MAX_BODIES, read_body};
use crate::http3;
use crate::idle::Idle;
use crate::log::{Level, Line, Log};
use crate::metrics::Metrics;
use crate::release::Release;
use crate::respond::{Asked, Body, Redirect, plain, respond};
use crate::tls::{Certificate, Certificates, server_config};

const MAX_CONNECTIONS: usize = 10_000;
/// From one address. High enough for many people behind one router.
const MAX_PER_CLIENT: usize = 256;
pub(crate) const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long nothing can happen on a connection before it is closed.
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
pub(crate) const MAX_HEADER_BYTES: u32 = 32 * 1024;
pub(crate) const MAX_STREAMS: u32 = 128;

/// What the server listens on and where certificates come from. Only the
/// sites can change while it runs.
#[derive(Debug, Default)]
pub struct ServerConfig {
    /// For plain HTTP.
    pub http: Option<SocketAddr>,
    /// For HTTPS.
    pub https: Option<SocketAddr>,
    /// Whether to offer HTTP/3 at the same address and port as HTTPS.
    pub http3: bool,
    /// For metrics. This should not be reachable from outside.
    pub metrics: Option<SocketAddr>,
    /// Servers in front of this one, whose `X-Forwarded-For` and
    /// `X-Forwarded-Proto` are believed. Anyone else could write anything there.
    pub proxies: Vec<IpAddr>,
    /// Needed if a site uses [`Tls::Acme`].
    pub acme: Option<Acme>,
}

/// A site and how to serve it.
#[derive(Debug)]
pub struct Host {
    /// In lowercase. The first is the main one, and the others redirect to
    /// it. With no names at all, this site answers for every host.
    pub names: Vec<String>,
    /// What to serve.
    pub source: Source,
    /// Applied in order to addresses that do not exist.
    pub redirects: Vec<Redirect>,
    /// Addresses that are answered by code. They win over files.
    pub dynamic: Vec<DynamicRoute>,
    /// Headers for every response. One without a value removes a default.
    pub headers: Vec<(HeaderName, Option<HeaderValue>)>,
    /// Whether to use HTTPS.
    pub tls: Tls,
}

/// Where the files of a site come from.
#[derive(Clone, Debug)]
pub enum Source {
    /// They are loaded already, and change only with the configuration.
    Release(Arc<Release>),
    /// Someone deploys them while the server runs.
    Store(Deployable),
}

/// Where the certificate of a site comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tls {
    /// Serve plain HTTP, for example behind another server.
    Off,
    /// From two PEM files.
    Files {
        /// The certificate, followed by those that lead to the root.
        certificate: PathBuf,
        /// The private key.
        key: PathBuf,
    },
    /// Get and renew it automatically.
    Acme,
}

/// What [`Host`] becomes once it is checked.
struct Site {
    /// The main name, or `None` if any will do.
    name: Option<String>,
    source: Served,
    dynamic: HashMap<String, DynamicRoute>,
    redirects: Vec<Redirect>,
    headers: HeaderMap,
    is_secure: bool,
}

/// What [`Source`] becomes once it is loaded.
enum Served {
    Fixed(Arc<Live>),
    Stage(Arc<Stage>, Deployable),
}

impl Served {
    fn live(&self) -> Arc<Live> {
        match self {
            Self::Fixed(live) => Arc::clone(live),
            Self::Stage(stage, _) => stage.live(),
        }
    }
}

/// Every site, by name.
#[derive(Default)]
struct Sites {
    by_name: HashMap<String, Arc<Site>>,
    any: Option<Arc<Site>>,
}

/// What all connections share.
pub(crate) struct Shared {
    sites: RwLock<Arc<Sites>>,
    certificates: Arc<Certificates>,
    challenges: Arc<Challenges>,
    metrics: Metrics,
    log: Log,
    clients: Mutex<HashMap<IpAddr, usize>>,
    /// The memory for the bodies of requests.
    bodies: Semaphore,
    proxies: Vec<IpAddr>,
    /// By directory. Kept while the configuration changes around them.
    stages: Mutex<HashMap<PathBuf, Arc<Stage>>>,
    nonces: Nonces,
    /// The names of the sites that need a certificate from ACME. `None` if it
    /// is not set up.
    managed: Option<watch::Sender<Vec<Vec<String>>>>,
    /// What to put after the name in an `https://` URL.
    https_port: Option<u16>,
    /// Tells clients of the other versions about HTTP/3.
    alt_svc: Option<HeaderValue>,
}

/// A server that has bound its addresses.
pub struct Server {
    http: Option<TcpListener>,
    https: Option<TcpListener>,
    http3: Option<Endpoint>,
    metrics: Option<TcpListener>,
    tls: rustls::ServerConfig,
    acme: Option<Acme>,
    shared: Arc<Shared>,
}

/// Replaces the sites of a running [`Server`].
#[derive(Clone)]
pub struct ServerHandle(Arc<Shared>);

impl ServerHandle {
    /// Swaps in new sites. Requests that have started finish with the old
    /// ones.
    ///
    /// # Errors
    ///
    /// Fails if a certificate or a store cannot be used, or if the sites need
    /// something that the server was not started with. Then the sites stay.
    pub fn replace(&self, hosts: Vec<Host>) -> io::Result<()> {
        let files = certificate_files(&hosts)?;
        let managed = managed(&hosts);
        let secure = hosts.iter().filter(|host| host.tls != Tls::Off);
        let secure: HashSet<_> = secure.flat_map(|host| host.names.clone()).collect();
        if self.0.https_port.is_none() && hosts.iter().any(|host| host.tls != Tls::Off) {
            return Err(invalid(
                "a site uses HTTPS now, which needs a restart of the server",
            ));
        }
        let sites = Arc::new(Sites::new(hosts, &self.0.stages)?);
        match &self.0.managed {
            Some(sender) => {
                sender.send_replace(managed);
            }
            None if managed.is_empty() => {}
            None => {
                return Err(invalid(
                    "a site uses ACME now, which needs a restart of the server",
                ));
            }
        }
        for (names, certificate) in files {
            self.0.certificates.set(&names, &certificate);
        }
        self.0.certificates.keep_only(&secure);
        *self.0.sites.write().unwrap_or_else(PoisonError::into_inner) = sites;
        Ok(())
    }
}

impl Server {
    /// Binds the addresses and loads certificates from files. Port 0 picks a
    /// free one.
    ///
    /// # Errors
    ///
    /// Fails if an address is taken or not allowed, if a certificate cannot be
    /// used, or if something is missing for what the sites ask for.
    pub async fn bind(config: ServerConfig, hosts: Vec<Host>, log: Log) -> io::Result<Self> {
        let is_secure = hosts.iter().any(|host| host.tls != Tls::Off);
        if is_secure && config.https.is_none() {
            return Err(invalid("a site uses HTTPS, but there is no address for it"));
        }
        let managed = managed(&hosts);
        if config.acme.is_none() && !managed.is_empty() {
            return Err(invalid("a site uses ACME, but it is not set up"));
        }
        let managed = config.acme.is_some().then(|| watch::channel(managed).0);
        let certificates = Arc::new(Certificates::default());
        for (names, certificate) in certificate_files(&hosts)? {
            certificates.set(&names, &certificate);
        }

        let http = listen(config.http).await?;
        let https = listen(config.https.filter(|_| is_secure)).await?;
        let metrics = listen(config.metrics).await?;
        let https_address = https.as_ref().map(TcpListener::local_addr).transpose()?;
        let https_port = https_address.map(|address| address.port());
        let tls = server_config(Arc::clone(&certificates))?;
        let http3 = match https_address {
            Some(address) if config.http3 => Some(http3::bind(address, &tls)?),
            _ => None,
        };
        let alt_svc = match (&http3, https_port) {
            (Some(_), Some(port)) => {
                let value = format!("h3=\":{port}\"; ma=86400");
                Some(HeaderValue::from_str(&value).map_err(io::Error::other)?)
            }
            _ => None,
        };
        let stages = Mutex::default();
        let shared = Arc::new(Shared {
            sites: RwLock::new(Arc::new(Sites::new(hosts, &stages)?)),
            certificates,
            challenges: Arc::default(),
            metrics: Metrics::default(),
            log,
            clients: Mutex::default(),
            bodies: Semaphore::new(MAX_BODIES),
            proxies: config.proxies,
            stages,
            nonces: Nonces::default(),
            managed,
            https_port,
            alt_svc,
        });
        Ok(Self {
            http,
            https,
            http3,
            metrics,
            tls,
            acme: config.acme,
            shared,
        })
    }

    /// The addresses for HTTP, HTTPS and metrics that were bound.
    #[must_use]
    pub fn addresses(&self) -> [Option<SocketAddr>; 3] {
        [&self.http, &self.https, &self.metrics]
            .map(|listener| listener.as_ref().and_then(|l| l.local_addr().ok()))
    }

    /// A handle for replacing the sites while the server runs.
    #[must_use]
    pub fn handle(&self) -> ServerHandle {
        ServerHandle(Arc::clone(&self.shared))
    }

    /// Serves until `stop` completes. Then takes no new connections and waits
    /// up to `grace` for requests to finish.
    pub async fn run(self, stop: impl Future<Output = ()>, grace: Duration) {
        let shared = self.shared;
        let graceful = Arc::new(GracefulShutdown::new());
        let (stopping, stopped) = watch::channel(false);
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut tasks = Vec::new();
        if let (Some(acme), Some(managed)) = (self.acme, &shared.managed) {
            tasks.push(tokio::spawn(acme::run(
                acme,
                managed.subscribe(),
                Arc::clone(&shared.challenges),
                Arc::clone(&shared.certificates),
                shared.log.clone(),
            )));
        }
        if let Some(listener) = self.metrics {
            tasks.push(tokio::spawn(serve_metrics(listener, Arc::clone(&shared))));
        }
        let tls = TlsAcceptor::from(Arc::new(self.tls));
        let mut accepting = Vec::new();
        for (listener, tls) in [(self.http, None), (self.https, Some(tls))] {
            let Some(listener) = listener else {
                continue;
            };
            accepting.push(tokio::spawn(accept(
                listener,
                tls,
                Arc::clone(&shared),
                Arc::clone(&slots),
                Arc::clone(&graceful),
                stopped.clone(),
            )));
        }

        let http3 = self.http3.map(|endpoint| {
            tokio::spawn(http3::run(
                endpoint,
                Arc::clone(&shared),
                Arc::clone(&slots),
                stopped.clone(),
            ))
        });

        stop.await;
        shared.log.event(Level::Info, "stopping");
        let _ = stopping.send(true);
        for task in accepting {
            let _ = task.await;
        }
        let finish = async {
            // The listeners held the other references, and they are done.
            if let Ok(graceful) = Arc::try_unwrap(graceful) {
                graceful.shutdown().await;
            }
            if let Some(http3) = http3 {
                let _ = http3.await;
            }
        };
        let in_time = tokio::time::timeout(grace, finish).await;
        for task in tasks {
            task.abort();
        }
        let message = match in_time {
            Ok(()) => "stopped",
            Err(_) => "stopped with connections still open",
        };
        shared.log.event(Level::Info, message);
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// The names of each site that gets its certificate from ACME.
fn managed(hosts: &[Host]) -> Vec<Vec<String>> {
    hosts
        .iter()
        .filter(|host| host.tls == Tls::Acme && !host.names.is_empty())
        .map(|host| host.names.clone())
        .collect()
}

async fn listen(address: Option<SocketAddr>) -> io::Result<Option<TcpListener>> {
    let Some(address) = address else {
        return Ok(None);
    };
    match TcpListener::bind(address).await {
        Ok(listener) => Ok(Some(listener)),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("cannot listen on {address}: {error}"),
        )),
    }
}

fn certificate_files(hosts: &[Host]) -> io::Result<Vec<(Vec<String>, Certificate)>> {
    let mut found = Vec::new();
    for host in hosts {
        let Tls::Files { certificate, key } = &host.tls else {
            continue;
        };
        let read = |path: &PathBuf| {
            std::fs::read(path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("cannot read {}: {error}", path.display()),
                )
            })
        };
        let loaded = Certificate::from_pem(&read(certificate)?, &read(key)?).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", certificate.display()))
        })?;
        found.push((host.names.clone(), loaded));
    }
    Ok(found)
}

impl Sites {
    fn new(hosts: Vec<Host>, stages: &Mutex<HashMap<PathBuf, Arc<Stage>>>) -> io::Result<Self> {
        let mut sites = Self::default();
        for host in hosts {
            let source = match host.source {
                Source::Release(release) => Served::Fixed(Arc::new(Live {
                    release,
                    previews: HashMap::new(),
                })),
                Source::Store(config) => Served::Stage(stage(&config.store, stages)?, config),
            };
            let is_secure = host.tls != Tls::Off;
            let site = Arc::new(Site {
                name: host.names.first().cloned(),
                source,
                dynamic: host
                    .dynamic
                    .into_iter()
                    .map(|route| (route.path.clone(), route))
                    .collect(),
                redirects: host.redirects,
                headers: headers(is_secure, host.headers),
                is_secure,
            });
            if host.names.is_empty() {
                sites.any = Some(Arc::clone(&site));
            }
            for name in host.names {
                sites.by_name.insert(name, Arc::clone(&site));
            }
        }
        Ok(sites)
    }

    fn find(&self, name: &str) -> Option<&Arc<Site>> {
        self.by_name.get(name).or(self.any.as_ref())
    }
}

/// The store in a directory, with everything that is in it now.
fn stage(path: &Path, stages: &Mutex<HashMap<PathBuf, Arc<Stage>>>) -> io::Result<Arc<Stage>> {
    let mut stages = stages.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(stage) = stages.get(path) {
        stage.load().map_err(io::Error::other)?;
        return Ok(Arc::clone(stage));
    }
    let stage = Arc::new(Stage::open(path.to_owned()).map_err(io::Error::other)?);
    stages.insert(path.to_owned(), Arc::clone(&stage));
    Ok(stage)
}

/// The security headers that every site gets, with the site's own on top. The
/// defaults are those that cannot break a page.
fn headers(is_secure: bool, own: Vec<(HeaderName, Option<HeaderValue>)>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let mut add = |name, value| headers.insert(name, HeaderValue::from_static(value));
    add(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    add(header::REFERRER_POLICY, "strict-origin-when-cross-origin");
    add(
        header::CONTENT_SECURITY_POLICY,
        "base-uri 'self'; frame-ancestors 'self'; object-src 'none'",
    );
    if is_secure {
        add(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    for (name, value) in own {
        match value {
            Some(value) => headers.insert(name, value),
            None => headers.remove(name),
        };
    }
    headers
}

/// Counts a connection for as long as it is alive.
pub(crate) struct Client {
    pub(crate) shared: Arc<Shared>,
    address: IpAddr,
}

impl Client {
    /// Returns `None` if this client has too many already.
    pub(crate) fn admit(shared: &Arc<Shared>, address: IpAddr) -> Option<Self> {
        let address = address.to_canonical();
        // A server in front of this one passes on everyone's connections.
        let is_proxy = address.is_loopback() || shared.proxies.contains(&address);
        let address = home(address);
        let mut clients = shared
            .clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let count = clients.entry(address).or_insert(0);
        if *count >= MAX_PER_CLIENT && !is_proxy {
            shared.metrics.refused.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        *count += 1;
        shared.metrics.connections.fetch_add(1, Ordering::Relaxed);
        Some(Self {
            shared: Arc::clone(shared),
            address,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let metrics = &self.shared.metrics;
        metrics.connections.fetch_sub(1, Ordering::Relaxed);
        let clients = &self.shared.clients;
        let mut clients = clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = clients.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                clients.remove(&self.address);
            }
        }
    }
}

/// What connections are counted by. One home usually has a whole /64.
fn home(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() >> 64 << 64)),
        address => address,
    }
}

async fn accept(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    shared: Arc<Shared>,
    slots: Arc<Semaphore>,
    graceful: Arc<GracefulShutdown>,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        let next = async {
            // The semaphore is never closed, so this always yields a slot.
            let slot = Arc::clone(&slots).acquire_owned().await;
            (slot, listener.accept().await)
        };
        let (slot, accepted) = tokio::select! {
            next = next => next,
            _ = stopped.changed() => return,
        };
        let Ok((stream, peer)) = accepted else {
            // Usually out of file descriptors. Wait for some to close.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Some(client) = Client::admit(&shared, peer.ip()) else {
            continue;
        };
        let (tls, watcher) = (tls.clone(), graceful.watcher());
        tokio::spawn(async move {
            connection(stream, tls, &client, peer, watcher).await;
            drop((client, slot));
        });
    }
}

async fn connection(
    stream: TcpStream,
    tls: Option<TlsAcceptor>,
    client: &Client,
    peer: SocketAddr,
    watcher: Watcher,
) {
    // Responses are written in large pieces, so waiting to fill a packet
    // would only add delay.
    let _ = stream.set_nodelay(true);
    let stream = Idle::new(stream, IDLE_TIMEOUT);
    let shared = &client.shared;
    match tls {
        None => serve(stream, shared, peer, false, watcher).await,
        Some(tls) => {
            let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, tls.accept(stream)).await;
            // A failure is a scanner or a client without a usable name.
            if let Ok(Ok(stream)) = handshake {
                serve(stream, shared, peer, true, watcher).await;
            }
        }
    }
}

async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    shared: &Arc<Shared>,
    peer: SocketAddr,
    is_secure: bool,
    watcher: Watcher,
) {
    let shared = Arc::clone(shared);
    let service = service_fn(move |mut request: Request<Incoming>| {
        let shared = Arc::clone(&shared);
        async move { Ok::<_, Infallible>(handle(&shared, &mut request, peer.ip(), is_secure).await) }
    });
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(MAX_HEADER_BYTES as usize);
    builder
        .http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(MAX_STREAMS)
        .max_header_list_size(MAX_HEADER_BYTES);
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    // An error here is the client closing or sending nonsense.
    let _ = watcher.watch(connection.into_owned()).await;
}

impl Shared {
    /// Who sent a request, and whether over HTTPS. If it came through a proxy
    /// that is trusted, that is what the proxy says.
    fn behind_proxy(&self, headers: &HeaderMap, peer: IpAddr, is_secure: bool) -> (IpAddr, bool) {
        if !self.proxies.contains(&peer.to_canonical()) {
            return (peer, is_secure);
        }
        let last = |name: &str| {
            let value = headers.get_all(name).iter().next_back()?.to_str().ok()?;
            Some(value.rsplit(',').next().unwrap_or(value).trim())
        };
        // Each proxy adds the address that it saw at the end. What is before
        // that could be made up by the client.
        let client = last("x-forwarded-for").and_then(|client| client.parse().ok());
        let is_https = last("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"));
        (client.unwrap_or(peer), is_secure || is_https)
    }
}

/// Answers a request and keeps a record of it.
pub(crate) async fn handle<B>(
    shared: &Shared,
    request: &mut Request<B>,
    client: IpAddr,
    is_secure: bool,
) -> Response<Body>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
{
    let started = Instant::now();
    let (client, is_secure) = shared.behind_proxy(request.headers(), client, is_secure);
    let host = host_of(request);
    let mut response = answer(shared, request, host.as_deref(), client, is_secure).await;
    let took = started.elapsed();

    if let Some(value) = &shared.alt_svc
        && is_secure
        && request.version() != Version::HTTP_3
    {
        let headers = response.headers_mut();
        headers.insert(header::ALT_SVC, value.clone());
    }

    let status = response.status().as_u16();
    let bytes = match request.method() {
        &hyper::Method::HEAD => 0,
        _ => {
            let len = response.headers().get(header::CONTENT_LENGTH);
            let len = len.and_then(|len| len.to_str().ok()?.parse().ok());
            len.or(response.body().size_hint().exact()).unwrap_or(0)
        }
    };
    shared.metrics.request(status, bytes, took);
    let text = |name| {
        let value = request.headers().get(name);
        value.map_or("", |value| value.to_str().unwrap_or("?"))
    };
    // For the same reason that the query is not logged.
    let referer = text(header::REFERER);
    let referer = referer.split(['?', '#']).next().unwrap_or_default();
    // The rest of this one is as good as a password.
    let path = match request.uri().path() {
        path if path.starts_with(PREVIEW) => PREVIEW,
        path => path,
    };
    let protocol = match request.version() {
        Version::HTTP_10 => "1.0",
        Version::HTTP_11 => "1.1",
        Version::HTTP_2 => "2",
        _ => "3",
    };
    shared.log.write(
        Line::new()
            .text("client", &client.to_canonical().to_string())
            .text("http", protocol)
            .text("method", request.method().as_str())
            .text("host", host.as_deref().unwrap_or(""))
            .text("path", path)
            .number("status", status.into())
            .number("bytes", bytes)
            .number("us", u64::try_from(took.as_micros()).unwrap_or(u64::MAX))
            .text("referer", referer)
            .text("agent", text(header::USER_AGENT)),
    );
    response
}

async fn answer<B>(
    shared: &Shared,
    request: &mut Request<B>,
    host: Option<&str>,
    client: IpAddr,
    is_secure: bool,
) -> Response<Body>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
{
    let uri = request.uri();
    let Some(host) = host else {
        return plain(StatusCode::BAD_REQUEST, "The request names no host.\n");
    };
    if !is_secure
        && let Some(token) = uri.path().strip_prefix(CHALLENGE)
        && let Some(answer) = shared.challenges.answer(token)
    {
        let mut response = plain(StatusCode::OK, "");
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(answer.len()));
        *response.body_mut() = http_body_util::Either::Left(answer.into());
        return response;
    }
    let sites = {
        // Cloning the pointer keeps these sites alive and releases the lock.
        let sites = shared.sites.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&sites)
    };
    let (name, port) = split_port(host);
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let Some(site) = sites.find(&name) else {
        return plain(StatusCode::NOT_FOUND, "There is no site with this name.\n");
    };

    let main_name = site.name.as_deref().unwrap_or(&name);
    let use_https = site.is_secure || is_secure;
    let origin = if site.is_secure {
        let port = match shared.https_port {
            None | Some(443) => String::new(),
            Some(port) => format!(":{port}"),
        };
        format!("https://{main_name}{port}")
    } else if is_secure {
        // Another server speaks HTTPS for this one, on a port of its own.
        format!("https://{main_name}{port}")
    } else {
        format!("http://{main_name}{port}")
    };
    let mut response = if use_https != is_secure || main_name != name {
        let path = uri.path_and_query().map_or("/", |path| path.as_str());
        let mut response = plain(StatusCode::PERMANENT_REDIRECT, "");
        if let Ok(location) = HeaderValue::from_str(&format!("{origin}{path}")) {
            response.headers_mut().insert(header::LOCATION, location);
        }
        response
    } else if let Served::Stage(stage, config) = &site.source
        && uri.path().starts_with(DEPLOY)
    {
        if is_secure || client.to_canonical().is_loopback() {
            deploy::receive(
                request,
                main_name,
                stage,
                config,
                &shared.nonces,
                &shared.log,
            )
            .await
        } else {
            plain(StatusCode::FORBIDDEN, "Deploys need HTTPS.\n")
        }
    } else if let Some(route) = site.dynamic.get(uri.path()) {
        let read = read_body(
            request.body_mut(),
            route.max_body,
            &shared.bodies,
            BODY_TIMEOUT,
        );
        // Held until there is an answer, because until then the body is.
        let (body, _held) = match read.await {
            Ok(read) => read,
            Err(status) => return plain(status, "The server cannot take this request.\n"),
        };
        let uri = request.uri();
        let request = DynamicRequest {
            method: request.method().clone(),
            path: uri.path().to_owned(),
            query: uri.query().unwrap_or_default().to_owned(),
            headers: request.headers().clone(),
            body,
            client,
            origin,
        };
        let mut answer = (route.answer)(request).await;
        if let Some(message) = answer.log.take() {
            let path = &route.path;
            shared
                .log
                .event(Level::Error, &format!("{main_name}{path}: {message}"));
        }
        answer.into_response()
    } else {
        let live = site.source.live();
        if let Some(token) = uri.path().strip_prefix(PREVIEW) {
            return deploy::switch(&live, token, is_secure);
        }
        let preview = deploy::previewed(&live, request.headers(), is_secure);
        let asked = Asked {
            method: request.method(),
            path: uri.path(),
            query: uri.query(),
            headers: request.headers(),
            origin: &origin,
        };
        let release = preview.as_ref().unwrap_or(&live.release);
        let mut response = respond(&asked, release, &site.redirects).await;
        if preview.is_some() {
            deploy::mark_as_preview(&mut response);
        }
        response
    };
    let headers = response.headers_mut();
    for (name, value) in &site.headers {
        // Browsers ignore this one over plain HTTP, and it must not be there.
        if is_secure || name != header::STRICT_TRANSPORT_SECURITY {
            headers.insert(name, value.clone());
        }
    }
    response
}

/// The host as the client wrote it. It can be in the target, as in HTTP/2, or
/// in the header.
fn host_of<B>(request: &Request<B>) -> Option<String> {
    let host = if let Some(authority) = request.uri().authority() {
        authority.as_str()
    } else {
        let mut hosts = request.headers().get_all(header::HOST).iter();
        let (Some(host), None) = (hosts.next(), hosts.next()) else {
            return None;
        };
        host.to_str().ok()?
    };
    // Goes into redirects, so nothing but a host is let through. In a target,
    // it could also have a user name in front, as in `a.example:x@b.example`.
    let is_host = host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b));
    (is_host && !host.is_empty()).then(|| host.to_owned())
}

/// Splits `example.com:80` into the name and `:80`.
fn split_port(host: &str) -> (&str, &str) {
    let after_name = host.rfind(']').map_or(0, |at| at + 1);
    let at = host[after_name..].find(':').map(|at| after_name + at);
    host.split_at(at.unwrap_or(host.len()))
}

async fn serve_metrics(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            let service = service_fn(move |request: Request<Incoming>| {
                let shared = Arc::clone(&shared);
                async move {
                    if request.uri().path() != "/metrics" {
                        let message = "The metrics are at /metrics.\n";
                        return Ok::<_, Infallible>(plain(StatusCode::NOT_FOUND, message));
                    }
                    let expiries = shared.certificates.expiries();
                    let text = shared.metrics.render(shared.log.dropped(), &expiries);
                    let mut response = plain(StatusCode::OK, "");
                    let len = HeaderValue::from(text.len());
                    response.headers_mut().insert(header::CONTENT_LENGTH, len);
                    *response.body_mut() = http_body_util::Either::Left(text.into());
                    Ok(response)
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .serve_connection(TokioIo::new(Idle::new(stream, IDLE_TIMEOUT)), service)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_clients_are_limited_and_not_proxies() {
        let [proxy, client] = ["2001:db8::5", "2001:db8:1::5"].map(|a| a.parse().unwrap());
        let config = ServerConfig {
            proxies: vec![proxy],
            ..ServerConfig::default()
        };
        let log = Log::new(io::sink());
        let server = Server::bind(config, Vec::new(), log).await.unwrap();
        let admit = |address| {
            let clients = (0..MAX_PER_CLIENT + 1).map(|_| Client::admit(&server.shared, address));
            clients.collect::<Vec<_>>().iter().flatten().count()
        };
        assert_eq!(admit(client), MAX_PER_CLIENT);
        assert_eq!(admit(proxy), MAX_PER_CLIENT + 1);
    }

    #[test]
    fn homes() {
        for (address, expected) in [
            ("192.0.2.1", "192.0.2.1"),
            ("2001:db8:1:2:3:4:5:6", "2001:db8:1:2::"),
        ] {
            let address: IpAddr = address.parse().unwrap();
            assert_eq!(home(address).to_string(), expected);
        }
    }

    #[test]
    fn splits_ports() {
        for (host, parts) in [
            ("a.b", ("a.b", "")),
            ("a.b:80", ("a.b", ":80")),
            ("[::1]", ("[::1]", "")),
            ("[::1]:80", ("[::1]", ":80")),
        ] {
            assert_eq!(split_port(host), parts);
        }
    }
}
