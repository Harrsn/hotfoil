# Contributing

Before opening a pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p hotfoil -p hotfoil-dynamic --all-features   # with forms and functions
```

- **Language changes** start as an issue, then update `docs/LANGUAGE.md` and a golden fixture in the same pull request as the code.
- **New dependencies** need a sentence in the pull request on why, and what they add to binary size.
- **Performance claims** need before and after numbers from a benchmark in this repository.
- **What the README shows** is tested. If the output of the compiler changes, so does the README.
- **Decisions that are hard to undo** get a record in `docs/adr`.

Golden files live in `crates/hotfoil-compiler/tests/fixtures`. Never regenerate one just to make a test pass. If the output changed on purpose, say so in the pull request.

Unless you state otherwise, contributions are dual-licensed under MIT and Apache 2.0, as described in the README.
