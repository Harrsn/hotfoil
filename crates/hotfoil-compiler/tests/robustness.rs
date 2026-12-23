//! Whatever the source, the compiler returns, and what it writes stays in its
//! place.

use hotfoil_compiler::compile;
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
            let count = |needle| page.html.matches(needle).count();
            assert!(page.html.starts_with("<!doctype html><html lang=\""));
            assert!(page.html.ends_with("</body></html>"));
            assert_eq!(count("<style>"), count("</style"), "{source:?}");
            assert!(count("</style") <= 1, "{source:?}");
            assert_eq!(count("</title"), 1, "{source:?}");
            // Inside `<style>` only `</style` means anything to a browser.
            let (before, rest) = page.html.split_once("<style>").unwrap_or((&page.html, ""));
            let after = rest.split_once("</style>").map_or("", |(_, after)| after);
            assert!(!before.contains("<script"), "{source:?}");
            assert!(!after.contains("<script"), "{source:?}");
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
