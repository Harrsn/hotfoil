# Changelog

## Unreleased

- **Security:** a request that named a user in its target, such as `GET http://example.com:x@other.example/about/`, could be redirected to that other server. It is refused now. Browsers do not send such requests, so this mattered at most to a cache in front of HotFoil.
- `hotfoil dev` says that `--port 0` picks a free port if its own is taken.

## 0.1.0-alpha.1

The first release. It is alpha software: everything below is tested, but the language and the configuration can still change, and what changes will be listed here.

- **Compile** `.foil` and Markdown to HTML and CSS, with components, scoped styles, data from TOML files, and errors that say what to write instead.
- **Images** become AVIF in several sizes, and get their width and height from the file.
- **Preview** with `hotfoil dev`, which reloads the browser on save.
- **Serve** over HTTP/1.1, HTTP/2 and optionally HTTP/3, with certificates from Let's Encrypt.
- **Deploy** what changed with one command, preview it first, and roll back.
- **Editors:** a language server, a grammar for tree-sitter and an extension for VS Code.

What has not been done yet: a load test of 24 hours, a check of HTTP/3 in browsers on a public domain, and a security review by someone else. The one public site so far runs behind Caddy.

There is a binary for Linux (x86-64 and ARM64, for any distribution), macOS (Apple silicon) and Windows (x86-64). Unpack it and put `hotfoil` in your `PATH`. `SHA256SUMS` has the checksums. The binaries are not signed, so macOS and Windows may ask before they start one. On macOS, `xattr -d com.apple.quarantine hotfoil` allows it.

Forms and WebAssembly functions are not in these binaries. [Build from source](https://github.com/Harrsn/hotfoil#build-from-source) with `--features forms,functions` to have them.
