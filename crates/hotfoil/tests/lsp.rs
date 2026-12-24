//! The language server, as an editor sees it.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the server helpers are for the other tests")]
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::{directory, page};
use serde_json::{Value, json};

struct Editor {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    root: PathBuf,
}

impl Editor {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut editor = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            root: root.to_owned(),
        };
        let answer = editor.ask("initialize", json!({ "capabilities": {} }));
        assert_eq!(answer["capabilities"]["positionEncoding"], "utf-16");
        editor.tell("initialized", json!({}));
        editor
    }

    fn uri(&self, path: &str) -> String {
        let root = self.root.to_str().unwrap().replace('\\', "/");
        format!("file:///{}/{path}", root.trim_start_matches('/'))
    }

    fn send(&mut self, message: &Value) {
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn tell(&mut self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn receive(&mut self) -> Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "it ended");
            match line.trim_end().split_once(": ") {
                Some(("Content-Length", value)) => len = value.parse().unwrap(),
                Some(_) => {}
                None => break,
            }
        }
        let mut body = vec![0; len];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.send(&json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }));
        loop {
            let message = self.receive();
            if message["id"] == 7 {
                assert!(message.get("error").is_none(), "{message}");
                return message["result"].clone();
            }
        }
    }

    fn open(&mut self, path: &str, text: &str) {
        let document = json!({ "uri": self.uri(path), "text": text });
        self.tell("textDocument/didOpen", json!({ "textDocument": document }));
    }

    fn change(&mut self, path: &str, text: &str) {
        let params = json!({
            "textDocument": { "uri": self.uri(path) },
            "contentChanges": [{ "text": text }],
        });
        self.tell("textDocument/didChange", params);
    }

    /// The next problems shown: the file and `line:column message` for each.
    fn problems(&mut self) -> (String, Vec<String>) {
        loop {
            let message = self.receive();
            if message["method"] != "textDocument/publishDiagnostics" {
                continue;
            }
            let params = &message["params"];
            let name = params["uri"].as_str().unwrap().rsplit('/').next().unwrap();
            let show = |problem: &Value| {
                let start = &problem["range"]["start"];
                let text = problem["message"].as_str().unwrap();
                format!("{}:{} {text}", start["line"], start["character"])
            };
            let all = params["diagnostics"].as_array().unwrap();
            return (name.to_owned(), all.iter().map(show).collect());
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn shows_problems_while_typing() {
    let dir = directory("lsp_problems");
    fs::create_dir(dir.join("c")).unwrap();
    let index = format!("@use \"c/card.foil\" as Card\n{}Card n=1\n", page("hi"));
    fs::write(dir.join("index.foil"), &index).unwrap();
    fs::write(dir.join("c/card.foil"), "@props\n  n: number\nb \"{n}\"\n").unwrap();
    let mut editor = Editor::start(&dir);
    editor.open("index.foil", &index.replace("n=1", "n=x"));
    let (file, problems) = editor.problems();
    assert_eq!(file, "index.foil");
    assert!(problems[0].starts_with("5:5 "), "{problems:?}");
    editor.change("index.foil", &index);
    assert_eq!(editor.problems(), ("index.foil".into(), vec![]));

    // An unsaved change in a component shows in the page that uses it.
    editor.open("c/card.foil", "@props\n  m: number\nb \"𝄞 {m} {x}\"\n");
    let mut found = vec![editor.problems(), editor.problems()];
    found.sort();
    assert_eq!(found[0].0, "card.foil");
    assert!(found[0].1[0].starts_with("2:10 "), "{found:?}");
    assert_eq!(found[1].0, "index.foil");
    // Closing it without saving goes back to the file.
    let uri = editor.uri("c/card.foil");
    editor.tell(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": uri } }),
    );
    let mut found = vec![editor.problems(), editor.problems()];
    found.sort();
    let none = |name: &str| (name.to_owned(), Vec::new());
    assert_eq!(found, [none("card.foil"), none("index.foil")]);

    // Not used by any page, but still checked.
    editor.open("c/new.foil", "mian\n");
    let (file, problems) = editor.problems();
    assert_eq!(file, "new.foil");
    assert!(problems[0].contains("unknown tag `mian`\nhelp: did you mean `main`?"));
}

#[test]
fn completes_and_jumps() {
    let dir = directory("lsp_completes");
    fs::create_dir(dir.join("c")).unwrap();
    fs::write(dir.join("c/card.foil"), "b \"x\"\n").unwrap();
    let text = "@use \"c/card.foil\" as Card\n@page\n  title: T\n@theme\n  ink: red\n@style\n  .a\n    color: $\nCard\n@\n";
    fs::write(dir.join("index.foil"), text).unwrap();
    let mut editor = Editor::start(&dir);
    editor.open("index.foil", text);
    let uri = editor.uri("index.foil");
    let at = |line: u32, character: u32| {
        json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character },
        })
    };
    let mut labels = |line, character| {
        let items = editor.ask("textDocument/completion", at(line, character));
        let items = items.as_array().cloned().unwrap_or_default();
        items
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(7, 12), ["ink"]);
    let words = labels(8, 2);
    assert!(words.contains(&"Card".into()) && words.contains(&"main".into()));
    assert!(labels(9, 1).contains(&"markdown".into()));
    assert!(labels(2, 9).is_empty());
    for (line, character) in [(0, 8), (8, 1)] {
        let target = editor.ask("textDocument/definition", at(line, character));
        let target = target["uri"].as_str().unwrap();
        assert!(target.ends_with("/c/card.foil"), "{target}");
    }
    assert!(editor.ask("textDocument/definition", at(2, 3)).is_null());
}

#[test]
fn survives_nonsense_and_ends_when_told() {
    let dir = directory("lsp_nonsense");
    let mut editor = Editor::start(&dir);
    write!(editor.input, "Content-Length: 3\r\nX: y\r\n\r\n{{x}}").unwrap();
    editor.send(&json!([1, 2]));
    editor.tell("textDocument/didOpen", json!(3));
    editor.tell("textDocument/didChange", json!({ "textDocument": {} }));
    editor.send(&json!({ "id": 9, "method": "no/such" }));
    assert_eq!(editor.receive()["error"]["code"], -32601);
    assert!(editor.ask("shutdown", Value::Null).is_null());
    editor.tell("exit", Value::Null);
    assert!(editor.child.wait().unwrap().success());
}
