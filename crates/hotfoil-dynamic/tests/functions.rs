//! Functions, with modules written by hand.
#![cfg(feature = "functions")]
// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hotfoil_dynamic::{FunctionConfig, FunctionError, Runtime};
use hotfoil_server::{Dynamic, DynamicRequest, DynamicResponse};
use hyper::{HeaderMap, Method};

fn module(name: &str, text: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.wasm"));
    std::fs::write(&path, wat::parse_str(text).unwrap()).unwrap();
    path
}

fn config() -> FunctionConfig {
    FunctionConfig {
        timeout: Duration::from_millis(300),
        memory: 1024 * 1024,
        env: BTreeMap::from([("SECRET".into(), "s3cret".into())]),
    }
}

fn function(name: &str, text: &str) -> Result<Dynamic, FunctionError> {
    Runtime::new()?.function(&module(name, text), config())
}

fn ask(function: &Dynamic, body: &str) -> DynamicResponse {
    let mut headers = HeaderMap::new();
    headers.insert("x-one", "1".parse().unwrap());
    headers.insert("proxy", "http://evil.example".parse().unwrap());
    // Would be the same variable as `x-one`.
    headers.insert("x_one", "2".parse().unwrap());
    let request = DynamicRequest {
        method: Method::POST,
        path: "/f".into(),
        query: "q=1".into(),
        headers,
        body: body.to_owned().into(),
        client: "192.0.2.1".parse().unwrap(),
        origin: "https://a.example".into(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(function(request))
}

/// A module that writes `text` to a file: 1 is the response, 2 the log.
fn writes(file: u32, text: &str, then: &str) -> String {
    let len = text.len();
    let text = text
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('"', "\\\"");
    format!(
        r#"(module
            (import "wasi_snapshot_preview1" "fd_write"
                (func $write (param i32 i32 i32 i32) (result i32)))
            (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "\10\00\00\00")
            (data (i32.const 16) "{text}")
            (func (export "_start")
                (i32.store (i32.const 4) (i32.const {len}))
                (drop (call $write (i32.const {file}) (i32.const 0) (i32.const 1) (i32.const 8)))
                {then}))"#
    )
}

/// Answers with its environment and then its input.
const ECHO: &str = r#"(module
    (import "wasi_snapshot_preview1" "fd_write"
        (func $write (param i32 i32 i32 i32) (result i32)))
    (import "wasi_snapshot_preview1" "fd_read"
        (func $read (param i32 i32 i32 i32) (result i32)))
    (import "wasi_snapshot_preview1" "environ_sizes_get"
        (func $sizes (param i32 i32) (result i32)))
    (import "wasi_snapshot_preview1" "environ_get"
        (func $environ (param i32 i32) (result i32)))
    (memory (export "memory") 2)
    (data (i32.const 100) "content-type: text/plain\n\n")
    (func $out (param i32 i32)
        (i32.store (i32.const 0) (local.get 0))
        (i32.store (i32.const 4) (local.get 1))
        (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8))))
    (func (export "_start")
        (call $out (i32.const 100) (i32.const 26))
        (drop (call $sizes (i32.const 16) (i32.const 20)))
        (drop (call $environ (i32.const 1000) (i32.const 8000)))
        (call $out (i32.const 8000) (i32.load (i32.const 20)))
        (i32.store (i32.const 0) (i32.const 40000))
        (i32.store (i32.const 4) (i32.const 20000))
        (drop (call $read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 8)))
        (call $out (i32.const 40000) (i32.load (i32.const 8)))))"#;

#[test]
fn sees_the_request_and_nothing_else() {
    let response = ask(&function("echo", ECHO).unwrap(), "the body");
    assert_eq!((response.status.as_u16(), response.log), (200, None));
    assert_eq!(response.headers["content-type"], "text/plain");
    let body = String::from_utf8(response.body.to_vec()).unwrap();
    let (environment, input) = body.rsplit_once('\0').unwrap();
    assert_eq!(input, "the body");
    let mut variables: Vec<_> = environment.split('\0').collect();
    variables.sort_unstable();
    assert_eq!(
        variables,
        [
            "CONTENT_LENGTH=8",
            "CONTENT_TYPE=",
            "GATEWAY_INTERFACE=CGI/1.1",
            "HOTFOIL_ORIGIN=https://a.example",
            "HTTP_X_ONE=1",
            "QUERY_STRING=q=1",
            "REMOTE_ADDR=192.0.2.1",
            "REQUEST_METHOD=POST",
            "SCRIPT_NAME=/f",
            "SECRET=s3cret",
            "SERVER_SOFTWARE=hotfoil",
        ]
    );
}

