# Running a server

`hotfoil serve` shows a build on your own machine, at `http://127.0.0.1:4601/`.

`hotfoil serve --config server.toml` runs a public server. It speaks HTTP/1.1 and HTTP/2, gets its own certificates, and serves any number of sites.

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

[[site]]
hosts = ["example.com"]
root = "/srv/example/dist"
https = false
```

The other server has to pass on the original `Host`. The log then shows its address as the client, because HotFoil does not trust `X-Forwarded-For`.

## Logs

One JSON object per line on standard output, for requests and for events:

```json
{"time":"2026-12-23T21:51:04Z","client":"203.0.113.7","http":"2","method":"GET","host":"example.com","path":"/about","status":200,"bytes":2381,"us":31,"referer":"","agent":"…"}
{"time":"2026-12-23T21:51:09Z","level":"info","message":"certificate for example.com is valid until 2027-03-23T20:51:08Z"}
```

`us` is how long it took to find the response, in microseconds. Queries are left out, because they can hold secrets. Client addresses are personal data in many countries, so decide how long to keep them.

## Limits

10,000 connections, 256 from one address, 128 requests at once on an HTTP/2 connection, 32 KB of headers. A connection is closed when nothing happens on it for 75 seconds.
