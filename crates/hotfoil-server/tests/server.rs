//! The production server, over real sockets.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hotfoil_server::{
    DynamicRequest, DynamicResponse, DynamicRoute, HeaderName, HeaderValue, Host, Log, Redirect,
    Release, Server, ServerConfig, ServerHandle, Source, StatusCode, Tls,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("server")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn put(root: &Path, path: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn host(names: &[&str], root: &Path) -> Host {
    Host {
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        source: Source::Release(Arc::new(Release::load(root).unwrap())),
        redirects: Vec::new(),
        dynamic: Vec::new(),
        headers: Vec::new(),
        tls: Tls::Off,
    }
}

/// Collects the log.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Lines {
    /// Waits for a line with `text` in it, because another thread writes them.
    fn wait_for(&self, text: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let all = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
            if let Some(line) = all.lines().find(|line| line.contains(text)) {
                return line.to_owned();
            }
            assert!(Instant::now() < deadline, "no {text} in\n{all}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Running {
    http: SocketAddr,
    https: Option<SocketAddr>,
    metrics: SocketAddr,
    handle: ServerHandle,
    log: Lines,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

fn start(hosts: Vec<Host>) -> Running {
    start_behind(hosts, Vec::new())
}

fn start_behind(hosts: Vec<Host>, proxies: Vec<IpAddr>) -> Running {
    let any = Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let config = ServerConfig {
        http: any,
        https: any,
        http3: true,
        metrics: any,
        proxies,
        acme: None,
    };
    let (sender, receiver) = mpsc::channel();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let log = Lines::default();
    let out = log.clone();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = Server::bind(config, hosts, Log::new(out)).await.unwrap();
            sender.send((server.addresses(), server.handle())).unwrap();
            let stopped = async {
                let _ = stopped.await;
            };
            server.run(stopped, Duration::from_secs(5)).await;
        });
    });
    let ([http, https, metrics], handle) = receiver.recv().unwrap();
    Running {
        http: http.unwrap(),
        https,
        metrics: metrics.unwrap(),
        handle,
        log,
        stop: Some(stop),
        thread: Some(thread),
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let result = thread.join();
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }
}

fn connect(address: SocketAddr) -> TcpStream {
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
}

/// Sends raw bytes and returns the head in lowercase and the body.
fn exchange(mut stream: impl Read + Write, request: &str) -> (String, Vec<u8>) {
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    // TLS reports a connection that ends without saying so.
    let _ = stream.read_to_end(&mut response);
    let end = response.windows(4).position(|w| w == b"\r\n\r\n");
    let end = end.unwrap_or_else(|| panic!("{:?}", String::from_utf8_lossy(&response)));
    let head = String::from_utf8(response[..end].to_vec()).unwrap();
    (head.to_ascii_lowercase(), response[end + 4..].to_vec())
}

fn request(host: &str, path: &str, headers: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\r\n")
}

fn get(address: SocketAddr, host: &str, path: &str, headers: &str) -> (String, String) {
    let (head, body) = exchange(connect(address), &request(host, path, headers));
    (head, String::from_utf8(body).unwrap())
}

fn header<'h>(head: &'h str, name: &str) -> Option<&'h str> {
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(n, _)| *n == name)
        .map(|(_, value)| value)
}

fn status(head: &str) -> &str {
    head.split(' ').nth(1).unwrap()
}

