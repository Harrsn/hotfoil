//! From saving a page to receiving the reload event, through the real binary,
//! file watcher and socket. The debounce is included.

// The helpers are shared with the tests, where failing fast is right.
#![allow(clippy::unwrap_used)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::fs;
use std::time::{Duration, Instant};

use common::{Dev, directory, page};
use criterion::{Criterion, criterion_group, criterion_main};

fn bench(c: &mut Criterion) {
    let dir = directory("bench_reload");
    let file = dir.join("index.foil");
    fs::write(&file, page("start")).unwrap();
    let dev = Dev::start(&dir);
    let mut reloads = dev.open("/");
    let mut n = 0;
    c.bench_function("save_to_reload_event", |b| {
        b.iter_custom(|rounds| {
            let mut total = Duration::ZERO;
            for _ in 0..rounds {
                n += 1;
                let source = page(&n.to_string());
                let started = Instant::now();
                fs::write(&file, source).unwrap();
                reloads.wait();
                total += started.elapsed();
                // An event left over from an earlier save would look very fast.
                assert!(dev.get("/").contains(&format!("<p>{n}</p>")));
            }
            total
        });
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
