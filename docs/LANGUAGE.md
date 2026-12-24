# The HotFoil language

This is the normative reference for what works today. Anything not described here is an error, so later versions can add syntax without breaking existing sites.

## Files and lines

- Source is UTF-8. A leading byte order mark is skipped, and `\r\n` is read as `\n`.
- One statement per line. Children are indented by exactly two more spaces than their parent. Tabs in indentation are an error.
- Blank lines are ignored.
- `//` starts a comment only when it is the first thing on a line. Elsewhere it is ordinary text, so URLs need no escaping.
- A run of spaces between the parts of a line counts as one, and whitespace at the end of a line is ignored. Tabs between parts are an error.
- Elements nest at most 256 deep, and so do style rules. A source file is at most 4 MiB.
- After 100 errors in one file the compiler stops looking for more.

## Elements

```foil
tag.class#id attr=value flag "text"
```

| Part | Rule |
|---|---|
| Tag | Any standard HTML element except `svg` and `math`, or a custom element containing `-`. Leave it out and `.card` or `#main` means `div`. |
| `.class`, `#id` | Follow the tag with no spaces. Several classes are allowed, one id. |
| Attributes | `name=bare`, `name="quoted"` or a bare `name` for a flag, such as `hidden` or `required`. A word that HTML has no flag for is an error, so that forgotten quotes in `p hello world` are noticed. Any name with a `-` can be a flag, and so can every attribute of a custom element. A bare value ends at whitespace and cannot contain `"`, `{` or `}`, but it can be a single `{name}`. |
| Text | A quoted string at the end of the line. |

Tags, names and attribute names are ASCII. Attribute names ignore case when checked for duplicates, as in HTML.

An element can have text and children; the text comes first. A line holding only a quoted string is a text node.