#[test]
fn pages_and_files() {
    let root = directory("pages_and_files");
    put(&root, "index.html", "home");
    put(&root, "about/index.html", "about");
    put(&root, "a b.css", "a{}");
    put(&root, "_hotfoil/0123.avif", "image");
    put(&root, ".env", "secret");
    put(&root, ".git/config", "secret");
    put(&root, ".well-known/security.txt", "contact");
    let server = start(vec![host(&[], &root)]);
    let get = |path: &str, headers: &str| get(server.http, "x", path, headers);

    let (head, body) = get("/", "");
    assert_eq!((status(&head), body.as_str()), ("200", "home"));
    assert_eq!(
        header(&head, "content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(header(&head, "cache-control"), Some("no-cache"));
    assert_eq!(header(&head, "content-length"), Some("4"));
    // Security headers without any configuration.
    assert_eq!(header(&head, "x-content-type-options"), Some("nosniff"));
    assert_eq!(
        header(&head, "content-security-policy"),
        Some("base-uri 'self'; frame-ancestors 'self'; object-src 'none'")
    );
    assert_eq!(
        header(&head, "referrer-policy"),
        Some("strict-origin-when-cross-origin")
    );
    assert_eq!(header(&head, "strict-transport-security"), None);

    let (again, body) = get(
        "/",
        &format!(
            "If-None-Match: \"x\", W/{}\r\n",
            header(&head, "etag").unwrap()
        ),
    );
    assert_eq!((status(&again), body.as_str()), ("304", ""));
    assert_eq!(header(&again, "etag"), header(&head, "etag"));

    assert_eq!(get("/about?x=1", "").1, "about");
    assert_eq!(get("/a%20b.css", "").1, "a{}");
    assert_eq!(get("/.well-known/security.txt", "").1, "contact");
    let (head, _) = get("/_hotfoil/0123.avif", "");
    assert_eq!(
        header(&head, "cache-control"),
        Some("public, max-age=31536000, immutable")
    );
    for path in [
        "/.env",
        "/.git/config",
        "/index.html",
        "/about/index.html",
        "/../server.rs",
        "/..%2fserver.rs",
        "/%00",
        "/_hotfoil/",
    ] {
        let (head, body) = get(path, "");
        assert_eq!((status(&head), body.as_str()), ("404", "Not found.\n"));
    }

    let head = exchange(
        connect(server.http),
        "HEAD / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(header(&head.0, "content-length"), Some("4"));
    assert!(head.1.is_empty());
    let post = exchange(
        connect(server.http),
        "POST / HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 2\r\n\r\nhi",
    );
    assert_eq!(status(&post.0), "405");
    assert_eq!(header(&post.0, "allow"), Some("get, head"));
}

#[test]
fn a_page_for_missing_addresses() {
    let root = directory("missing_addresses");
    put(&root, "404/index.html", "lost?");
    let server = start(vec![host(&[], &root)]);
    let (head, body) = get(server.http, "x", "/nothing", "");
    assert_eq!((status(&head), body.as_str()), ("404", "lost?"));
    assert_eq!(header(&head, "etag"), None);
}

#[test]
fn compressed_versions() {
    let root = directory("compressed_versions");
    put(&root, "index.html", "plain");
    put(&root, "index.html.br", "brotli");
    put(&root, "index.html.gz", "gzip");
    put(&root, "archive.tar.gz", "archive");
    let server = start(vec![host(&[], &root)]);
    let get = |path: &str, headers: &str| get(server.http, "x", path, headers);

    let mut etags = Vec::new();
    for (accept, encoding, expected) in [
        ("", None, "plain"),
        ("Accept-Encoding: gzip\r\n", Some("gzip"), "gzip"),
        ("Accept-Encoding: gzip, br\r\n", Some("br"), "brotli"),
        (
            "Accept-Encoding: br;q=0, gzip;q=0.5\r\n",
            Some("gzip"),
            "gzip",
        ),
    ] {
        let (head, body) = get("/", accept);
        assert_eq!(body, expected);
        assert_eq!(header(&head, "content-encoding"), encoding);
        assert_eq!(header(&head, "vary"), Some("accept-encoding"));
        etags.push(header(&head, "etag").unwrap().to_owned());
    }
    assert_ne!(etags[0], etags[1]);
    assert_ne!(etags[1], etags[2]);

    // Not a version of anything, so it is a file of its own.
    let (head, body) = get("/archive.tar.gz", "Accept-Encoding: gzip\r\n");
    assert_eq!(body, "archive");
    assert_eq!(header(&head, "content-encoding"), None);
}

#[test]
fn large_files_and_ranges() {
    let root = directory("large_files");
    let large: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
    put(&root, "video.mp4", &large);
    put(&root, "small.bin", b"0123456789");
    let server = start(vec![host(&[], &root)]);
    let get =
        |path: &str, headers: &str| exchange(connect(server.http), &request("x", path, headers));

    let (head, body) = get("/video.mp4", "");
    assert_eq!(header(&head, "accept-ranges"), Some("bytes"));
    assert!(body == large);
    let etag = header(&head, "etag").unwrap().to_owned();
    let (head, body) = get(
        "/video.mp4",
        &format!("Range: bytes=1000000-2999999\r\nIf-Range: {etag}\r\n"),
    );
    assert_eq!(status(&head), "206");
    assert_eq!(
        header(&head, "content-range"),
        Some("bytes 1000000-2999999/3000000")
    );
    assert!(body == large[1_000_000..]);
    // The file is another one by now, so a part of it would be wrong.
    let (head, _) = get("/video.mp4", "Range: bytes=0-1\r\nIf-Range: \"other\"\r\n");
    assert_eq!(status(&head), "200");

    let (head, body) = get("/small.bin", "Range: bytes=-3\r\n");
    assert_eq!((status(&head), body.as_slice()), ("206", &b"789"[..]));
    let (head, body) = get("/small.bin", "Range: bytes=10-\r\n");
    assert_eq!((status(&head), body.len()), ("416", 0));
    assert_eq!(header(&head, "content-range"), Some("bytes */10"));

    // Replaced behind the server's back: an error rather than half of each.
    put(&root, "video.mp4", b"short");
    let (head, _) = get("/video.mp4", "");
    assert_eq!(status(&head), "500");
}

#[test]
fn hosts_and_redirects() {
    let (one, two) = (directory("host_one"), directory("host_two"));
    put(&one, "index.html", "one");
    put(&one, "about/index.html", "about");
    put(&two, "index.html", "two");
    let mut first = host(&["one.example", "www.one.example"], &one);
    let redirect = |from: &str, to: &str, status| Redirect {
        from: from.into(),
        to: to.into(),
        status,
    };
    first.redirects = vec![
        redirect("/old", "/about", StatusCode::MOVED_PERMANENTLY),
        redirect("/blog/*", "/*", StatusCode::FOUND),
        redirect("/about", "/never", StatusCode::FOUND),
        redirect(
            "/away",
            "https://else.example/?a=1",
            StatusCode::TEMPORARY_REDIRECT,
        ),
    ];
    first.headers = vec![
        (
            HeaderName::from_static("x-custom"),
            Some(HeaderValue::from_static("yes")),
        ),
        (HeaderName::from_static("referrer-policy"), None),
    ];
    let server = start(vec![first, host(&["two.example"], &two)]);
    let get = |host: &str, path: &str| get(server.http, host, path, "");

    let (head, body) = get("ONE.example.:80", "/");
    assert_eq!(body, "one");
    assert_eq!(header(&head, "x-custom"), Some("yes"));
    assert_eq!(header(&head, "referrer-policy"), None);
    assert_eq!(get("two.example", "/").1, "two");
    for unknown in ["three.example", "one.example.evil.example", "127.0.0.1"] {
        assert_eq!(status(&get(unknown, "/").0), "404", "{unknown}");
    }
    for bad in ["", "a/b", "a b", "a@b"] {
        assert_eq!(status(&get(bad, "/").0), "400", "{bad}");
    }

    for (host, path, code, location) in [
        (
            "www.one.example",
            "/a?b=c",
            "308",
            "http://one.example/a?b=c",
        ),
        (
            "one.example",
            "/old?x=1",
            "301",
            "http://one.example/about?x=1",
        ),
        ("one.example", "/blog/a/b", "302", "http://one.example/a/b"),
        // Not to the host `evil.example`.
        (
            "one.example",
            "/blog//evil.example",
            "302",
            "http://one.example//evil.example",
        ),
        ("one.example", "/about/", "308", "http://one.example/about"),
        ("one.example", "/away", "307", "https://else.example/?a=1"),
    ] {
        let (head, _) = get(host, path);
        assert_eq!(status(&head), code, "{path}");
        assert_eq!(header(&head, "location"), Some(location), "{path}");
    }
    // What exists is never redirected.
    assert_eq!(get("one.example", "/about").1, "about");
}

#[test]
fn behind_another_server() {
    let root = directory("proxy");
    put(&root, "about/index.html", "about");
    let sites = || vec![host(&["a.example", "www.a.example"], &root)];
    let forwarded = "X-Forwarded-For: 198.51.100.9\r\nX-Forwarded-For: 203.0.113.7, 192.0.2.1\r\nX-Forwarded-Proto: https\r\n";

    let server = start_behind(sites(), vec![Ipv4Addr::LOCALHOST.into()]);
    for (host, path) in [("a.example", "/about/"), ("www.a.example", "/about")] {
        let (head, _) = get(server.http, host, path, forwarded);
        assert_eq!(header(&head, "location"), Some("https://a.example/about"));
    }
    let (head, _) = get(server.http, "a.example:8443", "/about/", forwarded);
    let expected = "https://a.example:8443/about";
    assert_eq!(header(&head, "location"), Some(expected));
    let (head, _) = get(server.http, "a.example", "/about/", "");
    assert_eq!(header(&head, "location"), Some("http://a.example/about"));
    // The last one is what the proxy saw. The others can be made up.
    server.log.wait_for("\"client\":\"192.0.2.1\"");

    // Without being trusted, all of it could be made up.
    let server = start(sites());
    let (head, _) = get(server.http, "a.example", "/about/", forwarded);
    assert_eq!(header(&head, "location"), Some("http://a.example/about"));
    server.log.wait_for("\"client\":\"127.0.0.1\"");
}

/// A certificate for `names`, as PEM: the certificate and the key.
fn certificate(names: &[&str]) -> (String, String) {
    let names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    (made.cert.pem(), made.signing_key.serialize_pem())
}

fn client_config(trusted: &str) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_slice(trusted.as_bytes()).unwrap())
        .unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

fn tls_client(
    address: SocketAddr,
    name: &str,
    trusted: &str,
    protocol: &[u8],
) -> StreamOwned<ClientConnection, TcpStream> {
    let mut config = client_config(trusted);
    config.alpn_protocols = vec![protocol.to_vec()];
    let name = ServerName::try_from(name.to_owned()).unwrap();
    let connection = ClientConnection::new(Arc::new(config), name).unwrap();
    StreamOwned::new(connection, connect(address))
}

#[test]
fn https() {
    let root = directory("https");
    put(&root, "index.html", "safe");
    let (cert, key) = certificate(&["a.example", "www.a.example"]);
    put(&root, "../https.pem", &cert);
    put(&root, "../https.key", &key);
    let mut site = host(&["a.example", "www.a.example"], &root);
    site.tls = Tls::Files {
        certificate: root.join("../https.pem"),
        key: root.join("../https.key"),
    };
    let plain = host(&["b.example"], &root);
    let server = start(vec![site, plain]);
    let https = server.https.unwrap();
    let port = https.port();

    let stream = tls_client(https, "a.example", &cert, b"http/1.1");
    let (head, body) = exchange(stream, &request("a.example", "/", ""));
    assert_eq!((status(&head), body.as_slice()), ("200", &b"safe"[..]));
    assert_eq!(
        header(&head, "strict-transport-security"),
        Some("max-age=31536000")
    );

    // One step from the wrong name and scheme to the right ones.
    let (head, _) = get(server.http, "www.a.example", "/x?y", "");
    assert_eq!(status(&head), "308");
    let expected = format!("https://a.example:{port}/x?y");
    assert_eq!(header(&head, "location"), Some(expected.as_str()));
    assert_eq!(header(&head, "strict-transport-security"), None);
    assert_eq!(get(server.http, "b.example", "/", "").1, "safe");

    // HTTP/2 begins with the settings of the server.
    let mut stream = tls_client(https, "www.a.example", &cert, b"h2");
    stream
        .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
        .unwrap();
    let mut frame = [0; 9];
    stream.read_exact(&mut frame).unwrap();
    assert_eq!(frame[3], 4);
    assert_eq!(stream.conn.alpn_protocol(), Some(&b"h2"[..]));

    // There is no certificate for other names, and none is made up.
    let mut stream = tls_client(https, "c.example", &cert, b"h2");
    assert!(
        stream
            .write_all(b"x")
            .and_then(|()| stream.flush())
            .is_err()
    );

    let (_, metrics) = get(server.metrics, "x", "/metrics", "");
    assert!(metrics.contains("hotfoil_certificate_expiry_timestamp_seconds{host=\"a.example\"} "));
}

/// Fetches paths one after the other over one HTTP/3 connection. Returns the
/// status, the headers and the body of each.
fn http3(
    address: SocketAddr,
    name: &str,
    trusted: &str,
    requests: &[(&str, &str)],
) -> Vec<(u16, hyper::HeaderMap, Vec<u8>)> {
    use hyper::body::Buf;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut tls = client_config(trusted);
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let tls = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
        let config = quinn::ClientConfig::new(Arc::new(tls));
        let mut endpoint = quinn::Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        endpoint.set_default_client_config(config);
        let connection = endpoint.connect(address, name).unwrap().await.unwrap();
        let connection = h3_quinn::Connection::new(connection);
        let (mut driver, mut sender) = h3::client::new(connection).await.unwrap();
        let driver = tokio::spawn(async move {
            std::future::poll_fn(|context| driver.poll_close(context)).await
        });
        let mut responses = Vec::new();
        for (method, path) in requests {
            let request = hyper::Request::builder()
                .method(*method)
                .uri(format!("https://{name}:{}{path}", address.port()))
                .body(())
                .unwrap();
            let mut stream = sender.send_request(request).await.unwrap();
            stream.finish().await.unwrap();
            let response = stream.recv_response().await.unwrap();
            let mut body = Vec::new();
            while let Some(mut part) = stream.recv_data().await.unwrap() {
                body.extend(part.copy_to_bytes(part.remaining()));
            }
            let status = response.status().as_u16();
            responses.push((status, response.headers().clone(), body));
        }
        drop(sender);
        driver.await.unwrap();
        endpoint.close(0_u32.into(), b"");
        endpoint.wait_idle().await;
        responses
    })
}

