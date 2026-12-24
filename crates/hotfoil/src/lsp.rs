//! `hotfoil lsp`: a language server for editors, over standard input and
//! output.
//!
//! It finds the same problems as `hotfoil dev`, but in text that is not saved
//! yet. It also completes names and jumps to components.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use hotfoil_syntax::{Diagnostic, Span, parse};
use serde_json::{Value, json};

use crate::project::{Builder, PAGES, Problem};

/// Larger than any source file can be.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
/// How long to wait for the next key before checking.
const QUIET: Duration = Duration::from_millis(30);

const DIRECTIVES: [(&str, &str); 14] = [
    ("page", "The title, description and language of a page"),
    ("head", "An icon, and what other sites show about the page"),
    ("use", "Include a component"),
    ("props", "What a component takes"),
    ("slot", "Where the content of a call goes"),
    ("theme", "Values for `$name` in styles"),
    ("style", "Styles for this file"),
    ("font", "Load a font"),
    ("data", "Read a TOML file"),
    ("pages", "List the pages in a directory"),
    ("markdown", "Include a Markdown file"),
    ("for", "Repeat for each item"),
    ("if", "Only if there is a value"),
    ("else", "Otherwise"),
];

const NOT_READY: i64 = -32002;
const UNKNOWN_METHOD: i64 = -32601;

