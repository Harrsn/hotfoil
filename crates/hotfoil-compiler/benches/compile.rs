//! Compiles one generated 10 KB page, in memory.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use hotfoil_compiler::compile;

const HEAD: &str = "\
@page
  title: Benchmark & page
  description: A generated page with the usual mix of layout, text and links.

@theme
  ink: #1a1714
  brand: #b3411e
  gap: 1.5rem

@style
  body
    margin: 0
    color: $ink
    font: 1.125rem/1.6 system-ui, sans-serif
  .grid
    display: grid
    gap: $gap
    grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr))
  a
    color: $brand
    &:hover
      text-decoration-thickness: 2px
  @media (max-width: 30rem)
    .grid
      padding: 0 1rem

";

/// A page of at least 10,240 bytes, ending after a whole section.
fn page() -> String {
    let mut source = HEAD.to_owned();
    let mut n = 0;
    while source.len() < 10 * 1024 {
        n += 1;
        source += &format!(
            "\
section#part-{n}.grid
  h2 \"Part {n}: fish & chips\"
  p.lead \"Some *emphasis*, some **strong text** and `inline code` in a sentence.\"
  p \"A longer paragraph with [a link](/docs?part={n}&from=bench) and a \\\"quoted\\\" word, then enough plain text to look like prose.\"
  ul.links
    li
      a href=/part/{n} title=\"Go to part {n}\" \"Next\"
    li
      img src=/img/{n}.png alt=\"Picture {n}\" width=640 height=480 loading=lazy
"
        );
    }
    source
}

fn bench(c: &mut Criterion) {
    let source = page();
    assert!(compile(&source).is_ok());
    let mut group = c.benchmark_group("compile");
    group.throughput(Throughput::Bytes(source.len() as u64));
    group.bench_function("page_10kb", |b| b.iter(|| compile(black_box(&source))));
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