#[test]
fn http3_serves_the_same() {
    let root = directory("http3");
    let large: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
    put(&root, "index.html", "safe");
    put(&root, "large.bin", &large);
    let (cert, key) = certificate(&["a.example", "www.a.example"]);
    put(&root, "../http3.pem", &cert);
    put(&root, "../http3.key", &key);
    let mut site = host(&["a.example", "www.a.example"], &root);
    site.tls = Tls::Files {
        certificate: root.join("../http3.pem"),
        key: root.join("../http3.key"),
    };
    let mut server = start(vec![site]);
    let https = server.https.unwrap();

    let stream = tls_client(https, "a.example", &cert, b"http/1.1");
    let (head, _) = exchange(stream, &request("a.example", "/", ""));
    let expected = format!("h3=\":{}\"; ma=86400", https.port());
    assert_eq!(header(&head, "alt-svc"), Some(expected.as_str()));
    let (head, _) = get(server.http, "a.example", "/", "");
    assert_eq!(header(&head, "alt-svc"), None);

    let requests = [
        ("GET", "/"),
        ("HEAD", "/"),
        ("GET", "/large.bin"),
        ("GET", "/none"),
        ("POST", "/"),
    ];
    let responses = http3(https, "a.example", &cert, &requests);
    let statuses: Vec<_> = responses.iter().map(|response| response.0).collect();
    assert_eq!(statuses, [200, 200, 200, 404, 405]);
    assert_eq!(responses[0].2, b"safe");
    assert_eq!(responses[0].1["x-content-type-options"], "nosniff");
    assert!(responses[0].1.contains_key("strict-transport-security"));
    assert!(!responses[0].1.contains_key("alt-svc"));
    assert_eq!(responses[1].1["content-length"], "4");
    assert!(responses[1].2.is_empty());
    assert!(responses[2].2 == large);
    server.log.wait_for("\"http\":\"3\"");

    let responses = http3(https, "www.a.example", &cert, &[("GET", "/x")]);
    let expected = format!("https://a.example:{}/x", https.port());
    assert_eq!(responses[0].1["location"], expected.as_str());

    // Nonsense over UDP.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    for bytes in [&b""[..], b"x", &[0xff; 1200], &[0xc0; 1500]] {
        socket.send_to(bytes, https).unwrap();
    }
    assert_eq!(http3(https, "a.example", &cert, &[("GET", "/")])[0].0, 200);

    drop(server.stop.take());
    server.log.wait_for("\"message\":\"stopped\"");
}

