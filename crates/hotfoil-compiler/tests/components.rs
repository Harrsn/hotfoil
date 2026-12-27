//! Components: props, slots, scoped styles, and every problem they can cause.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use hotfoil_compiler::{Library, MAX_PAGE_BYTES, Problem};

/// Compiles the first file, a page, with the others as components.
fn compile(files: &[(&str, &str)]) -> Result<String, Vec<Problem>> {
    let mut library = Library::default();
    library.add_page(files[0].0, files[0].1);
    for (path, source) in &files[1..] {
        library.add_file(path, source);
    }
    let site = library.finish()?;
    let (path, page) = site.pages().next().unwrap();
    assert_eq!(path, files[0].0);
    page.map(|page| page.html)
}

const HEAD: &str = "@use \"c.foil\" as C\n@page\n  title: T\n";

/// The body of a page that has `markup` and can use the component `C`.
#[track_caller]
fn body(markup: &str, component: &str) -> String {
    let html = html(markup, component);
    let start = html.find("<body>").unwrap() + "<body>".len();
    html[start..html.len() - "</body></html>".len()].to_owned()
}

#[track_caller]
fn html(markup: &str, component: &str) -> String {
    let page = format!("{HEAD}{markup}");
    compile(&[("page.foil", &page), ("c.foil", component)]).unwrap_or_else(|problems| {
        panic!("{problems:#?}");
    })
}

/// Problems as `path:line:col: message | help`. Lines in the page count from
/// after `HEAD`.
fn problems(markup: &str, component: &str) -> Vec<String> {
    let page = format!("{HEAD}{markup}");
    list(&[("page.foil", &page), ("c.foil", component)], 3)
}

fn list(files: &[(&str, &str)], skip: u32) -> Vec<String> {
    let found = compile(files).err().unwrap_or_default();
    let show = |p: &Problem| {
        let source = files.iter().find(|f| f.0 == p.path).unwrap().1;
        let at = p.diagnostic.span.line_col(source);
        let line = at.line - if p.path == files[0].0 { skip } else { 0 };
        let help = p.diagnostic.help.as_ref();
        let help = help.map_or(String::new(), |h| format!(" | {h}"));
        assert!(p.report.starts_with(&format!("{}:{}:", p.path, at.line)));
        format!(
            "{}:{line}:{}: {}{help}",
            p.path, at.col, p.diagnostic.message
        )
    };
    found.iter().map(show).collect()
}

#[test]
fn props_of_every_type() {
    let component = "\
@props
  s: string
  u: url = /x?a=1&b
  n: number = 1.50
  b: bool = true
a href={u} title={s} data-n=\"{n}!\" hidden={b} \"{s} {n} `{s}` [{s}]({u})\"
";
    assert_eq!(
        body("C s=\"<\\\"&\"", component),
        "<a href=\"/x?a=1&amp;b\" title=\"&lt;&quot;&amp;\" data-n=\"1.50!\" hidden>\
         &lt;\"&amp; 1.50 <code>&lt;\"&amp;</code> <a href=\"/x?a=1&amp;b\">&lt;\"&amp;</a></a>"
    );
    assert_eq!(
        body("C s=a u=/ n=-2 b=false", component),
        "<a href=\"/\" title=\"a\" data-n=\"-2!\">a -2 <code>a</code> <a href=\"/\">a</a></a>"
    );
    assert!(body("C s=a b", component).contains(" hidden"));
}

#[test]
fn values_are_text_and_never_markup() {
    // Braces, stars and escapes in a value were text to the caller.
    assert_eq!(
        body(
            r#"C s="*a* \{s\} \\ [b](c)""#,
            "@props\n  s: string\np \"{s}\""
        ),
        "<p>*a* {s} \\ [b](c)</p>"
    );
}

