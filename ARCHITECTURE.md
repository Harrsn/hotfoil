# Architecture

HotFoil is a compiler and a web server that share one data structure: an immutable, content-addressed **release**. The compiler produces releases, the store keeps them and the server swaps between them.

```mermaid
flowchart LR
  src[".foil source"] --> lex[Lexer] --> parse[Parser] --> ast[AST]
  ast --> resolve["Resolve<br/>imports, data, tokens"]
  resolve --> lower["Lower and optimize<br/>scope CSS, fold static nodes"]
  lower --> emit["Emit HTML and CSS"]
  img["Images, fonts"] --> assets["Asset pipeline<br/>AVIF, hashing"]
  emit --> rel["Release<br/>manifest + blobs"]
  assets --> rel
  rel --> dev["Dev server"]
  rel --> dep["hotfoil deploy"] --> store["Remote store"] --> prod["Server<br/>h1, h2, h3"]
```

## Crates

| Crate | Owns | Must not | Phase |
|---|---|---|---|
| `hotfoil-syntax` | Lexer, parser, AST, spans, diagnostics | Do I/O, or know more of HTML than its element names | 1 |
| `hotfoil-compiler` | Resolution, lowering, optimization, HTML and CSS output | Do I/O | 1 |
| `hotfoil-server` | Route tables, HTTP, TLS and certificates, dev reload, logs, metrics | Parse `.foil` | 1 |
| `hotfoil` | CLI, file watching, language server, wiring | Hold logic worth testing alone | 1 |
| `hotfoil-assets` | Image sizes and encoding, compression, cache | Run on the hot rebuild path | 3 |
| `hotfoil-dynamic` | Forms in SQLite, WebAssembly functions | Be in the default binary | 7 |
| `hotfoil-deploy` | Store, manifests, signing | Speak HTTP | 5 |

Later crates are created when their phase starts. Dependencies point one way: `hotfoil` → `compiler` → `syntax`, and `hotfoil` → `dynamic` → `server` → `deploy`. The server never depends on the compiler, so a serving-only build stays possible.

## Compiler

1. **Parse.** A hand-written, single-pass lexer and recursive-descent parser. AST nodes live in one `Vec`, refer to each other by `u32` index and borrow their text from the source. Nothing is copied until output.
2. **Resolve and check.** The caller reads files and adds them to a `Library`, which says what is still missing. Then each file is checked once, however many pages use it: elements, attributes, props, component calls and theme tokens. Fields are checked against everything the data files have. Its CSS is finished here too.
3. **Lower.** Fill in components, loops and conditions. Subtrees with no dynamic parts fold into a single string, so a loop body is mostly `memcpy`.
4. **Emit.** Append to one preallocated buffer. Escaping happens here and only here, by context: text, attribute, URL or CSS.

Lowering and emitting are one walk over checked files, which fills in components as it goes. There is no intermediate representation until something needs one.

**Scoping.** A page's own CSS is already isolated because the page is its own document. Component classes get a short suffix at compile time, a hash of the component's path, which costs nothing in the browser. See [ADR 0004](docs/adr/0004-components.md).

**Parallelism and incrementality.** Pages are split over the available cores, and each thread reads, checks and writes its share. A finished page is kept with the list of files it was made from, and compiled again only if one of them has changed. See [ADR 0006](docs/adr/0006-pages.md).

**Errors** are values with spans. The parser recovers at the next line of equal or lower indentation, so one run reports every error.

## Assets

AVIF encoding takes far longer than compiling a page, so it never blocks a rebuild. Development serves the original image. `build` encodes in parallel and caches by `hash(input bytes, settings, encoder version)`. Unchanged images are never encoded twice.

The compiler does not read files. Whoever calls it describes the images and fonts in an `Assets`: their sizes, and the addresses of their smaller versions. Each page then says which it used, and only those are encoded. See [ADR 0007](docs/adr/0007-assets.md).

## Release and store

```text
/var/lib/hotfoil/<site>/
  blobs/<2>/<62>            file contents by BLAKE3 hash, never changed
  releases/<id>.json        path → hash and size
  previews/<token>          the release that a preview shows
  current                   the active release id
```

Going live is a single rename of `current`, then an atomic pointer swap in memory. A request holds the release it started with until it finishes, so it can never see half a deploy.

A visitor may load the old HTML just before a swap and request its CSS just after. The server therefore keeps answering hashed asset URLs from recent releases, until garbage collection removes them. HTML paths always come from the current release.

## Server

- Requests look up a prebuilt table of path → bytes and headers. URLs are never joined to filesystem paths, which removes path traversal as a class of bug.
- Response bodies are precompressed at build time. The hot path allocates nothing for the body. Files over 1 MB are streamed from disk.
- HTML is revalidated by ETag. Hashed assets are cached for a year as `immutable`.
- TCP (HTTP/1.1 and HTTP/2) and QUIC (HTTP/3) are listeners behind one internal function from request to response. HTTP/3 is off by default, and advertised through `Alt-Svc`; see [ADR 0010](docs/adr/0010-http3.md). If UDP is blocked, clients stay on HTTP/2.
- All sites are behind one pointer. Replacing them is a swap, and a request keeps those it started with. See [ADR 0008](docs/adr/0008-production-server.md).
- Certificates come from ACME by default. HTTP/3 always requires TLS, so the dev server uses plain HTTP/1.1.

## Deploy protocol

1. The client sends the release manifest.
2. The server replies with the blob hashes it does not have.
3. The client uploads those blobs. The server verifies each hash.
4. The client commits with the manifest. The server checks that every blob exists, syncs to disk, and swaps.

Each step can be repeated safely, and nothing is visible before step 4. Requests are signed with a per-user Ed25519 key, and include a timestamp and nonce to stop replay. Git push is a hook that runs `hotfoil deploy`. See [ADR 0009](docs/adr/0009-deploys.md).

## Dynamic features

SQLite and WebAssembly functions are optional Cargo features and are off in the default binary. Static routes never pass through them. A function has a memory limit, a time limit and no ambient access to files or network. See [ADR 0011](docs/adr/0011-dynamic.md).

## Where speed does and does not come from

- For distant visitors, network round trips outweigh everything a single server does. The answer is replicas near users, or a CDN in front, and content-addressed releases make both simple.
- HTTP/3 mainly helps on lossy and mobile networks. On a good connection expect little difference from HTTP/2.
- The largest win for most visitors is sending fewer bytes and no JavaScript.

## Performance budgets

These are targets, not measurements. The first two rows have benchmarks: see [`bench/`](bench).

| Operation | Target |
|---|---|
| Compile one 10 KB page, in memory | under 1 ms |
| Save to reload event sent, one page | under 10 ms, including debounce |
| Cold build, 10,000 text pages, 8 cores | under 1 s |
| Server processing time per cached request, p99 | under 100 µs |
| Default release binary, stripped | under 15 MB |

## Security rules

- The dev server binds to `127.0.0.1` and rejects unexpected `Host` headers, which blocks DNS rebinding. Static files come from an allowlist made by walking `public/`; symlinks that lead out of it are left out.
- All text and attribute output is escaped. There is no raw HTML, neither in `.foil` nor in Markdown.
- `unsafe` is denied across the workspace. Lifting that needs an ADR and a benchmark.
- What strangers can send is fuzzed: sources, images, deploy manifests and requests. The targets are in `fuzz/` and run every week.
- What visitors send to forms and functions has a time limit, and all of it together a limit on memory.
- Attributes that run scripts are errors, because a value in one would be code.
- The [brief for a security review](docs/review/security.md) has the whole picture, with what is known to be missing.
