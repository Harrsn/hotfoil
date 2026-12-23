//! The development server, over real sockets.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use hotfoil_server::{DevServer, Publisher, Site, public_files};

const PAGE: &str = "<!doctype html><html><body><p>home</p></body></html>";

fn start(site: Site) -> (SocketAddr, Publisher) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let server = DevServer::bind(0, site).await.unwrap();
            sender.send((server.address(), server.publisher())).unwrap();
            server.run().await
        });
    });
    receiver.recv().unwrap()
}

fn home(html: &str) -> Site {
    let mut site = Site::default();
    site.add_page("/".into(), html.into());
    site
}

/// Sends raw bytes and returns everything up to the end of the connection.
fn send(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    String::from_utf8_lossy(&response).into_owned()
}

fn request(address: SocketAddr, method: &str, path: &str) -> String {
    send(
        address,
        &format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
    )
}

fn get(address: SocketAddr, path: &str) -> String {
    request(address, "GET", path)
}

fn status(response: &str) -> &str {
    response.split(' ').nth(1).unwrap_or("none")
}

fn body(response: &str) -> &str {
    response.split_once("\r\n\r\n").unwrap().1
}

/// Opens the event stream that a served page asks for.
fn events_for(address: SocketAddr, page: &str) -> impl Iterator<Item = String> + use<> {
    let path = page.split("EventSource(\"").nth(1).unwrap();
    events(address, path.split('"').next().unwrap())
}

fn events(address: SocketAddr, path: &str) -> impl Iterator<Item = String> + use<> {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
    BufReader::new(stream)
        .lines()
        .map(Result::unwrap)
        .filter(|line| line.starts_with(':') || line.starts_with("event:"))
}

fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn with_public(root: &Path) -> Site {
    let mut site = home(PAGE);
    for file in public_files(root).unwrap() {
        site.add_file(file);
    }
    site
}

#[test]
fn pages_get_headers_and_the_reload_script() {
    let (address, _) = start(home(PAGE));
    let response = get(address, "/");
    let (head, _) = response.split_once("\r\n\r\n").unwrap();
    let head = head.to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 200 "), "{head}");
    assert!(head.contains("content-type: text/html; charset=utf-8"));
    assert!(head.contains("cache-control: no-store"));
    assert!(head.contains("x-content-type-options: nosniff"));
    let html = body(&response);
    assert!(html.starts_with("<!doctype html><html><body><p>home</p><script>new EventSource("));
    assert!(html.ends_with("</script></body></html>"));
}

#[test]
fn methods() {
    let (address, _) = start(home(PAGE));
    let head = request(address, "HEAD", "/");
    assert_eq!((status(&head), body(&head)), ("200", ""));
    let head = request(address, "HEAD", "/__hotfoil/events");
    assert_eq!((status(&head), body(&head)), ("200", ""));
    let post = request(address, "POST", "/");
    assert_eq!(status(&post), "405");
    assert!(post.to_ascii_lowercase().contains("allow: get, head"));
}

#[test]
fn unknown_paths_are_not_found() {
    let (address, _) = start(home(PAGE));
    for path in ["/x", "/../Cargo.toml", "/%2e%2e/Cargo.toml", "/%", "//"] {
        let response = get(address, path);
        assert_eq!(status(&response), "404", "{path}");
        // The page can appear later, so this one reloads too.
        assert!(response.contains("EventSource"));
    }
}

#[test]
fn other_hosts_are_rejected() {
    let (address, _) = start(home(PAGE));
    let port = address.port();
    for good in [format!("localhost:{port}"), format!("[::1]:{port}")] {
        let request = format!("GET / HTTP/1.1\r\nHost: {good}\r\nConnection: close\r\n\r\n");
        assert_eq!(status(&send(address, &request)), "200", "{good}");
    }
    for path in ["/", "/__hotfoil/events"] {
        for headers in [
            "Host: evil.example\r\n",
            "Host: localhost.evil.example\r\n",
            "",
            "Host: localhost\r\nHost: evil.example\r\n",
        ] {
            let request = format!("GET {path} HTTP/1.1\r\n{headers}Connection: close\r\n\r\n");
            let response = send(address, &request);
            assert!(["400", "403"].contains(&status(&response)), "{headers:?}");
            assert!(!response.contains("home") && !response.contains("evil"));
        }
    }
    let absolute =
        "GET http://evil.example/ HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    assert_eq!(status(&send(address, absolute)), "403");
}

