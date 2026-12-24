//! `hotfoil build`.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the server helpers are for the other tests")]
mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::{directory, page};

/// Runs `hotfoil build <arguments>` in `dir`.
fn build(dir: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hotfoil"))
        .arg("build")
        .args(arguments)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[track_caller]
fn succeeds(output: &Output) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{message}");
}

/// Checks for exit code 1 and returns what was printed to stderr.
#[track_caller]
fn fails(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The names in a directory, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn writes_pages_and_public_files() {
    let dir = directory("writes_pages");
    fs::write(dir.join("index.foil"), page("home")).unwrap();
    fs::write(dir.join("about.foil"), page("about")).unwrap();
    fs::create_dir_all(dir.join("public/img")).unwrap();
    fs::write(dir.join("public/img/a b.bin"), [0, 159, 255]).unwrap();
    succeeds(&build(&dir, &[]));

    let dist = dir.join("dist");
    assert_eq!(
        names(&dist),
        [".hotfoil-build", "about", "img", "index.html"]
    );
    let home = fs::read_to_string(dist.join("index.html")).unwrap();
    assert!(home.ends_with("<body><p>home</p></body></html>"));
    assert!(!home.contains("<script"), "the reload script is for dev");
    let about = fs::read_to_string(dist.join("about/index.html")).unwrap();
    assert!(about.contains("<p>about</p>"));
    assert_eq!(fs::read(dist.join("img/a b.bin")).unwrap(), [0, 159, 255]);
}

#[test]
fn a_new_build_replaces_the_old_one_and_leaves_nothing_behind() {
    let dir = directory("a_new_build");
    fs::write(dir.join("index.foil"), page("one")).unwrap();
    fs::write(dir.join("gone.foil"), page("gone")).unwrap();
    succeeds(&build(&dir, &[]));
    fs::remove_file(dir.join("gone.foil")).unwrap();
    fs::write(dir.join("index.foil"), page("two")).unwrap();
    succeeds(&build(&dir, &[]));
    assert_eq!(names(&dir), ["dist", "index.foil"]);
    assert_eq!(names(&dir.join("dist")), [".hotfoil-build", "index.html"]);
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert!(html.contains("two"));
}

#[test]
fn errors_are_all_reported_and_keep_the_old_build() {
    let dir = directory("errors_keep_the_old_build");
    fs::write(dir.join("index.foil"), page("good")).unwrap();
    succeeds(&build(&dir, &[]));

    fs::write(dir.join("index.foil"), page("{")).unwrap();
    fs::write(dir.join("about.foil"), "mian \"\u{1b}[2J\"").unwrap();
    fs::write(dir.join("bytes.foil"), b"@page\n\xff").unwrap();
    fs::write(dir.join("two words.foil"), page("x")).unwrap();
    let message = fails(&build(&dir, &[]));
    assert!(message.contains("index.foil:4:4: error: expected `{name}`"));
    assert!(message.contains("about.foil:1:1: error: unknown tag `mian`"));
    assert!(message.contains("bytes.foil: error: it is not UTF-8 (at byte 6)"));
    assert!(message.contains("two words.foil: error: page names can use only"));
    assert!(!message.contains('\u{1b}'), "terminal escapes are removed");
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert!(html.contains("good"));
}

#[test]
fn oversized_and_empty_sites() {
    let dir = directory("oversized_and_empty");
    let message = fails(&build(&dir, &[]));
    assert_eq!(
        message.trim_end(),
        format!(
            "error: no pages in {}; write an index.foil there",
            dir.canonicalize().unwrap().display()
        )
    );
    fs::write(dir.join("index.foil"), "é".repeat(3 << 20)).unwrap();
    assert!(fails(&build(&dir, &[])).contains("source is larger than 4 MiB"));
}

#[test]
fn output_paths_that_would_delete_something_are_refused() {
    let dir = directory("refused_output");
    let site = dir.join("site");
    fs::create_dir_all(site.join("public")).unwrap();
    fs::write(site.join("index.foil"), page("x")).unwrap();
    fs::create_dir(dir.join("photos")).unwrap();
    fs::write(dir.join("photos/a.jpg"), "a").unwrap();
    fs::write(dir.join("file"), "a").unwrap();
    for (out, why) in [
        (".", "contains the source directory"),
        ("site", "contains the source directory"),
        ("site/../site", "contains the source directory"),
        ("..", "contains the source directory"),
        ("site/public", "is inside public/"),
        ("site/public/new/dist", "is inside public/"),
        ("photos", "has files that hotfoil did not write"),
        ("file", "exists and is not a directory"),
    ] {
        let output = build(&dir, &["site", "--out", out]);
        assert!(!output.status.success(), "{out} was accepted");
        let message = fails(&output);
        assert!(message.contains(why), "{out}: {message}");
    }
    assert_eq!(names(&dir), ["file", "photos", "site"]);
    assert_eq!(names(&dir.join("photos")), ["a.jpg"]);

    fs::create_dir(dir.join("empty")).unwrap();
    succeeds(&build(&dir, &["site", "--out", "empty"]));
    succeeds(&build(&dir, &["site", "--out", "new/nested/dist"]));
    succeeds(&build(&dir, &["site", "--out", "site/dist"]));
}

/// Windows resolves `..` in the path itself, so there this is just `dist`.
#[cfg(unix)]
#[test]
fn output_below_a_missing_directory_cannot_go_back_up() {
    let dir = directory("missing_parent");
    fs::write(dir.join("index.foil"), page("x")).unwrap();
    let message = fails(&build(&dir, &["--out", "missing/../dist"]));
    assert!(message.contains("cannot use missing/../dist as output"));
    assert_eq!(names(&dir), ["index.foil"]);
}

#[test]
fn components_are_read_from_subdirectories() {
    let dir = directory("components_are_read");
    fs::create_dir_all(dir.join("components/ui")).unwrap();
    let uses = "@use \"components/card.foil\" as Card\n";
    for name in ["index", "about"] {
        let source = format!("{uses}{}Card \"in {name}\"\n", page("x"));
        fs::write(dir.join(format!("{name}.foil")), source).unwrap();
    }
    fs::write(
        dir.join("components/card.foil"),
        "@use \"components/ui/box.foil\" as Box\nBox\n  @slot\n",
    )
    .unwrap();
    fs::write(dir.join("components/ui/box.foil"), "section\n  @slot\n").unwrap();
    succeeds(&build(&dir, &[]));
    // Components are not pages.
    assert_eq!(
        names(&dir.join("dist")),
        [".hotfoil-build", "about", "index.html"]
    );
    let html = fs::read_to_string(dir.join("dist/about/index.html")).unwrap();
    assert!(html.contains("<section>in about</section>"));

    // An error in a component is reported once, however many pages use it.
    fs::write(dir.join("components/ui/box.foil"), "mian\n  @slot\n").unwrap();
    let message = fails(&build(&dir, &[]));
    let line = "components/ui/box.foil:1:1: error: unknown tag `mian`";
    assert_eq!(message.matches(line).count(), 1, "{message}");

    fs::remove_file(dir.join("components/ui/box.foil")).unwrap();
    let message = fails(&build(&dir, &[]));
    let line = "components/card.foil:1:1: error: cannot read `components/ui/box.foil`: ";
    assert!(message.contains(line), "{message}");
}

#[test]
fn pages_in_subdirectories() {
    let dir = directory("pages_in_subdirectories");
    fs::create_dir_all(dir.join("pages/blog/2026")).unwrap();
    fs::create_dir_all(dir.join("components")).unwrap();
    fs::write(dir.join("index.foil"), page("home")).unwrap();
    let list = "@pages posts from \"pages/blog\"\n@page\n  title: Blog\n@for post in posts\n  a href={post.url} \"{post.title}\"\n";
    fs::write(dir.join("pages/blog/index.foil"), list).unwrap();
    let post = |title: &str, date: &str| {
        format!(
            "+++\ntitle = \"{title}\"\ndate = {date}\nlayout = \"components/post.foil\"\n+++\nHello *there*.\n"
        )
    };
    fs::write(dir.join("pages/blog/old.md"), post("Old", "2025-01-02")).unwrap();
    fs::write(dir.join("pages/blog/new.md"), post("New", "2026-01-02")).unwrap();
    fs::write(
        dir.join("pages/blog/2026/deep.md"),
        post("Deep", "2026-01-03"),
    )
    .unwrap();
    fs::write(dir.join("pages/.draft.md"), "not a page").unwrap();
    fs::write(
        dir.join("components/post.foil"),
        "@props\n  title: string\nh1 \"{title}\"\n@slot\n",
    )
    .unwrap();
    succeeds(&build(&dir, &[]));

    let read = |path: &str| fs::read_to_string(dir.join("dist").join(path)).unwrap();
    assert_eq!(
        names(&dir.join("dist/blog")),
        ["2026", "index.html", "new", "old"]
    );
    let expected = "<a href=\"/blog/new\">New</a><a href=\"/blog/old\">Old</a>";
    assert!(read("blog/index.html").contains(expected));
    let deep = read("blog/2026/deep/index.html");
    assert!(deep.contains("<h1>Deep</h1><p>Hello <em>there</em>.</p>"));

    // Two pages at one address.
    fs::write(dir.join("blog.foil"), page("x")).unwrap();
    let message = fails(&build(&dir, &[]));
    let line = "error: blog.foil and pages/blog/index.foil have the same address, /blog";
    assert!(message.contains(line), "{message}");
}

/// More pages than one thread would take, so that they are shared out.
#[test]
fn many_pages() {
    let dir = directory("many_pages");
    fs::create_dir_all(dir.join("pages")).unwrap();
    fs::create_dir_all(dir.join("components")).unwrap();
    fs::write(dir.join("components/c.foil"), "b \"ok\"\n").unwrap();
    for i in 0..200 {
        let source =
            format!("@use \"components/c.foil\" as C\n@page\n  title: Page {i}\nC\n\"{i}\"\n");
        fs::write(dir.join(format!("pages/p{i}.foil")), source).unwrap();
    }
    succeeds(&build(&dir, &[]));
    for i in [0, 99, 199] {
        let html = fs::read_to_string(dir.join(format!("dist/p{i}/index.html"))).unwrap();
        assert!(html.contains(&format!("<body><b>ok</b>{i}</body>")));
    }
    // Every thread finds this problem, but it is one problem.
    fs::write(dir.join("components/c.foil"), "bb \"ok\"\n").unwrap();
    let message = fails(&build(&dir, &[]));
    assert_eq!(message.matches("unknown tag").count(), 1, "{message}");
}

#[test]
fn the_target_example_builds() {
    let out = directory("target_example").join("dist");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = out.to_str().unwrap();
    succeeds(&build(&root, &["examples/target-v1", "--out", out]));
    let html = fs::read_to_string(Path::new(out).join("index.html")).unwrap();
    assert_eq!(html.matches("<article").count(), 2);
    assert_eq!(html.matches("<strong>Sold out</strong>").count(), 1);
}

#[test]
fn problems_in_data_files_point_into_them() {
    let dir = directory("data_problems");
    fs::create_dir(dir.join("data")).unwrap();
    let source = format!("@data xs from \"data/x.toml\"\n{}", page("x"));
    fs::write(dir.join("index.foil"), &source).unwrap();
    let message = fails(&build(&dir, &[]));
    let line = "index.foil:1:1: error: cannot read `data/x.toml`: ";
    assert!(message.contains(line), "{message}");

    fs::write(dir.join("data/x.toml"), "a = 1\nb = \n").unwrap();
    let message = fails(&build(&dir, &[]));
    assert!(message.starts_with("data/x.toml:2:"), "{message}");
}

#[test]
fn a_long_chain_of_components_is_an_error() {
    let dir = directory("long_chain");
    fs::create_dir(dir.join("c")).unwrap();
    let source = format!("@use \"c/0.foil\" as C\n{}C\n", page("x"));
    fs::write(dir.join("index.foil"), source).unwrap();
    for i in 0..5_000 {
        let source = format!("@use \"c/{}.foil\" as C\nC\n", i + 1);
        fs::write(dir.join(format!("c/{i}.foil")), source).unwrap();
    }
    fs::write(dir.join("c/5000.foil"), "p").unwrap();
    let message = fails(&build(&dir, &[]));
    assert!(
        message.contains("components use each other more than 256 levels deep"),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn a_component_cannot_be_a_link_out_of_the_site() {
    let outer = directory("component_link");
    let dir = outer.join("site");
    fs::create_dir_all(dir.join("components")).unwrap();
    fs::write(outer.join("secret.foil"), "p \"secret\"").unwrap();
    std::os::unix::fs::symlink("../../secret.foil", dir.join("components/x.foil")).unwrap();
    let source = format!("@use \"components/x.foil\" as X\n{}X\n", page("x"));
    fs::write(dir.join("index.foil"), source).unwrap();
    let message = fails(&build(&dir, &[]));
    assert!(message.contains("it is a link to outside the site directory"));
}

#[test]
fn a_page_and_a_public_file_cannot_share_an_address() {
    for (n, file) in ["about", "about/index.html"].iter().enumerate() {
        let dir = directory(&format!("shared_address_{n}"));
        fs::write(dir.join("about.foil"), page("x")).unwrap();
        let path = dir.join("public").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
        assert_eq!(
            fails(&build(&dir, &[])).trim_end(),
            format!("error: public/{file} and the page /about have the same address")
        );
    }
}

fn photo(path: &Path, width: u32, height: u32) {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        // Noise, so that the file is large enough to be worth encoding.
        let noise = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) as u8;
        image::Rgb([noise, x as u8, y as u8])
    });
    image.save(path).unwrap();
}

