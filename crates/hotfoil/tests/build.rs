//! `hotfoil build`.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the server helpers are for the other tests")]
mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::{directory, page};

/// Runs `hotfoil build <arguments>` in `dir`.
fn build(dir: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hotfoil"))
        .arg("build")
        .args(arguments)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[track_caller]
fn succeeds(output: &Output) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{message}");
}

/// Checks for exit code 1 and returns what was printed to stderr.
#[track_caller]
fn fails(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The names in a directory, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn writes_pages_and_public_files() {
    let dir = directory("writes_pages");
    fs::write(dir.join("index.foil"), page("home")).unwrap();
    fs::write(dir.join("about.foil"), page("about")).unwrap();
    fs::create_dir_all(dir.join("public/img")).unwrap();
    fs::write(dir.join("public/img/a b.bin"), [0, 159, 255]).unwrap();
    succeeds(&build(&dir, &[]));

    let dist = dir.join("dist");
    assert_eq!(
        names(&dist),
        [".hotfoil-build", "about", "img", "index.html"]
    );
    let home = fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(home.ends_with("<body><p>home</p></body></html>"));
    assert!(!home.contains("<script"), "the reload script is for dev");
    let about = fs::read_to_string(dist.join("about/index.html")).unwrap();
    assert!(about.contains("<p>about</p>"));
    assert_eq!(fs::read(dist.join("img/a b.bin")).unwrap(), [0, 159, 255]);
}

#[test]
fn a_new_build_replaces_the_old_one_and_leaves_nothing_behind() {
    let dir = directory("a_new_build");
    fs::write(dir.join("index.foil"), page("one")).unwrap();
    fs::write(dir.join("gone.foil"), page("gone")).unwrap();
    succeeds(&build(&dir, &[]));
    fs::remove_file(dir.join("gone.foil")).unwrap();
    fs::write(dir.join("index.foil"), page("two")).unwrap();
    succeeds(&build(&dir, &[]));
    assert_eq!(names(&dir), ["dist", "index.foil"]);
    assert_eq!(names(&dir.join("dist")), [".hotfoil-build", "index.html"]);
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert!(html.contains("two"));
}

#[test]
fn errors_are_all_reported_and_keep_the_old_build() {
    let dir = directory("errors_keep_the_old_build");
    fs::write(dir.join("index.foil"), page("good")).unwrap();
    succeeds(&build(&dir, &[]));

    fs::write(dir.join("index.foil"), page("{")).unwrap();
    fs::write(dir.join("about.foil"), "mian \"\u{1b}[2J\"").unwrap();
    fs::write(dir.join("bytes.foil"), b"@page\n\xff").unwrap();
    fs::write(dir.join("two words.foil"), page("x")).unwrap();
    let message = fails(&build(&dir, &[]));
    assert!(message.contains("index.foil:4:4: error: unescaped `{`"));
    assert!(message.contains("about.foil:1:1: error: unknown tag `mian`"));
    assert!(message.contains("bytes.foil: error: source is not UTF-8 (at byte 6)"));
    assert!(message.contains("two words.foil: error: page names can use only"));
    assert!(!message.contains('\u{1b}'), "terminal escapes are removed");
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert!(html.contains("good"));
}

#[test]
fn oversized_and_empty_sites() {
    let dir = directory("oversized_and_empty");
    let message = fails(&build(&dir, &[]));
    assert_eq!(
        message.trim_end(),
        format!(
            "error: no .foil files in {}",
            dir.canonicalize().unwrap().display()
        )
    );
    fs::write(dir.join("index.foil"), "é".repeat(3 << 20)).unwrap();
    assert!(fails(&build(&dir, &[])).contains("source is larger than 4 MiB"));
}

#[test]
fn output_paths_that_would_delete_something_are_refused() {
    let dir = directory("refused_output");
    let site = dir.join("site");
    fs::create_dir_all(site.join("public")).unwrap();
    fs::write(site.join("index.foil"), page("x")).unwrap();
    fs::create_dir(dir.join("photos")).unwrap();
    fs::write(dir.join("photos/a.jpg"), "a").unwrap();
    fs::write(dir.join("file"), "a").unwrap();
    for (out, why) in [
        (".", "contains the source directory"),
        ("site", "contains the source directory"),
        ("site/../site", "contains the source directory"),
        ("..", "contains the source directory"),
        ("site/public", "is inside public/"),
        ("site/public/new/dist", "is inside public/"),
        ("photos", "has files that hotfoil did not write"),
        ("file", "exists and is not a directory"),
    ] {
        let output = build(&dir, &["site", "--out", out]);
        assert!(!output.status.success(), "{out} was accepted");
        let message = fails(&output);
        assert!(message.contains(why), "{out}: {message}");
    }
    assert_eq!(names(&dir), ["file", "photos", "site"]);
    assert_eq!(names(&dir.join("photos")), ["a.jpg"]);

    fs::create_dir(dir.join("empty")).unwrap();
    succeeds(&build(&dir, &["site", "--out", "empty"]));
    succeeds(&build(&dir, &["site", "--out", "new/nested/dist"]));
    succeeds(&build(&dir, &["site", "--out", "site/dist"]));
}

/// Windows resolves `..` in the path itself, so there this is just `dist`.
#[cfg(unix)]
#[test]
fn output_below_a_missing_directory_cannot_go_back_up() {
    let dir = directory("missing_parent");
    fs::write(dir.join("index.foil"), page("x")).unwrap();
    let message = fails(&build(&dir, &["--out", "missing/../dist"]));
    assert!(message.contains("cannot use missing/../dist as output"));
    assert_eq!(names(&dir), ["index.foil"]);
}

#[test]
fn a_page_and_a_public_file_cannot_share_an_address() {
    for (n, file) in ["about", "about/index.html"].iter().enumerate() {
        let dir = directory(&format!("shared_address_{n}"));
        fs::write(dir.join("about.foil"), page("x")).unwrap();
        let path = dir.join("public").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
        assert_eq!(
            fails(&build(&dir, &[])).trim_end(),
            format!("error: public/{file} and the page /about have the same address")
        );
    }
}
