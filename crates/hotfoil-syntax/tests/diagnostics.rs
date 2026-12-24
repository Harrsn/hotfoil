//! The message, position and help of every diagnostic the parser reports.

use hotfoil_syntax::{MAX_DEPTH, MAX_SOURCE_BYTES, parse};

/// Each problem as `line:col: message` or `line:col: message | help`.
fn problems(source: &str) -> Vec<String> {
    parse(source)
        .diagnostics
        .iter()
        .map(|d| {
            let at = d.span.line_col(source);
            let help = d.help.as_ref().map(|h| format!(" | {h}"));
            format!(
                "{}:{}: {}{}",
                at.line,
                at.col,
                d.message,
                help.unwrap_or_default()
            )
        })
        .collect()
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        assert_eq!(problems(source), [*expected], "source: {source:?}");
    }
}

#[test]
fn indentation() {
    check(&[
        (
            "main\n\tp \"x\"",
            "2:1: tabs cannot be used for indentation | use two spaces per level",
        ),
        (
            "main\n  \tp",
            "2:3: tabs cannot be used for indentation | use two spaces per level",
        ),
        (
            "main\n   p",
            "2:1: indentation must be a multiple of two spaces, found 3",
        ),
        (
            "main\n    p",
            "2:1: indented too far: expected at most 2 spaces, found 4 | indent children by exactly two more spaces than their parent",
        ),
        (
            "  p",
            "1:1: indented too far: expected at most 0 spaces, found 2 | indent children by exactly two more spaces than their parent",
        ),
        ("\"x\"\n  p", "2:1: text cannot have an indented block"),
        (
            "@page\n  title: x\n    p",
            "3:1: a `@page` entry cannot have an indented block",
        ),
        (
            "@theme\n  a: x\n    p",
            "3:1: a `@theme` entry cannot have an indented block",
        ),
    ]);
}

#[test]
fn a_run_of_tabs_is_reported_once() {
    assert_eq!(
        problems("main\n\th1 \"x\"\n\tp\n\t\tb\n\n\tp\nfooter\n\tp").len(),
        2
    );
}

#[test]
fn heads() {
    check(&[
        ("dvi", "1:1: unknown tag `dvi` | did you mean `div`?"),
        ("paragraph", "1:1: unknown tag `paragraph`"),
        (
            "svg width=1",
            "1:1: unknown tag `svg` | save the picture in `public`, and use `img src=/picture.svg`",
        ),
        (
            "p: \"x\"",
            "1:2: expected a space after the element name, found `:`",
        ),
        (
            "a href: /x",
            "1:3: expected a value right after `href` | write `href=value`, without a space",
        ),
        (
            "div .card",
            "1:5: expected an attribute or quoted text, found `.` | write it without a space, such as `div.card`",
        ),
        (
            "p.a #b",
            "1:5: expected an attribute or quoted text, found `#` | write it without a space, such as `p.a#b`",
        ),
        (
            "p \"{{x}}\"",
            "1:4: expected `{name}` | use one brace on each side; for a literal one, write `\\{`",
        ),
        (
            "@elseif x",
            "1:1: unknown directive `@elseif` | put an `@if` inside `@else`",
        ),
        (
            "@import \"x\"",
            "1:1: unknown directive `@import` | include a component with `@use`",
        ),
        (
            "h1. \"x\"",
            "1:3: expected a name after `.` | names start with a letter, `_` or `-`",
        ),
        (
            "p#1",
            "1:2: expected a name after `#` | names start with a letter, `_` or `-`",
        ),
        ("p#a.b#c", "1:6: an element can have only one id"),
        (
            "p\"x\"",
            "1:2: expected a space after the element name, found `\"`",
        ),
        (
            "p.é",
            "1:2: expected a name after `.` | names start with a letter, `_` or `-`",
        ),
        (
            "<p>",
            "1:1: expected an element, a directive or quoted text, found `<` | write an element without `<` and `>`, such as `p \"text\"`",
        ),
        (
            "Card.wide",
            "1:5: components do not take `.class` or `#id` | put the call inside an element that has them",
        ),
        (
            "Card_x",
            "1:5: expected a space after the component name, found `_`",
        ),
        (
            "{x}",
            "1:1: `{…}` has to be inside quotes here | for example `\"{title}\"`",
        ),
    ]);
}