These are errors: an unknown tag, a void element (`img`, `br`, `input` and so on) with content, a duplicate attribute, `class=` alongside `.class`, and `id=` alongside `#id`. `html`, `head`, `body`, `title`, `meta` and `base` are errors because the compiler writes them; [`@head`](#head-at-most-once) is for tags of your own. `script` and `style` are errors too: use `@style`, and scripts are not supported yet. The same goes for `onclick` and every other attribute that starts with `on`, and for `srcdoc`.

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
| `[label](/url)` | `<a href="/url">label</a>` (see below for the URL) |

Emphasis, strong and link labels can contain the other forms, but no form can contain itself at any depth. An unclosed or empty form is an error, and so is a `]` with no `[`.

A link URL ends at the first `)`. It cannot contain whitespace, quotes or backslashes: percent-encode them, and any `)` or literal brace. It can contain values.

A backslash escapes these characters in text: `\ " * [ ] { }` and the backtick. In attribute strings it escapes `\ " { }`. Any other escape is an error. Unescaped braces hold [values](#values), and are an error around anything else. Inside inline code only `\"`, `\\`, `` \` ``, `\{` and `\}` are recognized, and any other backslash is an error.

## Directives

Directives appear only at the top level, in any order. `@slot`, `@for`, `@if`, `@else` and `@markdown` are the exception: they can be anywhere among the elements.

### `@page` (required in pages, once)

One `key: value` per line. The value is the rest of the line, trimmed and taken literally. An empty value or a repeated key is an error.

| Key | |
|---|---|
| `title` | Required |
| `description` | Optional |
| `lang` | Optional, defaults to `en` |

### `@head` (at most once)

Holds `meta` and `link` elements for the `<head>` of the page, such as an icon, or what other sites show when someone shares the page.

```foil
@head
  link rel=icon href=/favicon.svg
  meta property=og:title content="Two coffees"
  meta property=og:image content=https://example.com/coffees.png
```

- It can be in a page or a component. In a layout, it can use props, `@if` and `@for`, so one `@head` is enough for a whole site. Markdown pages get theirs from their layout.
- A page's own tags come first, then those of components, in the order in which they are used. The same tag is written only once.
- A `link` needs `rel` and `href`. A `meta` needs `content`, and `name` or `property`.
- `charset`, `viewport` and `description` are errors, because the compiler writes them. `http-equiv` is an error too: headers and redirects belong in the configuration of the server.
- Nobody checks what a tag means. For `og:image`, most sites want a full address that starts with `https://`.

### `@theme` (at most once)

One `name: value` per line. Each becomes a custom property on `:root`. It can be in a page or in one component that the page uses, such as its layout. If it is in both, the page's own values win. Names match `[a-z][a-z0-9-]*`. An empty value or a repeated name is an error. Values follow the CSS text rules under `@style`.

### `@style` (any number, concatenated in order)

CSS without braces or semicolons. Property names are standard CSS.

`@style global` is for rules that belong to no component, such as `body`. They come before all others.

- A line **with** an indented block opens a rule: a selector or an at-rule. Rules nest using native CSS nesting.
- A line **without** one is a `property: value` declaration. Declarations belong inside a rule, so one directly under `@style` is an error.

Telling the two apart by indentation is what keeps `a:hover` and `color:red` unambiguous.

`$name` in a value becomes `var(--name)`. It is an error if neither the page nor a component that it uses defines `name` in `@theme`.

Browsers resolve `var()` only in values, so elsewhere `$name` is not replaced:

- In a CSS string or comment, `$` is ordinary text.
- In a selector or at-rule, such as `@media (width > $bp)`, `$name` is an error. `[href$=".pdf"]` is ordinary CSS.
- In a `@theme` value, `$` is an error outside strings. Write `var(--name)`.

**CSS text rules.** Every line of `@style` and value of `@theme` must stay inside its own place in the output. These are errors:

- `</`, anywhere, because it could end the `<style>` element
- `{`, `}` and `;` outside a CSS string
- an unclosed CSS string, comment or bracket, or a closing bracket with no opening one
- a backslash at the end of the line

## Images and fonts

Images and fonts are files in `public/`. `/photo.jpg` is `public/photo.jpg`. If the file does not exist, that is an error.

```foil
img src=/photo.jpg alt="A trefoil knot"
```

An `img` gets its `width` and `height` from the file. If you set one of them, the other follows in proportion. An image from anywhere else needs both.

`hotfoil build` also writes smaller AVIF versions of JPEG and PNG files, and the browser picks one:

```html
<picture><source type="image/avif" srcset="/_hotfoil/….avif 480w, /_hotfoil/….avif 960w" sizes="(max-width:960px) 100vw, 960px"><img src="/photo.jpg" alt="A trefoil knot" width="960" height="640"></picture>
```

`sizes` says how wide the image is on the page. The default is its `width`, or the window if that is narrower. Set it if your CSS makes the image smaller, such as `sizes=50vw`. With `loading=lazy`, newer browsers work it out by themselves. An `img` with its own `srcset`, or inside a `picture`, gets only its size.

Pages with such images also get `:where(img){height:auto}` and `:where(picture){display:contents}`, which any CSS of yours overrides.

Images in Markdown work in the same way and are always lazy. They have to be in `public/`.

### `@font`

```foil
@font "Inter" 100-900 from "/fonts/inter.woff2"
@font "Inter" 100-900 italic from "/fonts/inter-italic.woff2"
```

Declares a WOFF2 font for `font-family`. The weight is one number or a range, and both it and `italic` can be left out. The page loads the font early and shows its text in another one until then. It can be in a page or a component, such as the layout.

## Pages

| File | Address |
|---|---|
| `index.foil` | `/` |
| `about.foil` | `/about` |
| `pages/blog/index.foil` | `/blog` |
| `pages/blog/first.md` | `/blog/first` |

Pages are the `.foil` files directly in the site directory, and the `.foil` and `.md` files in `pages/` at any depth. Names use letters, digits, `-`, `_` and `.`. Hidden files and links to directories are left out. Two pages at one address are an error.

### Markdown pages

```md
+++
title = "First post"
date = 2026-12-23
layout = "components/post.foil"
+++

Written in *Markdown*.
```

The part between the `+++` lines is TOML. `title` is required, and `description`, `lang` and `layout` are optional. `layout` is a component with a `@slot`, where the text goes. Its props get the values of the same names. Other values are there for `@pages`; one that is nearly the name of a prop is an error.

Markdown is [CommonMark](https://commonmark.org) with tables and `~~strikethrough~~`. Raw HTML is shown as text, and comments are left out. Headings get an `id` made from their text. `javascript:` URLs are errors, and `{`, `}` and `$` are ordinary text.

### `@markdown`

`@markdown "text/about.md"` writes a Markdown file into any page or component. The path follows the same rules as in `@use`, but ends with `.md`. If the file has values at the top, they are ignored.

### `@pages`

```foil
@pages posts from "pages/blog"

ul
  @for post in posts
    li
      a href={post.url} "{post.title}"
```

`@pages name from "directory"` lists the pages directly in `pages` or a directory in it, except its `index`. Each has `url`, `title` and whatever else is at its top, apart from `layout`. Those with the latest `date` come first, and those without one last.

## Components

A component is a `.foil` file that is not a [page](#pages). Pages and other components include it with `@use`.

```foil
@use "components/card.foil" as Card

main
  Card title="Kiosk" href=/coffee/kiosk featured
    p "Cocoa, orange peel."
```

```foil
@props
  title: string
  href: url
  featured: bool = false

@style
  .card
    padding: 1rem

article.card data-featured={featured}
  h2
    a href={href} "{title}"
  @slot
    p "Nothing here yet."
```

`@page` belongs to pages, and `@props` and `@slot` to components. Everything else can be in both.

### `@use`

`@use "path" as Name`, once per component. The path starts from the site directory, whichever file it is in. Its parts are separated by `/`, use only letters, digits, `-`, `_` and `.`, do not start with `.`, and the last ends with `.foil`. `Name` is a capital letter followed by letters and digits.

A component that ends up inside itself is an error, and so is using a page.

### `@props` (at most once)

One `name: type` or `name: type = default` per line. Names match `[a-z][a-z0-9_]*`. A component can have at most 100 props.

| Type | Takes |
|---|---|
| `string` | Any text |
| `url` | A URL. `javascript:` is an error |
| `number` | Digits, with an optional `-` before and fraction after. Written out as given |
| `bool` | `name` alone or `name=true`, and `name=false` |

A default is written like an attribute value, and cannot contain values.

### Calls

`Name prop=value flag "text"`, with children like an element. Props are written like attributes, but there is no `.class` or `#id`. A prop without a default has to be given. A prop that the component does not have is an error, and so is a value of the wrong type.

The text and children go where the component has `@slot`. Names in them mean what they mean in the file that they are written in. It is an error to give content to a component without a `@slot`.

### `@slot` (at most once)

Marks where content goes. An indented block below it is used when a call has none. Content that turns out to be empty, such as a loop over nothing, still counts as content.

### Values

`{name}` stands for a prop, data or the item of a loop, in text, inline code, link URLs and attribute values. `{name.field}` is a field of it, to any depth. There are no spaces inside the braces. Values are escaped like any other text and never read as markup.

- A `bool` has no text. It can only be a whole attribute, as in `hidden={featured}`, which is written as a flag or left out.
- A list or table has no text either.
- In a `style` attribute, a value cannot contain `;`, `{`, `}`, `\`, quotes or `/*`, so that it cannot add styles of its own. A value that is the whole attribute can.
- A whole URL, as in `href={link}`, has to be a `url`, or text from a data file. Any value can be part of one, as in `href="/coffee/{slug}"`.
- To pass a prop on, its type has to match, except that a `string` also takes a `url` or `number`. Text from a data file can be passed as a `string` or a `url`. Lists and tables cannot be passed.

### Component styles

Every class that a component's `@style` names belongs to that component. The compiler adds a short suffix to it, there and in the `.class` shorthand of the component's elements, so `.card` in two components is two different classes.

- Outside any other rule, each selector in `@style` needs a class that is not in brackets, so that it cannot reach the rest of the page. `.card a` is fine and `a` is an error.
- Classes that the component uses but does not style are left alone, for the page to style. So is anything in a written-out `class=`.
- `@style global` is not scoped.
- The names of `@keyframes` are shared by the whole page.

### Limits

Once components and loops are filled in, elements, calls, slots, loops and conditions nest at most 256 deep, and a page is at most 64 MiB.

## Data

```foil
@data coffees from "data/coffees.toml"

main
  @for coffee in coffees
    h2 "{coffee.name}"
    @if coffee.notes
      p "{coffee.notes}"
    @else
      p "No notes yet."
```

```toml
[[coffees]]
name = "Kiosk"
notes = "Cocoa, orange peel, toast."

[[coffees]]
name = "Low Tide"
```

### `@data`

`@data name from "path"` takes the top-level key `name` from a [TOML](https://toml.io) file of at most 4 MiB. The path follows the same rules as in `@use`, but ends with `.toml`. It is an error if the file has no such key.

- Text, dates and times are written as they are in the file, and never read as markup.
- Numbers are written as they are in the file, without `_` and a leading `+`. Hexadecimal, octal, binary, exponents, `inf` and `nan` are errors.
- A key can be used as a field if it matches `[a-z][a-z0-9_]*`.

### `@for`

`@for item in list` repeats its block for each item. `list` is a name or a field.

`item` is a new name inside the block. No two values that can be used in the same place have the same name.

### `@if` and `@else`

`@if value` shows its block if there is something: anything but `false`, empty text, an empty list, or a field that is missing. `0` is something. There are no operators.

`@else` comes right after the block of an `@if`, with the same indentation, and shows its block in the other case.

### Missing fields

A field that no item in a list has is an error everywhere, because it is probably a typo.

If only some items have it, `@if` and `@for` treat it as empty where it is missing. Writing it out or passing it on is an error there, unless that is inside an `@if` that rules it out.

## Output

Output is fully determined, and the golden files in `crates/hotfoil-compiler/tests/fixtures` pin it.

- The document is `<!doctype html><html lang="…"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>…</title>`, then the description `<meta>` if set, then the tags from `@head`, then a preload for each font, then one `<style>` if there is any CSS (`@theme`, then `@style global`, then `@style`; within each, the components that are used, each after those it uses, then the page itself), then `</head><body>…</body></html>`. No trailing newline.
- Attributes are written `id`, then `class`, then the rest in source order, whether `id` and `class` come from shorthand or are written out. Values are always double-quoted. Flags are written bare. Void elements have no trailing slash.
- Text escapes `&` and `<`. Attribute values escape `&`, `<` and `"`.
- CSS is written as `selector{prop:value;prop:value}`. A semicolon separates a declaration from whatever follows it in the same block, and there is none before `}`. Selectors and values are otherwise unchanged.
- `javascript:` URLs are an error in `href`, `src`, `action`, `formaction`, `data` and inline links.

## Grammar

The rest of the line after `@use`, `@data`, `@pages`, `@font`, `@markdown`, `@style`, `@for` and `@if`, and the inside of `@props`, are described above.

```ebnf
file       = { line } ;
line       = INDENT ( comment | directive | element | call | text ) NEWLINE ;
comment    = "//" { any } ;
directive  = "@" ( "page" | "head" | "theme" | "style" | "use" | "props" | "slot" | "data" | "for" | "if" | "else" | "markdown" | "pages" | "font" ) ;       (* body is its indented block *)
element    = head { SP attr } [ SP text ] ;
head       = tag { shorthand } | shorthand { shorthand } ;
shorthand  = "." name | "#" name ;
call       = upper { letter | digit } { SP attr } [ SP text ] ;
attr       = attr-name [ "=" ( bare | value | string ) ] ;
value      = "{" name { "." name } "}" ;
name       = lower { lower | digit | "_" } ;
text       = string ;
tag        = lower { lower | digit | "-" } ;
name       = ( letter | "_" | "-" ) { letter | digit | "_" | "-" } ;
attr-name  = ( letter | "_" ) { letter | digit | "_" | "-" | ":" } ;
```
