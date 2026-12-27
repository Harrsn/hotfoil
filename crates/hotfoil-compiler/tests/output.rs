//! Output rules that the golden files do not reach, and every diagnostic that
//! comes from the compiler rather than the parser.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use hotfoil_compiler::compile;
use hotfoil_syntax::Diagnostic;

const PAGE: &str = "@page\n  title: T\n";

#[track_caller]
fn html(source: &str) -> String {
    let source = format!("{PAGE}{source}");
    match compile(&source) {
        Ok(page) => page.html,
        Err(problems) => panic!("{problems:?} in {source:?}"),
    }
}

#[track_caller]
fn body(source: &str) -> String {
    let html = html(source);
    let start = html.find("<body>").unwrap() + "<body>".len();
    html[start..html.len() - "</body></html>".len()].to_owned()
}

/// The contents of `<style>`, or `None` if there is no such element.
#[track_caller]
fn style(source: &str) -> Option<String> {
    let html = html(source);
    let start = html.find("<style>")? + "<style>".len();
    Some(html[start..html.find("</style>").unwrap()].to_owned())
}

/// Problems as `line:col: message | help`. Lines count from after `PAGE`.
fn problems(source: &str) -> Vec<String> {
    let full = format!("{PAGE}{source}");
    let show = |d: &Diagnostic| {
        let at = d.span.line_col(&full);
        let help = d.help.as_ref().map_or(String::new(), |h| format!(" | {h}"));
        format!("{}:{}: {}{help}", at.line - 2, at.col, d.message)
    };
    compile(&full)
        .err()
        .unwrap_or_default()
        .iter()
        .map(show)
        .collect()
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        assert_eq!(problems(source), [*expected], "source: {source:?}");
    }
}

#[test]
fn id_and_class_come_first_however_they_are_written() {
    assert_eq!(
        body("p title=t class=\"a b\" lang=fr id=x"),
        "<p id=\"x\" class=\"a b\" title=\"t\" lang=\"fr\"></p>"
    );
    assert_eq!(
        body("p.a.b hidden id=x"),
        "<p id=\"x\" class=\"a b\" hidden></p>"
    );
    assert_eq!(
        body("p#x title=\"\" Class=a"),
        "<p id=\"x\" Class=\"a\" title=\"\"></p>"
    );
}

#[test]
fn void_and_empty_elements() {
    assert_eq!(body("br\nhr.x\nbr \"\""), "<br><hr class=\"x\"><br>");
    assert_eq!(body("p\nmy-tag"), "<p></p><my-tag></my-tag>");
}

