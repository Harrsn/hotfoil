//! Forms through the real binary.
#![cfg(feature = "forms")]
// `clippy.toml` allows these in `#[test]` functions, but not in their helpers.
#![allow(clippy::unwrap_used)]

#[allow(dead_code, reason = "the other helpers are for the other tests")]
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};

use common::directory;

#[test]
fn forms_end_up_in_the_database() {
    let dir = directory("forms");
    fs::create_dir(dir.join("dist")).unwrap();
    fs::write(dir.join("dist/index.html"), "home").unwrap();
    fs::write(
        dir.join("server.toml"),
        "[listen]\nhttp = \"127.0.0.1:0\"\n[[site]]\nhosts = [\"a.example\"]\nroot = \"dist\"\n\
         [[site.forms]]\npath = \"/contact\"\nthen = \"/thanks\"\ndatabase = \"forms.db\"\n\
         required = [\"email\"]\ntrap = \"website\"\n",
    )
    .unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
        .args(["serve", "--config", "server.toml"])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let line = lines.next().unwrap().unwrap();
    let address = line.split("http on ").nth(1).unwrap();
    let address = address.trim_end_matches("\"}").to_owned();
    let send = |method: &str, headers: &str, body: &str| {
        let mut stream = TcpStream::connect(&address).unwrap();
        let len = body.len();
        write!(
            stream,
            "{method} /contact HTTP/1.1\r\nHost: a.example\r\nConnection: close\r\nContent-Length: {len}\r\n{headers}\r\n{body}"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let form = "Content-Type: application/x-www-form-urlencoded\r\n";

    let own = format!("{form}Origin: http://a.example\r\n");
    let sent = send(
        "POST",
        &own,
        "email=a%40b.example&text=Hi+%22there%22&website=",
    );
    assert!(sent.starts_with("HTTP/1.1 303 "), "{sent}");
    assert!(sent.contains("location: /thanks\r\n"));
    assert!(sent.contains("x-content-type-options: nosniff"));
    for (method, headers, body, status) in [
        ("GET", "", "", 405),
        ("POST", form, "email=+&text=x", 422),
        ("POST", "Content-Type: text/plain\r\n", "email=x", 415),
        ("POST", form, "email=%zz", 400),
        // A program filled in everything. It is not told.
        ("POST", form, "email=x&website=spam", 303),
        (
            "POST",
            &format!("{form}Origin: https://evil.example\r\n"),
            "email=x",
            403,
        ),
        ("POST", &format!("{form}Origin: null\r\n"), "email=x", 403),
        ("POST", form, &"a".repeat(70_000), 413),
    ] {
        let response = send(method, headers, body);
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")),
            "{body}: {response}"
        );
    }

    // While the server has it open.
    let output = Command::new(env!("CARGO_BIN_EXE_hotfoil"))
        .args(["submissions", "forms.db"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(printed.lines().count(), 1, "{printed}");
    assert!(printed.contains("\"form\":\"/contact\""), "{printed}");
    assert!(
        printed.contains(r#""fields":{"email":"a@b.example","text":"Hi \"there\""}"#),
        "{printed}"
    );
    server.kill().unwrap();
    server.wait().unwrap();
}