#[test]
fn slots_keep_the_scope_they_were_written_in() {
    let page = format!("{HEAD}C t=page\n  i \"x\"\n");
    let html = compile(&[
        ("page.foil", &page),
        (
            "c.foil",
            "@use \"d.foil\" as D\n@props\n  t: string\nD t=\"inner of {t}\" \"{t}: \"\n  @slot\n",
        ),
        ("d.foil", "@props\n  t: string\nb \"{t}\"\n@slot\n"),
    ]);
    assert!(
        html.unwrap()
            .contains("<body><b>inner of page</b>page: <i>x</i></body>")
    );
}

#[test]
fn slot_fallback_shows_only_without_content() {
    let component = "@props\n  t: string = d\ndiv\n  @slot\n    p \"{t}\"\n";
    assert_eq!(body("C", component), "<div><p>d</p></div>");
    assert_eq!(body("C \"x\"", component), "<div>x</div>");
    assert_eq!(body("C\n  hr", component), "<div><hr></div>");
}

#[test]
fn only_the_classes_a_component_styles_are_its_own() {
    let component = "@props\n  k: string\n@style\n  .a\n    b: c\ni.a.b\nu class=\"a {k}\"\n";
    let html = html("p.a\nC k=z", component);
    let own = html
        .split("<style>.")
        .nth(1)
        .and_then(|css| css.split('{').next())
        .unwrap();
    assert!(own.starts_with("a-") && own.len() == 8, "{own}");
    assert!(html.contains(&format!(
        "<p class=\"a\"></p><i class=\"{own} b\"></i><u class=\"a z\"></u>"
    )));
}

#[test]
fn selectors_are_scoped_by_class() {
    let suffix = {
        let html = html("C", "@style\n  .x\n    b: c\np");
        html.split(".x").nth(1).unwrap()[..7].to_owned()
    };
    for (selector, expected) in [
        (".a", ".a~"),
        (".a.b-c > .d_1:hover", ".a~.b-c~ > .d_1~:hover"),
        ("a.a, .b *", "a.a~, .b~ *"),
        (":is(.a, .b) .c", ":is(.a~, .b~) .c~"),
        (
            ".a[href$=\".pdf\"][b=c\\].d]",
            ".a~[href$=\".pdf\"][b=c\\].d]",
        ),
        (".a:lang(\"x.y\") /* .z */", ".a~:lang(\"x.y\") /* .z */"),
        (".é, .sm\\:x", ".é~, .sm\\:x~"),
        (".a::before", ".a~::before"),
    ] {
        let html = html("C", &format!("@style\n  {selector}\n    b: c\np"));
        let expected = format!("<style>{}{{b:c}}</style>", expected.replace('~', &suffix));
        assert!(html.contains(&expected), "{selector}: {html}");
    }
    // Inside a rule, a selector is already limited to what the rule matches.
    let nested =
        "@style\n  @media print\n    .a\n      b\n        c: d\n      &.x .y\n        e: f\np";
    assert!(html("C", nested).contains(&format!(
        "@media print{{.a{suffix}{{b{{c:d}}&.x{suffix} .y{suffix}{{e:f}}}}}}"
    )));
    // At-rules other than `@scope` do not contain class selectors.
    let at_rules = "@style\n  @keyframes a.b\n    from\n      c: d\n    33.3%\n      c: e\n  @scope (.a)\n    .b\n      c: f\np";
    assert!(html("C", at_rules).contains(&format!(
        "@keyframes a.b{{from{{c:d}}33.3%{{c:e}}}}@scope (.a{suffix}){{.b{suffix}{{c:f}}}}"
    )));
}

#[test]
fn styles_come_once_before_those_that_use_them() {
    let page = "@use \"b.foil\" as B\n@use \"a.foil\" as A\n@page\n  title: T\n@theme\n  t: 1\n@style\n  p\n    x: y\nA\nA\nB\n";
    let html = compile(&[
        ("page.foil", page),
        ("a.foil", "@style\n  @layer a\n    .c\n      x: $t\np"),
        (
            "b.foil",
            "@use \"a.foil\" as A\n@style\n  @layer b\n    .c\n      x: y\nA\n",
        ),
    ])
    .unwrap();
    let at = |text: &str| {
        html.find(text)
            .unwrap_or_else(|| panic!("no {text}: {html}"))
    };
    assert!(at(":root{--t:1}") < at("@layer a{"));
    assert!(at("@layer a{") < at("@layer b{"));
    assert!(at("@layer b{") < at("}p{x:y}</style>"));
    assert_eq!(html.matches("@layer a{").count(), 1);
}

