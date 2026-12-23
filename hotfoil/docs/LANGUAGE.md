# The HotFoil language

This is the normative reference for the **Phase 1** grammar. Anything not described here is an error, so later phases can add syntax without breaking existing sites. Features planned for Phase 2 are listed at the end.

## Files and lines

- Source is UTF-8. A leading byte order mark is skipped, and `\r\n` is read as `\n`.
- One statement per line. Children are indented by exactly two more spaces than their parent. Tabs in indentation are an error.
- Blank lines are ignored.
- `//` starts a comment only when it is the first thing on a line. Elsewhere it is ordinary text, so URLs need no escaping.
- Elements nest at most 256 deep.

## Elements

```foil
tag.class#id attr=value flag "text"
```

| Part | Rule |
|---|---|
| Tag | Any standard HTML element, or a custom element containing `-`. Leave it out and `.card` or `#main` means `div`. |
| `.class`, `#id` | Follow the tag with no spaces. Several classes are allowed, one id. |
| Attributes | `name=bare`, `name="quoted"` or a bare `name` for a flag. A bare value ends at whitespace and cannot contain `"`, `{` or `}`. |
| Text | A quoted string at the end of the line. |

An element can have text and children; the text comes first. A line holding only a quoted string is a text node.

These are errors: an unknown tag, a void element (`img`, `br`, `input` and so on) with content, a duplicate attribute, `class=` alongside `.class`, and `id=` alongside `#id`. `html`, `head`, `body`, `title`, `meta` and `base` are errors because the compiler writes them. `script` and `style` are errors too: use `@style`, and see Phase 2 for scripts.

### Whitespace

HotFoil never adds whitespace between siblings. If you want a space, put it inside a string:

```foil
p "Read "
  a href=/docs "the docs"
  "."
```

gives `<p>Read <a href="/docs">the docs</a>.</p>`.

## Text

Text strings support four inline forms. Attribute strings do not.

| Source | Output |
|---|---|
| `*word*` | `<em>word</em>` |
| `**word**` | `<strong>word</strong>` |
| `` `word` `` | `<code>word</code>` (contents are literal) |
| `[label](/url)` | `<a href="/url">label</a>` (no spaces in the URL) |

Emphasis, strong and link labels can contain the other forms. An unclosed form is an error.

A backslash escapes these characters in text: `\ " * [ ] { }` and the backtick. In attribute strings it escapes `\ " { }`. Any other escape is an error. Unescaped braces are an error because Phase 2 uses them for interpolation. Inside inline code only `\"`, `\\`, `` \` ``, `\{` and `\}` are recognized.

## Directives

Directives appear only at the top level, in any order.

### `@page` (required, once)

One `key: value` per line. The value is the rest of the line, trimmed and taken literally.

| Key | |
|---|---|
| `title` | Required |
| `description` | Optional |
| `lang` | Optional, defaults to `en` |

### `@theme` (at most once)

One `name: value` per line. Each becomes a custom property on `:root`. Names match `[a-z][a-z0-9-]*`.

### `@style` (any number, concatenated in order)

CSS without braces or semicolons. Property names are standard CSS.

- A line **with** an indented block opens a rule: a selector or an at-rule. Rules nest using native CSS nesting.
- A line **without** one is a `property: value` declaration.

Telling the two apart by indentation is what keeps `a:hover` and `color:red` unambiguous.

`$name` in a value becomes `var(--name)`. It is an error if `@theme` does not define `name`. The sequence `</` is an error anywhere in a style block.

## Output

Phase 1 output is fully determined, and the golden files in `crates/hotfoil-compiler/tests/fixtures` pin it.

- The document is `<!doctype html><html lang="…"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>…</title>`, then the description `<meta>` if set, then one `<style>` if there is any CSS, then `</head><body>…</body></html>`. No trailing newline.
- Attributes are written `id`, then `class`, then the rest in source order. Values are always double-quoted. Flags are written bare. Void elements have no trailing slash.
- Text escapes `&` and `<`. Attribute values escape `&`, `<` and `"`.
- CSS is written as `selector{prop:value;prop:value}`. A semicolon separates a declaration from whatever follows it in the same block, and there is none before `}`. Selectors and values are otherwise unchanged.
- `javascript:` URLs are an error in `href`, `src`, `action`, `formaction` and inline links.

## Grammar

```ebnf
file       = { line } ;
line       = INDENT ( comment | directive | element | text ) NEWLINE ;
comment    = "//" { any } ;
directive  = "@" ( "page" | "theme" | "style" ) ;       (* body is its indented block *)
element    = head { SP attr } [ SP text ] ;
head       = tag { shorthand } | shorthand { shorthand } ;
shorthand  = "." name | "#" name ;
attr       = attr-name [ "=" ( bare | string ) ] ;
text       = string ;
tag        = lower { lower | digit | "-" } ;
name       = ( letter | "_" | "-" ) { letter | digit | "_" | "-" } ;
attr-name  = ( letter | "_" ) { letter | digit | "_" | "-" | ":" } ;
```

## Phase 2 preview

`@props`, `@use`, `@slot`, `@data`, `@for`, `@if`, `{interpolation}`, capitalized component calls, `"""` block strings and Markdown content. See [`examples/target-v1`](../examples/target-v1).
