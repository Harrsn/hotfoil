# HotFoil for VS Code

Colors for `.foil` files, errors while you type, completion, and jumping to components.

Errors come from `hotfoil lsp`, so install [HotFoil](https://github.com/Harrsn/hotfoil) and put it in the `PATH`, or set `hotfoil.path`.

To build and install the extension from this directory:

```sh
npm ci
npx vsce package
code --install-extension foil-0.0.1.vsix
```
