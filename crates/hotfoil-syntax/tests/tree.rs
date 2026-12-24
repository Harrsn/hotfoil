//! What valid source parses to.

use hotfoil_syntax::{Ast, Node, NodeKind, Part, PropType, Str, parse};

fn text(s: Str<'_>) -> String {
    s.parts()
        .map(|part| match part {
            Part::Text(text) => text.to_owned(),
            Part::Value(name, _) => format!("${name}$"),
        })
        .collect()
}

fn write_node(ast: &Ast<'_>, node: &Node<'_>, depth: usize, out: &mut String) {
    let line = match node.kind {
        NodeKind::Element(e) => {
            let mut line = e.tag.to_owned();
            if let Some(id) = e.id() {
                line += &format!(" #{id}");
            }
            for class in e.classes() {
                line += &format!(" .{class}");
            }
            for attr in ast.attrs(&e) {
                line += &match attr.value {
                    Some(v) => format!(" {}=<{}>", attr.name, text(v)),
                    None => format!(" {}", attr.name),
                };
            }
            line
        }
        NodeKind::Text(s) => format!("text <{}>", text(s)),
        NodeKind::Emphasis => "em".into(),
        NodeKind::Strong => "strong".into(),
        NodeKind::Code(s) => format!("code <{}>", text(s)),
        NodeKind::Link { url } => format!("link <{}>", text(url)),
        NodeKind::Call(call) => {
            let mut line = format!("call {}", call.name);
            for arg in ast.args(&call) {
                line += &match arg.value {
                    Some(v) => format!(" {}=<{}>", arg.name, text(v)),
                    None => format!(" {}", arg.name),
                };
            }
            line
        }
        NodeKind::Slot => "slot".into(),
        NodeKind::For { item, list } => format!("for <{item}> <{list}>"),
        NodeKind::If { condition } => format!("if <{condition}>"),
        NodeKind::Else => "else".into(),
        NodeKind::Markdown { path } => format!("markdown <{path}>"),
        NodeKind::Rule { prelude } => format!("rule <{prelude}>"),
        NodeKind::Declaration { property, value } => format!("decl <{property}> <{value}>"),
    };
    out.push_str(&format!("{}{line}\n", "  ".repeat(depth)));
    for child in ast.children(node) {
        write_node(ast, child, depth + 1, out);
    }
}

fn outline<'a, 's: 'a>(ast: &Ast<'s>, nodes: impl Iterator<Item = &'a Node<'s>>) -> String {
    let mut out = String::new();
    for node in nodes {
        write_node(ast, node, 0, &mut out);
    }
    out
}

#[track_caller]
fn valid(source: &str) -> Ast<'_> {
    let result = parse(source);
    assert_eq!(result.diagnostics, [], "source: {source:?}");
    result.ast
}

#[track_caller]
fn body(source: &str) -> String {
    let ast = valid(source);
    outline(&ast, ast.body())
}

#[track_caller]
fn style(source: &str) -> String {
    let ast = valid(source);
    outline(&ast, ast.style())
}

#[test]
fn fixture_001() {
    let ast = valid(include_str!(
        "../../hotfoil-compiler/tests/fixtures/001-basic/input.foil"
    ));
    let page = ast.page.unwrap();
    assert_eq!(
        (page.title, page.description, page.lang),
        (Some("Basic"), None, Some("en"))
    );
    let theme: Vec<_> = ast.theme.iter().map(|t| (t.name, t.value)).collect();
    assert_eq!(theme, [("brand", "#b3411e")]);
    assert_eq!(
        outline(&ast, ast.style()),
        "\
rule <a>
  decl <color> <$brand>
  rule <&:hover>
    decl <color> <black>
rule <@media (max-width: 30rem)>
  rule <.hero>
    decl <padding> <0 1rem>
"
    );
    assert_eq!(
        outline(&ast, ast.body()),
        "\
main
  div .hero
    h1
      text <Basic>
    img src=</logo.svg> alt=<The logo> width=<64> height=<64>
  p #next .links .small
    text <Read >
    a href=<https://example.com/docs>
      text <the docs>
    text <.>
"
    );
}