#[test]
fn images_are_encoded_once() {
    let dir = directory("images_are_encoded_once");
    fs::create_dir_all(dir.join("public/img")).unwrap();
    photo(&dir.join("public/img/a.png"), 600, 60);
    photo(&dir.join("public/img/unused.png"), 600, 60);
    fs::write(dir.join("public/logo.svg"), "<svg viewBox=\"0 0 9 8\"/>").unwrap();
    let body = |src: &str| {
        format!("@page\n  title: T\nimg src=/img/{src}.png alt=\"\"\nimg src=/logo.svg alt=\"\"\n")
    };
    fs::write(dir.join("index.foil"), body("a")).unwrap();

    let first = build(&dir, &[]);
    succeeds(&first);
    let printed = String::from_utf8_lossy(&first.stdout);
    assert!(printed.contains("encoded 2 images, "), "{printed}");
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert!(html.contains("width=\"600\" height=\"60\""));
    assert!(html.contains("width=\"9\" height=\"8\""));
    let images = names(&dir.join("dist/_hotfoil"));
    assert_eq!(images.len(), 2, "only what a page uses: {images:?}");
    for name in &images {
        assert!(html.contains(&format!("/_hotfoil/{name} ")));
        let bytes = fs::read(dir.join("dist/_hotfoil").join(name)).unwrap();
        assert_eq!(&bytes[4..12], b"ftypavif");
    }

    // A changed page needs no image again, a renamed image neither.
    fs::rename(
        dir.join("public/img/a.png"),
        dir.join("public/img/renamed.png"),
    )
    .unwrap();
    fs::write(dir.join("index.foil"), body("renamed")).unwrap();
    let second = build(&dir, &[]);
    succeeds(&second);
    let printed = String::from_utf8_lossy(&second.stdout);
    assert!(!printed.contains("encoded"), "{printed}");
    assert_eq!(names(&dir.join("dist/_hotfoil")), images);

    // A changed image needs all of its versions, under new names.
    photo(&dir.join("public/img/renamed.png"), 600, 61);
    let third = build(&dir, &[]);
    succeeds(&third);
    let printed = String::from_utf8_lossy(&third.stdout);
    assert!(printed.contains("encoded 2 images, "), "{printed}");
    let now = names(&dir.join("dist/_hotfoil"));
    assert!(now.iter().all(|name| !images.contains(name)));
}

