//! Helpers for running the real binary. Also used by the benchmark.

use std::fs;
use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

/// An empty directory that belongs to one test.
pub fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

pub fn page(text: &str) -> String {
    format!("@page\n  title: T\n\np \"{text}\"\n")
}

/// `hotfoil dev` on a free port, stopped when dropped.
pub struct Dev {
    child: Child,
    address: String,
    // Kept open, so that the server can go on printing.
    _output: Lines<BufReader<ChildStdout>>,
}

impl Dev {
    pub fn start(dir: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
            .arg("dev")
            .arg(dir)
            .args(["--port", "0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let first = output.next().unwrap().unwrap();
        let address = first.split("http://").nth(1).unwrap();
        Self {
            child,
            address: address.trim_end_matches('/').to_owned(),
            _output: output,
        }
    }

    fn connect(&self, path: &str) -> TcpStream {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let close = "Connection: close\r\n\r\n";
        let request = format!("GET {path} HTTP/1.1\r\nHost: {}\r\n{close}", self.address);
        stream.write_all(request.as_bytes()).unwrap();
        stream
    }

    pub fn get(&self, path: &str) -> String {
        let mut response = String::new();
        self.connect(path).read_to_string(&mut response).unwrap();
        response
    }

    /// Connects to the event stream the way the page at `path` would.
    pub fn open(&self, path: &str) -> Reloads {
        let html = self.get(path);
        let events = html.split("EventSource(\"").nth(1).unwrap();
        let events = events.split('"').next().unwrap();
        let mut lines = BufReader::new(self.connect(events)).lines();
        // The first comment shows that the server is listening for changes.
        assert!(lines.any(|line| line.unwrap() == ":"));
        Reloads(lines)
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Reloads(Lines<BufReader<TcpStream>>);

impl Reloads {
    /// Blocks until the server sends a reload event.
    pub fn wait(&mut self) {
        assert!(self.0.any(|line| line.unwrap() == "event: reload"));
    }
}
