//! The parser must survive any input, in time proportional to its size.

use hotfoil_syntax::{Ast, MAX_SOURCE_BYTES, Node, NodeKind, Part, Span, parse};

const SOURCES: [&str; 5] = [
    include_str!("../../hotfoil-compiler/tests/fixtures/003-components/input.foil"),
    include_str!("../../hotfoil-compiler/tests/fixtures/003-components/components/card.foil"),
    include_str!("../../hotfoil-compiler/tests/fixtures/001-basic/input.foil"),
    include_str!("../../hotfoil-compiler/tests/fixtures/002-inline-and-escaping/input.foil"),
    include_str!("../../../examples/target-v1/index.foil"),
];

/// Parses and checks everything a caller could trip over.
fn exercise(source: &str) {
    let result = parse(source);
    let in_source = |s: Span| source.get(s.start as usize..s.end as usize).is_some();
    let mut end = 0;
    for d in &result.diagnostics {
        assert!(in_source(d.span), "{d:?} in {source:?}");
        assert!(d.span.start >= end, "out of order in {source:?}");
        end = d.span.start;
        let _ = d.render("x.foil", source);
    }
    let mut left = source.len() + 1;
    for node in result
        .ast
        .body()
        .chain(result.ast.style())
        .chain(result.ast.global_style())
    {
        walk(&result.ast, node, source, &mut left);
    }
}

/// `left` runs out if the links ever form a cycle.
fn walk(ast: &Ast<'_>, node: &Node<'_>, source: &str, left: &mut usize) {
    let in_source = |s: Span| source.get(s.start as usize..s.end as usize).is_some();
    assert!(*left > 0, "more nodes than bytes");
    *left -= 1;
    assert!(in_source(node.span));
    match &node.kind {
        NodeKind::Element(e) => assert!(ast.attrs(e).iter().all(|a| in_source(a.span))),
        NodeKind::Call(c) => assert!(ast.args(c).iter().all(|a| in_source(a.span))),
        NodeKind::Text(s) | NodeKind::Code(s) => {
            assert!(s.parts().count() > 0);
            for part in s.parts() {
                if let Part::Value(name, span) = part {
                    let written = &source[span.start as usize..span.end as usize];
                    assert_eq!(written, format!("{{{name}}}"));
                }
            }
        }
        _ => {}
    }
    for child in ast.children(node) {
        walk(ast, child, source, left);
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
            exercise(&source[end..]);
        }
    }
}

#[test]
fn mutated_sources() {
    const PIECES: [&str; 45] = [
        "@markdown \"a.md\"\n",
        "@pages a from \"pages\"\n",
        "@style global\n",
        "{a.b}",
        "@for a in b\n",
        "@if a\n",
        "@else\n",
        "@data a from \"a.toml\"\n",
        "{a}",
        "@slot\n",
        "@props\n",
        "@use \"x.foil\" as X\n",
        "X ",
        "\"",
        "\\",
        "*",
        "**",
        "`",
        "[",
        "](",
        ")",
        "{",
        "}",
        "\n",
        "\r\n",
        "\r",
        "\t",
        " ",
        "  ",
        "@",
        "@style\n",
        "@page\n",
        ".",
        "#",
        "=",
        ":",
        ";",
        "</",
        "/*",
        "//",
        "é",
        "\u{feff}",
        "\0",
        "\"\"\"",
        "Card",
    ];
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for round in 0..60_000 {
        let mut bytes = SOURCES[round % SOURCES.len()].as_bytes().to_vec();
        for _ in 0..=random.below(8) {
            let at = random.below(bytes.len() + 1);
            let to = (at + random.below(24)).min(bytes.len());
            match random.below(4) {
                0 => drop(bytes.drain(at..to)),
                1 => {
                    let piece = PIECES[random.below(PIECES.len())];
                    bytes.splice(at..at, piece.bytes());
                }
                2 => {
                    let copy = bytes[at..to].to_vec();
                    let target = random.below(bytes.len() + 1);
                    bytes.splice(target..target, copy);
                }
                _ => {
                    if let Some(byte) = bytes.get_mut(at) {
                        *byte = random.below(256) as u8;
                    }
                }
            }
        }
        exercise(&String::from_utf8_lossy(&bytes));
    }
}

/// Shapes that would take minutes if any step were quadratic.
#[test]
fn largest_sources() {
    let fill = |head: &str, unit: &str| {
        let mut source = head.to_owned();
        while source.len() + unit.len() <= MAX_SOURCE_BYTES {
            source.push_str(unit);
        }
        source
    };
    let mut many_attributes = String::from("p");
    for i in 0..400_000 {
        many_attributes.push_str(&format!(" a{i}"));
    }
    let mut many_tokens = String::from("@theme\n");
    for i in 0..300_000 {
        many_tokens.push_str(&format!("  a{i}: b\n"));
    }
    let sources = [
        many_attributes,
        many_tokens,
        fill("p ", "a "),
        fill("p \"", "*a*"),
        fill("p \"", "[a](b)"),
        fill("p \"", "\\\\"),
        fill("", "?\n"),
        fill("", "p\n"),
        fill("", "\t\n"),
        fill("", "\tp\n"),
        fill("p", ".a"),
        fill("", "z"),
        fill("@style\n  a\n", "    b: c\n"),
        fill("@style\n  a\n", "\n"),
        fill("@style\n", "  a\n    b: c\n\n//\n"),
        fill("@style\n  ", "("),
    ];
    for source in &sources {
        let result = parse(source);
        assert!(result.diagnostics.len() <= 101);
    }
}
