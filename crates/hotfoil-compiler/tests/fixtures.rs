//! Compiles every fixture and compares the output byte for byte.

// `clippy.toml` allows this in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use hotfoil_compiler::{Library, Problem, compile};

#[test]
fn golden_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut directories: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    directories.sort();
    // A wrong path must not look like success.
    assert!(directories.len() >= 2, "fixtures missing in {root:?}");

    let mut failures = String::new();
    for directory in &directories {
        let expected = fs::read_to_string(directory.join("expected.html")).unwrap();
        let name = directory.file_name().unwrap().to_string_lossy();
        match compile_site(directory) {
            Ok(html) if html == expected => {}
            Ok(html) => {
                failures += &format!("{name}\n  expected {expected:?}\n  found    {html:?}\n");
            }
            Err(problems) => {
                for problem in problems {
                    failures += &format!("{name}: {}\n", problem.report);
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{failures}");
}

/// Compiles `input.foil` or `input.md` with the components next to it.
fn compile_site(directory: &Path) -> Result<String, Vec<Problem>> {
    let read = |path: &str| fs::read_to_string(directory.join(path)).unwrap();
    let input = ["input.foil", "input.md"]
        .into_iter()
        .find(|name| directory.join(name).exists())
        .unwrap();
    let mut sources = vec![(input.to_owned(), read(input))];
    loop {
        let mut library = Library::default();
        let (page, components) = sources.split_first().unwrap();
        library.add_page(&page.0, &page.1);
        for (path, source) in components {
            library.add_file(path, source);
        }
        let missing: Vec<_> = library.missing().into_iter().map(str::to_owned).collect();
        if missing.is_empty() {
            let site = library.finish()?;
            let (_, page) = site.pages().next().unwrap();
            return page.map(|page| page.html);
        }
        sources.extend(missing.into_iter().map(|path| {
            let source = read(&path);
            (path, source)
        }));
    }
}

#[test]
fn hello_example() {
    let page = compile(include_str!("../../../examples/hello/index.foil")).unwrap();
    assert!(page.html.contains("<title>Hello from HotFoil</title>"));
    assert!(!page.html.contains("<script"));
}
