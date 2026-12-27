//! Data files, loops and conditions.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use hotfoil_compiler::{Library, Problem};

const HEAD: &str = "@data d from \"d.toml\"\n@page\n  title: T\n";

fn compile(files: &[(&str, &str)]) -> Result<String, Vec<Problem>> {
    let mut library = Library::default();
    library.add_page(files[0].0, files[0].1);
    for (path, source) in &files[1..] {
        library.add_file(path, source);
    }
    let site = library.finish()?;
    let (_, page) = site.pages().next().unwrap();
    page.map(|page| page.html)
}

/// The body of a page with `markup`, where `d` comes from `data`.
#[track_caller]
fn body(data: &str, markup: &str) -> String {
    let page = format!("{HEAD}{markup}");
    let html = compile(&[("page.foil", &page), ("d.toml", data)])
        .unwrap_or_else(|problems| panic!("{problems:#?}"));
    let start = html.find("<body>").unwrap() + "<body>".len();
    html[start..html.len() - "</body></html>".len()].to_owned()
}

/// Problems as `path:line:col: message | help`. Lines in the page count from
/// after `HEAD`.
fn problems(data: &str, markup: &str) -> Vec<String> {
    let page = format!("{HEAD}{markup}");
    let found = compile(&[("page.foil", &page), ("d.toml", data)]);
    let show = |p: Problem| {
        let (source, skip) = match p.path.as_str() {
            "page.foil" => (page.as_str(), 3),
            _ => (data, 0),
        };
        let at = p.diagnostic.span.line_col(source);
        let help = p
            .diagnostic
            .help
            .map_or(String::new(), |h| format!(" | {h}"));
        let line = i64::from(at.line) - skip;
        format!(
            "{}:{line}:{}: {}{help}",
            p.path, at.col, p.diagnostic.message
        )
    };
    found
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(show)
        .collect()
}

#[track_caller]
fn check(data: &str, markup: &str, expected: &str) {
    assert_eq!(
        problems(data, markup),
        [expected],
        "{markup:?} with {data:?}"
    );
}

#[test]
fn values_are_written_as_they_are_in_the_file() {
    let data = "[d]\ns = \"<a> & \\\"b\\\" {c} *d* \\\\\"\nn = 4.50\nbig = 1_000_000\nplus = +5\nday = 2026-12-23\ntime = 07:30:00\nzone = 2026-12-23T07:30:00-05:00\nmulti = \"\"\"\none\ntwo\"\"\"\n";
    for (field, expected) in [
        ("s", "&lt;a> &amp; \"b\" {c} *d* \\"),
        ("n", "4.50"),
        ("big", "1000000"),
        ("plus", "5"),
        ("day", "2026-12-23"),
        ("time", "07:30:00"),
        ("zone", "2026-12-23T07:30:00-05:00"),
        ("multi", "one\ntwo"),
    ] {
        assert_eq!(body(data, &format!("\"{{d.{field}}}\"")), expected);
    }
    assert_eq!(
        body(data, "p title={d.s} \"`{d.n}`\""),
        "<p title=\"&lt;a> &amp; &quot;b&quot; {c} *d* \\\"><code>4.50</code></p>"
    );
}

#[test]
fn loops_go_through_lists_in_order() {
    assert_eq!(
        body("d = [\"a\", \"b\"]", "@for x in d\n  i \"{x}\"\n  hr"),
        "<i>a</i><hr><i>b</i><hr>"
    );
    assert_eq!(body("d = []", "@for x in d\n  i \"{x.any.thing}\""), "");
    assert_eq!(
        body(
            "d = [{ n = 1, xs = [1, 2] }, { n = 2 }, { n = 3, xs = [3] }]",
            "@for a in d\n  @for b in a.xs\n    i \"{a.n}{b}\""
        ),
        "<i>11</i><i>12</i><i>33</i>"
    );
}

#[test]
fn conditions_ask_whether_there_is_something() {
    let data = "[d]\nyes = true\nno = false\ntext = \"x\"\nempty = \"\"\nzero = 0\nlist = [1]\nnone = []\ntable = {}\n";
    for (field, shown) in [
        ("yes", true),
        ("no", false),
        ("text", true),
        ("empty", false),
        ("zero", true),
        ("list", true),
        ("none", false),
        ("table", true),
    ] {
        let expected = if shown { "yes" } else { "no" };
        assert_eq!(
            body(data, &format!("@if d.{field}\n  \"yes\"\n@else\n  \"no\"")),
            expected,
            "{field}"
        );
    }
}