#[test]
fn problems_with_calls() {
    let component = "@props\n  title: string\n  n: number = 1\n  u: url = /\n  b: bool = false\np";
    for (call, expected) in [
        ("C", "1:1: `C` needs `title` | its type is `string`"),
        (
            "C title",
            "1:3: `title` needs a value | its type is `string`",
        ),
        (
            "C title=x titel=y",
            "1:11: `C` has no prop `titel` | did you mean `title`?",
        ),
        (
            "C title=x size=y",
            "1:11: `C` has no prop `size` | it has `title`, `n`, `u`, `b`",
        ),
        (
            "C title=x n=1e3",
            "1:11: `n` takes a number | write digits, with an optional `-` before and fraction after",
        ),
        (
            "C title=x b=yes",
            "1:11: `b` takes a bool | write `b` alone, or `b=true` or `b=false`",
        ),
        (
            "C title=x u=javascript:y",
            "1:11: `javascript:` URLs are not allowed",
        ),
        (
            "C title=x \"y\"",
            "1:1: `C` cannot have content | add `@slot` to `c.foil` where it should go",
        ),
        (
            "C title=\"{x}\"",
            "1:10: unknown value `x` | values come from `@data` and `@for`; for a literal brace, write `\\{`",
        ),
    ] {
        assert_eq!(problems(call, component), [format!("page.foil:{expected}")]);
    }
    assert_eq!(
        problems("C x=1", "p"),
        ["page.foil:1:3: `C` has no prop `x` | add `@props` to `c.foil`"]
    );
}

#[test]
fn unknown_components() {
    for (name, help) in [
        ("D", "did you mean `C`?"),
        ("Button", "for the HTML element, write `button`"),
        (
            "Gallery",
            "add `@use \"components/gallery.foil\" as Gallery`",
        ),
    ] {
        assert_eq!(
            problems(&format!("{name} x=1"), "p"),
            [format!(
                "page.foil:1:1: unknown component `{name}` | {help}"
            )]
        );
    }
}

#[test]
fn problems_with_values() {
    let props = "@props\n  title: string\n  on: bool\n  link: url\n";
    let used = "C title=x on link=/";
    for (line, expected) in [
        (
            "p \"{titel}\"",
            "5:4: unknown value `titel` | did you mean `title`?",
        ),
        (
            "p \"{other}\"",
            "5:4: unknown value `other` | values come from `@props`, `@data` and `@for`; for a literal brace, write `\\{`",
        ),
        (
            "p \"{on}\"",
            "5:4: `on` is a bool, which has no text | use it as a whole attribute, such as `hidden={on}`, or in `@if on`",
        ),
        (
            "p class=\"a {on}\"",
            "5:12: `on` is a bool, which has no text | use it as a whole attribute, such as `hidden={on}`, or in `@if on`",
        ),
        (
            "a href={title}",
            "5:8: `title` is a string, but this takes a url | declare it as `title: url`",
        ),
        (
            "p \"[a]({title})\"",
            "5:8: `title` is a string, but this takes a url | declare it as `title: url`",
        ),
        (
            "a href=\"javascript:{title}\"",
            "5:3: `javascript:` URLs are not allowed",
        ),
    ] {
        assert_eq!(
            problems(used, &format!("{props}{line}")),
            [format!("c.foil:{expected}")]
        );
    }
    // Passing a value on to another component.
    let page = format!("{HEAD}{used}");
    let inner = "@props\n  u: url = /\n  n: number = 1\n  b: bool = false\n  s: string = a\np";
    for (arg, expected) in [
        ("u={title}", "6:5: `title` is a string, but `u` takes a url"),
        (
            "n={title}",
            "6:5: `title` is a string, but `n` takes a number",
        ),
        ("b={link}", "6:5: `link` is a url, but `b` takes a bool"),
        ("s={on}", "6:5: `on` is a bool, but `s` takes a string"),
    ] {
        let component = format!("@use \"d.foil\" as D\n{props}D {arg}");
        assert_eq!(
            list(
                &[
                    ("page.foil", &page),
                    ("c.foil", &component),
                    ("d.foil", inner)
                ],
                3
            ),
            [format!("c.foil:{expected}")]
        );
    }
    for good in [
        "u={link}",
        "s={link}",
        "b={on}",
        "s=\"{title}\"",
        "u=\"/{title}\"",
    ] {
        let component = format!("@use \"d.foil\" as D\n{props}D {good}");
        let files = [
            ("page.foil", page.as_str()),
            ("c.foil", &component),
            ("d.foil", inner),
        ];
        assert_eq!(list(&files, 3), [""; 0], "{good}");
    }
}

