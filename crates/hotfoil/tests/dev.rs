//! `hotfoil dev`, from saving a file to the browser's reload event.

// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Dev, directory, page};

/// Fetches `path` until the response contains `text`.
#[track_caller]
fn eventually(dev: &Dev, path: &str, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let response = dev.get(path);
        if response.contains(text) {
            return;
        }
        assert!(Instant::now() < deadline, "no {text:?} in {response}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn saving_a_file_reloads_the_page() {
    let dir = directory("saving_a_file");
    fs::write(dir.join("index.foil"), page("before")).unwrap();
    let dev = Dev::start(&dir);
    assert!(dev.get("/").contains("<p>before</p>"));

    let mut reloads = dev.open("/");
    fs::write(dir.join("index.foil"), page("after")).unwrap();
    reloads.wait();
    eventually(&dev, "/", "<p>after</p>");
}

#[test]
fn replacing_a_file_reloads_the_page() {
    // Many editors write a temporary file and rename it over the original.
    let dir = directory("replacing_a_file");
    fs::write(dir.join("index.foil"), page("before")).unwrap();
    let dev = Dev::start(&dir);
    let mut reloads = dev.open("/");
    fs::write(dir.join(".index.foil.tmp"), page("after")).unwrap();
    fs::rename(dir.join(".index.foil.tmp"), dir.join("index.foil")).unwrap();
    reloads.wait();
    eventually(&dev, "/", "<p>after</p>");
}

#[test]
fn errors_are_shown_and_the_next_good_save_recovers() {
    let dir = directory("errors_are_shown");
    fs::write(dir.join("index.foil"), "mian \"<b>\"\n").unwrap();
    let dev = Dev::start(&dir);
    let response = dev.get("/");
    assert!(response.starts_with("HTTP/1.1 500 "));
    assert!(response.contains("index.foil:1:1: error: unknown tag `mian`"));
    assert!(response.contains("&lt;b>") && !response.contains("<b>"));

    let mut reloads = dev.open("/");
    fs::write(dir.join("index.foil"), page("fixed")).unwrap();
    reloads.wait();
    eventually(&dev, "/", "<p>fixed</p>");
}

#[test]
fn pages_and_public_files_come_and_go() {
    let dir = directory("pages_and_public_files");
    fs::write(dir.join("index.foil"), page("home")).unwrap();
    let dev = Dev::start(&dir);

    fs::write(dir.join("about.foil"), page("about")).unwrap();
    eventually(&dev, "/about", "<p>about</p>");
    fs::remove_file(dir.join("about.foil")).unwrap();
    eventually(&dev, "/about", "HTTP/1.1 404 ");

    // `public/` does not exist when the server starts.
    let nested = dir.join("public/css");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("a.css"), "one").unwrap();
    eventually(&dev, "/css/a.css", "\r\n\r\none");
    let mut reloads = dev.open("/");
    fs::write(nested.join("a.css"), "three").unwrap();
    reloads.wait();
    eventually(&dev, "/css/a.css", "\r\n\r\nthree");

    // A replaced directory has to be watched again.
    fs::remove_dir_all(dir.join("public")).unwrap();
    eventually(&dev, "/css/a.css", "HTTP/1.1 404 ");
    fs::create_dir_all(dir.join("public")).unwrap();
    fs::write(dir.join("public/b.txt"), "b").unwrap();
    eventually(&dev, "/b.txt", "\r\n\r\nb");
    fs::write(dir.join("public/b.txt"), "changed").unwrap();
    eventually(&dev, "/b.txt", "\r\n\r\nchanged");
}

#[test]
fn components_reload_the_pages_that_use_them() {
    let dir = directory("components_reload");
    let source = format!("@use \"parts/ui/box.foil\" as Box\n{}Box\n", page("x"));
    fs::write(dir.join("index.foil"), source).unwrap();
    let dev = Dev::start(&dir);
    // Neither the file nor its directories exist yet.
    assert!(dev.get("/").contains("cannot read `parts/ui/box.foil`"));
    fs::create_dir_all(dir.join("parts/ui")).unwrap();
    fs::write(dir.join("parts/ui/box.foil"), "b \"one\"").unwrap();
    eventually(&dev, "/", "<b>one</b>");

    let mut reloads = dev.open("/");
    fs::write(dir.join("parts/ui/box.foil"), "b \"two\"").unwrap();
    reloads.wait();
    eventually(&dev, "/", "<b>two</b>");

    // A directory swapped for another, as a Git checkout can do.
    fs::create_dir_all(dir.join("new/ui")).unwrap();
    fs::write(dir.join("new/ui/box.foil"), "b \"three\"").unwrap();
    fs::rename(dir.join("parts"), dir.join("old")).unwrap();
    eventually(&dev, "/", "cannot read `parts/ui/box.foil`");
    fs::rename(dir.join("new"), dir.join("parts")).unwrap();
    eventually(&dev, "/", "<b>three</b>");
    fs::write(dir.join("parts/ui/box.foil"), "b \"four\"").unwrap();
    eventually(&dev, "/", "<b>four</b>");
}

