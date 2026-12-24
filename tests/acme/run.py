#!/usr/bin/env python3
"""Gets a certificate from Pebble, the test server of Let's Encrypt.

    go install github.com/letsencrypt/pebble/v2/cmd/pebble@v2.10.3
    echo 127.0.0.1 site.hotfoil.test www.site.hotfoil.test | sudo tee -a /etc/hosts
    tests/acme/run.py --hotfoil target/debug/hotfoil --pebble ~/go/bin/pebble

Checks that both names get a certificate over the HTTP challenge, that a
restart uses it again, and that nobody else can read the key.
"""

import argparse
import json
import os
import pathlib
import ssl
import subprocess
import tempfile
import time
import urllib.request

NAMES = ["site.hotfoil.test", "www.site.hotfoil.test"]
HTTP, HTTPS, ACME, MANAGEMENT = 5002, 5443, 14000, 15000


def fetch(url, trusted=None):
    context = ssl.create_default_context(cafile=trusted) if trusted else None
    if url.startswith("https") and not trusted:
        # Pebble's own management page, on this machine.
        context = ssl._create_unverified_context()
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=context)
    )
    return opener.open(url, timeout=5).read().decode()


# Pebble rejects some requests on purpose. The server then waits for a minute
# before it tries again.
def attempt(what, action, seconds=200):
    deadline = time.time() + seconds
    while True:
        try:
            return action()
        except Exception as error:
            if time.time() > deadline:
                raise SystemExit(f"{what} failed: {error}")
            time.sleep(0.25)


def main():
    options = argparse.ArgumentParser()
    options.add_argument("--hotfoil", required=True, type=pathlib.Path)
    options.add_argument("--pebble", required=True, type=pathlib.Path)
    options = options.parse_args()
    work = pathlib.Path(tempfile.mkdtemp(prefix="hotfoil-acme-"))

    # Pebble needs a certificate for its own address.
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
         "-nodes", "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
         "-addext", "basicConstraints=critical,CA:FALSE",
         "-keyout", work / "ca.key", "-out", work / "ca.pem"],
        check=True, capture_output=True,
    )
    (work / "pebble.json").write_text(json.dumps({"pebble": {
        "listenAddress": f"127.0.0.1:{ACME}",
        "managementListenAddress": f"127.0.0.1:{MANAGEMENT}",
        "certificate": str(work / "ca.pem"),
        "privateKey": str(work / "ca.key"),
        "httpPort": HTTP,
        "tlsPort": 5001,
        "profiles": {"default": {"description": "", "validityPeriod": 7776000}},
    }}))
    site = work / "site"
    site.mkdir()
    (site / "index.html").write_text("hello over TLS")
    (work / "server.toml").write_text(f"""
[listen]
http = "127.0.0.1:{HTTP}"
https = "127.0.0.1:{HTTPS}"

[acme]
accept_terms = true
email = "test@hotfoil.test"
storage = "acme"
directory = "https://localhost:{ACME}/dir"
ca = "ca.pem"

[[site]]
hosts = {json.dumps(NAMES)}
root = "site"
""")

    pebble = subprocess.Popen(
        [options.pebble.resolve(), "-config", work / "pebble.json"],
        env={**os.environ, "PEBBLE_VA_NOSLEEP": "1", "PEBBLE_WFE_NONCEREJECT": "5"},
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    server = None
    log = open(work / "log", "w+")
    start = lambda: subprocess.Popen(
        [options.hotfoil.resolve(), "serve", "--config", work / "server.toml"], stdout=log
    )
    try:
        roots = f"https://localhost:{MANAGEMENT}/roots/0"
        (work / "root.pem").write_text(attempt("starting Pebble", lambda: fetch(roots)))
        server = start()
        home = lambda: fetch(f"https://{NAMES[0]}:{HTTPS}/", work / "root.pem")
        assert attempt("the first certificate", home) == "hello over TLS"
        # The other name redirects over TLS, and so does plain HTTP.
        for url in [f"https://{NAMES[1]}:{HTTPS}/", f"http://{NAMES[1]}:{HTTP}/"]:
            assert fetch(url, work / "root.pem") == "hello over TLS", url
        for file in (work / "acme").iterdir():
            assert file.stat().st_mode & 0o077 == 0, f"others can read {file}"

        server.terminate()
        assert server.wait(10) == 0
        pebble.terminate()
        pebble.wait(10)
        server = start()
        attempt("the certificate after a restart", home, seconds=10)
        text = (work / "log").read_text()
        assert text.count("is valid until") == 1, text
        print("ok")
    except BaseException:
        print((work / "log").read_text())
        raise
    finally:
        for process in (pebble, server):
            if process and process.poll() is None:
                process.kill()


main()