#[test]
fn status_and_headers() {
    let text = "Status: 418 Teapot\r\nX-A: 1\nContent-Type: text/html\n\nhi";
    let response = ask(&function("status", &writes(1, text, "")).unwrap(), "");
    assert_eq!(response.status.as_u16(), 418);
    assert_eq!(response.headers["x-a"], "1");
    assert_eq!(&response.body[..], b"hi");
    let text = "Location: /there\n\n";
    let exit = "(call $exit (i32.const 0))";
    let response = ask(&function("location", &writes(1, text, exit)).unwrap(), "");
    assert_eq!(response.status.as_u16(), 302);
    assert_eq!(response.headers["location"], "/there");

    let response = ask(
        &function("stderr", &writes(2, "look here", "")).unwrap(),
        "",
    );
    let log = response.log.unwrap();
    assert!(log.ends_with(": look here"), "{log}");
}

#[test]
fn failures_are_contained() {
    let empty = |body: &str| {
        format!("(module (memory (export \"memory\") 1) (func (export \"_start\") {body}))")
    };
    for (name, text, status, reason) in [
        ("loop", empty("(loop (br 0))"), 504, "longer than 300 ms"),
        ("trap", empty("unreachable"), 500, "unreachable"),
        ("silent", empty(""), 500, "no empty line"),
        (
            "deep",
            "(module (memory (export \"memory\") 1) (func $f (export \"_start\") (call $f)))"
                .into(),
            500,
            "stack",
        ),
        (
            // Asks for 100 MB, and stops if it gets them.
            "greedy",
            empty(
                "(if (i32.ne (memory.grow (i32.const 1600)) (i32.const -1)) (then (loop (br 0))))",
            ),
            500,
            "no empty line",
        ),
        (
            "exit",
            writes(2, "why", "(call $exit (i32.const 3))"),
            500,
            "status 3: why",
        ),
        (
            "header",
            writes(1, "nonsense\n\n", ""),
            500,
            "instead of a header",
        ),
        ("kind", writes(1, "\nbody", ""), 500, "no Content-Type"),
        (
            "code",
            writes(1, "Status: 99\n\n", ""),
            500,
            "the status \"99\"",
        ),
        (
            "split",
            writes(1, "a: b\rc: d\n\n", ""),
            500,
            "invalid header",
        ),
    ] {
        let function = function(name, &text).unwrap();
        let started = Instant::now();
        let response = ask(&function, "");
        assert!(started.elapsed() < Duration::from_secs(5), "{name}");
        assert_eq!(response.status.as_u16(), status, "{name}");
        assert_eq!(&response.body[..], b"Something went wrong.\n", "{name}");
        let log = response.log.unwrap();
        assert!(log.contains(reason), "{name}: {log}");
    }
}

#[test]
fn sleeping_counts_as_running() {
    // Subscribes to a clock that fires in 20 seconds.
    let text = r#"(module
        (import "wasi_snapshot_preview1" "poll_oneoff"
            (func $poll (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "_start")
            (i32.store (i32.const 16) (i32.const 1))
            (i64.store (i32.const 24) (i64.const 20000000000))
            (drop (call $poll (i32.const 0) (i32.const 100) (i32.const 1) (i32.const 200)))))"#;
    let function = function("sleep", text).unwrap();
    let started = Instant::now();
    let response = ask(&function, "");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(response.status.as_u16(), 504);
}

#[test]
fn modules_that_cannot_work_are_refused() {
    let error = |name: &str, text: &str| function(name, text).err().unwrap().to_string();
    let import = "(module (import \"env\" \"open_socket\" (func)))";
    assert!(error("import", import).contains("open_socket"));
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("text.wasm");
    std::fs::write(&path, "text").unwrap();
    assert!(Runtime::new().unwrap().function(&path, config()).is_err());
}