#[test]
fn an_item_can_lack_what_others_have() {
    let data = "d = [{ a = { b = 1 } }, {}, { a = {} }]";
    assert_eq!(
        body(
            data,
            "@for x in d\n  @if x.a.b\n    \"{x.a.b}\"\n  @else\n    \"-\""
        ),
        "1--"
    );
    check(
        data,
        "@for x in d\n  p \"{x.a.b}\"",
        "page.foil:2:6: `x.a.b` is missing in item 2 of `d` | add it to the data, or put this inside `@if x.a.b`",
    );
    // Inside another loop it is still about the item that lacks it.
    check(
        "d = [{ xs = [1] }, { n = 1, xs = [1] }]",
        "@for a in d\n  @for b in a.xs\n    p \"{b}{a.n}\"",
        "page.foil:3:11: `a.n` is missing in item 1 of `d` | add it to the data, or put this inside `@if a.n`",
    );
}

#[test]
fn bools_and_urls_from_data() {
    let data = "[d]\non = true\noff = false\nurl = \"/x?a&b\"\nbad = \"JavaScript:x\"\n";
    assert_eq!(
        body(data, "p hidden={d.on} inert={d.off}"),
        "<p hidden></p>"
    );
    assert_eq!(
        body(data, "a href={d.url} \"[x]({d.url})\""),
        "<a href=\"/x?a&amp;b\"><a href=\"/x?a&amp;b\">x</a></a>"
    );
    check(
        data,
        "a href={d.bad}",
        "page.foil:1:3: `javascript:` URLs are not allowed",
    );
}

#[test]
fn problems_with_names_and_fields() {
    let data = "[d]\nname = \"x\"\nn = 1\nxs = [1]\non = true\n[d.t]\na = 1\n";
    for (markup, expected) in [
        ("\"{e}\"", "1:2: unknown value `e` | did you mean `d`?"),
        (
            "\"{other}\"",
            "1:2: unknown value `other` | values come from `@data` and `@for`; for a literal brace, write `\\{`",
        ),
        (
            "\"{d.nmae}\"",
            "1:2: `d` has no field `nmae` | did you mean `name`?",
        ),
        (
            "\"{d.price}\"",
            "1:2: `d` has no field `price` | it has `n`, `name`, `on`, `t`, `xs`",
        ),
        (
            "\"{d.t.price}\"",
            "1:2: `d.t` has no field `price` | it has `a`",
        ),
        (
            "\"{d.name.x}\"",
            "1:2: `d.name` is a string, so it has no fields",
        ),
        ("\"{d.xs.x}\"", "1:2: `d.xs` is a list, so it has no fields"),
        (
            "\"{d.xs}\"",
            "1:2: `d.xs` is a list, which has no text | go through it with `@for item in d.xs`",
        ),
        (
            "\"{d.t}\"",
            "1:2: `d.t` is a table, which has no text | use one of its fields, such as `{d.t.a}`",
        ),
        (
            "\"{d.on}\"",
            "1:2: `d.on` is a bool, which has no text | use it as a whole attribute, such as `hidden={d.on}`, or in `@if d.on`",
        ),
        (
            "p title={d.t}",
            "1:9: `d.t` is a table, which has no text | use one of its fields, such as `{d.t.a}`",
        ),
        (
            "a href={d.n}",
            "1:8: `d.n` is a number, but this takes a url",
        ),
        (
            "@for x in d.name\n  p",
            "1:11: `d.name` is a string, but `@for` takes a list",
        ),
        (
            "@for x in  d.nope\n  p",
            "1:12: `d` has no field `nope` | it has `n`, `name`, `on`, `t`, `xs`",
        ),
        (
            "@if  d.xz\n  p",
            "1:6: `d` has no field `xz` | did you mean `xs`?",
        ),
        (
            "@for d in d.xs\n  p",
            "1:1: `d` is already the name of another value",
        ),
        (
            "@for x in d.xs\n  @for x in d.xs\n    p",
            "2:3: `x` is already the name of another value",
        ),
        (
            "@for x in d.xs\n  p\n\"{x}\"",
            "3:2: unknown value `x` | did you mean `d`?",
        ),
        (
            "br\n  @if d.on\n    p",
            "1:1: `br` cannot have content | HTML has no closing tag for it; put the content next to it",
        ),
    ] {
        check(data, markup, &format!("page.foil:{expected}"));
    }
}