#[test]
fn problems_with_props() {
    for (entry, expected) in [
        (
            "a: number = x",
            "2:13: `a` takes a number | write digits, with an optional `-` before and fraction after",
        ),
        (
            "a: bool = 1",
            "2:11: `a` takes a bool | write `a` alone, or `a=true` or `a=false`",
        ),
        (
            "a: url = javascript:x",
            "2:10: `javascript:` URLs are not allowed",
        ),
        (
            "a: string = \"{b}\"",
            "2:13: a default cannot contain `{…}`",
        ),
        (
            "a: string = x\n  a: url = /",
            "3:3: `a` is already declared",
        ),
    ] {
        assert_eq!(
            problems("p", &format!("@props\n  {entry}\np")),
            [format!("c.foil:{expected}")]
        );
    }
    let many: String = (0..101).map(|i| format!("  a{i}: bool = true\n")).collect();
    assert_eq!(
        problems("C", &format!("@props\n{many}p")),
        ["c.foil:102:3: a component can have at most 100 props"]
    );
}

#[test]
fn directives_belong_to_one_kind_of_file() {
    let component = "it is for components, which other files include with `@use`";
    let page = "it belongs in the pages that use the component";
    assert_eq!(
        problems(
            "@props\n  a: string\n@slot",
            "@page\n  title: x\n@theme\n  a: b"
        ),
        [
            format!("page.foil:1:1: a page cannot have `@props` | {component}"),
            format!("page.foil:3:1: a page cannot have `@slot` | {component}"),
            format!("c.foil:1:1: a component cannot have `@page` | {page}"),
        ]
    );
}

#[test]
fn problems_with_uses() {
    let mut library = Library::default();
    library.add_page("a.foil", "@use \"b.foil\" as B\n@use \"c.foil\" as C\n@use \"x.foil\" as B\n@use \"b.foil\" as D\n@page\n  title: x\nB\nC");
    library.add_page("b.foil", "@page\n  title: x");
    assert_eq!(library.missing(), ["c.foil", "x.foil"]);
    library.add_unreadable("c.foil", "it is on fire".into());
    library.add_file("x.foil", "p");
    assert_eq!(library.missing(), [""; 0]);
    let found: Vec<_> = library
        .finish()
        .err()
        .unwrap()
        .into_iter()
        .map(|p| (p.diagnostic.span.start, p.diagnostic.message))
        .collect();
    assert_eq!(
        found,
        [
            (0, "`b.foil` is a page".to_owned()),
            (19, "cannot read `c.foil`: it is on fire".to_owned()),
            (
                38,
                "`B` is already the name of another component".to_owned()
            ),
            (57, "`b.foil` is a page".to_owned()),
        ]
    );
}

