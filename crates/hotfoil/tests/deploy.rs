//! Deploying to a running server, through both ends of the real binary.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the other helpers are for the other tests")]
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{directory, page};

/// A server with a store, and the site that is deployed to it.
struct Setup {
    root: PathBuf,
    port: u16,
    server: Option<Child>,
}

impl Setup {
    fn new(name: &str) -> Self {
        let root = directory(name);
        fs::create_dir(root.join("site")).unwrap();
        // Free now, and unlikely to be taken before the server starts. It has
        // to stay the same when the server is started again.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut setup = Self {
            root,
            port,
            server: None,
        };
        let key = setup.run(&["key"]);
        assert_eq!(setup.run(&["key"]), key, "it is made only once");
        let config = format!(
            "[listen]\nhttp = \"127.0.0.1:{port}\"\n[[site]]\nhosts = [\"localhost\"]\n\
             store = \"store\"\nkeep_releases = 4\ndeploy_keys = {{ me = \"{}\" }}\n",
            key.trim()
        );
        fs::write(setup.root.join("server.toml"), config).unwrap();
        setup.start();
        setup
    }

    fn start(&mut self) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
            .args(["serve", "--config", "server.toml"])
            .current_dir(&self.root)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().contains("serving 1 sites")));
        let log = self.root.join("log");
        std::thread::spawn(move || {
            let mut log = fs::File::options()
                .create(true)
                .append(true)
                .open(log)
                .unwrap();
            lines.for_each(|line| writeln!(log, "{}", line.unwrap()).unwrap());
        });
        self.server = Some(child);
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hotfoil"));
        command
            .args(arguments)
            .current_dir(self.root.join("site"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env_remove("HOTFOIL_KEY");
        if !matches!(arguments, ["key"]) {
            command.args(["--to", &format!("http://localhost:{}", self.port)]);
        }
        command
    }

    /// Runs a command that has to work, and returns what it printed.
    #[track_caller]
    fn run(&self, arguments: &[&str]) -> String {
        let output = self.command(arguments).output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{arguments:?}: {error}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let path = self.root.join("site").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn get(&self, path: &str, headers: &str) -> String {
        get(self.port, path, headers).unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(server) = &mut self.server {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

fn send(port: u16, request: &str) -> std::io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(String::from_utf8_lossy(&response).into_owned())
}

fn get(port: u16, path: &str, headers: &str) -> std::io::Result<String> {
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}\r\n");
    send(port, &request)
}

#[test]
fn deploys_previews_and_rolls_back() {
    let setup = Setup::new("deploys_previews");
    assert!(setup.get("/", "").starts_with("HTTP/1.1 404 "));

    setup.write("index.foil", page("one"));
    setup.write("public/a.txt", "shared");
    let printed = setup.run(&["deploy"]);
    assert!(printed.contains("Release 00000001-"), "{printed}");
    assert!(printed.contains(": 2 of 2 files uploaded"), "{printed}");
    assert!(setup.get("/", "").contains("<p>one</p>"));
    assert!(setup.get("/a.txt", "").ends_with("shared"));

    // Only what changed is uploaded, and nothing at all the second time.
    setup.write("index.foil", page("two"));
    let printed = setup.run(&["deploy"]);
    assert!(printed.contains(": 1 of 2 files uploaded"), "{printed}");
    let printed = setup.run(&["deploy"]);
    assert!(printed.contains("Release 00000002-"), "{printed}");
    assert!(printed.contains(": 0 of 2 files uploaded"), "{printed}");
    assert!(setup.get("/", "").contains("<p>two</p>"));

    setup.write("index.foil", page("three"));
    let printed = setup.run(&["deploy", "--preview"]);
    let address = printed.lines().last().unwrap();
    let path = &address[address.find("/_hotfoil/").unwrap()..];
    assert!(setup.get("/", "").contains("<p>two</p>"));
    let response = setup.get(path, "").to_ascii_lowercase();
    assert!(response.starts_with("http/1.1 303 "), "{response}");
    let cookie = response.split("set-cookie: ").nth(1).unwrap();
    let cookie = format!("Cookie: a=b; {}\r\n", cookie.split(';').next().unwrap());
    let shown = setup.get("/", &cookie);
    assert!(shown.contains("<p>three</p>"));
    assert!(shown.contains("private, no-store"));
    assert!(shown.contains("noindex"));
    let wrong = "Cookie: hotfoil-preview=00000000000000000000000000000000\r\n";
    assert!(setup.get("/", wrong).contains("<p>two</p>"));
    let nothing = setup.get("/_hotfoil/preview/00000000000000000000000000000000", "");
    assert!(nothing.starts_with("HTTP/1.1 404 "));

    setup.run(&["rollback"]);
    assert!(setup.get("/", "").contains("<p>one</p>"));
    let token = path.rsplit('/').next().unwrap();
    let log = fs::read_to_string(setup.root.join("log")).unwrap();
    assert!(log.contains("me made a preview of release 00000003-"));
    assert!(!log.contains(token), "whoever reads the log could use it");
    let listed = setup.run(&["releases"]);
    let lines: Vec<_> = listed.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].starts_with("  00000002-") && lines[1].ends_with("  me"));
    assert!(lines[2].starts_with("* 00000001-"));
    let second = &lines[1][2..19];
    setup.run(&["rollback", "--release", second]);
    assert!(setup.get("/", "").contains("<p>two</p>"));
}

