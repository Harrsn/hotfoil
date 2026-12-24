//! Counters, in the text format of Prometheus.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

/// Upper bounds in microseconds.
const BUCKETS: [u64; 9] = [50, 100, 250, 500, 1_000, 5_000, 25_000, 100_000, 1_000_000];

#[derive(Debug, Default)]
pub(crate) struct Metrics {
    /// By the first digit of the status, from 1 to 5.
    requests: [AtomicU64; 5],
    bytes: AtomicU64,
    /// The requests that took at most as long as each bound, but longer than
    /// the one before it.
    times: [AtomicU64; BUCKETS.len()],
    time_sum: AtomicU64,
    pub(crate) connections: AtomicI64,
    pub(crate) refused: AtomicU64,
}

impl Metrics {
    pub(crate) fn request(&self, status: u16, bytes: u64, took: Duration) {
        let class = usize::from(status / 100).clamp(1, 5) - 1;
        self.requests[class].fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        self.time_sum.fetch_add(micros, Ordering::Relaxed);
        if let Some(i) = BUCKETS.iter().position(|bound| micros <= *bound) {
            self.times[i].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// `expiries` are the hosts with a certificate and when it ends.
    pub(crate) fn render(&self, dropped_lines: u64, expiries: &[(String, i64)]) -> String {
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let mut out = String::new();
        let mut total = 0;
        out.push_str("# TYPE hotfoil_requests_total counter\n");
        for (i, count) in self.requests.iter().enumerate() {
            let (class, count) = (i + 1, get(count));
            total += count;
            let _ = writeln!(
                out,
                "hotfoil_requests_total{{status=\"{class}xx\"}} {count}"
            );
        }
        out.push_str("# TYPE hotfoil_request_seconds histogram\n");
        let mut so_far = 0;
        for (bound, count) in BUCKETS.iter().zip(&self.times) {
            so_far += get(count);
            let bound = *bound as f64 / 1e6;
            let _ = writeln!(
                out,
                "hotfoil_request_seconds_bucket{{le=\"{bound}\"}} {so_far}"
            );
        }
        let sum = get(&self.time_sum) as f64 / 1e6;
        let _ = writeln!(
            out,
            "hotfoil_request_seconds_bucket{{le=\"+Inf\"}} {total}\n\
             hotfoil_request_seconds_sum {sum}\n\
             hotfoil_request_seconds_count {total}"
        );
        for (name, kind, value) in [
            ("response_bytes_total", "counter", get(&self.bytes) as i64),
            (
                "connections",
                "gauge",
                self.connections.load(Ordering::Relaxed),
            ),
            (
                "connections_refused_total",
                "counter",
                get(&self.refused) as i64,
            ),
            ("log_lines_dropped_total", "counter", dropped_lines as i64),
        ] {
            let _ = writeln!(out, "# TYPE hotfoil_{name} {kind}\nhotfoil_{name} {value}");
        }
        if !expiries.is_empty() {
            out.push_str("# TYPE hotfoil_certificate_expiry_timestamp_seconds gauge\n");
        }
        for (host, at) in expiries {
            // Host names were checked and need no escaping.
            let _ = writeln!(
                out,
                "hotfoil_certificate_expiry_timestamp_seconds{{host=\"{host}\"}} {at}"
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        let metrics = Metrics::default();
        metrics.request(200, 10, Duration::from_micros(60));
        metrics.request(304, 0, Duration::from_micros(50));
        metrics.request(500, 5, Duration::from_secs(9));
        let text = metrics.render(2, &[("a.b".into(), 7)]);
        for line in [
            "hotfoil_requests_total{status=\"2xx\"} 1",
            "hotfoil_requests_total{status=\"4xx\"} 0",
            "hotfoil_request_seconds_bucket{le=\"0.00005\"} 1",
            "hotfoil_request_seconds_bucket{le=\"0.0001\"} 2",
            "hotfoil_request_seconds_bucket{le=\"1\"} 2",
            "hotfoil_request_seconds_bucket{le=\"+Inf\"} 3",
            "hotfoil_response_bytes_total 15",
            "hotfoil_log_lines_dropped_total 2",
            "hotfoil_certificate_expiry_timestamp_seconds{host=\"a.b\"} 7",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        }
    }
}
