//! The size of an image, from as little of the file as possible.

use std::fmt;
use std::io::{self, BufRead, Read, Seek, SeekFrom};

use image::metadata::Orientation;

/// Enough for every format except JPEG, whose size can follow large metadata.
const HEAD: u64 = 64 * 1024;

/// What the header of an image says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    /// Width in pixels, as a browser shows it.
    pub width: u32,
    /// Height in pixels, as a browser shows it.
    pub height: u32,
    /// Whether [`crate::avif`] can read it. False for animations and vectors.
    pub can_encode: bool,
}

/// Why the size of an image could not be found.
#[derive(Debug)]
pub enum InfoError {
    /// The file could not be read.
    Io(io::Error),
    /// It is not an image, or it is damaged.
    Invalid,
    /// An SVG without a size of its own.
    NoSize,
}

impl fmt::Display for InfoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Invalid => f.write_str("it is not an image, or it is damaged"),
            Self::NoSize => f.write_str("its `<svg>` has neither a size nor a `viewBox`"),
        }
    }
}

impl std::error::Error for InfoError {}

impl From<io::Error> for InfoError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Invalid,
            _ => Self::Io(error),
        }
    }
}

/// Reads the size of a JPEG, PNG, GIF, WebP, AVIF or SVG. What counts is the
/// content, as it does for browsers, and not the name of the file.
///
/// # Errors
///
/// Fails if the file cannot be read, is something else or has no size.
pub fn read_info(mut file: impl BufRead + Seek) -> Result<ImageInfo, InfoError> {
    let mut head = Vec::new();
    file.by_ref().take(HEAD).read_to_end(&mut head)?;
    let info = if head.starts_with(&[0xff, 0xd8]) {
        file.seek(SeekFrom::Start(2))?;
        jpeg(file)?
    } else {
        other(&head)?
    };
    if info.width == 0 || info.height == 0 {
        return Err(InfoError::Invalid);
    }
    Ok(info)
}

fn other(head: &[u8]) -> Result<ImageInfo, InfoError> {
    let size = |width, height, can_encode| ImageInfo {
        width,
        height,
        can_encode,
    };
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        let (width, height) = (be32(head, 16)?, be32(head, 20)?);
        let before_pixels = find(head, b"IDAT").unwrap_or(head.len());
        let animated = find(&head[..before_pixels], b"acTL").is_some();
        return Ok(size(width, height, !animated));
    }
    if head.starts_with(b"GIF8") {
        return Ok(size(le(head, 6, 2)?, le(head, 8, 2)?, false));
    }
    if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP") {
        return match head.get(12..16) {
            Some(b"VP8X") => Ok(size(le(head, 24, 3)? + 1, le(head, 27, 3)? + 1, false)),
            Some(b"VP8L") => {
                let bits = le(head, 21, 4)?;
                Ok(size(
                    (bits & 0x3fff) + 1,
                    ((bits >> 14) & 0x3fff) + 1,
                    false,
                ))
            }
            Some(b"VP8 ") => Ok(size(
                le(head, 26, 2)? & 0x3fff,
                le(head, 28, 2)? & 0x3fff,
                false,
            )),
            _ => Err(InfoError::Invalid),
        };
    }
    if head.get(4..8) == Some(b"ftyp") {
        // The sizes of the image, its transparency and any tiles or preview.
        // The image is the largest.
        let mut largest = size(0, 0, false);
        let mut at = 0;
        while let Some(found) = find(&head[at..], b"ispe") {
            at += found + 4;
            let (width, height) = (be32(head, at + 4)?, be32(head, at + 8)?);
            if u64::from(width) * u64::from(height)
                > u64::from(largest.width) * u64::from(largest.height)
            {
                largest = size(width, height, false);
            }
        }
        if let Some(at) = find(head, b"irot")
            && head.get(at + 4).is_some_and(|angle| angle & 1 == 1)
        {
            std::mem::swap(&mut largest.width, &mut largest.height);
        }
        return Ok(largest);
    }
    svg(&String::from_utf8_lossy(head))
}

