//! Sends whatever it is given to the production server, over a real socket.
//!
//! Without TLS, both HTTP/1.1 and HTTP/2 can be spoken here. HTTP/3 shares
//! everything after the framing.
#![no_main]

use std::cell::OnceCell;
use std::fs;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hotfoil_server::{
    Deployable, DynamicResponse, DynamicRoute, Host, Log, Redirect, Release, Server, ServerConfig,
    Source, StatusCode, Tls,
};
use libfuzzer_sys::fuzz_target;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;

/// Is in files that nobody may get.
const SECRET: &[u8] = b"not for visitors";

struct Fuzzed {
    runtime: Runtime,
    address: SocketAddr,
}

thread_local!(static SERVER: OnceCell<Fuzzed> = const { OnceCell::new() });

fuzz_target!(|bytes: &[u8]| {
    SERVER.with(|server| {
        let Fuzzed { runtime, address } = server.get_or_init(start);
        let response = runtime.block_on(exchange(*address, bytes));
        check(&response);
    });
});

/// The client and the server take turns on this thread, so that the same input
/// always does the same.
fn start() -> Fuzzed {
    let root = std::env::temp_dir().join(format!("hotfoil-fuzz-{}", std::process::id()));
    let site = root.join("site");
    for (path, contents) in [
        ("secret.txt", SECRET),
        ("site/.env", SECRET),
        ("site/index.html", b"home"),
        ("site/index.html.br", b"brotli"),
        ("site/index.html.gz", b"gzip"),
        ("site/about/index.html", b"about"),
        ("site/404/index.html", b"lost"),
        ("site/data.bin", b"0123456789"),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    let count = DynamicRoute {
        path: "/count".into(),
        max_body: 1000,
        answer: Arc::new(|request| {
            assert!(request.body.len() <= 1000);
            // Not the body itself, or the client could send the secret.
            let response = DynamicResponse::new(StatusCode::OK, request.body.len().to_string());
            Box::pin(async move { response })
        }),
    };
    let redirect = |from: &str, to: &str| Redirect {
        from: from.into(),
        to: to.into(),
        status: StatusCode::MOVED_PERMANENTLY,
    };
    let hosts = vec![
        Host {
            names: vec!["a.test".into(), "www.a.test".into()],
            source: Source::Release(Arc::new(Release::load(&site).unwrap())),
            redirects: vec![redirect("/old/*", "/new/*"), redirect("/r*", "/*")],
            dynamic: vec![count],
            headers: Vec::new(),
            tls: Tls::Off,
        },
        Host {
            names: vec!["b.test".into()],
            source: Source::Store(Deployable {
                store: root.join("store"),
                keys: Vec::new(),
                keep: hotfoil_deploy::Retention::default(),
            }),
            redirects: Vec::new(),
            dynamic: Vec::new(),
            headers: Vec::new(),
            tls: Tls::Off,
        },
    ];
    let config = ServerConfig {
        http: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
        proxies: vec![Ipv4Addr::LOCALHOST.into()],
        ..ServerConfig::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let server = runtime
        .block_on(Server::bind(config, hosts, Log::new(Lines::default())))
        .unwrap();
    let address = server.addresses()[0].unwrap();
    runtime.spawn(server.run(std::future::pending(), Duration::ZERO));
    Fuzzed { runtime, address }
}

async fn exchange(address: SocketAddr, bytes: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(address).await.unwrap();
    // Otherwise the ports run out after a few seconds.
    stream.set_zero_linger().unwrap();
    let mut response = Vec::new();
    // The server may hang up at any point, so neither of these has to work.
    let _ = stream.write_all(bytes).await;
    // Hyper drops a request if the client is gone before the answer is.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let _ = stream.shutdown().await;
    let read = stream.read_to_end(&mut response);
    let read = tokio::time::timeout(Duration::from_secs(5), read).await;
    assert!(read.is_ok(), "the server kept a finished connection open");
    response
}

/// What has to be true of every response, whatever was asked.
fn check(response: &[u8]) {
    let has = |needle: &[u8]| response.windows(needle.len()).any(|w| w == needle);
    assert!(!has(SECRET), "a file that is not public was sent");
    // HTTP/2 packs its headers, so the rest is only for HTTP/1.
    if !response.starts_with(b"HTTP/1.") {
        return;
    }
    let status = std::str::from_utf8(&response[9..12]).unwrap();
    assert!(status != "500", "it failed inside");
    let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&response[..end]).unwrap();
    for line in head.lines() {
        let Some(location) = line.strip_prefix("location: ") else {
            continue;
        };
        // Everything up to the path, which a browser reads as the server.
        let rest = location
            .strip_prefix("http://")
            .or_else(|| location.strip_prefix("https://"))
            .unwrap();
        let server = rest.split(['/', '?', '#', '\\']).next().unwrap();
        let name = server.split(':').next().unwrap();
        assert!(
            (name == "a.test" || name == "b.test") && !server.contains('@'),
            "a redirect leads to {location}"
        );
    }
}

/// Checks the lines of the log, which a request must not be able to forge.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            if *byte != b'\n' {
                self.0.push(*byte);
                continue;
            }
            let line = std::str::from_utf8(&self.0).unwrap();
            assert!(
                line.starts_with("{\"time\":\"") && line.ends_with('}'),
                "{line}"
            );
            assert!(!line.contains(char::is_control), "{line:?}");
            self.0.clear();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
