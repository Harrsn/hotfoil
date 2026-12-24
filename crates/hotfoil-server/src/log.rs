//! Structured logs: one JSON object per line.

use std::fmt::Write as _;
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};

use crate::clock;

/// How many lines can wait to be written. A slow disk must not slow down
/// responses, so beyond this lines are dropped and counted.
const WAITING: usize = 8192;

/// Writes lines on a thread of its own.
#[derive(Clone, Debug)]
pub struct Log {
    lines: SyncSender<String>,
    dropped: Arc<AtomicU64>,
}

/// How serious an event is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Something worth knowing.
    Info,
    /// Something to look into.
    Error,
}

impl Log {
    /// Logs to `out`, for example standard output.
    #[must_use]
    pub fn new(out: impl Write + Send + 'static) -> Self {
        let (lines, waiting) = sync_channel::<String>(WAITING);
        std::thread::spawn(move || {
            let mut out = BufWriter::new(out);
            while let Ok(first) = waiting.recv() {
                let mut next = Some(first);
                while let Some(line) = next {
                    // Whoever reads the log may be gone. Serving goes on.
                    let _ = out.write_all(line.as_bytes());
                    next = waiting.try_recv().ok();
                }
                let _ = out.flush();
            }
        });
        Self {
            lines,
            dropped: Arc::default(),
        }
    }

    /// Logs something other than a request.
    pub fn event(&self, level: Level, message: &str) {
        let level = match level {
            Level::Info => "info",
            Level::Error => "error",
        };
        self.write(Line::new().text("level", level).text("message", message));
    }

    pub(crate) fn write(&self, line: Line) {
        let mut line = line.0;
        line.push_str("}\n");
        if self.lines.try_send(line).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How many lines did not fit.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// A line that is being put together. Starts with the time.
pub(crate) struct Line(String);

impl Line {
    pub(crate) fn new() -> Self {
        let mut line = String::with_capacity(256);
        line.push_str("{\"time\":\"");
        line.push_str(&clock::format(clock::unix_now()));
        line.push('"');
        Self(line)
    }

    pub(crate) fn number(mut self, name: &str, value: u64) -> Self {
        let _ = write!(self.0, ",\"{name}\":{value}");
        self
    }

    /// Adds text that can come from anyone, so nothing in it may end the
    /// string or the line.
    pub(crate) fn text(mut self, name: &str, value: &str) -> Self {
        let _ = write!(self.0, ",\"{name}\":\"");
        for c in value.chars() {
            match c {
                '"' => self.0.push_str("\\\""),
                '\\' => self.0.push_str("\\\\"),
                c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                    let _ = write!(self.0, "\\u{:04x}", c as u32);
                }
                c => self.0.push(c),
            }
        }
        self.0.push('"');
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text() {
        let line = Line::new().text("a", "\"}\n\u{1b}[2J\\é").number("b", 3);
        let (_, rest) = line.0.split_once("Z\"").unwrap();
        assert_eq!(rest, ",\"a\":\"\\\"}\\u000a\\u001b[2J\\\\é\",\"b\":3");
    }
}
