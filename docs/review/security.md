# Brief for a security review

HotFoil is one Rust binary that compiles websites, serves them on the internet and receives new versions of them. It is alpha software with one public site, which runs behind Caddy. Nobody outside the project has reviewed it. This says what to look at, and what is known already.

## What is worth attacking

1. **The production server**, `hotfoil serve --config`. Anyone can send it anything, over TCP and UDP. It holds TLS keys and the ACME account.
2. **Deploying.** Whoever can forge a deploy controls the site. Requests are signed with Ed25519, and the server keeps a list of public keys for each site.
3. **The compiler.** Its authors are trusted, but data files and Markdown can hold text from elsewhere. That text must never become markup, script or a second style.
4. **Forms and functions**, in builds that have them. Forms take text from strangers into SQLite. Functions are WebAssembly without files or network.
5. **The dev server.** Only on loopback, but a web page that its user has open must not be able to read from it.

## Where the code is

| Part | Files |
|---|---|
| Connections, limits, virtual hosts, proxies | `crates/hotfoil-server/src/server.rs`, `idle.rs`, `http3.rs` |
| Requests to responses | `crates/hotfoil-server/src/respond.rs`, `release.rs`, `dynamic.rs` |
| Signatures, nonces, previews | `crates/hotfoil-server/src/deploy.rs`, `crates/hotfoil-deploy/src/sign.rs` |
| The store and manifests | `crates/hotfoil-deploy/src/store.rs`, `manifest.rs` |
| Certificates and ACME | `crates/hotfoil-server/src/tls.rs`, `acme.rs` |
| Escaping and checks on URLs and attributes | `crates/hotfoil-compiler/src/html.rs`, `check.rs`, `css.rs`, `escape.rs`, `markdown.rs` |
| Forms and functions | `crates/hotfoil-dynamic/src/` |
| The dev server | `crates/hotfoil-server/src/dev.rs` |

In all, that is about 8,500 lines with their unit tests. There is no `unsafe` in this repository. The libraries that matter most are hyper, h2, h3, quinn, rustls with aws-lc-rs, instant-acme, wasmtime and SQLite.

## What it promises

- A request never becomes a path in the file system. It is looked up in a table that was built when the site was loaded.
- Sizes and times have limits: headers, bodies, connections in all and from each address, streams, idle time, and the memory for all bodies together. [SERVER.md](../SERVER.md#limits) has the numbers.
- A deploy is signed over the method, the host, the path, the time, a nonce and the hash of the body. It is refused outside of five minutes, or with a nonce that was used.
- Visitors see the old release or the new one, whatever is killed in between.
- Values are escaped for where they are written. `javascript:` URLs, scripts, event handlers and `srcdoc` are errors.
- `X-Forwarded-For` and `X-Forwarded-Proto` count only from addresses that are configured.

## What is known

- Nonces are kept in memory. A signed request that was captured could be sent again right after a restart, for up to five minutes. That takes a break of TLS first.
- Someone with a deploy key can fill the disk. There is no quota.
- Forms accept requests without an `Origin` header, because only browsers send it. The limit is 20 an hour for each IPv4 address or IPv6 /64.
- A value that is a whole `style` attribute can hold several declarations.
- The default `Content-Security-Policy` allows scripts, because files in `public/` can have some.
- `paste`, a build-time dependency of the AVIF encoder, is no longer maintained ([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436)).

## What has been tested

Unit and integration tests, with real sockets. Fuzzing of the compiler, the image parser, manifests, and requests over HTTP/1.1 and HTTP/2, every week. ACME against Pebble, and HTTP/3 against quic-go and Chrome. A search for known vulnerabilities in the dependencies, every week. Nobody has fuzzed HTTP/3, TLS or accepted deploys, or tried to get out of a function.

## Questions we would like answered

1. Can one client keep others from being served, without a large network of its own?
2. Can requests be smuggled, or one site be reached through another, also behind a proxy?
3. Can a deploy be forged, repeated or sent to another site? Can someone find or guess a preview?
4. Can text from a data file or Markdown get out of its place in the page?
5. Can an upload or a manifest that is made with care damage the store or stop the server?

## How to start

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
cargo test --workspace
cargo run --release --features forms,functions -- serve --config server.toml
```

[SERVER.md](../SERVER.md) describes the configuration, [ARCHITECTURE.md](../../ARCHITECTURE.md) the design, and `docs/adr` the reasons for it. `fuzz/` has the fuzz targets. Please note the commit that you looked at, and send what you find as [SECURITY.md](../../SECURITY.md) says.
