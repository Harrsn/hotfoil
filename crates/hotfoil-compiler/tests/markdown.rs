//! Markdown files, Markdown pages, and listings.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use hotfoil_compiler::{Library, Problem};

const FRONT: &str = "+++\ntitle = \"T\"\n+++\n";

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

/// The HTML of a Markdown page without a layout.
#[track_caller]
fn body(markdown: &str) -> String {
    let source = format!("{FRONT}{markdown}");
    let html = compile(&[("pages/x.md", &source)]).unwrap_or_else(|p| panic!("{p:#?}"));
    let start = html.find("<body>").unwrap() + "<body>".len();
    html[start..html.len() - "</body></html>".len()].to_owned()
}

fn list(files: &[(&str, &str)]) -> Vec<String> {
    let show = |p: Problem| {
        let source = files.iter().find(|f| f.0 == p.path).unwrap().1;
        let at = p.diagnostic.span.line_col(source);
        let help = p
            .diagnostic
            .help
            .map_or(String::new(), |h| format!(" | {h}"));
        format!(
            "{}:{}:{}: {}{help}",
            p.path, at.line, at.col, p.diagnostic.message
        )
    };
    compile(files)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(show)
        .collect()
}

#[test]
fn raw_html_is_text() {
    assert_eq!(body("a <b>c</b>"), "<p>a &lt;b>c&lt;/b></p>");
    assert_eq!(body("<div>\nx\n</div>"), "<p>&lt;div>\nx\n&lt;/div></p>");
    assert_eq!(body("<!-- x -->\n\ny <!-- z -->"), "<p>y </p>");
}

#[test]
fn headings_get_unique_ids() {
    assert_eq!(
        body("# A b!\n# A b\n# a-b-2\n# A b\n# ?\n# Ünï `code`"),
        "<h1 id=\"a-b\">A b!</h1><h1 id=\"a-b-2\">A b</h1><h1 id=\"a-b-2-2\">a-b-2</h1>\
         <h1 id=\"a-b-3\">A b</h1><h1 id=\"section\">?</h1><h1 id=\"ünï-code\">Ünï <code>code</code></h1>"
    );
}

#[test]
fn links_and_images() {
    assert_eq!(
        body("<a@b.co> ![x `y` [z](/w)](/i.png \"T\")"),
        "<p><a href=\"mailto:a@b.co\">a@b.co</a> <img src=\"/i.png\" title=\"T\" alt=\"x y z\"></p>"
    );
    for url in ["javascript:x", "JAVA&#115;cript:x", "<java\tscript:x>"] {
        let source = format!("{FRONT}a [b]({url})");
        assert_eq!(
            list(&[("pages/x.md", &source)]),
            ["pages/x.md:4:3: `javascript:` URLs are not allowed"],
            "{url}"
        );
    }
}

#[test]
fn front_matter_problems() {
    let layout = "components/post.foil";
    let component = "@props\n  title: string\n  views: number\n  summary: string = none\n@slot\n";
    let title = "start the file with `+++`, then `title = \"…\"`, then `+++`";
    for (front, expected) in [
        ("", format!("1:1: the page has no `title` | {title}")),
        ("+++\n+++\n", format!("1:1: the page has no `title` | {title}")),
        (
            "+++\ntitle = \"x\"\n",
            "1:1: front matter is not closed | end it with a line that has only `+++`".into(),
        ),
        ("+++\ntitle = 1\n+++", "2:1: `title` has to be text | put it in quotes".into()),
        ("+++\ntitle = \"x\"\nlang = \"\"\n+++", "3:1: `lang` has to be text | put it in quotes".into()),
        ("+++\ntitle = \"x\"\ntitle = \"y\"\n+++", "3:1: duplicate key".into()),
        (
            "+++\ntitle = \"x\"\nn = 1e3\n+++",
            "3:5: this kind of number cannot be shown on a page | write it with digits only, or as text in quotes".into(),
        ),
        (
            "+++\ntitle = \"x\"\nlayout = \"../x.foil\"\n+++",
            "3:1: invalid component path | name a component from the site directory, such as `layout = \"components/post.foil\"`".into(),
        ),
        (
            "+++\ntitle = \"x\"\nlayout = \"no.foil\"\n+++",
            "3:1: cannot read `no.foil`: it was not provided".into(),
        ),
        (
            "+++\ntitle = \"x\"\nlayout = \"LAYOUT\"\n+++",
            format!("3:1: `{layout}` needs `views` | its type is `number`"),
        ),
        (
            "+++\ntitle = \"x\"\nviews = \"9\"\nlayout = \"LAYOUT\"\n+++",
            format!("3:1: `views` is a string, but `{layout}` takes a number"),
        ),
        (
            "+++\ntitle = \"x\"\nviews = 9\nsumary = \"9\"\nlayout = \"LAYOUT\"\n+++",
            format!("4:1: `{layout}` has no prop `sumary` | did you mean `summary`?"),
        ),
    ] {
        let source = front.replace("LAYOUT", layout);
        assert_eq!(
            list(&[("pages/x.md", &source), (layout, component)]),
            [format!("pages/x.md:{expected}")],
            "{front}"
        );
    }
    let source = format!("+++\ntitle = \"x\"\nlayout = \"{layout}\"\n+++");
    assert_eq!(
        list(&[("pages/x.md", &source), (layout, "p")]),
        [format!(
            "pages/x.md:3:1: `{layout}` has no `@slot` | the text of the page goes there"
        )]
    );
    let source = format!("+++\ntitle = \"x\"\nu = \"javascript:x\"\nlayout = \"{layout}\"\n+++");
    assert_eq!(
        list(&[("pages/x.md", &source), (layout, "@props\n  u: url\n@slot")]),
        ["pages/x.md:3:1: `javascript:` URLs are not allowed"]
    );
}