#[test]
fn sites_are_replaced_while_running() {
    let root = directory("replaced");
    put(&root, "index.html", "old");
    let server = start(vec![host(&["a.example"], &root)]);
    assert_eq!(get(server.http, "a.example", "/", "").1, "old");
    put(&root, "index.html", "new");
    assert_eq!(get(server.http, "a.example", "/", "").1, "old");
    let new = host(&["a.example"], &root);
    server.handle.replace(vec![new]).unwrap();
    assert_eq!(get(server.http, "a.example", "/", "").1, "new");

    // A site that cannot work changes nothing.
    let mut broken = host(&["a.example"], &root);
    broken.tls = Tls::Files {
        certificate: root.join("none.pem"),
        key: root.join("none.key"),
    };
    let error = server.handle.replace(vec![broken]).unwrap_err();
    assert!(error.to_string().starts_with("cannot read "));
    let mut acme = host(&["a.example"], &root);
    acme.tls = Tls::Acme;
    assert!(server.handle.replace(vec![acme]).is_err());
    assert_eq!(get(server.http, "a.example", "/", "").1, "new");
}

#[test]
fn requests_are_logged_and_counted() {
    let root = directory("logged");
    put(&root, "index.html", "home");
    let server = start(vec![host(&["a.example"], &root)]);
    get(
        server.http,
        "a.example",
        "/?token=secret",
        "User-Agent: \"x\\\r\nReferer: http://r.example/a?token=secret#secret\r\n",
    );
    get(server.http, "a.example", "/none", "");
    let line = server.log.wait_for("\"status\":200");
    assert!(!line.contains("secret"), "queries can hold secrets");
    for part in [
        "\"client\":\"127.0.0.1\"",
        "\"http\":\"1.1\"",
        "\"method\":\"GET\"",
        "\"host\":\"a.example\"",
        "\"path\":\"/\"",
        "\"bytes\":4",
        "\"referer\":\"http://r.example/a\"",
        "\"agent\":\"\\\"x\\\\\"}",
    ] {
        assert!(line.contains(part), "{part} in {line}");
    }
    server.log.wait_for("\"status\":404");
    let (_, metrics) = get(server.metrics, "x", "/metrics", "");
    assert!(metrics.contains("hotfoil_requests_total{status=\"2xx\"} 1\n"));
    assert!(metrics.contains("hotfoil_requests_total{status=\"4xx\"} 1\n"));
    assert_eq!(status(&get(server.metrics, "x", "/", "").0), "404");
}