#[test]
fn components_cannot_contain_themselves() {
    assert_eq!(
        problems("C", "@use \"c.foil\" as C\nC"),
        ["c.foil:1:1: `c.foil` would end up inside itself"]
    );
    let page = format!("{HEAD}C");
    assert_eq!(
        list(
            &[
                ("page.foil", &page),
                ("c.foil", "@use \"d.foil\" as D\nD"),
                ("d.foil", "@use \"e.foil\" as E\nE"),
                ("e.foil", "p\n@use \"d.foil\" as D\nD"),
            ],
            3
        ),
        ["e.foil:2:1: `d.foil` would end up inside itself"]
    );
}

#[test]
fn problems_with_component_styles() {
    let help = "otherwise it reaches the rest of the page; write `.card a`, not `a`";
    let message = "a component's selector needs a class outside any brackets";
    for (selector, at) in [
        ("a", "2:3"),
        (".a, b , .c", "2:7"),
        (":not(.a)", "2:3"),
        ("[a=\".b\"]", "2:3"),
        (":root", "2:3"),
        (".a,", "2:6"),
    ] {
        assert_eq!(
            problems("C", &format!("@style\n  {selector}\n    b: c\np")),
            [format!("c.foil:{at}: {message} | {help}")],
            "{selector}"
        );
    }
    assert_eq!(
        problems("@theme\n  a: b\nC", "@style\n  .a\n    b: $x\np"),
        [
            "c.foil:3:8: `page.foil` has no `@theme` that defines `x` | add `x: …` to the page or to one component that it uses"
        ]
    );
}

#[test]
fn values_cannot_make_a_javascript_url() {
    let component = "@props\n  a: string\n  b: string\na href=\"{a}{b}\"";
    assert_eq!(
        problems("C a=\" java\" b=\"Script:x\"", component),
        ["c.foil:4:3: `javascript:` URLs are not allowed"]
    );
    let link = "@props\n  a: string\np \"x [y](java{a})\"";
    assert_eq!(
        problems("C a=script:x", link),
        ["c.foil:3:6: `javascript:` URLs are not allowed"]
    );
    // Passed on as a url.
    let page = format!("{HEAD}C a=script:x");
    assert_eq!(
        list(
            &[
                ("page.foil", &page),
                (
                    "c.foil",
                    "@use \"d.foil\" as D\n@props\n  a: string\nD u=\"java{a}\""
                ),
                ("d.foil", "@props\n  u: url\nimg src={u}"),
            ],
            3
        ),
        ["d.foil:3:5: `javascript:` URLs are not allowed"]
    );
    assert_eq!(problems("C a=/java b=script:x", component), [""; 0]);
}

#[test]
fn an_unreadable_component_does_not_blame_its_callers() {
    assert_eq!(
        problems("C title=x \"y\"", "@props\n  title string\n!").len(),
        2
    );
}

/// Sources that expand exponentially have to stop at the limits.
#[test]
fn expansion_is_bounded() {
    let chain = |length: usize, body: &dyn Fn(usize) -> String, last: &str| -> Vec<String> {
        let mut files: Vec<_> = (1..length)
            .map(|i| format!("@use \"{}.foil\" as N\n{}", i + 1, body(i)))
            .collect();
        files.push(last.to_owned());
        files
    };
    let run = |first: &str, sources: &[String]| {
        let page = format!("@use \"1.foil\" as N\n@page\n  title: T\n{first}");
        let names: Vec<_> = (1..=sources.len()).map(|i| format!("{i}.foil")).collect();
        let mut files = vec![("page.foil", page.as_str())];
        files.extend(
            names
                .iter()
                .map(String::as_str)
                .zip(sources.iter().map(String::as_str)),
        );
        compile(&files).map_err(|problems| problems[0].diagnostic.message.clone())
    };
    let size = format!(
        "the page is larger than {} MiB once components and loops are filled in",
        MAX_PAGE_BYTES >> 20
    );
    // Twice as many calls at each level, with output and without any.
    for last in ["p \"x\"", ""] {
        let sources = chain(60, &|_| "N\nN".into(), last);
        assert_eq!(run("N", &sources), Err(size.clone()));
    }
    // Text that doubles at each level, even if it is never written.
    let props = "@props\n  t: string\n";
    for last in ["p", "p \"{t}\""] {
        let sources = chain(
            60,
            &|_| format!("{props}N t=\"{{t}}{{t}}\""),
            &format!("{props}{last}"),
        );
        assert_eq!(run("N t=x", &sources), Err(size.clone()));
    }
    // Nesting that no single file shows.
    let sources = chain(200, &|_| "b\n  N".into(), "p");
    assert_eq!(
        run("N", &sources),
        Err("elements nest more than 256 deep once components and loops are filled in".into())
    );
    let sources = chain(20_000, &|_| "N".into(), "p");
    assert!(run("N", &sources).is_err());
    assert!(run("N", &chain(100, &|_| "b\n  N".into(), "p")).is_ok());
}

