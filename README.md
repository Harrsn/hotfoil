# [![HotFoil](docs/images/banner.svg)](https://hotfoil.dev)

HotFoil is one binary that compiles a website from short, indented files, serves it, and deploys it.

[hotfoil.dev](https://hotfoil.dev) · [Docs](https://hotfoil.dev/docs) · [Benchmarks](bench/README.md)

[![CI](https://github.com/Harrsn/hotfoil/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Harrsn/hotfoil/actions/workflows/ci.yml) [![License: MIT or Apache 2.0](https://img.shields.io/badge/license-MIT_or_Apache_2.0-14140f)](#license)

**Status: alpha.** What is described here works and is tested, but the language can still change. One real site runs on it: [hotfoil.dev](https://hotfoil.dev), behind Caddy. HotFoil's own HTTPS, certificates and HTTP/3 pass their tests, but have not served the public yet.

You write this:

```foil
@page
  title: Hello from HotFoil

@theme
  foil: #ffd91a

@style
  a:hover
    background: $foil

main
  h1 "Hello from HotFoil"
  p "Write *little*. Ship **less**."
  a href=/docs "Read the docs"
```

You get this, all of it. HotFoil writes it on one line, and it is broken up here to fit:

```html
<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Hello from HotFoil</title>
<style>:root{--foil:#ffd91a}a:hover{background:var(--foil)}</style></head>
<body><main><h1>Hello from HotFoil</h1>
<p>Write <em>little</em>. Ship <strong>less</strong>.</p>
<a href="/docs">Read the docs</a></main></body></html>
```

A mistake is an error that points at the character and, where it can, says what to write instead:

```text
index.foil:4:5: error: there is no image `public/logo.sgv`
  | img src=/logo.sgv alt="HotFoil"
  |     ^
  = help: did you mean `/logo.svg`?
```

## What it does

### Compile

`.foil` and Markdown become HTML and CSS. Components have typed props and styles of their own, lists come from TOML files, and images become AVIF in several sizes. HotFoil adds no JavaScript, and [scripts are not supported yet](docs/LANGUAGE.md#elements).

```sh
hotfoil build
```

### Serve

The same binary is the web server. It answers from memory over HTTP/1.1, HTTP/2 and optionally HTTP/3, and gets its own certificates. There is no Node and no separate server to set up.

```sh
hotfoil serve --config server.toml
```

### Deploy

Only what changed is uploaded, and one step makes it live. Visitors get the old release or the new one, never a mix, and `hotfoil rollback` goes back.

```sh
hotfoil deploy --to https://example.com
```

Forms that are kept in SQLite and WebAssembly functions are [optional parts](docs/SERVER.md#forms), and the usual build has neither. There is a [language server](editors) for your editor.

## How fast it builds

Result from December 2026, 1,000 posts and one list, 20 runs each, on the 4 cores (AMD EPYC 9V45) of a GitHub runner:

| | Cold median | Cold p95 | Warm median | Warm p95 |
|---|---|---|---|---|
| HotFoil | 102 ms | 106 ms | 137 ms | 140 ms |
| Zola 0.23.2 | 166 ms | 169 ms | 206 ms | 216 ms |
| Hugo 0.171.0 | 279 ms | 294 ms | 327 ms | 377 ms |

This is one small, text-only site. It says nothing about large ones, or about those with images or syntax highlighting. In a warm build, the old output is still there and has to be replaced.

[`bench/`](bench/README.md) has the method and the commands to run it yourself.

## Build from source

You need [rustup](https://rustup.rs) and a C compiler. The first build installs the right version of Rust and takes a few minutes.

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
cargo install --path crates/hotfoil --locked
```

## Use it

```sh
hotfoil dev examples/hello      # http://127.0.0.1:4600, reloads on save
hotfoil build examples/hello    # writes dist/
hotfoil serve                   # shows dist/ as visitors would see it
```

- A site is a directory with an `index.foil`. Nothing else is needed.
- `index.foil` becomes `/` and `about.foil` becomes `/about`, written as `about/index.html`. More pages go in `pages/`, at any depth, in `.foil` or Markdown.
- Keep components in any other directory and include them with `@use`. Lists and other data go in `.toml` files, read with `@data`.
- Images, fonts and other files go in `public/`, so `public/logo.svg` is `/logo.svg`. `build` makes smaller versions of the images and keeps them in `.hotfoil/`. Symlinks that lead out of `public/` are skipped, and so are symlinks to directories.
- `dev` listens on `127.0.0.1` only. Use `--port` to change the port. If a page has an error, the browser shows it until the next good save.
- `build` replaces the output directory as a whole, and only if every page compiles. It refuses to replace a directory that it did not write, which it recognizes by a `.hotfoil-build` file inside.
- [`docs/LANGUAGE.md`](docs/LANGUAGE.md) describes the language, and [`docs/SERVER.md`](docs/SERVER.md) how to run a public server and deploy to it.

## Before 1.0

- A 24-hour load test, and a check of HTTP/3 in browsers on a public domain
- More real sites, because the language can only be frozen after that
- A frozen language with a compatibility promise
- An external security review

[ROADMAP.md](ROADMAP.md) has what is done, and what will not be.

## Contributing

Build something with it, and [open an issue](https://github.com/Harrsn/hotfoil/issues) with what got in your way. That helps most right now. [CONTRIBUTING.md](CONTRIBUTING.md) says how to send a change, [ARCHITECTURE.md](ARCHITECTURE.md) how the code is laid out, and the [decision records](docs/adr) why it is that way. Report security problems [in private](SECURITY.md).

## License

[Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
