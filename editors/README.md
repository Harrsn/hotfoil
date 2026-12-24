# Editor support

`hotfoil lsp` is a language server. It finds the same problems as `hotfoil dev`, but while you type, completes names and jumps to components. Any editor with support for language servers can start it.

- [`vscode`](vscode) is an extension for VS Code.
- [`tree-sitter-foil`](tree-sitter-foil) is a grammar for editors that use tree-sitter, such as Neovim, Helix and Zed.

For Helix, in `languages.toml`:

```toml
[language-server.hotfoil]
command = "hotfoil"
args = ["lsp"]

[[language]]
name = "foil"
scope = "source.foil"
file-types = ["foil"]
roots = ["hotfoil.toml", "index.foil"]
comment-token = "//"
indent = { tab-width = 2, unit = "  " }
language-servers = ["hotfoil"]

[[grammar]]
name = "foil"
source = { git = "https://github.com/Harrsn/hotfoil", rev = "main", subpath = "editors/tree-sitter-foil" }
```

Then run `hx --grammar fetch` and `hx --grammar build`, and copy `queries/highlights.scm` to `runtime/queries/foil/`.