#[test]
fn damaged_images_are_errors() {
    let dir = directory("damaged_images");
    fs::create_dir_all(dir.join("public")).unwrap();
    photo(&dir.join("public/a.png"), 600, 60);
    let mut bytes = fs::read(dir.join("public/a.png")).unwrap();
    bytes.truncate(20_000);
    fs::write(dir.join("public/a.png"), bytes).unwrap();
    fs::write(dir.join("public/b.png"), "text").unwrap();
    let source = "@page\n  title: T\nimg src=/a.png\n";
    fs::write(dir.join("index.foil"), source).unwrap();
    // `b.png` is damaged as well, but nothing uses it as an image.
    let message = fails(&build(&dir, &[]));
    assert!(message.starts_with("error: cannot encode "), "{message}");
    assert_eq!(message.lines().count(), 1, "{message}");

    fs::write(dir.join("index.foil"), source.replace("a.png", "b.png")).unwrap();
    let message = fails(&build(&dir, &[]));
    let expected = "index.foil:3:5: error: cannot use `public/b.png`: it is not an image";
    assert!(message.starts_with(expected), "{message}");
}

#[test]
fn fonts_get_an_address_from_their_contents() {
    let dir = directory("fonts");
    fs::create_dir_all(dir.join("public")).unwrap();
    fs::write(dir.join("public/a.woff2"), "wOF2").unwrap();
    let source = "@font \"A\" from \"/a.woff2\"\n@page\n  title: T\n";
    fs::write(dir.join("index.foil"), source).unwrap();
    succeeds(&build(&dir, &[]));
    let fonts = names(&dir.join("dist/_hotfoil"));
    let html = fs::read_to_string(dir.join("dist/index.html")).unwrap();
    assert_eq!(html.matches(&format!("/_hotfoil/{}", fonts[0])).count(), 2);
    let copy = fs::read(dir.join("dist/_hotfoil").join(&fonts[0])).unwrap();
    assert_eq!(copy, b"wOF2");
}

#[test]
fn compresses_text() {
    let dir = directory("compresses_text");
    fs::create_dir_all(dir.join("public")).unwrap();
    fs::write(dir.join("index.foil"), page(&"knot ".repeat(1000))).unwrap();
    fs::write(dir.join("about.foil"), page("short")).unwrap();
    fs::write(dir.join("public/a.css"), "a{b:c}".repeat(1000)).unwrap();
    fs::write(dir.join("public/a.css.gz"), "mine").unwrap();
    fs::write(dir.join("public/a.bin"), [0; 5000]).unwrap();
    succeeds(&build(&dir, &["--compress"]));
    let dist = dir.join("dist");
    assert_eq!(names(&dist.join("about")), ["index.html"]);
    assert_eq!(
        names(&dist),
        [
            ".hotfoil-build",
            "a.bin",
            "a.css",
            "a.css.br",
            "a.css.gz",
            "about",
            "index.html",
            "index.html.br",
            "index.html.gz"
        ]
    );
    assert_eq!(fs::read(dist.join("a.css.gz")).unwrap(), b"mine");
}
