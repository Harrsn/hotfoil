//! Whatever the source, the compiler returns, and what it writes stays in its
//! place.

use hotfoil_compiler::{Library, compile};
use hotfoil_syntax::MAX_SOURCE_BYTES;

const SOURCES: [&str; 3] = [
    include_str!("fixtures/001-basic/input.foil"),
    include_str!("fixtures/002-inline-and-escaping/input.foil"),
    include_str!("../../../examples/hello/index.foil"),
];

/// Returns whether the source compiled.
fn exercise(source: &str) -> bool {
    match compile(source) {
        Ok(page) => {
            check_output(&page.html, source);
            true
        }
        Err(problems) => {
            assert!(!problems.is_empty());
            for problem in &problems {
                let _ = problem.render("x.foil", source);
            }
            false
        }
    }
}

fn check_output(html: &str, source: &str) {
    let count = |needle| html.matches(needle).count();
    assert!(html.starts_with("<!doctype html><html lang=\""));
    assert!(html.ends_with("</body></html>"));
    assert_eq!(count("<style>"), count("</style"), "{source:?}");
    assert!(count("</style") <= 1, "{source:?}");
    assert_eq!(count("</title"), 1, "{source:?}");
    // Inside `<style>` only `</style` means anything to a browser.
    let (before, rest) = html.split_once("<style>").unwrap_or((html, ""));
    let after = rest.split_once("</style>").map_or("", |(_, after)| after);
    assert!(!before.contains("<script"), "{source:?}");
    assert!(!after.contains("<script"), "{source:?}");
}

/// xorshift64*: repeatable, and no dependency.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

#[test]
fn truncated_sources() {
    for source in SOURCES {
        for end in (0..=source.len()).filter(|i| source.is_char_boundary(*i)) {
            exercise(&source[..end]);
        }
    }
}

#[test]
fn mutated_sources() {
    const PIECES: [&str; 20] = [
        "</style>",
        "</title>",
        "<script>",
        "\"",
        "\\",
        "*",
        "`",
        "$",
        "$brand",
        "$x",
        "'",
        "/*",
        "*/",
        "\n",
        "  ",
        "script",
        "br",
        "é",
        "\0",
        "javascript:",
    ];
    let mut random = Random(0xD1B5_4A32_D192_ED03);
    let mut compiled = 0;
    for round in 0..40_000 {
        let mut bytes = SOURCES[round % SOURCES.len()].as_bytes().to_vec();
        for _ in 0..=random.below(3) {
            let at = random.below(bytes.len() + 1);
            let to = (at + random.below(12)).min(bytes.len());
            if random.below(3) == 0 {
                drop(bytes.drain(at..to));
            } else {
                let piece = PIECES[random.below(PIECES.len())];
                bytes.splice(at..at, piece.bytes());
            }
        }
        compiled += usize::from(exercise(&String::from_utf8_lossy(&bytes)));
    }
    // If nearly everything failed, the checks on the output would be idle.
    assert!(compiled > 1_000, "only {compiled} compiled");
}

type Files<const N: usize> = [(&'static str, &'static str); N];

#[test]
fn mutated_components() {
    const FILES: Files<4> = [
        (
            "input.foil",
            include_str!("fixtures/003-components/input.foil"),
        ),
        (
            "components/layout.foil",
            include_str!("fixtures/003-components/components/layout.foil"),
        ),
        (
            "components/card.foil",
            include_str!("fixtures/003-components/components/card.foil"),
        ),
        (
            "components/badge.foil",
            include_str!("fixtures/003-components/components/badge.foil"),
        ),
    ];
    const PIECES: [&str; 18] = [
        "{title}",
        "{href}",
        "{featured}",
        "@slot\n",
        "\n",
        "  ",
        "Card ",
        "Badge ",
        "Layout",
        "Card",
        "</style>",
        "<script>",
        "\"",
        "\\",
        ".",
        ",",
        "[",
        "$brand",
    ];
    mutate(FILES, &PIECES, 40_000);
}