/// Runs until the editor closes the connection.
pub(crate) fn run() -> Result<(), String> {
    let (sender, messages) = channel();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        // Ends at the end of the input, or if it is not the protocol at all.
        while let Some(message) = read_message(&mut input) {
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    let mut server = Server::default();
    server
        .run(&messages)
        .map_err(|error| format!("error: {error}"))
}

fn read_message(input: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        let limited = &mut input.by_ref().take(1024);
        if limited.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            len = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; len.filter(|len| *len <= MAX_MESSAGE)?];
    input.read_exact(&mut body).ok()?;
    // One that is not JSON is ignored rather than ending everything.
    Some(serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn send(message: &Value) -> io::Result<()> {
    let body = message.to_string();
    let mut out = io::stdout().lock();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

#[derive(Default)]
struct Server {
    is_ready: bool,
    is_stopping: bool,
    /// Columns count bytes, if the editor can do that. The default of the
    /// protocol is UTF-16.
    utf8: bool,
    /// Open files, by path.
    open: HashMap<PathBuf, String>,
    /// The sites that open files belong to, by their directory.
    sites: BTreeMap<PathBuf, Site>,
}

struct Site {
    builder: Builder,
    is_stale: bool,
    /// The files that problems were shown in, to take them back later.
    shown: BTreeSet<PathBuf>,
}

impl Server {
    fn run(&mut self, messages: &Receiver<Value>) -> io::Result<()> {
        while let Ok(message) = messages.recv() {
            let mut next = Some(message);
            while let Some(message) = next {
                if message["method"] == "exit" {
                    return Ok(());
                }
                self.handle(&message)?;
                // Several keys in a row are checked once.
                next = messages.recv_timeout(QUIET).ok();
            }
            self.check()?;
        }
        Ok(())
    }

    fn handle(&mut self, message: &Value) -> io::Result<()> {
        let Some(method) = message["method"].as_str() else {
            return Ok(());
        };
        let params = &message["params"];
        let Some(id) = message.get("id") else {
            if self.is_ready {
                self.notice(method, params);
            }
            return Ok(());
        };
        let result = match method {
            "initialize" => Ok(self.initialize(params)),
            _ if !self.is_ready => Err((NOT_READY, "not initialized")),
            "shutdown" => {
                self.is_stopping = true;
                Ok(Value::Null)
            }
            "textDocument/completion" => Ok(self.complete(params)),
            "textDocument/definition" => Ok(self.definition(params)),
            _ => Err((UNKNOWN_METHOD, "not supported")),
        };
        send(&match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                let error = json!({ "code": code, "message": message });
                json!({ "jsonrpc": "2.0", "id": id, "error": error })
            }
        })
    }

    fn initialize(&mut self, params: &Value) -> Value {
        self.is_ready = true;
        let encodings = params["capabilities"]["general"]["positionEncodings"].as_array();
        self.utf8 = encodings.is_some_and(|all| all.iter().any(|one| one == "utf-8"));
        json!({
            "capabilities": {
                "positionEncoding": if self.utf8 { "utf-8" } else { "utf-16" },
                // The whole text with every change. The files are small.
                "textDocumentSync": { "openClose": true, "change": 1, "save": true },
                "completionProvider": { "triggerCharacters": ["@", "$"] },
                "definitionProvider": true,
            },
            "serverInfo": { "name": "hotfoil", "version": env!("CARGO_PKG_VERSION") },
        })
    }

    fn notice(&mut self, method: &str, params: &Value) {
        let document = &params["textDocument"];
        let Some(path) = document["uri"].as_str().and_then(to_path) else {
            return;
        };
        match method {
            "textDocument/didOpen" => {
                let text = document["text"].as_str().unwrap_or_default();
                self.change(path, Some(text.to_owned()));
            }
            "textDocument/didChange" => {
                let changes = params["contentChanges"].as_array();
                let text = changes.and_then(|changes| changes.last()?["text"].as_str());
                if let Some(text) = text {
                    self.change(path, Some(text.to_owned()));
                }
            }
            "textDocument/didClose" => self.change(path, None),
            // Other files can have changed on disk as well.
            "textDocument/didSave" => {
                if let Some(site) = self.sites.get_mut(&site_of(&path)) {
                    site.is_stale = true;
                }
            }
            _ => {}
        }
    }

    fn change(&mut self, path: PathBuf, text: Option<String>) {
        let root = site_of(&path);
        let site = self.sites.entry(root.clone()).or_insert_with(|| Site {
            builder: Builder::new(root.clone(), None),
            is_stale: true,
            shown: BTreeSet::new(),
        });
        if let Some(name) = path.strip_prefix(&root).ok().and_then(slashes) {
            site.builder.set_open(&name, text.clone());
        }
        site.is_stale = true;
        match text {
            Some(text) => self.open.insert(path, text),
            None => self.open.remove(&path),
        };
    }

    /// Shows the problems of every site that something changed in.
    fn check(&mut self) -> io::Result<()> {
        let (open, utf8) = (&self.open, self.utf8);
        for (root, site) in &mut self.sites {
            if !std::mem::take(&mut site.is_stale) || self.is_stopping {
                continue;
            }
            let mut found: BTreeMap<PathBuf, Vec<Diagnostic>> = BTreeMap::new();
            if let Err(problems) = site.builder.build(&[], &mut Vec::new()) {
                for problem in problems.0 {
                    if let Problem::Source(problem) = problem {
                        let path = root.join(&problem.path);
                        found.entry(path).or_default().push(problem.diagnostic);
                    }
                }
            }
            // One that no page uses yet is not part of the site.
            for (path, text) in open.iter().filter(|(path, _)| path.starts_with(root)) {
                let is_foil = path.extension().is_some_and(|e| e == "foil");
                if is_foil && !found.contains_key(path) && site_of(path) == *root {
                    let problems = parse(text).diagnostics;
                    if !problems.is_empty() {
                        found.insert(path.clone(), problems);
                    }
                }
            }
            for path in std::mem::take(&mut site.shown) {
                found.entry(path).or_default();
            }
            for (path, problems) in found {
                let text = match open.get(&path) {
                    Some(text) => text.clone(),
                    None => std::fs::read_to_string(&path).unwrap_or_default(),
                };
                show(&path, &text, &problems, utf8)?;
                if !problems.is_empty() {
                    site.shown.insert(path);
                }
            }
        }
        Ok(())
    }

    /// The open file that a request is about, and the place in it.
    fn place(&self, params: &Value) -> Option<(PathBuf, &str, usize)> {
        let path = to_path(params["textDocument"]["uri"].as_str()?)?;
        let text = self.open.get(&path)?;
        let position = &params["position"];
        let (line, column) = (position["line"].as_u64()?, position["character"].as_u64()?);
        let at = offset(text, line, column, self.utf8);
        Some((path, text, at))
    }

    fn complete(&self, params: &Value) -> Value {
        let Some((path, text, at)) = self.place(params) else {
            return Value::Null;
        };
        if path.extension().is_none_or(|extension| extension != "foil") {
            return Value::Null;
        }
        let line = &text[text[..at].rfind('\n').map_or(0, |i| i + 1)..at];
        let before = line.trim_start();
        let item = |label: &str, kind: u8, detail: &str| json!({ "label": label, "kind": kind, "detail": detail });
        // The numbers are the kinds of the protocol, which decide the icon.
        let (keyword, class, property, variable) = (14, 7, 10, 6);
        let ast = parse(text).ast;
        let is_word = |text: &str| text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let items: Vec<_> = if let Some(word) = before.strip_prefix('@') {
            if !is_word(word) {
                return Value::Null;
            }
            let items = DIRECTIVES.iter();
            items
                .map(|(name, what)| item(name, keyword, what))
                .collect()
        } else if let Some((_, word)) = line.rsplit_once('$')
            && is_word(word)
        {
            let names = ast.theme.iter();
            names
                .map(|token| item(token.name, variable, token.value))
                .collect()
        } else if is_word(before) {
            let components = ast.uses.iter();
            let components = components.map(|import| item(import.name, class, import.path));
            let tags = hotfoil_syntax::elements().iter();
            components
                .chain(tags.map(|tag| item(tag, property, "element")))
                .collect()
        } else {
            return Value::Null;
        };
        json!(items)
    }

    /// From the name or the `@use` of a component to its file, and from the
    /// other directives with a path to theirs.
    fn definition(&self, params: &Value) -> Value {
        let find = || {
            let (path, text, at) = self.place(params)?;
            let ast = parse(text).ast;
            let at = u32::try_from(at).ok()?;
            let is_here = |span: Span| (span.start..=span.end).contains(&at);
            let line = {
                let at = at as usize;
                let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
                let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
                text[start..end].trim()
            };
            let name = line.split([' ', '"']).next()?;
            let target = ast
                .uses
                .iter()
                .find(|import| is_here(import.span) || import.name == name)
                .map(|import| import.path)
                .or_else(|| {
                    let data = ast.data.iter().find(|data| is_here(data.span));
                    data.map(|data| data.path)
                })
                .or_else(|| line.strip_prefix("@markdown \"")?.strip_suffix('"'))?;
            let target = site_of(&path).join(target);
            let start = json!({ "line": 0, "character": 0 });
            target.is_file().then(
                || json!({ "uri": to_uri(&target), "range": { "start": start, "end": start } }),
            )
        };
        find().unwrap_or(Value::Null)
    }
}

fn show(path: &Path, text: &str, problems: &[Diagnostic], utf8: bool) -> io::Result<()> {
    let diagnostics: Vec<_> = problems
        .iter()
        .map(|problem| {
            let message = match &problem.help {
                Some(help) => format!("{}\nhelp: {help}", problem.message),
                None => problem.message.clone(),
            };
            json!({
                "range": {
                    "start": position(text, problem.span.start, utf8),
                    "end": position(text, problem.span.end, utf8),
                },
                "severity": 1,
                "source": "hotfoil",
                "message": message,
            })
        })
        .collect();
    send(&json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": { "uri": to_uri(path), "diagnostics": diagnostics },
    }))
}

