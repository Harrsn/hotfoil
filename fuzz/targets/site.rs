//! Compiles a small site: a page, a component, a data file and Markdown, with
//! a line of `====` between them.
#![no_main]

use hotfoil_compiler::{Assets, Image, Library, MAX_PAGE_BYTES};
use libfuzzer_sys::fuzz_target;

const PATHS: [&str; 4] = ["index.foil", "c.foil", "d.toml", "pages/m.md"];

fuzz_target!(|source: &str| {
    let mut assets = Assets::default();
    let image = Image {
        width: 30,
        height: 20,
        avif: vec![(30, "/_/x.avif".into())],
    };
    assets.add_image("/a.png".into(), image);
    assets.add_font("/a.woff2".into(), "/_/a.woff2".into());

    let mut library = Library::with_assets(&assets);
    let mut files = source.splitn(PATHS.len(), "\n====\n");
    for (i, path) in PATHS.into_iter().enumerate() {
        let source = files.next().unwrap_or_default();
        if matches!(i, 0 | 3) {
            library.add_page(path, source);
        } else {
            library.add_file(path, source);
        }
    }
    library.add_listing("pages", vec!["pages/m.md"]);
    let problems = match library.finish() {
        Err(problems) => {
            assert!(!problems.is_empty());
            problems
        }
        Ok(site) => {
            let mut problems = Vec::new();
            for (path, page) in site.pages() {
                site.dependencies(path);
                match page {
                    Ok(page) => check(&page.html),
                    Err(found) => problems.extend(found),
                }
            }
            problems
        }
    };
    for problem in problems {
        // Its place has to be one in the file.
        let i = PATHS.iter().position(|path| *path == problem.path).unwrap();
        let source = source.splitn(PATHS.len(), "\n====\n").nth(i);
        let span = problem.diagnostic.span;
        let source = source.unwrap_or_default();
        assert!(source.get(span.start as usize..span.end as usize).is_some());
        span.line_col(source);
    }
});

/// Nothing from a source gets out of its place.
fn check(html: &str) {
    // The limit is checked between nodes, and one can add its own size.
    assert!(html.len() < 2 * MAX_PAGE_BYTES);
    assert!(html.starts_with("<!doctype html><html lang=\""));
    assert!(html.ends_with("</body></html>"));
    let (head, body) = html.split_once("</head><body>").unwrap();
    assert!(head.matches("<style>").count() <= 1);
    assert_eq!(
        head.matches("<style>").count(),
        head.matches("</style").count()
    );
    assert_eq!(head.matches("</title").count(), 1);
    assert!(!body.contains("<script") && !body.contains("<!--"));
    // Outside of tags and quotes, `<` always starts a tag of ours.
    let mut quoted = false;
    let mut in_tag = false;
    for (i, byte) in body.bytes().enumerate() {
        match byte {
            b'"' if in_tag => quoted = !quoted,
            b'<' if !in_tag => {
                let next = body.as_bytes()[i + 1];
                assert!(next == b'/' || next.is_ascii_lowercase());
                in_tag = true;
            }
            b'>' if in_tag && !quoted => in_tag = false,
            _ => {}
        }
    }
    assert!(!in_tag && !quoted);
}
