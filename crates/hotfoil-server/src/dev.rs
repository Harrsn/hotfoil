//! The development server: HTTP/1.1 on loopback, with live reload.

use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use http_body_util::channel::{Channel, Sender};
use http_body_util::{Either, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};

use crate::site::{Route, Site};
use hotfoil_deploy::content_type;

const EVENTS: &str = "/__hotfoil/events";
const HTML: &str = "text/html; charset=utf-8";
const MAX_CONNECTIONS: usize = 256;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// How often to write to an idle event stream, to notice that it has closed.
const KEEP_ALIVE: Duration = Duration::from_secs(15);
const FILE_CHUNK: usize = 64 * 1024;

type Body = Either<Full<Bytes>, Channel<Bytes, io::Error>>;

/// A site and the number that tells browsers whether theirs is out of date.
struct Published {
    site: Site,
    version: u64,
}

/// A server bound to a loopback port.
pub struct DevServer {
    listener: TcpListener,
    address: SocketAddr,
    publisher: Publisher,
}

/// Replaces the site of a running [`DevServer`].
#[derive(Clone)]
pub struct Publisher(watch::Sender<Arc<Published>>);

impl Publisher {
    /// Swaps in `site` and reloads open pages. Does nothing and returns `false`
    /// if it is the same as the current one.
    ///
    /// Requests already being answered finish with the site they started with.
    pub fn publish(&self, site: Site) -> bool {
        self.0.send_if_modified(|current| {
            if current.site == site {
                return false;
            }
            *current = Arc::new(Published {
                site,
                version: current.version + 1,
            });
            true
        })
    }
}

impl DevServer {
    /// Binds `127.0.0.1:port`. Port 0 picks a free one.
    ///
    /// # Errors
    ///
    /// Fails if the port is taken or not allowed.
    pub async fn bind(port: u16, site: Site) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let address = listener.local_addr()?;
        // Starting from the time means that a page left open from an earlier
        // run reloads when it reconnects. Milliseconds stay exact in a
        // JavaScript number.
        let version = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let (sender, _) = watch::channel(Arc::new(Published { site, version }));
        Ok(Self {
            listener,
            address,
            publisher: Publisher(sender),
        })
    }

    /// The address that was bound.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// A handle for replacing the site while the server runs.
    #[must_use]
    pub fn publisher(&self) -> Publisher {
        self.publisher.clone()
    }

    /// Serves until the future is dropped.
    pub async fn run(self) -> Infallible {
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        loop {
            // The semaphore is never closed, so this always yields a slot.
            let slot = Arc::clone(&slots).acquire_owned().await;
            let Ok((stream, _)) = self.listener.accept().await else {
                // Usually out of file descriptors. Wait for some to close.
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let sites = self.publisher.0.subscribe();
            tokio::spawn(async move {
                let service = service_fn(|request| {
                    let sites = sites.clone();
                    async move { Ok::<_, Infallible>(respond(&request, sites).await) }
                });
                // An error here is the browser closing or sending nonsense.
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(HEADER_TIMEOUT)
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
                drop(slot);
            });
        }
    }
}

async fn respond(
    request: &Request<Incoming>,
    sites: watch::Receiver<Arc<Published>>,
) -> Response<Body> {
    let mut response = answer(request, sites).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn answer(
    request: &Request<Incoming>,
    sites: watch::Receiver<Arc<Published>>,
) -> Response<Body> {
    if !is_loopback_request(request) {
        return plain(
            StatusCode::FORBIDDEN,
            "The development server answers only to localhost.\n",
        );
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        let mut response = plain(StatusCode::METHOD_NOT_ALLOWED, "Use GET or HEAD.\n");
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }
    let path = request.uri().path();
    if path == EVENTS {
        return events(request, sites);
    }

    // Cloning the pointer keeps this site alive and releases the lock.
    let published = Arc::clone(&sites.borrow());
    let version = published.version;
    if let Some(report) = published.site.failure() {
        return html(
            StatusCode::INTERNAL_SERVER_ERROR,
            &failure_page(report),
            version,
        );
    }
    match published.site.route(path) {
        Some(Route::Page(page)) => html(StatusCode::OK, page, version),
        Some(Route::File(file)) => match open(&file.path).await {
            Ok((contents, len)) => {
                let body = if request.method() == Method::HEAD {
                    Either::Left(Full::default())
                } else {
                    let (sender, body) = Channel::new(1);
                    tokio::spawn(send_file(contents, sender));
                    Either::Right(body)
                };
                let mut response = with_type(StatusCode::OK, content_type(&file.url), body);
                response
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
                response
            }
            Err(_) => not_found(version),
        },
        None => not_found(version),
    }
}

/// Whether the request was addressed to this machine by a loopback name.
///
/// A site that points its own domain at 127.0.0.1 could otherwise read local
/// pages through the visitor's browser (DNS rebinding).
fn is_loopback_request(request: &Request<Incoming>) -> bool {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return false;
    };
    // `GET http://name/ HTTP/1.1` names a host as well.
    let in_target = request.uri().authority().map(|a| a.as_str());
    host.to_str().is_ok_and(is_loopback_host) && in_target.is_none_or(is_loopback_host)
}