#[test]
fn text_and_attributes_escape_for_their_context() {
    assert_eq!(
        body(r#"p title="<&\"'>" "<script>&amp;\"'""#),
        r#"<p title="&lt;&amp;&quot;'>">&lt;script>&amp;amp;"'</p>"#
    );
    assert_eq!(
        body(r#""[x](/?a='<&>)""#),
        r#"<a href="/?a='&lt;&amp;>">x</a>"#
    );
    let page =
        compile("@page\n  title: </title><b>\n  lang: \"><b>\n  description: \"><b>\n").unwrap();
    assert!(
        page.html
            .starts_with("<!doctype html><html lang=\"&quot;>&lt;b>\">")
    );
    assert!(page.html.contains("<title>&lt;/title>&lt;b></title>"));
    assert!(page.html.contains("content=\"&quot;>&lt;b>\">"));
}

#[test]
fn inline_forms_nest() {
    assert_eq!(
        body(r#"p "***a*** [*b* `c`](/d)""#),
        "<p><strong><em>a</em></strong> <a href=\"/d\"><em>b</em> <code>c</code></a></p>"
    );
}

#[test]
fn style_element_exists_only_if_there_is_css() {
    assert_eq!(style("p"), None);
    assert_eq!(style("@theme\n@style"), None);
    assert_eq!(
        style("@theme\n  a: 1px\n  b: 2px").as_deref(),
        Some(":root{--a:1px;--b:2px}")
    );
    assert_eq!(
        style("@style\n  a\n    b: c\n@style\n  d\n    e: f").as_deref(),
        Some("a{b:c}d{e:f}")
    );
}

#[test]
fn semicolons_only_follow_declarations() {
    assert_eq!(
        style("@style\n  a\n    b: c\n    &:hover\n      d: e\n    f: g\n    h: i").as_deref(),
        Some("a{b:c;&:hover{d:e}f:g;h:i}")
    );
}

#[test]
fn theme_names_in_values() {
    let css = |value: &str| {
        style(&format!(
            "@style\n  a\n    b: {value}\n@theme\n  x: 1\n  x-y: 2"
        ))
        .map(|css| {
            css.trim_start_matches(":root{--x:1;--x-y:2}a{b:")
                .trim_end_matches('}')
                .to_owned()
        })
    };
    assert_eq!(css("$x").as_deref(), Some("var(--x)"));
    assert_eq!(
        css("calc($x + $x-y*2)").as_deref(),
        Some("calc(var(--x) + var(--x-y)*2)")
    );
    // Browsers do not resolve `var()` in strings, so `$` is ordinary there.
    assert_eq!(
        css(r#""$x \"$x" $x '$x'"#).as_deref(),
        Some(r#""$x \"$x" var(--x) '$x'"#)
    );
    assert_eq!(
        css("1 /* don't $z */ $x").as_deref(),
        Some("1 /* don't $z */ var(--x)")
    );
    assert_eq!(
        style("@style\n  a[href$=\".pdf\"]\n    b: c").as_deref(),
        Some("a[href$=\".pdf\"]{b:c}")
    );
}

#[test]
fn elements_that_cannot_be_used() {
    let document = "the compiler writes the document around your elements";
    let meta = "set `title` and `description` in `@page`, and put others in `@head`";
    for (tag, help) in [
        ("html", document),
        ("head", document),
        ("body", document),
        ("base", document),
        ("title", "set `title` in `@page`"),
        ("meta", meta),
        ("style", "use `@style`"),
        ("script", "scripts are not supported yet"),
    ] {
        assert_eq!(
            problems(&format!("main\n  {tag}")),
            [format!(
                "2:3: `{tag}` cannot be used as an element | {help}"
            )]
        );
    }
}

/// What `@head` with `source` below it adds to a page.
#[track_caller]
fn head(source: &str) -> String {
    let html = html(source);
    let start = html.find("</title>").unwrap() + "</title>".len();
    html[start..html.find("</head>").unwrap()].to_owned()
}

#[test]
fn text_without_quotes_is_not_lost() {
    let help = |word: &str| {
        format!("put text in double quotes; for an attribute without a value, write `{word}=\"\"`")
    };
    check(&[
        (
            "p hello there",
            &format!("1:3: `hello` is not a flag | {}", help("hello")),
        ),
        (
            "a.b href=/x more",
            &format!("1:13: `more` is not a flag | {}", help("more")),
        ),
        (
            "a href",
            &format!("1:3: `href` is not a flag | {}", help("href")),
        ),
    ]);
    for source in [
        "input disabled required",
        "video controls muted",
        "img src=/a width=1 height=1 alt",
        "p data-x aria-busy",
        "my-tag open sesame",
    ] {
        assert_eq!(problems(source), [""; 0], "{source}");
    }
}

#[test]
fn attributes_that_would_run_scripts() {
    let html = "write the document as a page of its own, and use `src`";
    let script = "scripts are not supported yet";
    check(&[
        (
            "main\n  button.a onclick=\"x()\" \"b\"",
            &format!("2:12: `onclick` cannot be used | {script}"),
        ),
        (
            "p OnLoad=x",
            &format!("1:3: `OnLoad` cannot be used | {script}"),
        ),
        (
            "p onclick",
            &format!("1:3: `onclick` cannot be used | {script}"),
        ),
        (
            "x-a onfoo=x",
            &format!("1:5: `onfoo` cannot be used | {script}"),
        ),
        (
            "iframe srcdoc=x",
            &format!("1:8: `srcdoc` cannot be used | {html}"),
        ),
    ]);
    for source in [
        "p on=x",
        "p on-x=1",
        "p data-onclick=1",
        "p content=onclick",
    ] {
        assert_eq!(problems(source), [""; 0]);
    }
}

#[test]
fn head_tags_come_before_styles_and_only_once() {
    assert_eq!(head("p"), "");
    assert_eq!(head("@head\np"), "");
    let source = "\
@style
  p
    margin: 0

@head
  link rel=icon href=/i.svg
  meta name=robots content=\"a < b & \\\"c\\\"\"
  link rel=icon href=/i.svg
p";
    assert_eq!(
        head(source),
        "<link rel=\"icon\" href=\"/i.svg\">\
         <meta name=\"robots\" content=\"a &lt; b &amp; &quot;c&quot;\">\
         <style>p{margin:0}</style>"
    );
}

#[test]
fn head_problems() {
    let only = "it holds only `meta` and `link`, and `@if` and `@for` around them";
    let meta = "for example `meta property=og:type content=website`";
    let link = "for example `link rel=icon href=/favicon.svg`";
    let headers = "set headers and redirects in the configuration of the server";
    let cases = [
        ("p \"x\"", format!("2:3: `p` cannot be in `@head` | {only}")),
        ("title \"x\"", format!("2:3: `title` cannot be in `@head` | {only}")),
        ("script src=/x.js", format!("2:3: `script` cannot be in `@head` | {only}")),
        ("\"x\"", format!("2:4: text cannot be in `@head` | {only}")),
        ("link", format!("2:3: `link` needs `rel` | {link}")),
        ("link rel=icon", format!("2:3: `link` needs `href` | {link}")),
        ("link rel=icon href", format!("2:3: `link` needs `href` | {link}")),
        ("meta content=x", format!("2:3: `meta` needs `name` or `property` | {meta}")),
        ("meta name=robots", format!("2:3: `meta` needs `content` | {meta}")),
        (
            "meta charset=latin1",
            "2:8: `charset` cannot be set | every page is UTF-8, and says so".to_owned(),
        ),
        (
            "meta http-equiv=refresh content=\"0;url=/x\"",
            format!("2:8: `http-equiv` cannot be set | {headers}"),
        ),
        (
            "meta name=Description content=x",
            "2:8: `Description` is already there | set `description` in `@page`, or at the top of a Markdown page".to_owned(),
        ),
        (
            "meta name=viewport content=x",
            "2:8: `viewport` is already there | the compiler writes one that fits every screen".to_owned(),
        ),
        (
            "link rel=x href=\"javascript:x\"",
            "2:14: `javascript:` URLs are not allowed".to_owned(),
        ),
        (
            "meta name=a content=b \"x\"",
            "2:3: `meta` cannot have content | HTML has no closing tag for it; put the content next to it".to_owned(),
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(problems(&format!("@head\n  {line}")), [expected], "{line}");
    }
    check(&[("@head\n@head", "2:1: a file can have only one `@head`")]);
}

#[test]
fn void_elements_with_content() {
    let help = "HTML has no closing tag for it; put the content next to it";
    for tag in [
        "area", "br", "col", "embed", "hr", "img", "input", "link", "source", "track", "wbr",
    ] {
        let expected = format!("1:1: `{tag}` cannot have content | {help}");
        assert_eq!(problems(&format!("{tag} \"x\"")), [expected.as_str()]);
        assert_eq!(problems(&format!("{tag}\n  p")), [expected.as_str()]);
    }
}

#[test]
fn javascript_urls() {
    let message = "`javascript:` URLs are not allowed";
    for (source, at) in [
        ("a href=javascript:x", "1:3"),
        ("a HREF=JavaScript:x", "1:3"),
        ("img src=\" javascript:x\"", "1:5"),
        ("img src=\"java\tscript:x\"", "1:5"),
        ("form action=\"\u{1}javascript:\"", "1:6"),
        ("button formaction=javascript:x", "1:8"),
        ("p \"a [b](javascript:x)\"", "1:6"),
        ("object data=javascript:x", "1:8"),
    ] {
        assert_eq!(problems(source), [format!("{at}: {message}")]);
    }
    // Other attributes, and URLs that only look similar, are fine.
    for source in [
        "p title=javascript:x",
        "a href=/javascript:x",
        "a href=javascript",
        "a href=\"\"",
    ] {
        assert_eq!(problems(source), [""; 0]);
    }
}

#[test]
fn theme_name_problems() {
    let undefined = "`@theme` does not define `x` | add `x: …` to `@theme`";
    let literal =
        "expected a theme name after `$` | for a literal `$`, put the text in a CSS string";
    let place =
        "works only in values | browsers do not read custom properties in selectors or at-rules";
    check(&[
        ("@style\n  a\n    b: 1px $x", &format!("3:12: {undefined}")),
        ("@style\n  a\n    b: é $", &format!("3:10: {literal}")),
        (
            "@style\n  @media (width > $x)\n    a\n      b: c",
            &format!("2:19: `$x` {place}"),
        ),
        (
            "@theme\n  a: 1px\n  b:  $a",
            "3:7: `$a` cannot be used inside `@theme` | write `var(--a)`",
        ),
    ]);
}

#[test]
fn a_page_directive_is_required() {
    for source in ["", "p", "\n\n// nothing"] {
        let problems = compile(source).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].message, "the file has no `@page`");
        assert_eq!((problems[0].span.start, problems[0].span.end), (0, 0));
        assert_eq!(
            problems[0].help.as_deref(),
            Some("add `@page` with `title: …` indented below it")
        );
    }
}

#[test]
fn unreadable_lines_do_not_make_things_look_missing() {
    let problems = compile("@pgae\n  title: x\n").unwrap_err();
    assert_eq!(problems.len(), 1);
    assert_eq!(
        self::problems("@theme\n  x\n@style\n  a\n    b: $x"),
        ["2:3: expected `name: value`"]
    );
}

#[test]
fn problems_from_both_stages_are_in_source_order_and_limited() {
    let found = problems("br \"x\"\nmian\nhr \"x\"\np \"}\"");
    let lines: Vec<_> = found.iter().map(|p| &p[..2]).collect();
    assert_eq!(lines, ["1:", "2:", "3:", "4:"]);

    let found = problems(&"script\n".repeat(500));
    assert_eq!(found.len(), 101);
    assert_eq!(found[100], "101:1: too many errors, stopped after 100");
}
