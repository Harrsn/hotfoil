#!/usr/bin/env python3
"""Puts the production server under load and watches for errors and leaks.

    cargo install oha --locked
    bench/load/run.py --hotfoil target/release/hotfoil --minutes 1440

Runs rounds of HTTP/2 over TLS, HTTP/1.1 with a new connection for every
request, and HTTP/1.1 with connections that stay open. The sites are loaded
again in the middle of each round. Any response other than 200, any failed
request, or memory that keeps growing is a failure.
"""

import argparse
import json
import pathlib
import signal
import subprocess
import sys
import tempfile
import time

HTTP, HTTPS = 5080, 5443
PAGE = "<!doctype html><title>Load</title>" + "<p>The quick brown fox.</p>" * 400


def memory(pid):
    """Resident memory in KB."""
    status = pathlib.Path(f"/proc/{pid}/status").read_text()
    return int(status.split("VmRSS:")[1].split()[0])


def main():
    options = argparse.ArgumentParser()
    options.add_argument("--hotfoil", required=True, type=pathlib.Path)
    options.add_argument("--oha", default="oha")
    options.add_argument("--minutes", type=float, default=5)
    options.add_argument("--seconds-per-round", type=int, default=20)
    options.add_argument("--connections", type=int, default=50)
    options = options.parse_args()

    work = pathlib.Path(tempfile.mkdtemp(prefix="hotfoil-load-"))
    site = work / "site"
    (site / "about").mkdir(parents=True)
    (site / "index.html").write_text(PAGE)
    (site / "about/index.html").write_text(PAGE)
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
         "-nodes", "-days", "9", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
         "-keyout", work / "key.pem", "-out", work / "cert.pem"],
        check=True, capture_output=True,
    )
    (work / "server.toml").write_text(f"""
[listen]
http = "127.0.0.1:{HTTP}"
https = "127.0.0.1:{HTTPS}"
[[site]]
hosts = ["localhost"]
root = "site"
certificate = "cert.pem"
key = "key.pem"
[[site]]
root = "site"
""")
    server = subprocess.Popen(
        [options.hotfoil.resolve(), "serve", "--config", work / "server.toml"],
        stdout=subprocess.DEVNULL,
    )
    time.sleep(1)
    kinds = [
        ("h2 tls", ["--http2", "-p", "10", "--insecure", f"https://localhost:{HTTPS}/about"]),
        ("h1 new", ["--disable-keepalive", f"http://127.0.0.1:{HTTP}/about"]),
        ("h1 open", [f"http://127.0.0.1:{HTTP}/about"]),
    ]
    requests, bad, samples = 0, 0, []
    end = time.time() + options.minutes * 60
    try:
        while time.time() < end or not samples:
            for name, arguments in kinds:
                # Not at the end: that would count what oha itself cuts off.
                run = subprocess.Popen(
                    [options.oha, "--no-tui", "--output-format", "json", "--wait-ongoing-requests-after-deadline",
                     "-z", f"{options.seconds_per_round}s", "-c", str(options.connections), *arguments],
                    stdout=subprocess.PIPE, text=True,
                )
                time.sleep(options.seconds_per_round / 2)
                server.send_signal(signal.SIGHUP)
                result = json.loads(run.communicate()[0])
                statuses = result["statusCodeDistribution"]
                errors = result["errorDistribution"]
                good = statuses.pop("200", 0)
                failed = sum(statuses.values()) + sum(errors.values())
                requests += good + failed
                bad += failed
                samples.append(memory(server.pid))
                percentiles = result["latencyPercentiles"]
                print(f"{name:8} {result['summary']['requestsPerSec']:9.0f}/s  "
                      f"p50 {percentiles['p50'] * 1000:6.2f} ms  p99 {percentiles['p99'] * 1000:6.2f} ms  "
                      f"{samples[-1] / 1024:6.1f} MB  {statuses or ''} {errors or ''}", flush=True)
                if server.poll() is not None:
                    sys.exit("the server is gone")
        server.terminate()
        code = server.wait(40)
    finally:
        if server.poll() is None:
            server.kill()
    # The first rounds fill buffers. After that it has to stay level.
    settled = samples[len(samples) // 4:]
    third = max(1, len(settled) // 3)
    before, after = max(settled[:third]), max(settled[-third:])
    print(f"{requests} requests, {bad} failed, exit code {code}, "
          f"peak memory {before / 1024:.1f} MB early and {after / 1024:.1f} MB late")
    if bad or code or after > before * 1.1 + 2048:
        sys.exit("failed")


main()