#[test]
fn fixture_002() {
    let ast = valid(include_str!(
        "../../hotfoil-compiler/tests/fixtures/002-inline-and-escaping/input.foil"
    ));
    let page = ast.page.unwrap();
    assert_eq!(page.title, Some("Fish & <Chips>"));
    assert_eq!(page.description, Some("\"Quoted\" & escaped"));
    assert_eq!(ast.style().count(), 0);
    assert_eq!(
        outline(&ast, ast.body()),
        "\
p
  text <Fish & chips cost < $5 and >
  em
    text <taste>
  text < >
  strong
    text <great>
  text <.>
p
  text <Run >
  code <a < b>
  text <, see >
  link </docs?a=1&b=2>
    text <the docs>
  text <, escape *stars* and \"quotes\".>
input type=<checkbox> checked data-label=<a \"b\" & c>
p
  text <Braces are reserved, so write { and }.>
"
    );
}

#[test]
fn examples() {
    valid(include_str!("../../../examples/hello/index.foil"));
    let source = include_str!("../../../examples/target-v1/index.foil");
    let ast = valid(source);
    assert_eq!(ast.data.len(), 1);
    assert_eq!(
        (ast.data[0].name, ast.data[0].path),
        ("coffees", "data/coffees.toml")
    );
}

#[test]
fn loops_and_conditions() {
    let source = "\
@for  a_1  in  shop.coffees.all
  @if a_1.sold
    p \"{a_1.name.first}\"

  // still the same pair
  @else
    b
@if x
@else
";
    let ast = valid(source);
    assert_eq!(
        outline(&ast, ast.body()),
        "\
for <a_1> <shop.coffees.all>
  if <a_1.sold>
    p
      text <$a_1.name.first$>
  else
    b
if <x>
else
"
    );
    let line = ast.body().next().unwrap().span;
    assert!(source[..line.end as usize].ends_with(" shop.coffees.all"));
}

#[test]
fn empty_sources() {
    for source in ["", "\u{feff}", "\n\n", "  \n\t\n", "// only a comment"] {
        assert_eq!(body(source), "");
    }
}

#[test]
fn byte_order_mark_and_crlf_change_nothing() {
    let unix = "@page\n  title: T\n\nmain\n  p \"x\"\n";
    let windows = format!("\u{feff}{}", unix.replace('\n', "\r\n"));
    let ast = valid(&windows);
    assert_eq!(ast.page.unwrap().title, Some("T"));
    assert_eq!(outline(&ast, ast.body()), body(unix));
}

#[test]
fn comments_only_start_lines() {
    let source = "main\n  p \"a // b\"\n// here\n      // or here\n  a href=//cdn.example/x\n";
    assert_eq!(
        body(source),
        "main\n  p\n    text <a // b>\n  a href=<//cdn.example/x>\n"
    );
}

