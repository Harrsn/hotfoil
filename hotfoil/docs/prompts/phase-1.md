# Phase 1 kickoff

Build Phase 1 of HotFoil: a parser for the Phase 1 grammar, the HTML and CSS output, and a dev server that compiles and serves `examples/hello` with live reload.

Start by reading `docs/LANGUAGE.md`, `ARCHITECTURE.md` and both fixtures in `crates/hotfoil-compiler/tests/fixtures`. If the spec is ambiguous or contradicts a fixture, tell me before coding around it.

If you have a shell, work in the repo and run everything. If you don't, say so, give me complete files, and list the commands I should run.

## Build in this order

**1. `hotfoil-syntax`**
- `parse(source: &str) -> ParseResult`, holding the AST and every `Diagnostic` found. Never panics.
- Hand-written and single pass, with no parser library. Nodes in one `Vec`, linked by `u32` ids, text borrowed from the source.
- Recover at the next line of equal or lower indentation so several errors are reported together.
- Reject sources over 4 MiB and nesting deeper than 256.
- Helpful errors for likely mistakes: tabs, odd or skipped indentation, unclosed strings and inline marks, unescaped braces, unknown tags (suggest the closest), and Phase 2 syntax ("components arrive in Phase 2").

**2. `hotfoil-compiler`**
- `compile(source: &str) -> Result<Page, Vec<Diagnostic>>`, where `Page` holds the finished HTML. One walk over the AST into one buffer.
- Test harness that finds every fixture directory and compares output byte for byte.

**3. `hotfoil-server`**
- Dev server on Tokio and Hyper, HTTP/1.1, `127.0.0.1:4600` by default. Immutable route table, swapped atomically on rebuild.
- Live reload over server-sent events. The reload script is added by the dev server only and never appears in `build` output.
- A failed compile shows the diagnostics in the browser, escaped, and recovers on the next good save.
- Reject requests whose `Host` is not loopback. Send `Cache-Control: no-store`.
- Static files come from `public/` through an allowlist built by walking that directory at startup and on change. Do not follow symlinks out of it.

**4. `hotfoil` CLI**
- `hotfoil dev [dir] [--port N]`: watch, debounce, rebuild, print the compile time.
- `hotfoil build [dir] [--out dist]`: write to a temporary directory next to the target, then rename into place. Refuse an output path that contains the source directory. Exit 1 on errors.
- Phase 1 routing: `index.foil` is `/`, and `about.foil` is `/about`, written as `about/index.html`.

## Approved dependencies

`tokio`, `hyper`, `hyper-util`, `http-body-util`, `notify`, `clap` (derive), and for development `criterion`. Turn on only the features needed. Ask before adding others.

## Done when

- [ ] Both fixtures match byte for byte
- [ ] Every error in `docs/LANGUAGE.md` has a test for its message and position
- [ ] A test feeds the parser truncated and mutated versions of the fixtures without a panic
- [ ] An integration test starts the server on port 0, fetches `/`, edits the file, and receives a reload event and the new page
- [ ] `cargo bench` measures `compile` on a generated 10 KB page. Report the median and the machine. The target is under 1 ms
- [ ] `cargo fmt --check`, `clippy -D warnings` and all tests pass
- [ ] README and ROADMAP describe what now works

Stop after step 1 and show me the public API, test results and any spec questions. Continue when I approve.

Out of scope: components, data, loops, Markdown, images, TLS, HTTP/2, HTTP/3, deploys.
