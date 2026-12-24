//! Images and fonts.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::panic, clippy::unwrap_used)]

use hotfoil_compiler::{Assets, Image, Library, Page, Problem};

fn assets() -> Assets {
    let mut assets = Assets::default();
    let image = |width, height, avif: &[u32]| Image {
        width,
        height,
        avif: avif.iter().map(|w| (*w, format!("/_/{w}.avif"))).collect(),
    };
    assets.add_image("/photo.jpg".into(), image(1200, 800, &[480, 1200]));
    assets.add_image("/logo.svg".into(), image(30, 20, &[]));
    assets.add_unreadable_image("/bad.png".into(), "it is damaged".into());
    assets.add_font("/inter.woff2".into(), "/_/f.woff2".into());
    assets
}

fn compile(files: &[(&str, &str)]) -> Result<Page, Vec<Problem>> {
    let assets = assets();
    let mut library = Library::with_assets(&assets);
    library.add_page(files[0].0, files[0].1);
    for (path, source) in &files[1..] {
        library.add_file(path, source);
    }
    let site = library.finish()?;
    let (_, page) = site.pages().next().unwrap();
    page
}

#[track_caller]
fn page(body: &str) -> Page {
    compile(&[("a.foil", &format!("@page\n  title: T\n{body}\n"))])
        .unwrap_or_else(|p| panic!("{p:#?}"))
}

fn body(page: &Page) -> &str {
    let start = page.html.find("<body>").unwrap() + "<body>".len();
    &page.html[start..page.html.len() - "</body></html>".len()]
}

fn style(page: &Page) -> &str {
    let Some(start) = page.html.find("<style>") else {
        return "";
    };
    let end = page.html.find("</style>").unwrap();
    &page.html[start + "<style>".len()..end]
}

fn problems(files: &[(&str, &str)]) -> Vec<String> {
    let show = |p: Problem| {
        let source = files.iter().find(|f| f.0 == p.path).unwrap().1;
        let at = p.diagnostic.span.line_col(source);
        let help = p.diagnostic.help;
        let help = help.map_or(String::new(), |h| format!(" | {h}"));
        format!("{}:{}: {}{help}", at.line, at.col, p.diagnostic.message)
    };
    let found = compile(files).err().unwrap_or_default();
    found.into_iter().map(show).collect()
}

const SOURCE: &str =
    "<source type=\"image/avif\" srcset=\"/_/480.avif 480w, /_/1200.avif 1200w\" sizes=";

#[test]
fn images_get_their_size_and_smaller_versions() {
    let found = page("img.wide src=/photo.jpg alt=\"A knot\"");
    assert_eq!(
        body(&found),
        format!(
            "<picture>{SOURCE}\"(max-width:1200px) 100vw, 1200px\">\
             <img class=\"wide\" src=\"/photo.jpg\" alt=\"A knot\" width=\"1200\" height=\"800\"></picture>"
        )
    );
    assert_eq!(
        style(&found),
        ":where(img){height:auto}:where(picture){display:contents}"
    );
    assert_eq!(found.assets, ["/photo.jpg"]);

    // Nothing smaller to offer.
    let found = page("img src=/logo.svg?v=2 alt=\"\"");
    assert_eq!(
        body(&found),
        "<img src=\"/logo.svg?v=2\" alt=\"\" width=\"30\" height=\"20\">"
    );
    assert_eq!(style(&found), ":where(img){height:auto}");
}

#[test]
fn what_the_author_wrote_wins() {
    for (source, expected) in [
        (
            "img src=/photo.jpg width=300 loading=lazy",
            format!(
                "<picture>{SOURCE}\"auto, (max-width:300px) 100vw, 300px\">\
                 <img src=\"/photo.jpg\" width=\"300\" loading=\"lazy\" height=\"200\"></picture>"
            ),
        ),
        (
            "img src=/photo.jpg height=100 sizes=50vw",
            format!(
                "<picture>{SOURCE}\"50vw\">\
                 <img src=\"/photo.jpg\" height=\"100\" width=\"150\"></picture>"
            ),
        ),
        (
            "img src=/photo.jpg srcset=\"/logo.svg 2x\"",
            "<img src=\"/photo.jpg\" srcset=\"/logo.svg 2x\" width=\"1200\" height=\"800\">".into(),
        ),
        (
            "picture\n  source srcset=/x.webp\n  img src=/photo.jpg",
            "<picture><source srcset=\"/x.webp\">\
             <img src=\"/photo.jpg\" width=\"1200\" height=\"800\"></picture>"
                .into(),
        ),
        (
            "img src=https://example.com/a.png width=3 height=4",
            "<img src=\"https://example.com/a.png\" width=\"3\" height=\"4\">".into(),
        ),
    ] {
        assert_eq!(body(&page(source)), expected, "{source}");
    }
    let both = page("img src=/logo.svg width=3 height=4\np \"x\"");
    assert_eq!(style(&both), "");
}

#[test]
fn styles_of_the_page_come_after() {
    let found = page("@style\n  .a\n    height: 1px\nimg.a src=/logo.svg");
    assert_eq!(style(&found), ":where(img){height:auto}.a{height:1px}");
}

