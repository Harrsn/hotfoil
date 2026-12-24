/// <reference types="tree-sitter-cli/dsl" />
// The structure of `.foil` files, for highlighting and navigation. It accepts
// more than the compiler does: finding mistakes is the compiler's job.

const NAME = /[a-zA-Z_-][a-zA-Z0-9_-]*/;

/** Lines that are indented further. */
const block = ($, line) => seq($._indent, repeat1(line), $._dedent);

module.exports = grammar({
  name: "foil",

  externals: ($) => [$._newline, $._indent, $._dedent],
  extras: ($) => [/[ \r\n]/, $.comment],

  rules: {
    source_file: ($) => repeat($._line),

    comment: () => token(prec(-1, /\/\/[^\n]*/)),

    _line: ($) => choice($.style, $.entries, $.directive, $.call, $.element, $.text),
    _children: ($) => block($, $._line),

    // `@page`, `@theme` and `@props`.
    entries: ($) =>
      seq(field("name", alias(choice("@page", "@theme", "@props"), $.keyword)), $._newline,
        optional(block($, $.entry))),
    entry: ($) =>
      seq(field("name", alias(/[a-zA-Z_-][\w-]*:/, $.key)), field("value", optional($.value)), $._newline),
    value: () => token(prec(-2, /[^\s][^\n]*/)),

    directive: ($) =>
      seq(field("name", alias(/@[a-z]+/, $.keyword)), repeat($._argument), $._newline, optional($._children)),
    _argument: ($) =>
      choice($.quoted, $.number, $.component, $.path, alias(choice("as", "from", "in", "italic"), $.word)),
    quoted: () => /"[^"\n]*"/,
    number: () => /\d+(-\d+)?/,
    component: () => /[A-Z][A-Za-z0-9]*/,
    path: () => /[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*/,

    call: ($) =>
      seq(field("name", $.component), repeat($.attribute), optional($.string), $._newline, optional($._children)),

    element: ($) =>
      seq(
        choice(
          seq(field("tag", $.tag), repeat(choice($.class, $.id))),
          seq(alias(/\.[a-zA-Z_-][\w-]*/, $.class), repeat(choice($.class, $.id))),
          seq(alias(/#[a-zA-Z_-][\w-]*/, $.id), repeat(choice($.class, $.id))),
        ),
        repeat($.attribute), optional($.string), $._newline, optional($._children),
      ),
    tag: () => /[a-z][a-z0-9-]*/,
    class: () => token.immediate(/\.[a-zA-Z_-][\w-]*/),
    id: () => token.immediate(/#[a-zA-Z_-][\w-]*/),

    attribute: ($) =>
      prec.right(seq(field("name", alias(/[a-zA-Z_][\w:-]*/, $.attribute_name)),
        optional(seq(token.immediate("="), field("value", choice($.string, $.interpolation, $.bare)))))),
    bare: () => token.immediate(/[^\s"{}]+/),

    text: ($) => seq($.string, $._newline),
    string: ($) =>
      seq('"', repeat(choice($.escape, $.interpolation, $.code, $.markup, $._characters)), token.immediate('"')),
    _characters: () => token.immediate(prec(1, /[^"\\{`*\[\]()\n]+/)),
    // What these mean depends on what is around them.
    markup: () => token.immediate(/\*\*?|\[|\]\([^)\n"]*\)|\]|\(|\)/),
    escape: () => token.immediate(/\\./),
    code: () => token.immediate(/`[^`\n]*`/),
    interpolation: ($) =>
      seq(choice("{", token.immediate("{")), alias(token.immediate(/[a-z][a-z0-9_.]*/), $.path), token.immediate("}")),

    style: ($) =>
      seq(alias("@style", $.keyword), optional(alias("global", $.word)), $._newline,
        optional(block($, $._style_line))),
    _style_line: ($) => choice($.declaration, $.rule),
    declaration: ($) =>
      seq(field("property", $.property), field("value", $.css_value), $._newline),
    property: () => token(prec(2, /-{0,2}[a-zA-Z][\w-]*: +/)),
    css_value: ($) => repeat1(choice($.token, $._css_text)),
    rule: ($) => seq($.selector, $._newline, optional(block($, $._style_line))),
    selector: ($) => repeat1(choice($.token, $._css_text)),
    token: () => token(prec(1, new RegExp("\\$" + NAME.source))),
    _css_text: () => token(prec(-2, /[^\s$][^\n$]*/)),
  },
});
