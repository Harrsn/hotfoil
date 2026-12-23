# HotFoil

Write a page in a few indented lines. Compile it to plain HTML and CSS. Serve it and deploy it from the same binary.

> **Status: pre-alpha.** The parser and the compiler work as Rust libraries. So does the dev server. The `hotfoil` commands are not written yet. Follow [ROADMAP.md](ROADMAP.md).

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

## What it will do

- **Compile** `.foil` files to HTML and CSS, with no JavaScript unless you add some.
- **Serve** the result from memory over HTTP/1.1, HTTP/2 and HTTP/3, with automatic TLS.
- **Optimize** images to AVIF and WebP, and precompress everything else.
- **Deploy** atomically with one command, and roll back just as fast.

It is one static binary. There is no Node, no package manager and no separate web server.

## Build from source

You need [rustup](https://rustup.rs). It installs the pinned toolchain on first use.

```sh
git clone https://github.com/Harrsn/hotfoil
cd hotfoil
cargo test --workspace
cargo run -- --help
```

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
