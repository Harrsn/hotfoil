# Roadmap

Each phase ships something usable and ends when its exit criteria pass. Phases run in order.

## Phase 0: Foundation (done)

Workspace, CI, language spec, golden files, decision records.

## Phase 1: Parser and dev server (done)

`.foil` to HTML and CSS, `hotfoil build`, and `hotfoil dev` with live reload.

**Exit:** both golden fixtures match byte for byte; `examples/hello` reloads on save; a 10 KB page compiles in under 1 ms on the CI runner.

## Phase 2: Real sites (done)

Components, slots, data files, loops, conditions, Markdown, scoped CSS, multi-page sites, dependency graph, parallel builds.

**Exit:** `examples/target-v1` builds; editing one component rebuilds only its dependents; `bench/` compares HotFoil with Hugo and Zola on identical content.

## Phase 3: Assets (done)

AVIF with responsive sizes, font handling, content hashing, Brotli and gzip precompression, build cache.

**Exit:** a warm build with unchanged images encodes nothing; `<img>` always ships with dimensions.

## Phase 4: Production server (done, except for the 24-hour test)

HTTP/1.1 and HTTP/2, TLS through ACME, virtual hosts, redirects, custom headers, structured logs, metrics, graceful shutdown.

**Exit:** a 24-hour load test shows no errors and flat memory; security headers are on by default.

## Phase 5: Deploys (done)

Content-addressed store, `hotfoil deploy`, `hotfoil rollback`, previews, garbage collection, Git push.

**Exit:** deploying and rolling back repeatedly under load drops zero requests; killing the server at any step leaves a valid site.

## Phase 6: HTTP/3 (done, except for a check on a public domain)

QUIC listener, `Alt-Svc`, interop tests. This comes late on purpose: see [ADR 0001](docs/adr/0001-rust.md).

**Exit:** current Chrome, Firefox and Safari use HTTP/3; blocking UDP falls back to HTTP/2 cleanly.

## Phase 7: Dynamic features (done)

SQLite-backed form handling, then WebAssembly functions. Both optional.

**Exit:** the default binary and static-route latency are unchanged.

## 1.0

- [x] Fuzzed parsers
- [x] Editor support: a language server, a tree-sitter grammar and an extension for VS Code
- [ ] The 24-hour load test of Phase 4, and a check of HTTP/3 in browsers on a public domain
- [ ] Some real sites built with it, since the language can only be frozen after that
- [ ] Frozen language with a compatibility promise
- [ ] External security review

## Not planned

A visual editor, a client-side framework, a plugin system that runs Node packages, or a hosted service.
