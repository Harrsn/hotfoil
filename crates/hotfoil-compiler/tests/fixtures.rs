//! Compiles every fixture and compares the output byte for byte.

use std::fs;
use std::path::Path;

use hotfoil_compiler::compile;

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
        let source = fs::read_to_string(directory.join("input.foil")).unwrap();
        let expected = fs::read_to_string(directory.join("expected.html")).unwrap();
        let name = directory.file_name().unwrap().to_string_lossy();
        match compile(&source) {
            Ok(page) if page.html == expected => {}
            Ok(page) => {
                failures += &format!(
                    "{name}\n  expected {expected:?}\n  found    {:?}\n",
                    page.html
                );
            }
            Err(problems) => {
                for problem in problems {
                    failures += &problem.render(&format!("{name}/input.foil"), &source);
                    failures.push('\n');
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{failures}");
}

#[test]
fn hello_example() {
    let page = compile(include_str!("../../../examples/hello/index.foil")).unwrap();
    assert!(page.html.contains("<title>Hello from HotFoil</title>"));
    assert!(!page.html.contains("<script"));
}