#[test]
fn a_component_can_bring_the_theme() {
    let run = |page: &str, c: &str, d: &str| {
        let page = format!("{HEAD}{page}C");
        list(&[("page.foil", &page), ("c.foil", c), ("d.foil", d)], 3)
    };
    let theme = "@use \"d.foil\" as D\n@theme\n  ink: red\n  gap: 1px\nD";
    let uses = "@style\n  .a\n    color: $ink\np.a";
    assert_eq!(run("", theme, uses), [""; 0]);
    assert_eq!(
        run("", theme, &format!("@theme\n  a: b\n{uses}")),
        [
            "c.foil:2:1: `page.foil` uses `d.foil` as well, which has a `@theme` too | keep the theme in one component, such as the layout"
        ]
    );
    // The page's own values win, and each name is written once.
    let html = html(
        "@theme\n  ink: blue\n  own: 1\nC",
        "@theme\n  ink: red\n  gap: 1px\np",
    );
    assert!(
        html.contains("<style>:root{--gap:1px;--ink:blue;--own:1}</style>"),
        "{html}"
    );
}

#[test]
fn global_styles_are_not_scoped_and_come_first() {
    let html = html(
        "@style\n  p\n    a: b\n@style global\n  i\n    c: d\nC",
        "@style\n  .x\n    e: f\n@style global\n  body, .y\n    g: h\np.x.y",
    );
    let style = html.split("<style>").nth(1).unwrap();
    assert!(style.starts_with("body, .y{g:h}i{c:d}.x-"), "{style}");
    assert!(style.contains("{e:f}p{a:b}</style>"));
    assert!(html.contains(" y\"></p>"));
}

#[test]
fn head_of_a_component_uses_the_values_of_each_call() {
    let component = "\
@props
  n: number

@head
  meta name=n content={n}
i
";
    let html = html(
        "@head\n  meta name=n content=0\nC n=2\nC n=1\nC n=2",
        component,
    );
    assert!(
        html.contains(
            "</title><meta name=\"n\" content=\"0\"><meta name=\"n\" content=\"2\">\
             <meta name=\"n\" content=\"1\"></head><body><i></i><i></i><i></i></body>"
        ),
        "{html}"
    );
    for (line, what) in [("C", "`C`"), ("@slot", "`@slot`")] {
        let component = format!("@use \"d.foil\" as C\n@head\n  {line}\ni");
        let page = format!("{HEAD}C");
        let files = [
            ("page.foil", page.as_str()),
            ("c.foil", &component),
            ("d.foil", "i"),
        ];
        assert_eq!(
            list(&files, 3),
            [format!(
                "c.foil:3:3: {what} cannot be in `@head` | \
                 it holds only `meta` and `link`, and `@if` and `@for` around them"
            )]
        );
    }
}

#[test]
fn head_counts_toward_the_size_of_a_page() {
    let long = "x".repeat(1024 * 1024);
    let calls: String = (0..70).map(|i| format!("C n={i}\n")).collect();
    let component = format!("@props\n  n: number\n@head\n  meta name={{n}} content={long}\n");
    let found = problems(&calls, &component);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("larger than 64 MiB"), "{found:?}");
}