/// Walks the segments up to the one with the size. On the way is the
/// orientation, which can turn width into height.
fn jpeg(mut file: impl BufRead + Seek) -> Result<ImageInfo, InfoError> {
    let mut orientation = Orientation::NoTransforms;
    loop {
        let mut marker = [0; 2];
        file.read_exact(&mut marker)?;
        while marker == [0xff, 0xff] {
            file.read_exact(&mut marker[1..])?;
        }
        if marker[0] != 0xff {
            return Err(InfoError::Invalid);
        }
        let mut len = [0; 2];
        file.read_exact(&mut len)?;
        let len = u16::from_be_bytes(len)
            .checked_sub(2)
            .ok_or(InfoError::Invalid)?;
        match marker[1] {
            // Start of frame. The gaps are for other kinds of tables.
            0xc0..=0xcf if !matches!(marker[1], 0xc4 | 0xc8 | 0xcc) => {
                let mut frame = [0; 5];
                file.read_exact(&mut frame)?;
                let height = u32::from(u16::from_be_bytes([frame[1], frame[2]]));
                let width = u32::from(u16::from_be_bytes([frame[3], frame[4]]));
                let turned = matches!(
                    orientation,
                    Orientation::Rotate90
                        | Orientation::Rotate270
                        | Orientation::Rotate90FlipH
                        | Orientation::Rotate270FlipH
                );
                let (width, height) = if turned {
                    (height, width)
                } else {
                    (width, height)
                };
                return Ok(ImageInfo {
                    width,
                    height,
                    can_encode: true,
                });
            }
            0xe1 => {
                let mut segment = vec![0; usize::from(len)];
                file.read_exact(&mut segment)?;
                if let Some(exif) = segment.strip_prefix(b"Exif\0\0")
                    && let Some(found) = Orientation::from_exif_chunk(exif)
                {
                    orientation = found;
                }
            }
            // The pixels, without a size before them.
            0xd9 | 0xda => return Err(InfoError::Invalid),
            _ => file.seek_relative(i64::from(len))?,
        }
    }
}

/// Reads the start tag of `<svg>`. Without a width and height, browsers take
/// the shape from `viewBox`, so that is what counts here as well.
fn svg(text: &str) -> Result<ImageInfo, InfoError> {
    let start = text.find("<svg").ok_or(InfoError::Invalid)?;
    let tag = &text[start + "<svg".len()..];
    let tag = &tag[..tag.find('>').ok_or(InfoError::Invalid)?];
    let attribute = |name: &str| {
        let mut rest = tag;
        loop {
            let at = rest.find(name)?;
            let before = rest[..at].chars().next_back()?;
            rest = &rest[at + name.len()..];
            // `width`, but not `stroke-width`.
            if before.is_whitespace()
                && let Some(value) = rest.trim_start().strip_prefix('=')
            {
                let value = value.trim_start();
                let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                return value[1..].split(quote).next();
            }
        }
    };
    let pixels = |name| {
        let value: &str = attribute(name)?;
        whole(value.trim().trim_end_matches("px"))
    };
    let (width, height) = match (pixels("width"), pixels("height")) {
        (Some(width), Some(height)) => (width, height),
        (width, height) => {
            let view = attribute("viewBox").ok_or(InfoError::NoSize)?;
            let mut numbers = view
                .split([' ', ',', '\n', '\t'])
                .filter(|part| !part.is_empty())
                .skip(2)
                .filter_map(|part| part.parse::<f64>().ok())
                .filter(|number| number.is_finite() && *number > 0.0);
            let (Some(across), Some(down)) = (numbers.next(), numbers.next()) else {
                return Err(InfoError::NoSize);
            };
            let ratio = down / across;
            let (width, height) = match (width, height) {
                (Some(width), _) => (f64::from(width), f64::from(width) * ratio),
                (_, Some(height)) => (f64::from(height) / ratio, f64::from(height)),
                _ => (across, down),
            };
            (round(width), round(height))
        }
    };
    Ok(ImageInfo {
        width,
        height,
        can_encode: false,
    })
}

fn whole(text: &str) -> Option<u32> {
    let number: f64 = text.parse().ok()?;
    (number.is_finite() && number > 0.0).then(|| round(number))
}

/// Casting a float stops at the limits of the integer.
fn round(number: f64) -> u32 {
    (number.round() as u32).max(1)
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|window| window == what)
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, InfoError> {
    let bytes = bytes.get(at..at + 4).ok_or(InfoError::Invalid)?;
    Ok(bytes.iter().fold(0, |n, b| (n << 8) | u32::from(*b)))
}

