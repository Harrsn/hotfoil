# 0004: Components

**Status:** accepted, December 2026

Sites are full of component calls, so changing how they work later would mean editing every file. These three choices were made before any code.

## Props

**A. Typed, and required unless there is a default.** A missing, misspelled or mistyped prop is an error at the call. Costs a line per prop.
**B. Names only.** Shorter, but a wrong value goes unnoticed.
**C. No declaration.** Shortest, but a typo inside a component looks like a new prop.

A. Relaxing it later breaks nobody, and tightening B or C would break everyone.

## Content

**A. One `@slot`, with optional fallback content.** Covers cards and page layouts.
**B. Named slots as well.** More flexible, and more syntax at every call.
**C. Content as props.** No slots, but markup inside attributes.

A. Named slots can be added without breaking anything, once a real page needs them.

## Styles

**A. Rename classes when compiling.** Works in every browser. A selector has to include a class, so `a` alone is an error.
**B. CSS `@scope`.** Allows any selector, but a browser without it drops the styles.
**C. An attribute on every element.** Allows any selector, but makes every page larger.

A.

## Consequences

- Types make every file checkable on its own, once, however many pages use it. That takes a second walk over the tree, which added about a fifth to compiling a page without components.
- The suffix is a hash of the component's path, not of its contents. HTML and CSS are always written together, so nothing depends on it changing, and class names stay put while someone edits the styles.
- Only classes that the component's own `@style` names are renamed. Others are left for the page to style.
- `.card a` in a component also reaches links that a page puts in its slot.
- `@keyframes` names are shared by the whole page.
- Expansion can grow exponentially, so a page is limited in size and depth.