#[test]
fn windows_files_work() {
    let source = "\u{feff}+++\r\ntitle = \"T\"\r\n+++\r\n# a\r\n\r\nb\r\n";
    let html = compile(&[("pages/x.md", source)]).unwrap();
    assert!(html.contains("<title>T</title>"));
    assert!(html.contains("<body><h1 id=\"a\">a</h1><p>b</p></body>"));
}

#[test]
fn markdown_inside_a_page() {
    let page = "@page\n  title: T\nmain\n  @markdown \"text/a.md\"\n  @markdown \"text/b.md\"\n";
    let html = compile(&[
        ("index.foil", page),
        ("text/a.md", "# A {x}"),
        // Front matter is allowed and not shown.
        ("text/b.md", "+++\na = 1\n+++\nb"),
    ])
    .unwrap();
    assert!(html.contains("<main><h1 id=\"a-x\">A {x}</h1><p>b</p></main>"));
    assert_eq!(
        list(&[("index.foil", page), ("text/a.md", "a")]),
        ["index.foil:5:3: cannot read `text/b.md`: it was not provided"]
    );
}

#[test]
fn listings() {
    let mut library = Library::default();
    library.add_page(
        "index.foil",
        "@pages posts from \"pages/blog\"\n@page\n  title: T\n@for p in posts\n  a href={p.url} \"{p.title}\"\n  @if p.tags\n    @for t in p.tags\n      i \"{t}\"\n",
    );
    assert_eq!(library.missing_listings(), ["pages/blog"]);
    library.add_listed("pages/blog/a.md", "+++\ntitle = \"A\"\n+++\n");
    library.add_listed(
        "pages/blog/b.md",
        "+++\ntitle = \"B\"\ndate = 2026-01-01\nlayout = \"nowhere.foil\"\n+++\n",
    );
    library.add_listed(
        "pages/blog/c.md",
        "+++\ntitle = \"C\"\ndate = 2026-01-02\ntags = [\"t\"]\n+++\n",
    );
    // What a listed page uses, and what is wrong with it, is its own concern.
    library.add_listed(
        "pages/blog/d.foil",
        "@use \"x.foil\" as X\n@page\n  title: D\nmian",
    );
    library.add_listing(
        "pages/blog",
        vec![
            "pages/blog/a.md",
            "pages/blog/b.md",
            "pages/blog/c.md",
            "pages/blog/d.foil",
        ],
    );
    assert_eq!(library.missing(), [""; 0]);
    assert_eq!(library.missing_listings(), [""; 0]);
    let site = library.finish().unwrap_or_else(|p| panic!("{p:#?}"));
    let used = site.dependencies("index.foil");
    assert_eq!(used.directories, ["pages/blog"]);
    assert_eq!(used.files.len(), 5);
    let pages: Vec<_> = site.pages().collect();
    assert_eq!(pages.len(), 1);
    let html = &pages[0].1.as_ref().unwrap().html;
    let expected = "<body><a href=\"/blog/c\">C</a><i>t</i><a href=\"/blog/b\">B</a>\
                    <a href=\"/blog/a\">A</a><a href=\"/blog/d\">D</a></body>";
    assert!(html.contains(expected), "{html}");
}

#[test]
fn dependencies_reach_through_components() {
    let mut library = Library::default();
    library.add_page(
        "pages/x.md",
        "+++\ntitle = \"x\"\nlayout = \"c/l.foil\"\n+++\n",
    );
    library.add_page("other.foil", "@page\n  title: O\n");
    library.add_file(
        "c/l.foil",
        "@use \"c/d.foil\" as D\nD\n@slot\n@markdown \"t.md\"\n",
    );
    library.add_file("c/d.foil", "@data x from \"x.toml\"\n\"{x}\"\n");
    library.add_file("x.toml", "x = 1");
    library.add_file("t.md", "t");
    let site = library.finish().unwrap_or_else(|p| panic!("{p:#?}"));
    assert_eq!(
        site.dependencies("pages/x.md").files,
        ["c/d.foil", "c/l.foil", "pages/x.md", "t.md", "x.toml"]
    );
    assert_eq!(site.dependencies("other.foil").files, ["other.foil"]);
}
