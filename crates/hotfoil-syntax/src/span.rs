/// A half-open byte range into a source file.
///
/// Offsets are `u32`, which keeps AST nodes small and caps a file at 4 GiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// Byte offset of the first byte.
    pub start: u32,
    /// Byte offset one past the last byte.
    pub end: u32,
}

/// A one-based source position. Columns count characters, not bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineCol {
    /// One-based line number.
    pub line: u32,
    /// One-based column number.
    pub col: u32,
}

impl Span {
    /// Creates a span covering `start..end`.
    #[must_use]
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    /// Resolves the start of this span against its source text.
    ///
    /// Scans from the top of the file, so call it only when reporting errors.
    /// Offsets past the end, or inside a character, are moved back to the
    /// nearest valid boundary.
    #[must_use]
    pub fn line_col(self, source: &str) -> LineCol {
        let mut at = (self.start as usize).min(source.len());
        while !source.is_char_boundary(at) {
            at -= 1;
        }
        let before = &source[..at];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        // A leading byte order mark is skipped, so it is not a column either.
        let line = &before[line_start..];
        let line = match line.strip_prefix('\u{feff}') {
            Some(rest) if line_start == 0 => rest,
            _ => line,
        };
        LineCol {
            line: 1 + before.bytes().filter(|b| *b == b'\n').count() as u32,
            col: 1 + line.chars().count() as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_lines_and_characters() {
        let src = "h1 \"é\"\np \"x\"";
        assert_eq!(Span::new(0, 1).line_col(src), LineCol { line: 1, col: 1 });
        let p = src.find("p ").unwrap() as u32;
        assert_eq!(
            Span::new(p, p + 1).line_col(src),
            LineCol { line: 2, col: 1 }
        );
        // Byte 6 is the closing quote; `é` is two bytes but one column.
        assert_eq!(Span::new(6, 7).line_col(src), LineCol { line: 1, col: 6 });
    }

    #[test]
    fn byte_order_mark_is_not_a_column() {
        let src = "\u{feff}p x\nq";
        assert_eq!(Span::new(3, 4).line_col(src), LineCol { line: 1, col: 1 });
        assert_eq!(Span::new(5, 6).line_col(src), LineCol { line: 1, col: 3 });
        assert_eq!(Span::new(7, 8).line_col(src), LineCol { line: 2, col: 1 });
        assert_eq!(Span::new(0, 0).line_col(src), LineCol { line: 1, col: 1 });
    }

    #[test]
    fn clamps_bad_offsets() {
        assert_eq!(
            Span::new(99, 99).line_col("ab"),
            LineCol { line: 1, col: 3 }
        );
        assert_eq!(Span::new(1, 2).line_col("é"), LineCol { line: 1, col: 1 });
    }
}
