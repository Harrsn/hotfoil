//! Markdown files: front matter, and rendering to HTML.
//!
//! The parser is a library, but the HTML is written here, so that escaping
//! follows the same rules as everywhere else. Raw HTML is shown as text.

use std::collections::HashMap;

use hotfoil_syntax::{MAX_SOURCE_BYTES, Span};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::MAX_PAGE_BYTES;
use crate::assets::{Assets, Images, open_picture};
use crate::check::is_javascript;
use crate::data::{ParsedTable, parse_table};
use crate::escape;
use crate::report::Reporter;

/// The line before and after front matter.
const FENCE: &str = "+++";

/// A parsed and rendered Markdown file.
pub(crate) struct MarkdownFile<'s> {
    pub(crate) path: &'s str,
    pub(crate) source: &'s str,
    /// The TOML at the start, or `None` if there is none or it is not valid.
    pub(crate) front: Option<ParsedTable<'s>>,
    pub(crate) html: String,
    pub(crate) images: Images,
    /// Whether it could be read. If not, everything looks missing.
    pub(crate) parsed: bool,
    pub(crate) report: Reporter,
}

impl<'s> MarkdownFile<'s> {
    /// Reads a file. Its text is rendered only if `render_text` is set, which
    /// is most of the work and which a listing has no use for.
    pub(crate) fn new(
        path: &'s str,
        source: &'s str,
        render_text: bool,
        assets: Option<&Assets>,
    ) -> Self {
        let mut file = Self {
            path,
            source,
            front: None,
            html: String::new(),
            images: Images::default(),
            parsed: true,
            report: Reporter::default(),
        };
        if source.len() > MAX_SOURCE_BYTES {
            let message = "Markdown file is larger than 4 MiB";
            file.report.report(Span::new(0, 0), message);
            file.parsed = false;
            return file;
        }
        let start = if source.starts_with('\u{feff}') { 3 } else { 0 };
        let mut content = start;
        match front_matter(&source[start..]) {
            Some(Ok((toml, end))) => {
                let offset = start + toml.start;
                file.front =
                    parse_table(&source[offset..start + toml.end], offset, &mut file.report);
                file.parsed = file.front.is_some();
                content = start + end;
            }
            Some(Err(())) => {
                file.report
                    .report(
                        Span::new(start as u32, (start + FENCE.len()) as u32),
                        "front matter is not closed",
                    )
                    .help("end it with a line that has only `+++`");
                file.parsed = false;
                return file;
            }
            None => {}
        }
        if render_text {
            (file.html, file.images) =
                render(&source[content..], content, assets, &mut file.report);
        }
        file
    }
}

/// Finds TOML between two `+++` lines at the start. Returns where it is and
/// where the content after it starts, or an error if it does not end.
fn front_matter(source: &str) -> Option<Result<(std::ops::Range<usize>, usize), ()>> {
    let mut at = 0;
    let mut lines = source.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != FENCE {
        return None;
    }
    at += first.len();
    let start = at;
    for line in lines {
        if line.trim_end() == FENCE {
            return Some(Ok((start..at, at + line.len())));
        }
        at += line.len();
    }
    Some(Err(()))
}

struct Renderer<'a> {
    out: String,
    report: &'a mut Reporter,
    assets: Option<&'a Assets>,
    images: Images,
    /// Whether the current image is in a `<picture>`.
    in_picture: bool,
    /// Inside an image, everything is alternative text.
    alt: Option<String>,
    /// Inside a heading, where its tag ends and its text so far.
    heading: Option<(usize, String)>,
    /// How often each heading id was wanted.
    ids: HashMap<String, usize>,
    alignments: Vec<Alignment>,
    column: usize,
    in_head: bool,
}

fn render(
    source: &str,
    offset: usize,
    assets: Option<&Assets>,
    report: &mut Reporter,
) -> (String, Images) {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut renderer = Renderer {
        out: String::with_capacity(source.len() + source.len() / 4),
        report,
        assets,
        images: Images::default(),
        in_picture: false,
        alt: None,
        heading: None,
        ids: HashMap::new(),
        alignments: Vec::new(),
        column: 0,
        in_head: false,
    };
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        let span = Span::new((range.start + offset) as u32, (range.end + offset) as u32);
        renderer.event(event, span);
        // The parser fills up short table rows, so a small file with a wide
        // table can ask for a huge one.
        if renderer.out.len() > MAX_PAGE_BYTES {
            renderer
                .report
                .report(span, "this Markdown makes too much HTML");
            break;
        }
    }
    (renderer.out, renderer.images)
}