#[test]
fn stopping_lets_requests_finish() {
    let root = directory("stopping");
    // More than the buffers between the two hold.
    let large = vec![7_u8; 30_000_000];
    put(&root, "large.bin", &large);
    let mut server = start(vec![host(&[], &root)]);
    let mut stream = connect(server.http);
    stream
        .write_all(request("x", "/large.bin", "").as_bytes())
        .unwrap();
    let mut first = [0; 1000];
    stream.read_exact(&mut first).unwrap();

    let idle = connect(server.http);
    drop(server.stop.take());
    server.log.wait_for("\"message\":\"stopping\"");
    let mut rest = Vec::new();
    stream.read_to_end(&mut rest).unwrap();
    let body = first.iter().chain(&rest).filter(|b| **b == 7).count();
    assert!(body >= large.len());
    server.log.wait_for("\"message\":\"stopped\"");
    server.thread.take().unwrap().join().unwrap();
    assert!(TcpStream::connect(server.http).is_err());
    drop(idle);
}

#[test]
fn bad_input_does_not_stop_the_server() {
    let root = directory("bad_input");
    put(&root, "index.html", "home");
    let server = start(vec![host(&[], &root)]);
    for bytes in [
        &b"\0\0\0"[..],
        b"GET\r\n\r\n",
        b"GET / HTTP/9\r\n\r\n",
        b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\xff\xff\xff\x01\x05\0\0\0\x01",
        &[b'a'; 100_000],
    ] {
        let mut stream = connect(server.http);
        let _ = stream.write_all(bytes);
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let _ = stream.read_to_end(&mut Vec::new());
    }
    let long = format!("X: {}\r\n", "a".repeat(100_000));
    let mut stream = connect(server.http);
    let _ = stream.write_all(request("x", "/", &long).as_bytes());
    let _ = stream.read_to_end(&mut Vec::new());
    assert_eq!(get(server.http, "x", "/", "").1, "home");
}

