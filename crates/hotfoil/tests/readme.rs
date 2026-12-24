//! What the README shows has to be what HotFoil does.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the other helpers are for the other tests")]
mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::directory;

/// A file of this repository, with the line breaks that it has in Git.
fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = fs::read_to_string(root.join(path)).unwrap();
    text.replace("\r\n", "\n")
}

/// The only block of code in this language.
fn block<'t>(text: &'t str, language: &str) -> &'t str {
    let fence = format!("```{language}\n");
    let mut blocks = text.split(&fence).skip(1);
    let block = blocks.next().unwrap().split("```").next().unwrap();
    assert!(blocks.next().is_none(), "two blocks of {language}");
    block
}

fn build(dir: &Path) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hotfoil"));
    command.arg("build").current_dir(dir).output().unwrap()
}

#[test]
fn the_sample_compiles_to_the_output_below_it() {
    let readme = read("README.md");
    let dir = directory("readme_sample");
    fs::write(dir.join("index.foil"), block(&readme, "foil")).unwrap();
    let output = build(&dir);
    assert!(output.status.success(), "{output:?}");
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    // The README says that the line breaks are not in the output.
    assert_eq!(block(&readme, "html").replace('\n', ""), html);
}

#[test]
fn the_error_is_a_real_one() {
    let readme = read("README.md");
    let error = block(&readme, "text");
    let line = error.lines().nth(1).unwrap();
    let line = line.strip_prefix("  | ").unwrap();
    let dir = directory("readme_error");
    fs::create_dir(dir.join("public")).unwrap();
    let image = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    fs::write(dir.join("public/logo.svg"), image).unwrap();
    let page = format!("@page\n  title: T\n\n{line}\n");
    fs::write(dir.join("index.foil"), page).unwrap();
    let output = build(&dir);
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8(output.stderr).unwrap();
    assert_eq!(message.trim_end(), error.trim_end());
}

#[test]
fn the_benchmark_is_the_one_in_bench() {
    let readme = read("README.md");
    let (_, section) = readme.split_once("## How fast it builds\n\n").unwrap();
    let (result, _) = section.split_once("\n\n[`bench/`]").unwrap();
    assert!(result.starts_with("Result from "));
    assert!(read("bench/README.md").contains(result));
}
