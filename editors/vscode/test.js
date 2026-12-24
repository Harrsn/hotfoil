// Checks the scopes of a few pieces of source with the engine of VS Code.
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const oniguruma = require("vscode-oniguruma");
const { Registry, INITIAL, parseRawGrammar } = require("vscode-textmate");

const wasm = path.join(path.dirname(require.resolve("vscode-oniguruma")), "onig.wasm");
const file = path.join(__dirname, "syntaxes/foil.tmLanguage.json");

const source = `// A comment
@use "c/card.foil" as Card
@page
  title: The "title"
@props
  n: number = 3
@style global
  .card:hover
    color: $ink
main.wide#top hidden href=/x title="A {b.c}"
  "Some *text*"
  Card n={x} big
  @for post in posts
`;

const expected = [
  [0, "A comment", "comment"],
  [1, "@use", "keyword.control.directive"],
  [1, "c/card.foil", "string.quoted"],
  [1, "Card", "entity.name.type.component"],
  [3, "title", "variable.other.property"],
  [3, "The", "string.unquoted"],
  [5, "number", "storage.type"],
  [6, "global", "storage.modifier"],
  [7, ".card", "attribute-name.class"],
  [8, "color", "support.type.property-name"],
  [8, "$ink", "variable.other.token"],
  [9, "main", "entity.name.tag"],
  [9, ".wide", "attribute-name.class"],
  [9, "#top", "attribute-name.id"],
  [9, "hidden", "entity.other.attribute-name"],
  [9, "/x", "string.unquoted"],
  [9, "{b.c}", "variable.other.interpolation"],
  [10, "*text*", "markup.italic"],
  [11, "Card", "entity.name.type.component"],
  [11, "{x}", "variable.other.interpolation"],
  [11, "big", "entity.other.attribute-name"],
  [12, "@for", "keyword.control.directive"],
  [12, "in", "keyword.operator.word"],
];

(async () => {
  await oniguruma.loadWASM(fs.readFileSync(wasm).buffer);
  const registry = new Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new oniguruma.OnigScanner(patterns),
      createOnigString: (text) => new oniguruma.OnigString(text),
    }),
    loadGrammar: async () => parseRawGrammar(fs.readFileSync(file, "utf8"), file),
  });
  const grammar = await registry.loadGrammar("source.foil");
  let stack = INITIAL;
  const lines = source.split("\n").map((line) => {
    const result = grammar.tokenizeLine(line, stack);
    stack = result.ruleStack;
    return { line, tokens: result.tokens };
  });
  for (const [number, text, scope] of expected) {
    const { line, tokens } = lines[number];
    const at = line.indexOf(text);
    const token = tokens.find((token) => token.startIndex <= at && at < token.endIndex);
    assert(
      token.scopes.some((one) => one.includes(scope)),
      `${number + 1}: ${text} is ${token.scopes.join(" ")}, not ${scope}`,
    );
  }
  console.log(`${expected.length} scopes are right`);
})().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