#[test]
fn problems_with_items_of_different_kinds() {
    // No kind fits, so this is known before writing any page.
    check(
        "d = [[1], true]",
        "@for x in d\n  p \"{x}\"",
        "page.foil:2:6: `x` is a bool or list, which has no text | use it as a whole attribute, such as `hidden={x}`, or in `@if x`",
    );
    for (data, markup, expected) in [
        (
            "d = [1, true]",
            "@for x in d\n  p \"{x}\"",
            "2:6: `x` is a bool in item 2 of `d`, but this needs text",
        ),
        (
            "d = [[1], 1]",
            "@for x in d\n  @for y in x\n    p",
            "2:13: `x` is a number in item 2 of `d`, but this needs a list",
        ),
        (
            "d = [\"/\", {}]",
            "@for x in d\n  a href={x}",
            "2:10: `x` is a table in item 2 of `d`, but this needs text",
        ),
    ] {
        check(data, markup, &format!("page.foil:{expected}"));
    }
}

#[test]
fn passing_data_to_components() {
    let run = |data: &str, arg: &str| {
        let page = format!("@use \"c.foil\" as C\n{HEAD}@for x in d\n  C {arg}\n");
        let component = "@props\n  s: string = .\n  n: number = 0\n  b: bool = false\n  u: url = /\n\"{s}{n}{u}\"\n@if b\n  \"!\"";
        compile(&[
            ("page.foil", &page),
            ("c.foil", component),
            ("d.toml", data),
        ])
        .map(|html| {
            html.split("<body>")
                .nth(1)
                .unwrap()
                .replace("</body></html>", "")
        })
        .map_err(|problems| problems[0].diagnostic.message.clone())
    };
    let ok = |text: &str| Ok(text.to_owned());
    assert_eq!(run("d = [\"a\", 1.0]", "s={x}"), ok("a0/1.00/"));
    assert_eq!(run("d = [1, 2]", "n={x} b"), ok(".1/!.2/!"));
    assert_eq!(run("d = [true, false]", "b={x}"), ok(".0/!.0/"));
    assert_eq!(run("d = [\"/a\"]", "u={x} s=\"<{x}>\""), ok("&lt;/a>0/a"));
    let fails = |text: &str| Err(text.to_owned());
    assert_eq!(
        run("d = [\"a\"]", "n={x}"),
        fails("`x` is a string, but `n` takes a number")
    );
    assert_eq!(
        run("d = [{ a = 1 }]", "s={x}"),
        fails("`x` is a table, but `s` takes a string")
    );
    assert_eq!(
        run("d = [1, \"a\"]", "n={x}"),
        fails("`x` is a string in item 2 of `d`, but this needs a number")
    );
    assert_eq!(
        run("d = [true, \"a\"]", "b={x}"),
        fails("`x` is a string in item 2 of `d`, but this needs a bool")
    );
    assert_eq!(
        run("d = [{ a = 1 }, {}]", "s={x.a}"),
        fails("`x.a` is missing in item 2 of `d`")
    );
}

#[test]
fn components_can_have_data_and_slots_in_loops() {
    let page = format!("@use \"c.foil\" as C\n{HEAD}@for x in d\n  C\n    b \"{{x}}\"\n");
    let html = compile(&[
        ("page.foil", &page),
        (
            "c.foil",
            "@data e from \"e.toml\"\n@for x in e\n  i \"{x}\"\n  @slot\n",
        ),
        ("d.toml", "d = [1, 2]"),
        ("e.toml", "e = [8, 9]"),
    ])
    .unwrap();
    // The content keeps the page's `x`, not the component's.
    let expected = "<i>8</i><b>1</b><i>9</i><b>1</b><i>8</i><b>2</b><i>9</i><b>2</b>";
    assert!(html.contains(&format!("<body>{expected}</body>")), "{html}");
}

