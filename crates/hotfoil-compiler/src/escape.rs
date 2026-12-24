//! Escaping, by where in the output the text goes. All text passes through
//! here on its way out, except CSS, which has checks of its own.

/// Appends text between tags.
pub(crate) fn text(out: &mut String, text: &str) {
    escaped(out, text, |b| match b {
        b'&' => Some("&amp;"),
        b'<' => Some("&lt;"),
        _ => None,
    });
}

/// Appends text inside a double-quoted attribute value.
pub(crate) fn attribute(out: &mut String, text: &str) {
    escaped(out, text, |b| match b {
        b'&' => Some("&amp;"),
        b'<' => Some("&lt;"),
        b'"' => Some("&quot;"),
        _ => None,
    });
}

fn escaped(out: &mut String, text: &str, escape: impl Fn(u8) -> Option<&'static str>) {
    let mut from = 0;
    for (i, b) in text.bytes().enumerate() {
        if let Some(replacement) = escape(b) {
            out.push_str(&text[from..i]);
            out.push_str(replacement);
            from = i + 1;
        }
    }
    out.push_str(&text[from..]);
}
