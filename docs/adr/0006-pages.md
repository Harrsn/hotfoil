# 0006: Pages, Markdown and shared themes

**Status:** accepted, December 2026

## Where pages live

**A. `.foil` files directly in the site directory, and everything in `pages/`.** A small site needs no directories, and in a larger one every `.foil` file outside `pages/` is a component.
**B. Only `pages/`.** One rule, but the smallest site needs a directory.
**C. Everywhere, with components marked.** Forgetting the mark publishes a component.

A.

## Markdown

`pulldown-cmark` reads it. HotFoil writes the HTML itself, so escaping follows the same rules as everywhere else. Raw HTML in Markdown is shown as text: content is often written by more people than templates are, and a page should not run a script because someone pasted one.

A Markdown page names its layout, a component with a `@slot`. Its front matter is passed on as props, so a layout says what it needs and a post without it is an error.

Block strings (`"""`) were planned for longer text in `.foil` files. `@markdown "file.md"` does the same without a second syntax for text, so they are dropped.

## Shared themes and styles

`@theme` can be in a component, so that a layout brings it to every page that uses it. A page can replace single values. Two components with a theme on one page are an error, because neither order would be obviously right.

`@style global` is for rules such as `body` that belong to no component. It has to be asked for, so that a component cannot reach the rest of the page by accident.

## Building only what changed

Parsed files borrow their source, so keeping them between builds would mean copying everything. HotFoil keeps finished pages instead, with the list of files that each was made from. If none of them has a new size or timestamp, the page is used as it is, without reading anything. Everything else is compiled from scratch, split over the available cores.
