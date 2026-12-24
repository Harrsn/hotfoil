#!/usr/bin/env python3
"""Checks HTTP/3 with quic-go and Chrome.

    tests/http3/run.py --hotfoil target/release/hotfoil --chrome google-chrome

Chrome uses HTTP/3 on its own only with a certificate that the public trusts,
so here it is told to. It takes a real domain to see it switch by itself.
"""

import argparse
import base64
import hashlib
import json
import pathlib
import subprocess
import tempfile
import time

HTTPS = 5744


def main():
    options = argparse.ArgumentParser()
    options.add_argument("--hotfoil", required=True, type=pathlib.Path)
    options.add_argument("--chrome")
    options = options.parse_args()
    work = pathlib.Path(tempfile.mkdtemp(prefix="hotfoil-http3-"))
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
         "-nodes", "-days", "9", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
         "-addext", "basicConstraints=critical,CA:FALSE",
         "-keyout", work / "key.pem", "-out", work / "cert.pem"],
        check=True, capture_output=True,
    )
    site = work / "site"
    site.mkdir()
    for i in range(40):
        (site / f"{i}.css").write_text(f"body{{--n{i}:1}}".ljust(1000))
    (site / "large.bin").write_bytes(bytes(i % 251 for i in range(20_000_000)))
    links = "".join(f"<link rel=stylesheet href=/{i}.css>" for i in range(40))
    (site / "index.html").write_text(f"<!doctype html><title>T</title>{links}<p>over QUIC")
    (work / "server.toml").write_text(f"""
[listen]
http = "127.0.0.1:0"
https = "127.0.0.1:{HTTPS}"
http3 = true
[[site]]
hosts = ["localhost"]
root = "site"
certificate = "cert.pem"
key = "key.pem"
""")
    log = open(work / "log", "w")
    server = subprocess.Popen(
        [options.hotfoil.resolve(), "serve", "--config", work / "server.toml"], stdout=log
    )

    def versions():
        time.sleep(0.5)
        lines = map(json.loads, (work / "log").read_text().splitlines())
        return [line["http"] for line in lines if line.get("status") == 200]

    try:
        time.sleep(1)
        origin = f"https://localhost:{HTTPS}"
        subprocess.run(
            ["go", "run", ".", origin, work / "cert.pem"],
            cwd=pathlib.Path(__file__).parent, check=True,
        )
        before = len(versions())
        assert versions() == ["3"] * 2001, before
        print("quic-go: 2001 requests")
        if options.chrome:
            public = subprocess.run(
                f"openssl x509 -in {work}/cert.pem -pubkey -noout | openssl pkey -pubin -outform der",
                shell=True, check=True, capture_output=True,
            ).stdout
            pin = base64.b64encode(hashlib.sha256(public).digest()).decode()
            page = subprocess.run(
                [options.chrome, "--headless", "--no-sandbox", "--no-proxy-server",
                 f"--user-data-dir={work}/chrome",
                 "--host-resolver-rules=MAP localhost 127.0.0.1",
                 f"--origin-to-force-quic-on=localhost:{HTTPS}",
                 f"--ignore-certificate-errors-spki-list={pin}", "--dump-dom", f"{origin}/"],
                check=True, capture_output=True, text=True, timeout=60,
            ).stdout
            assert "over QUIC" in page, page
            seen = versions()[before:]
            assert len(seen) >= 41 and set(seen) == {"3"}, seen
            print(f"Chrome: {len(seen)} requests")
        server.terminate()
        assert server.wait(20) == 0
    finally:
        server.kill()


main()