/// Answers with the size of the body, and counts how often it is asked.
fn measure(path: &str, max_body: usize, asked: &Arc<AtomicUsize>) -> DynamicRoute {
    let asked = Arc::clone(asked);
    DynamicRoute {
        path: path.to_owned(),
        max_body,
        answer: Arc::new(move |request: DynamicRequest| {
            asked.fetch_add(1, Ordering::Relaxed);
            let len = request.body.len().to_string();
            Box::pin(async move { DynamicResponse::new(StatusCode::OK, len) })
        }),
    }
}

/// Starts to send a body of `len` bytes, and sends only `sent` of them.
fn begin_post(address: SocketAddr, path: &str, len: usize, sent: usize) -> TcpStream {
    let mut stream = connect(address);
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: a.example\r\nConnection: close\r\nContent-Length: {len}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    // The server may refuse it before reading everything.
    let _ = stream.write_all(&vec![b'x'; sent]);
    stream
}

#[test]
fn bodies_are_whole_and_limited() {
    const LARGE: usize = 32 * 1024 * 1024;
    let root = directory("bodies");
    put(&root, "index.html", "home");
    let asked = Arc::new(AtomicUsize::new(0));
    let mut site = host(&["a.example"], &root);
    site.dynamic = vec![
        measure("/small", 10, &asked),
        measure("/large", LARGE, &asked),
    ];
    let server = start(vec![site]);
    let post = |path, len, sent| {
        let stream = begin_post(server.http, path, len, sent);
        let (head, body) = exchange(stream, "");
        (status(&head).to_owned(), String::from_utf8(body).unwrap())
    };
    assert_eq!(post("/small", 10, 10), ("200".into(), "10".into()));
    assert_eq!(post("/small", 11, 11).0, "413");
    assert_eq!(asked.load(Ordering::Relaxed), 1);

    // All of these together would need more memory than there is for bodies.
    let waiting: Vec<_> = (0..5)
        .map(|_| begin_post(server.http, "/large", LARGE, LARGE - 1000))
        .collect();
    server.log.wait_for("\"status\":503");
    assert_eq!(post("/small", 10, 10).0, "200");
    drop(waiting);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut stream = begin_post(server.http, "/large", LARGE, LARGE);
        let mut answer = String::new();
        // One that is refused early can end with a reset, before the answer.
        let _ = stream.read_to_string(&mut answer);
        if answer.starts_with("HTTP/1.1 200 ") {
            break;
        }
        assert!(Instant::now() < deadline, "the memory was not given back");
    }
}