#[test]
fn publishing_reloads_open_pages() {
    let (address, publisher) = start(home(PAGE));
    let mut events = events_for(address, &get(address, "/"));
    assert_eq!(events.next().unwrap(), ":");

    assert!(!publisher.publish(home(PAGE)), "nothing changed");
    assert!(publisher.publish(home("<body>new</body>")));
    assert_eq!(events.next().unwrap(), "event: reload");
    assert!(get(address, "/").contains("<body>new<script>"));
}

#[test]
fn a_change_before_the_page_connects_is_not_missed() {
    let (address, publisher) = start(home(PAGE));
    let page = get(address, "/");
    publisher.publish(home("new"));
    assert_eq!(events_for(address, &page).next().unwrap(), "event: reload");
    // Without a version there is nothing to compare, so it only waits.
    assert_eq!(events(address, "/__hotfoil/events").next().unwrap(), ":");
}

#[test]
fn a_failed_build_is_shown_escaped_and_recovers() {
    let (address, publisher) = start(Site::failed("a <script>x</script> & b".into()));
    for path in ["/", "/about"] {
        let response = get(address, path);
        assert_eq!(status(&response), "500");
        assert!(response.contains("<pre>a &lt;script>x&lt;/script> &amp; b</pre>"));
    }
    let mut events = events_for(address, &get(address, "/"));
    assert_eq!(events.next().unwrap(), ":");
    publisher.publish(home(PAGE));
    assert_eq!(events.next().unwrap(), "event: reload");
    assert_eq!(status(&get(address, "/")), "200");
}

#[test]
fn public_files_are_served_from_the_allowlist() {
    let root = directory("public_files_are_served");
    fs::create_dir_all(root.join("img/deep")).unwrap();
    fs::write(root.join("a b.txt"), "spaced").unwrap();
    fs::write(root.join("img/deep/x.SVG"), "<svg/>").unwrap();
    let large = "0123456789".repeat(100_000);
    fs::write(root.join("large.bin"), &large).unwrap();
    let (address, _) = start(with_public(&root));

    assert_eq!(body(&get(address, "/a%20b.txt")), "spaced");
    let svg = get(address, "/img/deep/x.SVG").to_ascii_lowercase();
    assert!(svg.contains("content-type: image/svg+xml") && svg.contains("content-length: 6"));
    assert!(!svg.contains("eventsource"));
    assert_eq!(body(&get(address, "/large.bin")), large);
    let head = request(address, "HEAD", "/large.bin").to_ascii_lowercase();
    assert!(head.contains("content-length: 1000000") && body(&head).is_empty());

    // Not in the table, although it exists now.
    fs::write(root.join("late.txt"), "late").unwrap();
    assert_eq!(status(&get(address, "/late.txt")), "404");
    // In the table, although it is gone now.
    fs::remove_file(root.join("a b.txt")).unwrap();
    assert_eq!(status(&get(address, "/a%20b.txt")), "404");
    for path in ["/img", "/img/", "/img/deep/../../large.bin"] {
        assert_eq!(status(&get(address, path)), "404", "{path}");
    }
}

#[test]
fn a_missing_public_directory_is_empty() {
    let root = directory("a_missing_public_directory").join("none");
    assert_eq!(public_files(&root).unwrap(), []);
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_leave_the_public_directory() {
    use std::os::unix::fs::symlink;

    let outer = directory("symlinks_cannot_leave");
    let root = outer.join("public");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(outer.join("secret"), "secret").unwrap();
    fs::write(root.join("real"), "real").unwrap();
    symlink(outer.join("secret"), root.join("leak")).unwrap();
    symlink("../../secret", root.join("sub/leak")).unwrap();
    symlink(&outer, root.join("outside")).unwrap();
    symlink(&root, root.join("sub/loop")).unwrap();
    symlink("nowhere", root.join("broken")).unwrap();
    symlink("../real", root.join("sub/inside")).unwrap();

    let urls: Vec<_> = public_files(&root)
        .unwrap()
        .into_iter()
        .map(|file| file.url)
        .collect();
    assert_eq!(urls, ["/real", "/sub/inside"]);

    // A file swapped for a symlink after the walk is not followed either.
    let (address, _) = start(with_public(&root));
    assert_eq!(body(&get(address, "/sub/inside")), "real");
    fs::remove_file(root.join("real")).unwrap();
    symlink(outer.join("secret"), root.join("real")).unwrap();
    for path in ["/real", "/sub/inside", "/leak", "/outside/secret"] {
        assert_eq!(status(&get(address, path)), "404", "{path}");
    }
}