#[test]
fn elements() {
    assert_eq!(body(".card"), "div .card\n");
    assert_eq!(body("#main.a.b"), "div #main .a .b\n");
    assert_eq!(body("my-card.a#b.c"), "my-card #b .a .c\n");
    assert_eq!(body("h1   "), "h1\n");
    assert_eq!(body("p  hidden   \"x\""), "p hidden\n  text <x>\n");
    assert_eq!(body("p \"\""), "p\n");
    assert_eq!(body("\"loose\""), "text <loose>\n");
    assert_eq!(
        body(r#"a href=/x?a=b title="" data-p=C:\dir"#),
        "a href=</x?a=b> title=<> data-p=<C:\\dir>\n"
    );
}

#[test]
fn attributes_with_values_keep_their_case() {
    assert_eq!(body("p dataX=1 aB=\"\""), "p dataX=<1> aB=<>\n");
}

#[test]
fn blocks_close_at_any_lower_level() {
    assert_eq!(
        body("main\n  ul\n    li\n      b\n  p\nfooter\n"),
        "main\n  ul\n    li\n      b\n  p\nfooter\n"
    );
}

#[test]
fn inline_forms_nest() {
    assert_eq!(
        body(r#""*a **b** c*""#),
        "em\n  text <a >\n  strong\n    text <b>\n  text < c>\n"
    );
    assert_eq!(body(r#""***x***""#), "strong\n  em\n    text <x>\n");
    assert_eq!(
        body(r#""*a **b***""#),
        "em\n  text <a >\n  strong\n    text <b>\n"
    );
    assert_eq!(
        body(r#""**[a `b`](/c)**""#),
        "strong\n  link </c>\n    text <a >\n    code <b>\n"
    );
    assert_eq!(body(r#""`*a* [b] \` \\`""#), "code <*a* [b] ` \\>\n");
}

#[test]
fn values() {
    assert_eq!(
        body(r#"a.x href={url} title="\{{a_1}\}" "**{b}** `{c}` [{d}](/{e}?x)""#),
        "a .x href=<$url$> title=<{$a_1$}>\n  strong\n    text <$b$>\n  text < >\n  code <$c$>\n  text < >\n  link </$e$?x>\n    text <$d$>\n"
    );
}

#[test]
fn components() {
    let source = "\
@use \"components/ui/card.foil\" as Card
@props
  title: string
  href: url = /
  size: number = \"1 \\\"2\\\"\"
  wide: bool
main
  Card title=\"x {title}\" wide \"text\"
    @slot
      p
";
    let ast = valid(source);
    assert_eq!(ast.uses.len(), 1);
    assert_eq!(
        (ast.uses[0].path, ast.uses[0].name),
        ("components/ui/card.foil", "Card")
    );
    let props: Vec<_> = ast
        .props
        .iter()
        .map(|p| (p.name, p.kind, p.default.and_then(|d| d.value).map(text)))
        .collect();
    assert_eq!(
        props,
        [
            ("title", PropType::String, None),
            ("href", PropType::Url, Some("/".into())),
            ("size", PropType::Number, Some("1 \"2\"".into())),
            ("wide", PropType::Bool, None),
        ]
    );
    assert_eq!(
        outline(&ast, ast.body()),
        "main\n  call Card title=<x $title$> wide\n    text <text>\n    slot\n      p\n"
    );
}

#[test]
fn styles_join_in_order_and_split_by_indentation() {
    let source = "\
@style
  a:hover
    color:red
p
@style
  .b[href$=\".pdf\"]

    // not a declaration
    content: \"{;}\"
    --gap: calc(1px + $gap)
";
    assert_eq!(
        style(source),
        "\
rule <a:hover>
  decl <color> <red>
rule <.b[href$=\".pdf\"]>
  decl <content> <\"{;}\">
  decl <--gap> <calc(1px + $gap)>
"
    );
    assert_eq!(body(source), "p\n");
}

#[test]
fn global_styles_listings_and_markdown() {
    let source = "\
@pages posts from \"pages/blog\"
@style  global
  body
    margin: 0
@style
  .a
    b: c
@style global
  a
    d: e
main
  @markdown \"text/x.md\"
  p
";
    let ast = valid(source);
    assert_eq!(
        outline(&ast, ast.global_style()),
        "rule <body>\n  decl <margin> <0>\nrule <a>\n  decl <d> <e>\n"
    );
    assert_eq!(outline(&ast, ast.style()), "rule <.a>\n  decl <b> <c>\n");
    assert_eq!(
        outline(&ast, ast.body()),
        "main\n  markdown <text/x.md>\n  p\n"
    );
    assert_eq!(
        (ast.listings[0].name, ast.listings[0].directory),
        ("posts", "pages/blog")
    );
}

#[test]
fn spans_point_at_the_source() {
    let source = "main\n  p#x hidden \"a *b*\"\n";
    let ast = valid(source);
    let at = |s: hotfoil_syntax::Span| &source[s.start as usize..s.end as usize];
    let main = ast.body().next().unwrap();
    let p = ast.children(main).next().unwrap();
    assert_eq!((at(main.span), at(p.span)), ("main", "p#x"));
    let NodeKind::Element(element) = p.kind else {
        panic!("not an element")
    };
    assert_eq!(at(ast.attrs(&element)[0].span), "hidden");
    let theme = valid("@theme\n  ink:  #111  \n").theme;
    assert_eq!((theme[0].span.start, theme[0].span.end), (9, 19));

    let inline: Vec<_> = ast.children(p).map(|n| at(n.span)).collect();
    assert_eq!(inline, ["a ", "*b*"]);
}