#[test]
fn a_body_cut_off_over_http3_is_not_used() {
    let root = directory("cut_off");
    put(&root, "index.html", "home");
    let (cert, key) = certificate(&["a.example"]);
    put(&root, "../cut_off.pem", &cert);
    put(&root, "../cut_off.key", &key);
    let asked = Arc::new(AtomicUsize::new(0));
    let mut site = host(&["a.example"], &root);
    site.dynamic = vec![measure("/f", 100, &asked)];
    site.tls = Tls::Files {
        certificate: root.join("../cut_off.pem"),
        key: root.join("../cut_off.key"),
    };
    let server = start(vec![site]);
    let address = server.https.unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let send = |finish: bool| {
        runtime.block_on(async {
            let mut tls = client_config(&cert);
            tls.alpn_protocols = vec![b"h3".to_vec()];
            let tls = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
            let mut endpoint = quinn::Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(tls)));
            let connection = endpoint.connect(address, "a.example").unwrap();
            let connection = h3_quinn::Connection::new(connection.await.unwrap());
            let (mut driver, mut sender) = h3::client::new(connection).await.unwrap();
            let driver = tokio::spawn(async move {
                std::future::poll_fn(|context| driver.poll_close(context)).await
            });
            let request = hyper::Request::post(format!("https://a.example:{}/f", address.port()));
            let mut stream = sender
                .send_request(request.body(()).unwrap())
                .await
                .unwrap();
            stream.send_data("half".into()).await.unwrap();
            if finish {
                stream.finish().await.unwrap();
            } else {
                // Lets the server read what is there first.
                tokio::time::sleep(Duration::from_millis(100)).await;
                stream.stop_stream(h3::error::Code::H3_REQUEST_CANCELLED);
            }
            let response = stream.recv_response().await;
            driver.abort();
            response.map(|response| response.status().as_u16()).ok()
        })
    };
    assert_ne!(send(false), Some(200));
    server.log.wait_for("\"path\":\"/f\"");
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    assert_eq!(send(true), Some(200));
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}