fn is_loopback_host(host: &str) -> bool {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((name, port)) => (name, port),
            None => return false,
        },
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    let port_is_valid = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| p.parse::<u16>().is_ok());
    port_is_valid
        && (name.eq_ignore_ascii_case("localhost")
            || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}

/// Opens an allowlisted file, unless it has since been replaced by a symlink.
async fn open(path: &std::path::Path) -> io::Result<(File, u64)> {
    if tokio::fs::canonicalize(path).await? != path {
        return Err(io::ErrorKind::NotFound.into());
    }
    let file = File::open(path).await?;
    let metadata = file.metadata().await?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok((file, metadata.len()))
}

async fn send_file(mut file: File, mut sender: Sender<Bytes, io::Error>) {
    loop {
        let mut chunk = Vec::with_capacity(FILE_CHUNK);
        match file.read_buf(&mut chunk).await {
            Ok(0) => return,
            Ok(_) => {
                if sender.send_data(Bytes::from(chunk)).await.is_err() {
                    return;
                }
            }
            Err(error) => {
                sender.abort(error);
                return;
            }
        }
    }
}

/// Server-sent events. The page says which version it shows, so a change
/// between loading the page and connecting here is not missed.
fn events(request: &Request<Incoming>, sites: watch::Receiver<Arc<Published>>) -> Response<Body> {
    let seen = request
        .uri()
        .query()
        .and_then(|query| query.strip_prefix("v="))
        .and_then(|version| version.parse().ok());
    let body = if request.method() == Method::HEAD {
        Either::Left(Full::default())
    } else {
        let (sender, body) = Channel::new(1);
        tokio::spawn(send_events(sender, sites, seen));
        Either::Right(body)
    };
    with_type(StatusCode::OK, "text/event-stream", body)
}

async fn send_events(
    mut sender: Sender<Bytes, io::Error>,
    mut sites: watch::Receiver<Arc<Published>>,
    seen: Option<u64>,
) {
    let mut seen = seen.unwrap_or_else(|| sites.borrow().version);
    loop {
        let version = sites.borrow_and_update().version;
        // A line starting with a colon is a comment, which browsers ignore.
        let message = if version == seen {
            Bytes::from_static(b":\n\n")
        } else {
            Bytes::from(format!("event: reload\ndata: {version}\n\n"))
        };
        seen = version;
        if sender.send_data(message).await.is_err() {
            return;
        }
        if let Ok(Err(_)) = tokio::time::timeout(KEEP_ALIVE, sites.changed()).await {
            return;
        }
    }
}

fn not_found(version: u64) -> Response<Body> {
    html(
        StatusCode::NOT_FOUND,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Not found</title></head>\
         <body><h1>Not found</h1><p>No page or public file has this address.</p></body></html>",
        version,
    )
}

fn failure_page(report: &str) -> String {
    let report = report.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Build failed</title><style>\
         body{{margin:2rem;font-family:system-ui,sans-serif;color:#1a1714;background:#faf7f2}}\
         pre{{padding:1rem;overflow:auto;font:0.875rem/1.5 ui-monospace,monospace;\
         background:#fff;border-left:4px solid #b3411e}}</style></head>\
         <body><h1>Build failed</h1><pre>{report}</pre>\
         <p>This page reloads when you save a fix.</p></body></html>"
    )
}

/// Responds with `page` plus the reload script.
fn html(status: StatusCode, page: &str, version: u64) -> Response<Body> {
    let script = format!(
        "<script>new EventSource(\"{EVENTS}?v={version}\")\
         .addEventListener(\"reload\",()=>location.reload())</script>"
    );
    let (before, after) = page.split_at(page.rfind("</body>").unwrap_or(page.len()));
    let page = [before, &script, after].concat();
    with_type(status, HTML, Either::Left(Full::from(page)))
}

fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    with_type(
        status,
        "text/plain; charset=utf-8",
        Either::Left(Full::from(text)),
    )
}

fn with_type(status: StatusCode, content_type: &'static str, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_hosts() {
        for host in [
            "localhost",
            "LOCALHOST:4600",
            "127.0.0.1:4600",
            "127.0.0.2",
            "[::1]",
            "[::1]:80",
        ] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "",
            ":4600",
            "example.com",
            "localhost.example.com",
            "127.0.0.1.example.com",
            "localhost:x",
            "localhost:1:2",
            "user@localhost",
            "192.168.1.5",
            "0.0.0.0",
            "::1",
            "[::1",
            "[::1]x",
            "localhost.",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }
}