#[test]
fn addresses_can_come_from_values() {
    let files = [
        (
            "a.foil",
            "@use \"b.foil\" as B\n@page\n  title: T\nB src=/photo.jpg\n",
        ),
        ("b.foil", "@props\n  src: url\nimg src={src} width=30\n"),
    ];
    let found = compile(&files).unwrap();
    assert_eq!(found.assets, ["/photo.jpg"]);
    assert!(found.html.contains("height=\"20\"></picture>"));

    let files = [
        ("a.foil", files[0].1.replace("photo", "foto")),
        ("b.foil", files[1].1.into()),
    ];
    let files: Vec<_> = files.iter().map(|(p, s)| (*p, s.as_str())).collect();
    assert_eq!(
        problems(&files),
        ["3:5: there is no image `public/foto.jpg` | did you mean `/photo.jpg`?"]
    );
}

#[test]
fn images_in_markdown() {
    let front = "+++\ntitle = \"T\"\n+++\n";
    let post = format!("{front}![A *knot*](/photo.jpg \"T\") ![](/logo.svg)");
    let found = compile(&[("pages/a.md", &post)]).unwrap();
    assert_eq!(
        body(&found),
        format!(
            "<p><picture>{SOURCE}\"auto, (max-width:1200px) 100vw, 1200px\">\
             <img width=\"1200\" height=\"800\" loading=\"lazy\" src=\"/photo.jpg\" title=\"T\" alt=\"A knot\"></picture> \
             <img width=\"30\" height=\"20\" loading=\"lazy\" src=\"/logo.svg\" alt=\"\"></p>"
        )
    );
    assert_eq!(found.assets, ["/logo.svg", "/photo.jpg"]);

    let include = [
        ("a.foil", "@page\n  title: T\n@markdown \"t.md\"\n"),
        ("t.md", "![](/logo.svg)"),
    ];
    let found = compile(&include).unwrap();
    assert_eq!(found.assets, ["/logo.svg"]);
    assert_eq!(style(&found), ":where(img){height:auto}");

    let post = format!("{front}![](x.png) ![](/logo.sgv)\n");
    assert_eq!(
        problems(&[("pages/a.md", &post)]),
        [
            "4:1: the size of this image is not known | put it in `public`, and write its path there, such as `/photo.jpg`",
            "4:12: there is no image `public/logo.sgv` | did you mean `/logo.svg`?",
        ]
    );
}

#[test]
fn problems_with_images() {
    let unknown = "this image needs a `width` and a `height` | without them the page jumps when it loads; images in `public` get theirs from the file";
    for (source, expected) in [
        ("img src=/x.png", "3:5: there is no image `public/x.png`"),
        (
            "img src=/public/x.png",
            "3:5: there is no image `public/public/x.png` | `public` is not part of the address, so write `/x.png`",
        ),
        (
            "img src=x.png",
            "3:5: `x.png` depends on the address of the page | start it with `/`, so that `/x.png` is `public/x.png`",
        ),
        (
            "img src=/bad.png",
            "3:5: cannot use `public/bad.png`: it is damaged",
        ),
        (
            "img src=/photo.jpg width=50%",
            "3:20: this has to be a whole number of pixels",
        ),
        (
            "img src=/photo.jpg height=0",
            "3:20: this has to be a whole number of pixels",
        ),
        ("img src=https://a.b/c.png", &format!("3:1: {unknown}")),
        ("img src=//a.b/c.png width=3", &format!("3:1: {unknown}")),
    ] {
        let source = format!("@page\n  title: T\n{source}\n");
        assert_eq!(problems(&[("a.foil", &source)]), [expected], "{source}");
    }
}

#[test]
fn fonts() {
    let files = [
        (
            "a.foil",
            "@use \"b.foil\" as B\n@font \"Inter\" 100-900 from \"/inter.woff2\"\n@page\n  title: T\nB\n",
        ),
        (
            "b.foil",
            "@font \"Inter\" 100-900 from \"/inter.woff2\"\n@font \"Inter\" 400 italic from \"/inter.woff2\"\n@style global\n  body\n    font-family: Inter\np \"x\"\n",
        ),
    ];
    let found = compile(&files).unwrap();
    let preload =
        "<link rel=\"preload\" href=\"/_/f.woff2\" as=\"font\" type=\"font/woff2\" crossorigin>";
    assert_eq!(found.html.matches(preload).count(), 1);
    assert!(found.html.contains(&format!("</title>{preload}<style>")));
    let face = |how| {
        format!(
            "@font-face{{font-family:\"Inter\";src:url(\"/_/f.woff2\") format(\"woff2\");{how};font-display:swap}}"
        )
    };
    let (roman, italic) = (
        face("font-weight:100 900"),
        face("font-weight:400;font-style:italic"),
    );
    assert_eq!(
        style(&found),
        format!("{roman}{italic}body{{font-family:Inter}}")
    );
    assert_eq!(found.assets, ["/inter.woff2"]);

    assert_eq!(
        problems(&[(
            "a.foil",
            "@font \"A\" from \"/a.woff2\"\n@page\n  title: T\n"
        )]),
        ["1:1: there is no font `public/a.woff2`"]
    );
}

#[test]
fn without_assets_nothing_is_changed() {
    let source = "@font \"A\" from \"/a.woff2\"\n@page\n  title: T\nimg src=/x.png\n";
    let found = hotfoil_compiler::compile(source).unwrap();
    assert!(found.html.contains("<body><img src=\"/x.png\"></body>"));
    assert!(found.html.contains("url(\"/a.woff2\")"));
    assert!(found.assets.is_empty());
}