#[test]
fn attributes() {
    check(&[
        ("p a b a", "1:7: duplicate attribute `a`"),
        ("p a=1 A=2", "1:7: duplicate attribute `A`"),
        (
            "p.x class=y",
            "1:5: `class=` cannot be combined with `.class` shorthand",
        ),
        (
            "p#x ID=y",
            "1:5: `id=` cannot be combined with `#id` shorthand",
        ),
        (
            "a href=",
            "1:3: expected a value right after `href=` | for an empty value, write `href=\"\"`",
        ),
        (
            "a href= /x",
            "1:3: expected a value right after `href=` | for an empty value, write `href=\"\"`",
        ),
        (
            "a href=/{x}",
            "1:9: a value without quotes cannot contain `{` | quote the whole value",
        ),
        (
            "a href={x}y",
            "1:8: a value without quotes cannot mix `{…}` and text | quote the whole value",
        ),
        (
            "a href={x",
            "1:8: expected `{name}` | for a literal brace, write `\\{`",
        ),
        (
            "a href=x}",
            "1:9: a value without quotes cannot contain `}` | quote the whole value",
        ),
        (
            "a href=x\"y\"",
            "1:9: a value without quotes cannot contain `\"` | quote the whole value",
        ),
        (
            "p {x}",
            "1:3: `{…}` has to be inside quotes here | for example `\"{title}\"`",
        ),
        (
            "p Hello world",
            "1:3: flags are lowercase, found `Hello` | put text in double quotes; for a flag, write `hello`",
        ),
        (
            "input readOnly",
            "1:7: flags are lowercase, found `readOnly` | put text in double quotes; for a flag, write `readonly`",
        ),
        (
            "p a, b",
            "1:4: expected a space before the next attribute or text, found `,`",
        ),
        (
            "p a\tb",
            "1:4: expected a space before the next attribute or text, found `\\t`",
        ),
        (
            "p é",
            "1:3: expected an attribute or quoted text, found `é` | put text in double quotes",
        ),
        (
            "a title=\"x",
            "1:9: unclosed string | end it with `\"` on the same line",
        ),
        (
            "a title=\"{\"",
            "1:10: expected `{name}` | for a literal brace, write `\\{`",
        ),
        (
            "a title=\"}\"",
            "1:10: `}` without a matching `{` | for a literal brace, write `\\}`",
        ),
        (
            "a title=\"\\*\"",
            "1:10: unknown escape `\\*` | for a literal backslash, write `\\\\`",
        ),
    ]);
}