impl Renderer<'_> {
    fn event(&mut self, event: Event<'_>, span: Span) {
        match event {
            Event::Start(tag) => self.start(tag, span),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(text) => {
                if self.alt.is_none() {
                    self.out.push_str("<code>");
                }
                self.text(&text);
                if self.alt.is_none() {
                    self.out.push_str("</code>");
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                let html: &str = &html;
                let is_comment = html.trim_start().starts_with("<!--");
                if !is_comment {
                    self.text(html);
                }
            }
            Event::SoftBreak => self.text("\n"),
            Event::HardBreak if self.alt.is_some() => self.text(" "),
            Event::HardBreak => self.out.push_str("<br>"),
            Event::Rule => self.out.push_str("<hr>"),
            // Only options that are off produce the others.
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, heading)) = &mut self.heading {
            heading.push_str(text);
        }
        match &mut self.alt {
            Some(alt) => alt.push_str(text),
            None => escape::text(&mut self.out, text),
        }
    }

    fn start(&mut self, tag: Tag<'_>, span: Span) {
        if self.alt.is_some() {
            return;
        }
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.out.push_str("<p>"),
            Tag::Heading { level, .. } => {
                self.out.push_str("<h");
                self.out.push(char::from(b'0' + level as u8));
                self.heading = Some((self.out.len(), String::new()));
                self.out.push('>');
            }
            Tag::BlockQuote(_) => self.out.push_str("<blockquote>"),
            Tag::CodeBlock(kind) => {
                self.out.push_str("<pre><code");
                if let CodeBlockKind::Fenced(info) = kind
                    && let Some(language) = info.split_ascii_whitespace().next()
                {
                    self.out.push_str(" class=\"language-");
                    escape::attribute(&mut self.out, language);
                    self.out.push('"');
                }
                self.out.push('>');
            }
            Tag::List(Some(1)) => self.out.push_str("<ol>"),
            Tag::List(Some(start)) => {
                self.out.push_str("<ol start=\"");
                self.out.push_str(&start.to_string());
                self.out.push_str("\">");
            }
            Tag::List(None) => self.out.push_str("<ul>"),
            Tag::Item => self.out.push_str("<li>"),
            Tag::Emphasis => self.out.push_str("<em>"),
            Tag::Strong => self.out.push_str("<strong>"),
            Tag::Strikethrough => self.out.push_str("<del>"),
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                self.check_url(&dest_url, span);
                self.out.push_str("<a href=\"");
                if link_type == LinkType::Email {
                    self.out.push_str("mailto:");
                }
                escape::attribute(&mut self.out, &dest_url);
                self.title(&title);
                self.out.push('>');
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.check_url(&dest_url, span);
                self.image(&dest_url, span);
                self.title(&title);
                self.alt = Some(String::new());
            }
            Tag::Table(alignments) => {
                self.alignments = alignments;
                self.out.push_str("<table>");
            }
            Tag::TableHead => {
                self.in_head = true;
                self.column = 0;
                self.out.push_str("<thead><tr>");
            }
            Tag::TableRow => {
                self.column = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableCell => {
                self.out.push_str(if self.in_head { "<th" } else { "<td" });
                let align = match self.alignments.get(self.column) {
                    Some(Alignment::Left) => Some("left"),
                    Some(Alignment::Center) => Some("center"),
                    Some(Alignment::Right) => Some("right"),
                    _ => None,
                };
                if let Some(align) = align {
                    self.out.push_str(" style=\"text-align:");
                    self.out.push_str(align);
                    self.out.push('"');
                }
                self.out.push('>');
                self.column += 1;
            }
            _ => {}
        }
    }

    /// Writes an image up to the end of its address.
    fn image(&mut self, src: &str, span: Span) {
        let mut attributes = String::new();
        match self.assets.map(|assets| assets.image(src)) {
            None => {}
            Some(Ok(Some((url, image)))) => {
                self.in_picture = !image.avif.is_empty();
                if self.in_picture {
                    open_picture(&mut self.out, image, None, image.width, true);
                }
                // Text comes first in most Markdown, so its images can wait.
                attributes = format!(
                    " width=\"{}\" height=\"{}\" loading=\"lazy\"",
                    image.width, image.height
                );
                self.images.used.insert(url.to_owned());
                self.images.sized = true;
                self.images.pictures |= self.in_picture;
            }
            Some(Ok(None)) => {
                self.report
                    .report(span, "the size of this image is not known")
                    .help("put it in `public`, and write its path there, such as `/photo.jpg`");
            }
            Some(Err((message, help))) => {
                let report = self.report.report(span, message);
                if let Some(help) = help {
                    report.help(help);
                }
            }
        }
        self.out.push_str("<img");
        self.out.push_str(&attributes);
        self.out.push_str(" src=\"");
        escape::attribute(&mut self.out, src);
    }

    /// Ends the URL attribute, with a title after it if there is one.
    fn title(&mut self, title: &str) {
        self.out.push('"');
        if !title.is_empty() {
            self.out.push_str(" title=\"");
            escape::attribute(&mut self.out, title);
            self.out.push('"');
        }
    }

    fn check_url(&mut self, url: &str, span: Span) {
        if is_javascript([url]) {
            self.report
                .report(span, "`javascript:` URLs are not allowed");
        }
    }

    fn end(&mut self, tag: TagEnd) {
        if self.alt.is_some() && tag != TagEnd::Image {
            return;
        }
        let closing = match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => {
                // What is left of a block with only a comment in it.
                if self.out.ends_with("<p>") {
                    self.out.truncate(self.out.len() - "<p>".len());
                    return;
                }
                "</p>"
            }
            TagEnd::Heading(level) => {
                if let Some((at, text)) = self.heading.take() {
                    let id = self.heading_id(&text);
                    self.out.insert_str(at, &format!(" id=\"{id}\""));
                }
                self.out.push_str("</h");
                self.out.push(char::from(b'0' + level as u8));
                ">"
            }
            TagEnd::BlockQuote(_) => "</blockquote>",
            TagEnd::CodeBlock => "</code></pre>",
            TagEnd::List(true) => "</ol>",
            TagEnd::List(false) => "</ul>",
            TagEnd::Item => "</li>",
            TagEnd::Emphasis => "</em>",
            TagEnd::Strong => "</strong>",
            TagEnd::Strikethrough => "</del>",
            TagEnd::Link => "</a>",
            TagEnd::Image => {
                let alt = self.alt.take().unwrap_or_default();
                self.out.push_str(" alt=\"");
                escape::attribute(&mut self.out, &alt);
                if std::mem::take(&mut self.in_picture) {
                    "\"></picture>"
                } else {
                    "\">"
                }
            }
            TagEnd::Table => "</tbody></table>",
            TagEnd::TableHead => {
                self.in_head = false;
                "</tr></thead><tbody>"
            }
            TagEnd::TableRow => "</tr>",
            TagEnd::TableCell if self.in_head => "</th>",
            TagEnd::TableCell => "</td>",
            _ => "",
        };
        self.out.push_str(closing);
    }

    /// An id made from a heading's text, so that people can link to it. It has
    /// only letters, digits and `-`, so it needs no escaping.
    fn heading_id(&mut self, text: &str) -> String {
        let mut id = String::with_capacity(text.len());
        for c in text.trim().chars() {
            if c.is_alphanumeric() {
                id.extend(c.to_lowercase());
            } else if (c == '-' || c.is_whitespace()) && !id.ends_with('-') {
                id.push('-');
            }
        }
        let id = match id.trim_matches('-') {
            "" => "section",
            id => id,
        };
        let mut unique = id.to_owned();
        loop {
            let count = self.ids.entry(unique.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                return unique;
            }
            // Remember on the plain id how far the numbers have come.
            let number = self.ids.get(id).copied().unwrap_or(2);
            unique = format!("{id}-{number}");
            if self.ids.contains_key(&unique)
                && let Some(count) = self.ids.get_mut(id)
            {
                *count += 1;
            }
        }
    }
}