#[test]
fn only_known_keys_can_deploy() {
    let setup = Setup::new("only_known_keys");
    setup.write("index.foil", page("one"));
    let fails = |command: &mut Command| {
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        String::from_utf8(output.stderr).unwrap()
    };
    let mut stranger = setup.command(&["deploy"]);
    stranger.env("HOTFOIL_KEY", format!("hotfoil-secret-{}", "7".repeat(64)));
    let message = fails(&mut stranger);
    assert!(message.contains("localhost says: this key cannot deploy here"));
    let mut without = setup.command(&["deploy"]);
    without.env("XDG_CONFIG_HOME", setup.root.join("nobody"));
    assert!(fails(&mut without).contains("there is no key yet"));
    let mut nowhere = Command::new(env!("CARGO_BIN_EXE_hotfoil"));
    nowhere.arg("deploy").current_dir(setup.root.join("site"));
    assert!(fails(&mut nowhere).contains("say where to deploy"));
    // A signature is worth nothing if anyone can read along.
    let mut plain = Command::new(env!("CARGO_BIN_EXE_hotfoil"));
    plain
        .args(["deploy", "--to", "http://example.com"])
        .current_dir(setup.root.join("site"));
    assert!(fails(&mut plain).contains("write it like `https://example.com`"));

    for request in [
        "GET /_hotfoil/deploy/releases HTTP/1.1\r\n",
        "POST /_hotfoil/deploy/rollback HTTP/1.1\r\nContent-Length: 0\r\n",
        "GET /_hotfoil/deploy/releases HTTP/1.1\r\nAuthorization: HotFoil a;b;c;d;e\r\n",
    ] {
        let request = format!("{request}Host: localhost\r\nConnection: close\r\n\r\n");
        let response = send(setup.port, &request).unwrap();
        assert!(response.starts_with("HTTP/1.1 401 "), "{response}");
    }
}

/// The exit test of Phase 5.
#[test]
fn deploying_and_rolling_back_under_load_drops_nothing() {
    let setup = Setup::new("under_load");
    let font = |n: usize| {
        setup.write("public/f.woff2", format!("font {n}"));
        let page = format!("@font \"F\" from \"/f.woff2\"\n{}", page(&format!("v{n}")));
        setup.write("index.foil", page);
    };
    font(0);
    setup.run(&["deploy"]);
    let stop = AtomicBool::new(false);
    let answered = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let visitors: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        let html = get(setup.port, "/", "").unwrap();
                        assert!(html.starts_with("HTTP/1.1 200 "), "{html}");
                        // As a browser would, some time after the page.
                        std::thread::sleep(Duration::from_millis(20));
                        let at = html.find("/_hotfoil/").unwrap();
                        let font = html[at..].split('"').next().unwrap();
                        let font = get(setup.port, font, "").unwrap();
                        assert!(font.starts_with("HTTP/1.1 200 "), "{font}");
                        // Both are from the same release.
                        let version = html.split("<p>v").nth(1).unwrap();
                        let version = version.split('<').next().unwrap();
                        assert!(font.ends_with(&format!("font {version}")), "{html}\n{font}");
                        answered.fetch_add(2, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        for n in 1..=12 {
            font(n);
            setup.run(&["deploy"]);
            if n % 3 == 0 {
                setup.run(&["rollback"]);
            }
            // However slow the machine, visitors come between two deploys.
            let before = answered.load(Ordering::Relaxed);
            let deadline = Instant::now() + Duration::from_secs(20);
            while answered.load(Ordering::Relaxed) < before + 8 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        stop.store(true, Ordering::Relaxed);
        for visitor in visitors {
            visitor.join().unwrap();
        }
    });
    assert!(answered.load(Ordering::Relaxed) >= 12 * 8);
}

#[test]
fn a_killed_server_comes_back_with_a_whole_release() {
    let mut setup = Setup::new("killed_server");
    let version = |setup: &Setup, n: usize| {
        for i in 0..8 {
            setup.write(&format!("public/{i}.txt"), format!("{n}"));
        }
        setup.write("index.foil", page(&format!("v{n}")));
    };
    version(&setup, 0);
    setup.run(&["deploy"]);
    let mut finished = 0;
    for n in 1..=12_u64 {
        version(&setup, n as usize);
        let mut deploy = setup.command(&["deploy"]);
        let mut deploy = deploy.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        std::thread::sleep(Duration::from_millis(5 * n));
        let mut server = setup.server.take().unwrap();
        server.kill().unwrap();
        server.wait().unwrap();
        // The client tries again until the server is back.
        setup.start();
        finished += usize::from(deploy.as_mut().unwrap().wait().unwrap().success());

        let html = setup.get("/", "");
        let shown = html
            .split("<p>v")
            .nth(1)
            .unwrap()
            .split('<')
            .next()
            .unwrap();
        for i in 0..8 {
            let file = setup.get(&format!("/{i}.txt"), "");
            assert!(file.ends_with(&format!("\r\n\r\n{shown}")), "{file}");
        }
    }
    assert_eq!(finished, 12);
    assert!(setup.get("/", "").contains("<p>v12</p>"));
}

#[test]
fn the_key_is_private() {
    let setup = Setup::new("key_is_private");
    let path: &Path = &setup.root.join("config/hotfoil/key");
    let key = fs::read_to_string(path).unwrap();
    assert!(key.starts_with("hotfoil-secret-"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