#[test]
fn certificates_leave_with_their_site() {
    let root = directory("leaving");
    put(&root, "index.html", "home");
    let site = |name: &str| {
        let (cert, key) = certificate(&[name]);
        put(&root, &format!("../{name}.pem"), &cert);
        put(&root, &format!("../{name}.key"), &key);
        let mut site = host(&[name], &root);
        site.tls = Tls::Files {
            certificate: root.join(format!("../{name}.pem")),
            key: root.join(format!("../{name}.key")),
        };
        site
    };
    let server = start(vec![site("a.example"), site("b.example")]);
    let metrics = || get(server.metrics, "x", "/metrics", "").1;
    assert!(metrics().contains("host=\"a.example\"") && metrics().contains("host=\"b.example\""));
    server.handle.replace(vec![site("b.example")]).unwrap();
    assert!(!metrics().contains("host=\"a.example\"") && metrics().contains("host=\"b.example\""));
}

#[test]
fn a_host_in_the_target_cannot_lead_elsewhere() {
    let root = directory("host_in_the_target");
    put(&root, "about/index.html", "about");
    let server = start(vec![host(&["a.example", "www.a.example"], &root)]);
    let ask = |target: &str| {
        let request = format!("GET {target} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        exchange(connect(server.http), &request).0
    };
    // What is before the `@` is a user name, so this names evil.example.
    for target in [
        "http://a.example:x@evil.example/about/",
        "http://www.a.example:80@evil.example/about",
        "http://a.example@evil.example/about/",
    ] {
        let head = ask(target);
        assert_eq!((status(&head), header(&head, "location")), ("400", None));
    }
    assert_eq!(
        header(&ask("http://a.example:80/about/"), "location"),
        Some("http://a.example:80/about")
    );
}
