// Starts `hotfoil lsp` and lets the client library do the rest.
const { workspace, window } = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

exports.activate = async () => {
  const command = workspace.getConfiguration("hotfoil").get("path") || "hotfoil";
  client = new LanguageClient(
    "hotfoil",
    "HotFoil",
    { command, args: ["lsp"] },
    {
      // Markdown pages are checked against their layout.
      documentSelector: [
        { scheme: "file", language: "foil" },
        { scheme: "file", pattern: "**/pages/**/*.md" },
      ],
    },
  );
  try {
    await client.start();
  } catch {
    window.showWarningMessage(
      `HotFoil: cannot run "${command}". Install it, or set "hotfoil.path". Colors work without it.`,
    );
  }
};

exports.deactivate = () => client?.stop();