/// The directory of the site that a file belongs to.
///
/// That is the nearest one with a `hotfoil.toml`, or else the one that holds
/// `pages`, or else the nearest with an `index.foil`.
fn site_of(path: &Path) -> PathBuf {
    let directories = || path.ancestors().skip(1);
    let holds = |name: &'static str| directories().find(move |dir| dir.join(name).is_file());
    let around_pages = || {
        let inside = directories().filter(|dir| dir.file_name().is_some_and(|name| name == PAGES));
        inside.last()?.parent()
    };
    let found = holds("hotfoil.toml")
        .or_else(around_pages)
        .or_else(|| holds("index.foil"))
        .or_else(|| path.parent());
    found.unwrap_or(path).to_owned()
}

/// `a/b` on every system, as the compiler has it.
fn slashes(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn to_path(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let mut digit = || char::from(rest.next()?).to_digit(16);
            bytes.push((digit()? * 16 + digit()?) as u8);
        } else {
            bytes.push(byte);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    // `/C:/site` on Windows.
    let is_drive = path.as_bytes().get(2) == Some(&b':');
    let path = if is_drive { &path[1..] } else { &path };
    let path = PathBuf::from(path);
    // The builder wants real paths, but a new file has none yet.
    match (path.parent().map(Path::canonicalize), path.file_name()) {
        (Some(Ok(directory)), Some(name)) => Some(directory.join(name)),
        _ => Some(path),
    }
}

fn to_uri(path: &Path) -> String {
    let path = path.to_string_lossy();
    // What `canonicalize` puts in front on Windows.
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        match byte {
            b'\\' if cfg!(windows) => uri.push('/'),
            b'/' | b'-' | b'_' | b'.' | b'~' => uri.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => uri.push(byte.into()),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// Lines and columns from zero.
fn position(text: &str, at: u32, utf8: bool) -> Value {
    let mut at = (at as usize).min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = text[..start].bytes().filter(|b| *b == b'\n').count();
    let before = &text[start..at];
    let column = if utf8 {
        before.len()
    } else {
        before.encode_utf16().count()
    };
    json!({ "line": line, "character": column })
}

/// The opposite. What is past the end of a line or the file is moved there.
fn offset(text: &str, line: u64, column: u64, utf8: bool) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(end) => start += end + 1,
            None => return text.len(),
        }
    }
    let mut left = column;
    for (i, c) in text[start..].char_indices() {
        let width = if utf8 { c.len_utf8() } else { c.len_utf16() } as u64;
        if left < width || c == '\n' {
            return start + i;
        }
        left -= width;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions() {
        let text = "a\né𝄞b\n";
        let at = text.find('b').unwrap();
        for (utf8, column) in [(false, 3), (true, 6)] {
            let expected = json!({ "line": 1, "character": column });
            assert_eq!(position(text, at as u32, utf8), expected);
            assert_eq!(offset(text, 1, column, utf8), at);
        }
        assert_eq!(offset(text, 0, 99, false), 1);
        assert_eq!(offset(text, 99, 0, false), text.len());
        assert_eq!(offset("", 0, 5, false), 0);
    }

    #[test]
    fn uris() {
        let path = std::env::temp_dir().canonicalize().unwrap();
        let path = path.join("a b%é.foil");
        assert!(to_uri(&path).ends_with("/a%20b%25%C3%A9.foil"));
        #[cfg(unix)]
        assert_eq!(to_path(&to_uri(&path)), Some(path));
        assert_eq!(to_path("untitled:x"), None);
        assert_eq!(to_path("file:///%zz"), None);
    }
}
