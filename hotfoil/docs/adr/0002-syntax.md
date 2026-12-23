# 0002: Indentation-based syntax

**Status:** accepted, December 2026

## Options

**A. Indentation**

```foil
main
  .card
    h2 "Title"
    p "Some *text*."
```

The least punctuation, and closing-tag mistakes cannot happen. Large moves need re-indenting, and Pug and Haml show that some people dislike it.

**B. Braces**

```text
main {
  .card {
    h2 "Title"
    p "Some *text*."
  }
}
```

Easy to paste and auto-format. Noisier, and it brings back mismatched delimiters.

**C. Markdown first**

```text
# Title

Some *text*.

:::card
...
:::
```

Best for prose. Weak for layout, where it falls back to embedded HTML or special blocks.

## Decision

A, chosen over B. Braces are easier to paste and auto-format, but a formatter and editor support can close that gap for indentation, while nothing removes the extra punctuation from braces. A is also the shortest for page layout, which is most of what people write in `.foil`. Long prose will come from Markdown files in Phase 2, which covers most of the case for C.

Three rules limit the known problems with indentation: exactly two spaces, no tabs, and no whitespace added to output. CSS keeps its standard property names, so there is only one new syntax to learn.
