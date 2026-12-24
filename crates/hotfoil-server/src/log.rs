//! Structured logs: one JSON object per line.

use std::fmt::Write as _;
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

use crate::clock;

/// How many lines can wait to be written. A slow disk must not slow down
/// responses, so beyond this lines are dropped and counted.
const WAITING: usize = 8192;

/// What the thread that writes gets.
#[derive(Debug)]
enum Message {
    Line(String),
    /// Answer once everything before this is written.
    Flush(SyncSender<()>),
}

/// Writes lines on a thread of its own.
#[derive(Clone, Debug)]
pub struct Log {
    lines: SyncSender<Message>,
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
        let (lines, waiting) = sync_channel::<Message>(WAITING);
        std::thread::spawn(move || {
            let mut out = BufWriter::new(out);
            while let Ok(first) = waiting.recv() {
                let mut next = Some(first);
                while let Some(message) = next {
                    // Whoever reads the log may be gone. Serving goes on.
                    match message {
                        Message::Line(line) => {
                            let _ = out.write_all(line.as_bytes());
                        }
                        Message::Flush(done) => {
                            let _ = out.flush();
                            let _ = done.send(());
                        }
                    }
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
        if self.lines.try_send(Message::Line(line)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Waits until everything so far is written, or `patience` is over. Without
    /// this, the last lines are lost when the process ends.
    pub fn flush(&self, patience: Duration) {
        let deadline = Instant::now() + patience;
        let (done, written) = sync_channel(1);
        while self.lines.try_send(Message::Flush(done.clone())).is_err() {
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let _ = written.recv_timeout(left);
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

    /// Takes its time for each write.
    struct Slow(Arc<AtomicU64>, Duration);

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.1);
            self.0.fetch_add(bytes.len() as u64, Ordering::SeqCst);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn flushing_waits_but_not_forever() {
        let written = Arc::new(AtomicU64::new(0));
        let log = Log::new(Slow(Arc::clone(&written), Duration::from_millis(100)));
        log.event(Level::Info, "last words");
        log.flush(Duration::from_secs(20));
        assert!(written.load(Ordering::SeqCst) > 0);

        let log = Log::new(Slow(Arc::default(), Duration::from_secs(60)));
        log.event(Level::Info, "never written");
        let started = Instant::now();
        log.flush(Duration::from_millis(50));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn escapes_text() {
        let line = Line::new().text("a", "\"}\n\u{1b}[2J\\é").number("b", 3);
        let (_, rest) = line.0.split_once("Z\"").unwrap();
        assert_eq!(rest, ",\"a\":\"\\\"}\\u000a\\u001b[2J\\\\é\",\"b\":3");
    }
}
