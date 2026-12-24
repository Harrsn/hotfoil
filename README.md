# HotFoil

Write a page in a few indented lines. Compile it to plain HTML and CSS. Serve it and deploy it from the same binary.

> **Status: pre-alpha.** You can write pages in `.foil` and Markdown, share components between them, fill them from TOML files, preview them with live reload and build them to plain files with optimized images. `hotfoil serve` runs them in production, with HTTP/2 and automatic certificates. `hotfoil deploy` uploads what changed and swaps it in at once. HTTP/3 is there, but off by default for now. Forms and WebAssembly functions are optional. Follow [ROADMAP.md](ROADMAP.md).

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

## Where it is going

- **Compile** `.foil` files to HTML and CSS, with no JavaScript unless you add some.
- **Serve** the result from memory over HTTP/1.1, HTTP/2 and HTTP/3, with automatic TLS.
- **Optimize** images to AVIF, and precompress text.
- **Deploy** atomically with one command, and roll back just as fast.

It is one static binary. There is no Node, no package manager and no separate web server.

## Build from source

You need [rustup](https://rustup.rs). It installs the pinned toolchain on first use.

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
cargo test --workspace
cargo install --path crates/hotfoil
```

## Use it

```sh
hotfoil dev examples/hello      # http://127.0.0.1:4600, reloads on save
hotfoil build examples/hello    # writes dist/
```

- `index.foil` becomes `/` and `about.foil` becomes `/about`, written as `about/index.html`. More pages go in `pages/`, at any depth, in `.foil` or Markdown.
- Keep components in any other directory and include them with `@use`. Lists and other data go in `.toml` files, read with `@data`.
- Images and other files go in `public/`. `build` makes smaller versions of the images and keeps them in `.hotfoil/`.
- [`editors/`](editors) has support for VS Code and others.
- [`docs/LANGUAGE.md`](docs/LANGUAGE.md) describes the language, and [`docs/SERVER.md`](docs/SERVER.md) how to run a public server.
- Files in `public/` are copied as they are, so `public/logo.svg` is `/logo.svg`. Symlinks that lead out of `public/` are skipped, and so are symlinks to directories.
- `dev` listens on `127.0.0.1` only. Use `--port` to change the port. If a page has an error, the browser shows it until the next good save.
- `build` replaces the output directory as a whole, and only if every page compiles. It refuses to replace a directory that it did not write, which it recognizes by a `.hotfoil-build` file inside.

## Performance

The goal is to be the fastest way to build and serve a static site. We will say that we are once [`bench/`](bench) shows it with numbers anyone can reproduce, and not before.

## Documentation

- [Language reference](docs/LANGUAGE.md)
- [Architecture](ARCHITECTURE.md)
- [Roadmap](ROADMAP.md)
- [Decision records](docs/adr)
- [Contributing](CONTRIBUTING.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