#[test]
fn data_files_reload_the_pages_that_use_them() {
    let dir = directory("data_reload");
    fs::create_dir(dir.join("data")).unwrap();
    fs::write(dir.join("data/x.toml"), "xs = [\"one\"]").unwrap();
    fs::write(dir.join("top.toml"), "ys = [\"top\"]").unwrap();
    let uses = "@data xs from \"data/x.toml\"\n@data ys from \"top.toml\"\n";
    let loops = "@for x in xs\n  b \"{x}\"\n@for y in ys\n  i \"{y}\"\n";
    let source = [uses, &page("x"), loops].concat();
    fs::write(dir.join("index.foil"), source).unwrap();
    let dev = Dev::start(&dir);
    assert!(dev.get("/").contains("<b>one</b><i>top</i>"));

    let mut reloads = dev.open("/");
    fs::write(dir.join("data/x.toml"), "xs = [\"one\", \"two\"]").unwrap();
    reloads.wait();
    eventually(&dev, "/", "<b>one</b><b>two</b>");
    fs::write(dir.join("top.toml"), "ys = [\"new\"]").unwrap();
    eventually(&dev, "/", "<i>new</i>");
}

#[test]
fn listings_follow_the_pages_they_mention() {
    let dir = directory("listings_follow");
    let list = "@pages posts from \"pages/blog\"\n@page\n  title: Blog\n@for post in posts\n  i \"{post.title}\"\n";
    fs::write(dir.join("index.foil"), list).unwrap();
    let dev = Dev::start(&dir);
    assert!(dev.get("/").contains("cannot read `pages/blog`"));

    fs::create_dir_all(dir.join("pages/blog")).unwrap();
    let post = |title: &str| format!("+++\ntitle = \"{title}\"\n+++\nText.\n");
    fs::write(dir.join("pages/blog/a.md"), post("One")).unwrap();
    eventually(&dev, "/", "<i>One</i>");
    eventually(&dev, "/blog/a", "<p>Text.</p>");
    fs::write(dir.join("pages/blog/b.md"), post("Two")).unwrap();
    eventually(&dev, "/", "<i>One</i><i>Two</i>");
    fs::write(dir.join("pages/blog/a.md"), post("Uno")).unwrap();
    eventually(&dev, "/", "<i>Uno</i><i>Two</i>");
    fs::remove_file(dir.join("pages/blog/b.md")).unwrap();
    eventually(&dev, "/blog/b", "HTTP/1.1 404 ");
    assert!(!dev.get("/").contains("Two"));
}

#[test]
fn images_keep_their_size_up_to_date() {
    let dir = directory("images_up_to_date");
    let source = "@page\n  title: T\nimg src=/img/a.svg\n";
    fs::write(dir.join("index.foil"), source).unwrap();
    let dev = Dev::start(&dir);
    assert!(
        dev.get("/")
            .contains("there is no image `public/img/a.svg`")
    );

    let svg = |width| format!("<svg width=\"{width}\" height=\"10\"/>");
    fs::create_dir_all(dir.join("public/img")).unwrap();
    fs::write(dir.join("public/img/a.svg"), svg(20)).unwrap();
    eventually(&dev, "/", "src=\"/img/a.svg\" width=\"20\"");
    fs::write(dir.join("public/img/a.svg"), svg(30)).unwrap();
    eventually(&dev, "/", "src=\"/img/a.svg\" width=\"30\"");
    fs::remove_file(dir.join("public/img/a.svg")).unwrap();
    eventually(&dev, "/", "there is no image `public/img/a.svg`");
}

#[test]
fn a_directory_that_does_not_exist_is_an_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
        .args(["dev", "no-such-directory"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(message.starts_with("error: cannot read no-such-directory: "));
}
