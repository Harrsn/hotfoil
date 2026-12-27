# Running a server

`hotfoil serve` shows a build on your own machine, at `http://127.0.0.1:4601/`.

`hotfoil serve --config server.toml` runs a public server. It speaks HTTP/1.1, HTTP/2 and optionally HTTP/3, gets its own certificates, and serves any number of sites.

## Configuration

```toml
[acme]
accept_terms = true               # those of Let's Encrypt
email = "you@example.com"
storage = "/var/lib/hotfoil/acme"

[[site]]
hosts = ["example.com", "www.example.com"]
root = "/srv/example/dist"
```

That is enough for HTTPS. Both names have to point to this server, and ports 80 and 443 have to be open. `www.example.com` redirects to `example.com`, because it comes first.

Paths are relative to the file. A key that does not exist is an error.

### `[listen]`

| Key | Default | |
|---|---|---|
| `http` | `"[::]:80"` | On Linux and macOS, `[::]` is all IPv6 and IPv4 addresses |
| `https` | `"[::]:443"` | Used only if a site has HTTPS |
| `http3` | `false` | HTTP/3 as well, at the same port as `https`. Open that port for UDP too |
| `trusted_proxies` | none | Addresses of servers [in front of this one](#behind-another-server) |
| `metrics` | none | Prometheus metrics at `/metrics`. Do not make this public |

### `[acme]`

| Key | |
|---|---|
| `accept_terms` | Has to be `true` |
| `storage` | Where to keep the account, certificates and keys. Only the server's user can read them |
| `email` | Optional, for the authority |
| `directory` | Another authority. The default is Let's Encrypt |
| `ca` | A PEM file with the root certificate of that authority, if the system does not know it |

### `[[site]]`

| Key | |
|---|---|
| `hosts` | The names of the site. One site can be without, and gets all other requests |
| `root` | A directory that `hotfoil build` wrote. Use `--compress` for smaller responses |
| `store` | Instead of `root`: where to keep what is [deployed](#deploying) |
| `deploy_keys` | Who can deploy: a name for the log, and a public key |
| `keep_releases` | How many releases to keep, 10 by default. None is removed in its first hour |
| `keep_previews_days` | How long previews last, 14 days by default |
| `https` | `false` for plain HTTP, for example behind another server |
| `certificate`, `key` | PEM files to use instead of ACME |
| `headers` | Headers for every response. An empty value removes a default one |
| `redirects` | For addresses that do not exist. The first that fits wins |

```toml
[site.headers]
Content-Security-Policy = "default-src 'self'; style-src 'self' 'unsafe-inline'"
X-Frame-Options = "DENY"

[[site.redirects]]
from = "/blog/*"
to = "/articles/*"
status = 301                      # or 302, 307, 308 (the default)
```

A page at `/404` is shown for addresses that do not exist.

## Deploying

Give the site a `store` instead of a `root`, and say who can deploy to it:

```toml
[[site]]
hosts = ["example.com", "www.example.com"]
store = "/var/lib/hotfoil/example"

[site.deploy_keys]
harrison = "hotfoil-public-…"
```

`hotfoil key` prints your public key, and makes a key first if you have none. The secret half stays in `~/.config/hotfoil/key` (`%APPDATA%\hotfoil\key` on Windows).

| | |
|---|---|
| `hotfoil deploy --to https://example.com` | Build the site here, upload what changed and make it live |
| `hotfoil deploy --preview` | The same, but only those with the address it prints see it |
| `hotfoil rollback` | Make the release before the current one live, or any other with `--release` |
| `hotfoil releases` | List what the server still has |

With the address in `hotfoil.toml`, next to `index.foil`, there is no need for `--to`:

```toml
[deploy]
to = "https://example.com"
```

Visitors get either the old release or the new one, never a mix. A preview stays on in a browser until you visit `/_hotfoil/preview/off`. Do not put a cache that ignores cookies between a preview and its visitors.

In CI, put the secret key into the environment variable `HOTFOIL_KEY`.

### With `git push`

On the server, make a key for the hook with `hotfoil key`, add it to `deploy_keys`, and use this as `hooks/post-receive` in a bare repository:

```sh
#!/bin/sh
set -e
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
while read -r _ commit branch; do
  [ "$branch" = refs/heads/main ] || continue
  git archive "$commit" | tar -x -C "$work"
  hotfoil deploy "$work" --to https://example.com
done
```

If the build has an error, `git push` shows it and the site stays as it was.

## Forms

The usual build has no forms and no functions. To add them:

```sh
cargo install --path crates/hotfoil --locked --features forms,functions
```

```toml
[[site.forms]]
path = "/contact"                 # the `action` of the form
then = "/thanks"                  # where visitors go after that
database = "/var/lib/hotfoil/forms.db"
required = ["email"]              # fields that cannot be empty
trap = "website"                  # a field that only bots fill in
```

```foil
form action=/contact method=post
  label "Email"
    input name=email type=email required
  label "Message"
    textarea name=message
  input.trap name=website tabindex=-1 autocomplete=off
  button "Send"
```

Hide the trap with CSS. `hotfoil submissions /var/lib/hotfoil/forms.db` prints what came in, as one JSON object on each line. Forms cannot have files. Submissions are personal data, so delete them when they have served their purpose.

## Functions

```toml
[[site.functions]]
path = "/api/hello"
module = "hello.wasm"
timeout_ms = 1000                 # the default
memory_mb = 64                    # the default
max_body_kb = 1024                # the default, and at most 65536
env = { GREETING = "Hello" }
```

A function is a program for `wasm32-wasip1` that speaks CGI. In Rust:

```rust
use std::env::var;

fn main() {
    let greeting = var("GREETING").unwrap_or_default();
    println!("Content-Type: text/plain\n");
    println!("{greeting}! You asked for {}.", var("QUERY_STRING").unwrap_or_default());
}
```

```sh
rustup target add wasm32-wasip1
rustc --target wasm32-wasip1 -O hello.rs
```

The request is in the variables of CGI (`REQUEST_METHOD`, `QUERY_STRING`, `HTTP_COOKIE` and so on), and its body is standard input. A `Status: 404` line sets the status. Standard error goes to the log. The time limit includes waiting. Headers with a `_` in their name are left out, because they would look like others. A function has no files and no network, and starts anew for each request.

## With systemd

```ini
# /etc/systemd/system/hotfoil.service
[Unit]
Description=HotFoil
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/hotfoil serve --config /etc/hotfoil/server.toml
ExecReload=/bin/kill -HUP $MAINPID
Restart=always
DynamicUser=yes
StateDirectory=hotfoil
AmbientCapabilities=CAP_NET_BIND_SERVICE
LimitNOFILE=65536
ProtectHome=yes
ProtectSystem=strict
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
```

`systemctl reload hotfoil` loads the configuration and all sites again without dropping a request. If something is wrong, the old sites stay and the log says why. Changes to `[listen]` and `[acme]` need a restart.

`systemctl stop` gives requests up to 30 seconds to finish. Windows has neither signal: restart to load sites again, and use Ctrl+C to stop.

## Behind another server

Give the site `https = false` and set `http` to a local address:

```toml
[listen]
http = "127.0.0.1:8080"
trusted_proxies = ["127.0.0.1"]

[[site]]
hosts = ["example.com"]
root = "/srv/example/dist"
https = false
```

The other server has to pass on the original `Host`, and set `X-Forwarded-For` and `X-Forwarded-Proto`. Caddy does all of that by itself:

```text
example.com {
	reverse_proxy 127.0.0.1:8080
}
```

Without `trusted_proxies`, HotFoil does not believe those headers, because anyone can send them. Redirects then lead to `http://`, forms are refused, and the log shows the other server as the client.

## Logs

One JSON object per line on standard output, for requests and for events:

```json
{"time":"2026-12-23T21:51:04Z","client":"203.0.113.7","http":"2","method":"GET","host":"example.com","path":"/about","status":200,"bytes":2381,"us":31,"referer":"","agent":"…"}
{"time":"2026-12-23T21:51:09Z","level":"info","message":"certificate for example.com is valid until 2027-03-23T20:51:08Z"}
```

`us` is how long it took to find the response, in microseconds. Queries are left out, also from `referer`, because they can hold secrets. Client addresses are personal data in many countries, so decide how long to keep them.

## Limits

10,000 connections, 256 from one address, 128 requests at once on an HTTP/2 or HTTP/3 connection, 32 KB of headers. A connection is closed when nothing happens on it for 75 seconds.

What visitors send to forms and functions has to arrive within 60 seconds, and can take 128 MB of memory at the same time. Beyond that, they get the status 408 or 503.