#[test]
fn mutated_data() {
    const FILES: Files<3> = [
        ("input.foil", include_str!("fixtures/004-data/input.foil")),
        (
            "data/shop.toml",
            include_str!("fixtures/004-data/data/shop.toml"),
        ),
        (
            "components/card.foil",
            include_str!("fixtures/004-data/components/card.foil"),
        ),
    ];
    const PIECES: [&str; 17] = [
        "{coffee.name}",
        "{tag}",
        "coffee.",
        ".tags",
        "@if coffee\n",
        "@else\n",
        "@for x in coffees\n",
        "\n",
        "  ",
        "\"",
        "[",
        "]",
        "{}",
        "= true\n",
        "[[coffees]]\n",
        "<script>",
        "</title>",
    ];
    mutate(FILES, &PIECES, 40_000);
}

#[test]
fn mutated_markdown() {
    const FILES: Files<3> = [
        (
            "pages/post.md",
            include_str!("fixtures/005-markdown/input.md"),
        ),
        (
            "components/post.foil",
            include_str!("fixtures/005-markdown/components/post.foil"),
        ),
        (
            "text/note.md",
            include_str!("fixtures/005-markdown/text/note.md"),
        ),
    ];
    const PIECES: [&str; 22] = [
        "+++\n",
        "`",
        "```\n",
        "*",
        "_",
        "[",
        "](",
        ")",
        "<b>",
        "<!--",
        "-->",
        "|",
        "\n\n",
        "> ",
        "1. ",
        "- ",
        "![",
        "javascript:",
        "&",
        "\"",
        "<script>",
        "</title>",
    ];
    mutate(FILES, &PIECES, 40_000);
}

/// Compiles sites with one file damaged, and checks what still compiles.
fn mutate<const N: usize>(files: Files<N>, pieces: &[&str], rounds: usize) {
    let mut random = Random(0xA076_1D64_78BD_642F);
    let mut compiled = 0;
    for round in 0..rounds {
        let mut sources = files.map(|(_, source)| source.to_owned());
        let changed = round % files.len();
        let mut bytes = sources[changed].as_bytes().to_vec();
        for _ in 0..=random.below(2) {
            let at = random.below(bytes.len() + 1);
            let to = (at + random.below(10)).min(bytes.len());
            if random.below(3) == 0 {
                drop(bytes.drain(at..to));
            } else {
                let piece = pieces[random.below(pieces.len())];
                bytes.splice(at..at, piece.bytes());
            }
        }
        sources[changed] = String::from_utf8_lossy(&bytes).into_owned();

        let mut library = Library::default();
        library.add_page(files[0].0, &sources[0]);
        for (file, source) in files.iter().zip(&sources).skip(1) {
            library.add_file(file.0, source);
        }
        let Ok(site) = library.finish() else {
            continue;
        };
        for (_, page) in site.pages() {
            if let Ok(page) = page {
                check_output(&page.html, &sources[changed]);
                compiled += 1;
            }
        }
    }
    assert!(compiled > 1_000, "only {compiled} compiled");
}

/// Shapes that would take minutes if any step were quadratic.
#[test]
fn largest_sources() {
    let fill = |head: &str, unit: &str| {
        let mut source = format!("@page\n  title: x\n{head}");
        while source.len() + unit.len() <= MAX_SOURCE_BYTES {
            source.push_str(unit);
        }
        source
    };
    for unit in [
        "*a", "[a](b", "> ", "`", "- a\n", "|a", "# a\n", "<a ", "&", "a\n\n",
    ] {
        let mut source = String::from("+++\ntitle = \"x\"\n+++\n");
        while source.len() < MAX_SOURCE_BYTES / 4 {
            source.push_str(unit);
        }
        let mut library = Library::default();
        library.add_page("pages/x.md", &source);
        if let Ok(site) = library.finish() {
            assert_eq!(site.pages().count(), 1);
        }
    }
    let mut tokens = String::from("@page\n  title: x\n@theme\n");
    for i in 0..100_000 {
        tokens += &format!("  a{i}: b\n");
    }
    tokens += "@style\n  a\n";
    for i in 0..100_000 {
        tokens += &format!("    b: $a{i}\n");
    }
    assert!(exercise(&tokens));
    assert!(exercise(&fill("", "p\n")));
    assert!(exercise(&fill("p.a", ".a")));
    assert!(exercise(&fill(
        "@theme\n  x: 1\n@style\n  a\n    b: 0",
        " $x"
    )));
    assert!(!exercise(&fill("", "script\n")));
    assert!(!exercise(&fill("p \"", "&")));
}