#[test]
fn problems_with_data_directives() {
    let fails = |page: &str, component: &str| -> Vec<String> {
        let files = [
            ("page.foil", page),
            ("c.foil", component),
            ("d.toml", "coffees = []\nother = 1"),
        ];
        let problems = compile(&files).err().unwrap_or_default();
        problems
            .into_iter()
            .map(|p| {
                let help = p
                    .diagnostic
                    .help
                    .map_or(String::new(), |h| format!(" | {h}"));
                format!("{}: {}{help}", p.path, p.diagnostic.message)
            })
            .collect()
    };
    let head = "@page\n  title: T\n";
    assert_eq!(
        fails(
            &format!("@data coffee from \"d.toml\"\n{head}\"{{coffee.x}}\""),
            "p"
        ),
        ["page.foil: `d.toml` has no `coffee` at its top level | did you mean `coffees`?"]
    );
    assert_eq!(
        fails(&format!("@data shops from \"d.toml\"\n{head}"), "p"),
        [
            "page.foil: `d.toml` has no `shops` at its top level | a list there starts each item with `[[shops]]`"
        ]
    );
    assert_eq!(
        fails(
            &format!("@data other from \"d.toml\"\n@data other from \"d.toml\"\n{head}"),
            "p"
        ),
        ["page.foil: `other` is already the name of other data"]
    );
    assert_eq!(
        fails(&format!("@data x from \"no.toml\"\n{head}\"{{x}}\""), "p"),
        ["page.foil: cannot read `no.toml`: it was not provided"]
    );
    assert_eq!(
        fails(
            head,
            "@props\n  other: string\n@data other from \"d.toml\"\np"
        ),
        ["c.foil: `other` is already the name of another value"]
    );
}

#[test]
fn problems_in_data_files() {
    // The rest of the page is not blamed for what could not be read.
    let markup = "\"{d.x}\"";
    for (data, expected) in [
        ("d = 1\nd = 2", "2:1: duplicate key"),
        (
            "[d]\nx = 0xff",
            "2:5: this kind of number cannot be shown on a page | write it with digits only, or as text in quotes",
        ),
        (
            "[d]\nx = 1e3",
            "2:5: this kind of number cannot be shown on a page | write it with digits only, or as text in quotes",
        ),
        (
            "[d]\nx = nan",
            "2:5: this kind of number cannot be shown on a page | write it with digits only, or as text in quotes",
        ),
    ] {
        check(data, markup, &format!("d.toml:{expected}"));
    }
    assert_eq!(problems("d = {", markup).len(), 1);
    let deep = format!("d = {}{}", "[".repeat(50_000), "]".repeat(50_000));
    assert_eq!(problems(&deep, "p").len(), 1);
    let large = format!("d = 1\n#{}", "x".repeat(4 << 20));
    check(&large, "p", "d.toml:1:1: data file is larger than 4 MiB");
}

/// Loops multiply, so they have to stop at the limit as well.
#[test]
fn loops_are_bounded() {
    let data = format!("d = [{}]", "1,".repeat(10_000));
    for inner in ["p", "@if d\n    @else\n      p"] {
        let mut markup = String::new();
        for depth in 0..4 {
            markup += &format!("{}@for x{depth} in d\n", "  ".repeat(depth));
        }
        for line in inner.lines() {
            markup += &format!(
                "{}{line}\n",
                "  ".repeat(if line.starts_with(' ') { 2 } else { 4 })
            );
        }
        let found = problems(&data, &markup);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("the page is larger than 64 MiB"),
            "{found:?}"
        );
    }
}

/// A large file whose items all differ must not take quadratic time.
#[test]
fn large_data_files() {
    let mut data = String::from("d = [\n");
    for i in 0..150_000 {
        data += &format!("{{ k{i} = {i} }},\n");
    }
    data += "]";
    assert_eq!(body(&data, "@for x in d\n  @if x.k7\n    \"{x.k7}\""), "7");
}

#[test]
fn values_in_a_style_attribute_stay_in_their_property() {
    for (value, found) in [
        ("1px;color:red", ";"),
        ("url('x')", "'"),
        ("a\\\"b", "\\\""),
        ("}", "}"),
        ("1/*", "/"),
        ("\\\\3b", "\\\\"),
    ] {
        let data = format!("d = \"{value}\"");
        let found = found.trim_start_matches('\\');
        let found = if found.is_empty() { "\\" } else { found };
        assert_eq!(
            problems(&data, "p style=\"width:{d}\""),
            [format!(
                "page.foil:1:16: `d` contains `{found}`, which could end this style"
            )]
        );
    }
    assert_eq!(
        body("d = \"rgb(1 2 3 / 50%)\"", "p style=\"--c:{d}\""),
        "<p style=\"--c:rgb(1 2 3 / 50%)\"></p>"
    );
    assert_eq!(
        body("d = \"a:b;c:d\"", "p style={d}"),
        "<p style=\"a:b;c:d\"></p>"
    );
}
