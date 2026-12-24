//! Element names, used to catch misspelled tags while parsing.
//!
//! This is all the parser knows about HTML. What an element may contain, and
//! which ones HotFoil reserves, is decided by the compiler.

/// Every element in the HTML standard's index, sorted.
/// `svg` and `math` are left out: the grammar cannot express their contents.
const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "selectedcontent",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// Whether `tag` is a standard element or could be a custom one.
pub(crate) fn is_known(tag: &str) -> bool {
    tag.contains('-') || is_element(tag)
}

/// The standard element closest to a misspelled `tag`.
pub(crate) fn closest_tag(tag: &str) -> Option<&'static str> {
    closest(tag, TAGS)
}

/// Every standard HTML element, sorted.
#[must_use]
pub fn elements() -> &'static [&'static str] {
    TAGS
}

/// Whether `name` is a standard HTML element.
#[must_use]
pub fn is_element(name: &str) -> bool {
    TAGS.binary_search(&name).is_ok()
}

/// The candidate closest to `word`, if one is close enough to be a likely typo.
#[must_use]
pub fn closest<'c>(word: &str, candidates: &[&'c str]) -> Option<&'c str> {
    // In a short word, two edits reach something unrelated.
    let limit = if word.len() <= 4 { 1 } else { 2 };
    candidates
        .iter()
        .filter(|c| c.len().abs_diff(word.len()) <= limit)
        .map(|c| (distance(word.as_bytes(), c.as_bytes()), *c))
        .filter(|(d, _)| *d <= limit)
        .min()
        .map(|(_, c)| c)
}

/// Edit distance where swapping two neighbours counts as one edit.
fn distance(a: &[u8], b: &[u8]) -> usize {
    let mut before = vec![0; b.len() + 1];
    let mut above: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let changed = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (above[j] + 1)
                .min(row[j - 1] + 1)
                .min(above[j - 1] + changed);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut above, row);
    }
    above[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_for_binary_search() {
        assert!(TAGS.is_sorted());
    }

    #[test]
    fn suggests_only_likely_typos() {
        assert_eq!(closest_tag("dvi"), Some("div"));
        assert_eq!(closest_tag("buton"), Some("button"));
        assert_eq!(closest_tag("sectoin"), Some("section"));
        assert_eq!(closest_tag("image"), Some("img"));
        assert_eq!(closest_tag("svg"), None);
        assert_eq!(closest_tag("paragraph"), None);
    }
}
