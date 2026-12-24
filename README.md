# HotFoil

Write a page in a few indented lines. Compile it to plain HTML and CSS. Serve it and deploy it from the same binary.

> **Status: alpha.** Everything below works and is tested, but no real site has run on it yet, and the language can still change. [ROADMAP.md](ROADMAP.md) says what is missing for 1.0.

```foil
@page
  title: Hello from HotFoil

@theme
  brand: #b3411e

@style
  a
    color: $brand

main
  h1 "Hello from HotFoil"
  p "Write *little*. Ship **less**."
  a href=/docs "Read the docs"
```

## What it does

- **Compile** `.foil` and Markdown to HTML and CSS, with no JavaScript unless you add some. Components, data from TOML files, and errors that say how to fix them.
- **Preview** with live reload, and with errors in your [editor](editors) while you type.
- **Optimize** images to AVIF in several sizes, and precompress text.
- **Serve** from memory over HTTP/1.1, HTTP/2 and optionally HTTP/3, with automatic certificates.
- **Deploy** what changed with one command, preview it first, and roll back just as fast.
- **Extend**, if you need it, with forms in SQLite and WebAssembly functions. Both are left out of the usual build.

It is one static binary. There is no Node, no package manager and no separate web server.

## Build from source

You need [rustup](https://rustup.rs). It installs the pinned toolchain on first use.

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
cargo test --workspace
cargo install --path crates/hotfoil --locked
```

## Use it

```sh
hotfoil dev examples/hello      # http://127.0.0.1:4600, reloads on save
hotfoil build examples/hello    # writes dist/
hotfoil serve                   # shows dist/ as visitors would see it
```

- `index.foil` becomes `/` and `about.foil` becomes `/about`, written as `about/index.html`. More pages go in `pages/`, at any depth, in `.foil` or Markdown.
- Keep components in any other directory and include them with `@use`. Lists and other data go in `.toml` files, read with `@data`.
- Images and other files go in `public/`. `build` makes smaller versions of the images and keeps them in `.hotfoil/`.
- [`docs/LANGUAGE.md`](docs/LANGUAGE.md) describes the language, and [`docs/SERVER.md`](docs/SERVER.md) how to run a public server.
- Files in `public/` are copied as they are, so `public/logo.svg` is `/logo.svg`. Symlinks that lead out of `public/` are skipped, and so are symlinks to directories.
- `dev` listens on `127.0.0.1` only. Use `--port` to change the port. If a page has an error, the browser shows it until the next good save.
- `build` replaces the output directory as a whole, and only if every page compiles. It refuses to replace a directory that it did not write, which it recognizes by a `.hotfoil-build` file inside.

## Performance

The goal is to be the fastest way to build and serve a static site. We will say that we are once [`bench/`](bench) shows it with numbers anyone can reproduce, and not before.

## Documentation

- [Language reference](docs/LANGUAGE.md)
- [Running a server and deploying](docs/SERVER.md)
- [Editor support](editors)
- [Architecture](ARCHITECTURE.md)
- [Roadmap](ROADMAP.md)
- [Decision records](docs/adr)
- [Contributing](CONTRIBUTING.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
