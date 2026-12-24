//! Compiles one generated 10 KB page, in memory: once as plain elements, and
//! once with a component for each section. Then the same amount of output from
//! a loop over a data file.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use hotfoil_compiler::{Library, Page, compile};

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

const SECTION: &str = "\
@props
  number: number

@style
  .lead
    color: $brand

section.grid
  h2 \"Part {number}: fish & chips\"
  p.lead \"Some *emphasis*, some **strong text** and `inline code` in a sentence.\"
  @slot
  ul.links
    li
      a href=\"/part/{number}\" title=\"Go to part {number}\" \"Next\"
";

/// A page of at least 10,240 bytes that calls `SECTION` over and over.
fn page_of_components() -> String {
    let mut source = format!("@use \"section.foil\" as Section\n{HEAD}");
    let mut n = 0;
    while source.len() < 10 * 1024 {
        n += 1;
        source += &format!(
            "Section number={n}\n  p \"A paragraph with [a link](/docs?part={n}&from=bench) and enough plain text to look like prose.\"\n"
        );
    }
    source
}

fn compile_components(page: &str) -> Option<Page> {
    let mut library = Library::default();
    library.add_page("index.foil", page);
    library.add_file("section.foil", SECTION);
    let site = library.finish().ok()?;
    let (_, page) = site.pages().next()?;
    page.ok()
}

const LOOP: &str = "\
@page
  title: Data
@data parts from \"parts.toml\"
@for part in parts
  section
    h2 \"Part {part.number}: {part.title}\"
    p \"{part.text}\"
    @if part.link
      a href={part.link} title=\"Go to {part.title}\" \"Next\"
";

/// A data file of at least 10,240 bytes.
fn data() -> String {
    let mut source = String::new();
    let mut n = 0;
    while source.len() < 10 * 1024 {
        n += 1;
        source += &format!(
            "[[parts]]\nnumber = {n}\ntitle = \"Fish & chips\"\ntext = \"Enough plain text to look like a sentence or two of prose, which is what most data has.\"\nlink = \"/part/{n}\"\n\n"
        );
    }
    source
}

fn compile_data(data: &str) -> Option<Page> {
    let mut library = Library::default();
    library.add_page("index.foil", LOOP);
    library.add_file("parts.toml", data);
    let site = library.finish().ok()?;
    let (_, page) = site.pages().next()?;
    page.ok()
}

fn bench(c: &mut Criterion) {
    let source = page();
    assert!(compile(&source).is_ok());
    let mut group = c.benchmark_group("compile");
    group.throughput(Throughput::Bytes(source.len() as u64));
    group.bench_function("page_10kb", |b| b.iter(|| compile(black_box(&source))));

    let source = page_of_components();
    assert!(compile_components(&source).is_some());
    group.throughput(Throughput::Bytes(source.len() as u64));
    group.bench_function("components_10kb", |b| {
        b.iter(|| compile_components(black_box(&source)));
    });

    let source = data();
    assert!(compile_data(&source).is_some());
    group.throughput(Throughput::Bytes(source.len() as u64));
    group.bench_function("data_10kb", |b| {
        b.iter(|| compile_data(black_box(&source)));
    });
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