#[test]
fn text() {
    let literal = |mark: &str| format!("close it, or write `\\{mark}` for the character itself");
    let brackets = "for literal brackets, write `\\[` and `\\]`";
    let encode = "percent-encode it, for example `%20` for a space";
    let mark = "escape a literal mark with a backslash";
    let owned = [
        (r#"p "a *b""#, format!("1:6: unclosed `*` | {}", literal("*"))),
        (r#"p "a `b""#, format!("1:6: unclosed inline code | {}", literal("`"))),
        (r#"p "a [b""#, format!("1:6: unclosed `[` | {}", literal("["))),
        (r#"p "[a *b](/x)""#, format!("1:7: unclosed `*` | {}", literal("*"))),
        (r#"p "[a](b""#, "1:7: unclosed `(` | end the link URL with `)`".into()),
        (
            r#"p "**a""#,
            "1:4: unclosed `**` | close it with `**`, or write `\\*\\*` for literal stars".into(),
        ),
        (
            r#"p "*a **b* c**""#,
            "1:7: unclosed `**` | close it with `**`, or write `\\*\\*` for literal stars".into(),
        ),
        (r#"p "[a] b""#, format!("1:6: expected `(url)` right after `]` | {brackets}")),
        (
            r#"p "a] b""#,
            "1:5: `]` without a matching `[` | for a literal bracket, write `\\]`".into(),
        ),
        (
            r#"p "[a [b](/c)](/d)""#,
            "1:7: links cannot contain links | for a literal bracket, write `\\[`".into(),
        ),
        (r#"p "[a]()""#, "1:7: empty link URL".into()),
        (r#"p "[](/x)""#, format!("1:4: empty link label | {mark}")),
        (r#"p "****""#, format!("1:4: empty strong text | {mark}")),
        (r#"p "**a*``*""#, "1:8: empty inline code".into()),
        (
            r#"p "[a](/b c)""#,
            format!("1:10: invalid character in a link URL, found ` ` | {encode}"),
        ),
        (
            r#"p "[a](/b\)""#,
            format!("1:10: invalid character in a link URL, found `\\` | {encode}"),
        ),
        (
            r#"p "[a](/{b)""#,
            "1:9: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "{ x }""#,
            "1:4: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "{}""#,
            "1:4: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "{Name}""#,
            "1:4: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "{a.}""#,
            "1:4: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "{a.B}""#,
            "1:4: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "x}""#,
            "1:5: `}` without a matching `{` | for a literal brace, write `\\}`".into(),
        ),
        (
            r#"p "`{`""#,
            "1:5: expected `{name}` | for a literal brace, write `\\{`".into(),
        ),
        (
            r#"p "`}`""#,
            "1:5: `}` without a matching `{` | for a literal brace, write `\\}`".into(),
        ),
        (
            r#"p "a\n""#,
            "1:5: unknown escape `\\n` | for a literal backslash, write `\\\\`".into(),
        ),
        (
            r#"p "`\*`""#,
            "1:5: unknown escape `\\*` | for a literal backslash, write `\\\\`".into(),
        ),
        (
            r#"p "\é""#,
            "1:4: unknown escape `\\é` | for a literal backslash, write `\\\\`".into(),
        ),
        (r#"p "x"#, "1:3: unclosed string | end it with `\"` on the same line".into()),
        (r#"p "x\""#, "1:3: unclosed string | end it with `\"` on the same line".into()),
        (
            r#"p "say "hi"""#,
            "1:9: nothing can follow the text | attributes go before the text; write a quote inside it as `\\\"`".into(),
        ),
        (r#"p """"#, "1:3: text cannot span lines | put longer text in a `.md` file and include it with `@markdown`".into()),
    ];
    let cases: Vec<_> = owned.iter().map(|(s, e)| (*s, e.as_str())).collect();
    check(&cases);
}

#[test]
fn directives() {
    check(&[
        (
            "@styel",
            "1:1: unknown directive `@styel` | did you mean `@style`?",
        ),
        (
            "@media",
            "1:1: unknown directive `@media` | the directives are `@data`, `@else`, `@font`, `@for`, `@head`, `@if`, `@markdown`, `@page`, `@pages`, `@props`, `@slot`, `@style`, `@theme`, `@use`",
        ),
        (
            "main\n  @style\n    a\n      b: c",
            "2:3: `@style` is allowed only at the top level",
        ),
        ("@style x", "1:7: nothing can follow `@style` on its line"),
        (
            "@page\n  title: x\n@page\n  title: y",
            "3:1: a file can have only one `@page`",
        ),
        (
            "@theme\n@theme\n  a: b",
            "2:1: a file can have only one `@theme`",
        ),
    ]);
}

#[test]
fn uses() {
    let form =
        "expected `@use \"path\" as Name` | for example `@use \"components/card.foil\" as Card`";
    for source in [
        "@use",
        "@use x as X",
        "@use \"x.foil\"",
        "@use \"x.foil\"  as X",
    ] {
        assert_eq!(problems(source), [format!("1:1: {form}")], "{source}");
    }
    let path = "write it from the site directory with `/`, using letters, digits, `-`, `_` and `.`, and end it with `.foil`";
    for bad in [
        "",
        "x",
        "/x.foil",
        "../x.foil",
        "a/../x.foil",
        "./x.foil",
        "a//x.foil",
        "a\\x.foil",
        "C:/x.foil",
        "a b.foil",
        ".foil",
        "a/.x.foil",
        "{x}.foil",
    ] {
        assert_eq!(
            problems(&format!("@use \"{bad}\" as X")),
            [format!("1:7: invalid component path | {path}")],
            "{bad}"
        );
    }
    for bad in ["card", "", "Card-x", "Card x", "É"] {
        assert_eq!(
            problems(&format!("@use \"x.foil\" as {bad}!")),
            [
                "1:18: invalid component name | start with a capital letter, then use letters and digits"
            ],
            "{bad}"
        );
    }
    check(&[
        (
            "@use \"x.foil\" as X\n  p",
            "2:1: `@use` cannot have an indented block",
        ),
        (
            "main\n  @use \"x.foil\" as X",
            "2:3: `@use` is allowed only at the top level",
        ),
    ]);
}

#[test]
fn props() {
    let entry = "expected `name: type` | names start with a lowercase letter, then use lowercase letters, digits and `_`";
    for bad in [
        "title",
        "Title: string",
        "a-b: string",
        "1a: string",
        ": string",
    ] {
        assert_eq!(
            problems(&format!("@props\n  {bad}")),
            [format!("2:3: {entry}")]
        );
    }
    let types = "the types are `string`, `url`, `number` and `bool`";
    let fail = |entry: &str, expected: &str| {
        assert_eq!(problems(&format!("@props\n  {entry}")), [expected]);
    };
    fail("a: text", &format!("2:6: unknown type `text` | {types}"));
    fail("a:", &format!("2:5: unknown type `` | {types}"));
    fail("a: string x", "2:13: expected `=` and a default, found `x`");
    fail("a: string =", "2:13: expected a default after `=`");
    fail(
        "a: string = b c",
        "2:16: nothing can follow the default | quote a default that has spaces",
    );
    check(&[
        (
            "@props\n  a: string\n    p",
            "3:1: a `@props` entry cannot have an indented block",
        ),
        ("@props\n@props", "2:1: a file can have only one `@props`"),
    ]);
}

#[test]
fn data() {
    let form = "expected `@data name from \"path\"` | for example `@data coffees from \"data/coffees.toml\"`";
    for source in [
        "@data",
        "@data x",
        "@data x \"x.toml\"",
        "@data x from x.toml",
        "@data x from \"x.toml",
        "@data x from \"x.toml\" y",
        "@data X from \"x.toml\"",
        "@data a.b from \"x.toml\"",
    ] {
        assert_eq!(problems(source), [format!("1:1: {form}")], "{source}");
    }
    let path = "write it from the site directory with `/`, using letters, digits, `-`, `_` and `.`, and end it with `.toml`";
    for bad in ["", "x.json", "../x.toml", "/x.toml", "a//x.toml"] {
        assert_eq!(
            problems(&format!("@data x from \"{bad}\"")),
            [format!("1:15: invalid data path | {path}")]
        );
    }
    check(&[
        (
            "@data x from \"x.toml\"\n  p",
            "2:1: `@data` cannot have an indented block",
        ),
        (
            "p\n  @data x from \"x.toml\"",
            "2:3: `@data` is allowed only at the top level",
        ),
    ]);
}

#[test]
fn markdown_and_listings() {
    let form = "expected `@markdown \"path\"` | for example `@markdown \"text/about.md\"`";
    for bad in ["", " x.md", " \"x.md\" y", " \"x y.md\""] {
        assert_eq!(
            problems(&format!("p\n  @markdown{bad}")),
            [format!("2:3: {form}")]
        );
    }
    let path = "write it from the site directory with `/`, using letters, digits, `-`, `_` and `.`, and end it with `.md`";
    check(&[
        (
            "@markdown \"../x.md\"",
            &format!("1:12: invalid Markdown path | {path}"),
        ),
        (
            "@markdown \"x.md\"\n  p",
            "2:1: `@markdown` cannot have an indented block",
        ),
        (
            "@pages x",
            "1:1: expected `@pages name from \"directory\"` | for example `@pages posts from \"pages/blog\"`",
        ),
        (
            "p\n  @pages x from \"pages\"",
            "2:3: `@pages` is allowed only at the top level",
        ),
        (
            "@pages x from \"pages\"\n  p",
            "2:1: `@pages` cannot have an indented block",
        ),
        (
            "@style globl",
            "1:7: nothing can follow `@style` on its line",
        ),
    ]);
    let directory = "name a directory in `pages`, such as `pages/blog`, without a `/` at the end";
    for (source, expected) in [
        (
            "@font Inter from \"/a.woff2\"",
            "1:1: expected `@font \"Name\" from \"/file.woff2\"` | for example `@font \"Inter\" 100-900 from \"/fonts/inter.woff2\"`",
        ),
        (
            "@font \"A;b\" from \"/a.woff2\"",
            "1:8: invalid font name | use letters, digits, spaces and `-`",
        ),
        (
            "@font \"A\" 900-100 from \"/a.woff2\"",
            "1:10: invalid font style | write a weight such as `400` or `100-900`, then `italic` if it is",
        ),
        (
            "@font \"A\" bold from \"/a.woff2\"",
            "1:10: invalid font style | write a weight such as `400` or `100-900`, then `italic` if it is",
        ),
        (
            "@font \"A\" from \"/../a.woff2\"",
            "1:17: invalid font address | put a `.woff2` file in `public` and write its path there, such as `/fonts/inter.woff2`",
        ),
        (
            "@font \"A\" from \"/a.woff2\"\n  b: c",
            "2:1: `@font` cannot have an indented block",
        ),
    ] {
        assert_eq!(problems(source), [expected], "{source}");
    }
    for bad in ["", "blog", "pages/", "pages/../x", "/pages", "pagesx"] {
        assert_eq!(
            problems(&format!("@pages x from \"{bad}\"")),
            [format!("1:16: invalid directory | {directory}")],
            "{bad}"
        );
    }
}

#[test]
fn loops_and_conditions() {
    for bad in [
        "",
        " x",
        " x in",
        " x of y",
        " x in y z",
        " X in y",
        " a.b in y",
        " x in {y}",
        " x in y.",
    ] {
        assert_eq!(
            problems(&format!("p\n  @for{bad}")),
            ["2:3: expected `@for name in list` | for example `@for coffee in coffees`"],
            "{bad}"
        );
    }
    for bad in ["", " not x", " !x", " x == y", " {x}", " X", " x..y"] {
        assert_eq!(
            problems(&format!("@if{bad}\n  p")),
            [
                "1:1: expected `@if value` | a condition is a single value, such as `@if coffee.sold_out`; use `@else` for the opposite"
            ],
            "{bad}"
        );
    }
    let place = "`@else` has to come right after an `@if` block | give it the same indentation as the `@if`";
    check(&[
        ("@else", &format!("1:1: {place}")),
        ("@if x\n  p\np\n@else", &format!("4:1: {place}")),
        ("@if x\n  @else", &format!("2:3: {place}")),
        ("@if x\n@else\n@else", &format!("3:1: {place}")),
        ("@for x in y\n@else", &format!("2:1: {place}")),
        (
            "@if x\n@else y",
            "2:6: nothing can follow `@else` on its line",
        ),
        // The `@else` is fine once the `@if` is.
        (
            "@if !x\n  p\n@else\n  p",
            "1:1: expected `@if value` | a condition is a single value, such as `@if coffee.sold_out`; use `@else` for the opposite",
        ),
    ]);
}

#[test]
fn slots() {
    check(&[
        (
            "@slot\nmain\n  @slot",
            "3:3: a file can have only one `@slot`",
        ),
        ("@slot \"x\"", "1:6: nothing can follow `@slot` on its line"),
    ]);
}

#[test]
fn page_and_theme() {
    let name_help = "start with a lowercase letter, then use lowercase letters, digits and `-`";
    check(&[
        (
            "@page\n  lang: en",
            "1:1: `@page` needs a `title` | add `title: …` indented below it",
        ),
        ("@page\n  title:", "2:3: `title` needs a value"),
        (
            "@page\n  titel: x",
            "2:3: unknown `@page` key `titel` | did you mean `title`?",
        ),
        (
            "@page\n  title: x\n  author: y",
            "3:3: unknown `@page` key `author` | the keys are `title`, `description` and `lang`; anything else goes in `@head`",
        ),
        (
            "@page\n  title: x\n  title: y",
            "3:3: `title` is already set",
        ),
        ("@page\n  title x", "2:3: expected `name: value`"),
        ("@theme\n  a: b\n  a: c", "3:3: `a` is already set"),
        ("@theme\n  a:", "2:3: `a` needs a value"),
        (
            "@theme\n  Ink: b",
            &format!("2:3: invalid theme name `Ink` | {name_help}"),
        ),
        (
            "@theme\n  a b: c",
            &format!("2:3: invalid theme name `a b` | {name_help}"),
        ),
    ]);
}

#[test]
fn a_theme_error_does_not_hide_a_missing_title() {
    assert_eq!(
        problems("@theme\n  a: b\n  a: c\n@page\n  lang: en").len(),
        2
    );
}

#[test]
fn css() {
    let element = "it could end the `<style>` element; in a string, write `<\\/`";
    let braces = "indent the block by two spaces instead";
    let semicolons = "put each declaration on its own line, and quote URLs that contain `;`";
    let selector = "if this is a selector, indent its declarations below it";
    let in_rule = |line: &str| format!("@style\n  a\n    {line}");
    let cases = [
        (
            in_rule("content: \"</style>\""),
            format!("3:15: `</` is not allowed in CSS | {element}"),
        ),
        (
            "@style\n  a {\n    b: c".into(),
            format!("2:5: braces are not used in CSS here | {braces}"),
        ),
        (
            in_rule("b: c;"),
            format!("3:9: semicolons are not used in CSS here | {semicolons}"),
        ),
        (in_rule("b: \"c"), "3:8: unclosed CSS string".into()),
        (in_rule("b: calc(1"), "3:12: unclosed bracket in CSS".into()),
        (in_rule("b: 1)"), "3:9: unmatched `)` in CSS".into()),
        (
            in_rule("b: c /* d"),
            "3:10: unclosed CSS comment | for a comment on its own line, use `//`".into(),
        ),
        (
            in_rule("b: c\\"),
            "3:9: a CSS line cannot end with a backslash".into(),
        ),
        (in_rule("b"), "3:5: expected `name: value`".into()),
        (in_rule("b:"), "3:5: `b` needs a value".into()),
        (
            in_rule("&:hover"),
            format!("3:5: invalid property name `&` | {selector}"),
        ),
        (
            in_rule("b : c"),
            format!("3:5: invalid property name `b ` | {selector}"),
        ),
        (
            "@style\n  color: red".into(),
            "2:3: expected a rule with an indented block | declarations go inside a rule, indented below its selector".into(),
        ),
        // Theme values land in the same `<style>` element.
        (
            "@theme\n  a: </style><script>".into(),
            format!("2:6: `</` is not allowed in CSS | {element}"),
        ),
        (
            "@theme\n  a: b}".into(),
            format!("2:7: braces are not used in CSS here | {braces}"),
        ),
    ];
    for (source, expected) in &cases {
        check(&[(source, expected)]);
    }
}

#[test]
fn limits() {
    let nested = |depth: usize, line: &str| -> String {
        (0..depth)
            .map(|d| format!("{}{line}\n", "  ".repeat(d)))
            .collect()
    };
    assert_eq!(problems(&nested(MAX_DEPTH, "b")), [""; 0]);
    assert_eq!(
        problems(&nested(MAX_DEPTH + 9, "b")),
        ["257:513: elements can nest at most 256 deep"]
    );

    let ifs = nested(MAX_DEPTH + 1, "@if a");
    assert_eq!(
        problems(&ifs),
        ["257:513: elements can nest at most 256 deep"]
    );

    let rules = |depth: usize| {
        let body: String = (1..=depth + 1)
            .map(|d| {
                format!(
                    "{}{}\n",
                    "  ".repeat(d),
                    if d > depth { "b: c" } else { "&" }
                )
            })
            .collect();
        format!("@style\n{body}")
    };
    assert_eq!(problems(&rules(MAX_DEPTH)), [""; 0]);
    assert_eq!(
        problems(&rules(MAX_DEPTH + 1)),
        ["258:515: style rules can nest at most 256 deep"]
    );

    let largest = "\n".repeat(MAX_SOURCE_BYTES);
    assert_eq!(problems(&largest), [""; 0]);
    assert_eq!(
        problems(&(largest + "p")),
        ["1:1: source is larger than 4 MiB"]
    );

    let errors = problems(&"?\n".repeat(500));
    assert_eq!(errors.len(), 101);
    assert_eq!(errors[100], "101:1: too many errors, stopped after 100");
}

#[test]
fn several_errors_are_reported_together() {
    let source = "\
mian
  p \"}\"
  p !
    unknwon
  h1 \"ok\"
@theme
  a: b;
footer
     p
  p \"fine\"
  p \"*\"
";
    let found = problems(source);
    let places: Vec<_> = found
        .iter()
        .map(|p| p.split(": ").next().unwrap())
        .collect();
    // Line 4 is the block of an unreadable line, so it is skipped.
    assert_eq!(places, ["1:1", "2:6", "3:5", "7:7", "9:1", "11:6"]);
}

#[test]
fn columns_ignore_a_byte_order_mark() {
    assert_eq!(problems("\u{feff}p }").len(), 1);
    assert!(problems("\u{feff}p }")[0].starts_with("1:3: "));
}