fn le(bytes: &[u8], at: usize, count: usize) -> Result<u32, InfoError> {
    let bytes = bytes.get(at..at + count).ok_or(InfoError::Invalid)?;
    Ok(bytes.iter().rev().fold(0, |n, b| (n << 8) | u32::from(*b)))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn size(bytes: &[u8]) -> Result<(u32, u32, bool), InfoError> {
        read_info(Cursor::new(bytes)).map(|i| (i.width, i.height, i.can_encode))
    }

    fn webp(kind: &[u8], rest: &[u8]) -> Vec<u8> {
        [b"RIFF\0\0\0\0WEBP", kind, b"\0\0\0\0", rest].concat()
    }

    /// A JPEG header, with an orientation if there is one.
    fn jpeg_header(orientation: Option<u8>) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8];
        // Metadata that does not fit into the first read.
        for _ in 0..2 {
            bytes.extend([0xff, 0xe2, 0xff, 0xff]);
            bytes.extend(vec![0; 0xfffd]);
        }
        if let Some(value) = orientation {
            let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
            exif.extend([value, 0, 0, 0, 0, 0, 0]);
            bytes.extend([0xff, 0xe1, 0, exif.len() as u8 + 2]);
            bytes.extend(exif);
        }
        bytes.extend([0xff, 0xff, 0xc2, 0, 17, 8, 0, 200, 1, 44, 3]);
        bytes
    }

    #[test]
    fn reads_every_format() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\x2c\0\0\0\xc8".to_vec();
        assert_eq!(size(&png).unwrap(), (300, 200, true));
        png.extend(b"....acTL....IDAT");
        assert_eq!(size(&png).unwrap(), (300, 200, false));
        assert_eq!(size(b"GIF89a\x2c\x01\xc8\0").unwrap(), (300, 200, false));

        let extended = webp(b"VP8X", &[0, 0, 0, 0, 43, 1, 0, 199, 0, 0]);
        assert_eq!(size(&extended).unwrap(), (300, 200, false));
        let bits = 299_u32 | (199 << 14);
        let lossless = webp(b"VP8L", &[&[0x2f][..], &bits.to_le_bytes()].concat());
        assert_eq!(size(&lossless).unwrap(), (300, 200, false));
        let lossy = webp(b"VP8 ", &[0, 0, 0, 0x9d, 1, 0x2a, 44, 1, 200, 0]);
        assert_eq!(size(&lossy).unwrap(), (300, 200, false));

        let avif = b"\0\0\0\x1cftypavif....\0\0\0\x14ispe\0\0\0\0\0\0\0\x10\0\0\0\x10\
            \0\0\0\x14ispe\0\0\0\0\0\0\x01\x2c\0\0\0\xc8";
        assert_eq!(size(avif).unwrap(), (300, 200, false));
        let turned = [&avif[..], b"\0\0\0\x09irot\x01"].concat();
        assert_eq!(size(&turned).unwrap(), (200, 300, false));
    }

    #[test]
    fn reads_jpeg_orientation() {
        assert_eq!(size(&jpeg_header(None)).unwrap(), (300, 200, true));
        assert_eq!(size(&jpeg_header(Some(3))).unwrap(), (300, 200, true));
        assert_eq!(size(&jpeg_header(Some(6))).unwrap(), (200, 300, true));
    }

    #[test]
    fn reads_svg() {
        for (tag, expected) in [
            ("width=\"30\" height='20px'", (30, 20)),
            ("stroke-width=\"9\" viewBox=\"0 0 24 12.4\"", (24, 12)),
            ("width=\"48\" viewBox=\"0,0,24,12\"", (48, 24)),
            ("height=\"48\" viewBox=\"0 0 24 12\"", (96, 48)),
            (
                "width=\"100%\" height=\"100%\" viewBox=\"0 0 24 12\"",
                (24, 12),
            ),
        ] {
            let svg = format!("<?xml version=\"1.0\"?>\n<!-- x --><svg {tag}><path/></svg>");
            let found = size(svg.as_bytes()).unwrap();
            assert_eq!((found.0, found.1), expected, "{tag}");
        }
        for tag in ["", "viewBox=\"0 0 a b\"", "viewBox=\"0 0 0 0\""] {
            let svg = format!("<svg {tag}></svg>");
            assert!(matches!(size(svg.as_bytes()), Err(InfoError::NoSize)));
        }
    }

    #[test]
    fn damaged_files_are_errors() {
        let whole = jpeg_header(Some(6));
        for end in (0..whole.len())
            .step_by(1009)
            .chain(whole.len() - 60..whole.len() - 1)
        {
            assert!(size(&whole[..end]).is_err(), "{end}");
        }
        for bytes in [
            &b""[..],
            b"text",
            b"<svg",
            b"\x89PNG\r\n\x1a\n",
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\0\0\0\0\0",
            b"GIF89a",
            b"\0\0\0\x1cftypavif",
            b"\0\0\0\x1cftypavif....ispe",
            &[0xff, 0xd8, 0xff, 0xe0, 0, 1],
        ] {
            assert!(size(bytes).is_err(), "{bytes:?}");
        }
    }
}
