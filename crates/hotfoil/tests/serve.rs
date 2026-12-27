//! `hotfoil serve`.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the other helpers are for the other tests")]
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use common::{directory, page};

struct Serve {
    child: Child,
    output: Lines<BufReader<ChildStdout>>,
}

fn hotfoil(dir: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hotfoil"));
    command.args(arguments).current_dir(dir);
    command
}

impl Serve {
    fn start(dir: &Path, arguments: &[&str]) -> Self {
        let mut child = hotfoil(dir, arguments)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        Self { child, output }
    }

    fn wait_for(&mut self, text: &str) -> String {
        let mut lines = self.output.by_ref().map(Result::unwrap);
        lines.find(|line| line.contains(text)).unwrap()
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get(address: &str, host: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn site(dir: &Path, text: &str) {
    fs::write(dir.join("index.foil"), page(text)).unwrap();
    let output = hotfoil(dir, &["build"]).output().unwrap();
    assert!(output.status.success());
}

#[test]
fn previews_a_build() {
    let dir = directory("previews_a_build");
    site(&dir, "home");
    let mut serve = Serve::start(&dir, &["serve", "--port", "0"]);
    let line = serve.wait_for("Serving dist at http://127.0.0.1:");
    let address = line.split("http://").nth(1).unwrap().trim_end_matches('/');
    assert!(get(address, "localhost").contains("<p>home</p>"));
}

#[test]
fn problems_are_reported_before_serving() {
    let dir = directory("serve_problems");
    let error = |arguments: &[&str]| {
        let output = hotfoil(&dir, arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        String::from_utf8(output.stderr).unwrap()
    };
    assert_eq!(
        error(&["serve"]).trim_end(),
        "error: there is no dist; write a site there with `hotfoil build`"
    );
    fs::create_dir(dir.join("dist")).unwrap();
    assert!(error(&["serve"]).starts_with("error: dist is empty; "));
    let config = ["serve", "--config", "server.toml"];
    assert!(error(&config).starts_with("error: cannot read server.toml: "));
    fs::write(
        dir.join("server.toml"),
        "[[site]]\nroot = \"dist\"\nport = 80\n",
    )
    .unwrap();
    let message = error(&config);
    assert!(
        message.contains("line 3") && message.contains("unknown field `port`"),
        "{message}"
    );
}

/// SIGHUP loads the sites again, and SIGTERM ends the process cleanly.
#[cfg(unix)]
#[test]
fn follows_signals() {
    let dir = directory("follows_signals");
    site(&dir, "one");
    let config = |host: &str| {
        let text = format!(
            "[listen]\nhttp = \"127.0.0.1:0\"\n[[site]]\nhosts = [\"{host}\"]\nroot = \"dist\"\n"
        );
        fs::write(dir.join("server.toml"), text).unwrap();
    };
    config("a.example");
    // From elsewhere, because paths are relative to the file.
    let path = dir.join("server.toml");
    let arguments = ["serve", "--config", path.to_str().unwrap()];
    let mut serve = Serve::start(Path::new("/"), &arguments);
    let line = serve.wait_for("serving 1 sites: http on ");
    let address = line.split("http on ").nth(1).unwrap();
    let address = address.trim_end_matches("\"}").to_owned();
    assert!(get(&address, "a.example").contains("<p>one</p>"));

    let signal = |name: &str| {
        let id = serve.child.id().to_string();
        let status = Command::new("kill").args(["-s", name, &id]).status();
        assert!(status.unwrap().success());
    };
    site(&dir, "two");
    config("b.example");
    signal("HUP");
    let mut lines = serve.output.by_ref().map(Result::unwrap);
    assert!(lines.any(|line| line.contains("loaded the sites again")));
    assert!(get(&address, "b.example").contains("<p>two</p>"));
    assert!(get(&address, "a.example").contains(" 404 "));

    // A mistake in the file does not take the sites down.
    config("B");
    signal("HUP");
    assert!(lines.any(|line| line.contains("still serving the old sites")));
    assert!(get(&address, "b.example").contains("<p>two</p>"));

    signal("TERM");
    assert!(lines.any(|line| line.contains("\"stopped\"")));
    assert!(serve.child.wait().unwrap().success());
}
