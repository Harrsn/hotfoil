//! Work on files that is too slow for the rebuild path: encoding images and
//! compressing. [`Cache`] keeps results between builds, so that nothing is
//! done twice.

mod cache;
mod compress;
mod encode;
mod info;

pub use cache::{Cache, Key};
pub use compress::{brotli, gzip};
pub use encode::{EncodeError, avif};
pub use info::{ImageInfo, InfoError, read_info};

/// The largest image file that is read.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// The most pixels that an image can have. Decoding needs four bytes for each.
pub const MAX_PIXELS: u64 = 100_000_000;

/// Files smaller than this are already as good as an encoder would make them.
const WORTH_ENCODING: u64 = 10 * 1024;
/// The widths to offer. Twice a typical text column is below the largest.
const WIDTHS: [u32; 3] = [480, 960, 1920];

/// The widths in which to offer an image, smallest first. Empty if it is best
/// left as it is. Never larger than the original.
#[must_use]
pub fn avif_widths(info: &ImageInfo, file_len: u64) -> Vec<u32> {
    if !info.can_encode || file_len < WORTH_ENCODING {
        return Vec::new();
    }
    let largest = WIDTHS[WIDTHS.len() - 1].min(info.width);
    let mut widths: Vec<_> = WIDTHS
        .into_iter()
        // One that is nearly as large as the largest helps nobody.
        .filter(|width| width * 5 / 4 <= largest)
        .collect();
    widths.push(largest);
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_never_exceed_the_original() {
        let info = |width, can_encode| ImageInfo {
            width,
            height: 100,
            can_encode,
        };
        for (width, expected) in [
            (4000, &[480, 960, 1920][..]),
            (1920, &[480, 960, 1920]),
            (1000, &[480, 1000]),
            (500, &[500]),
            (1, &[1]),
        ] {
            assert_eq!(avif_widths(&info(width, true), 100_000), expected);
        }
        assert!(avif_widths(&info(4000, false), 100_000).is_empty());
        assert!(avif_widths(&info(4000, true), 2_000).is_empty());
    }
}
