//! Resizing and encoding.

use std::fmt;
use std::io::Cursor;

use image::codecs::{jpeg::JpegDecoder, png::PngDecoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageError};
use moxcms::{ColorProfile, Layout, TransformOptions};
use ravif::{Encoder, Img, RGB8, RGBA8};

use crate::MAX_PIXELS;

/// Around where most people stop seeing a difference.
const QUALITY: f32 = 65.0;
/// From 1 to 10. Lower takes longer for slightly smaller files.
const SPEED: u8 = 6;
/// Part of every cache key. Change it with anything above or below that
/// changes the result, including the version of the encoder.
pub(crate) const VERSION: &str = "avif 1: ravif 0.13.0, quality 65, speed 6";

/// Why an image could not be encoded.
#[derive(Debug)]
pub enum EncodeError {
    /// It is damaged, or of a kind that cannot be read.
    Decode(ImageError),
    /// It has more than [`MAX_PIXELS`].
    TooLarge,
    /// The encoder failed.
    Encode(ravif::Error),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => error.fmt(f),
            Self::TooLarge => write!(f, "it has more than {} megapixels", MAX_PIXELS / 1_000_000),
            Self::Encode(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for EncodeError {}

/// Encodes a JPEG or PNG as AVIF, `width` pixels wide and turned the right way
/// up. Uses one thread, because images are encoded next to each other.
///
/// Metadata is left out, which includes where a photo was taken. Colors are
/// converted to sRGB, because without its profile a photo in another color
/// space would look wrong.
///
/// # Errors
///
/// Fails if the image cannot be read or is too large.
pub fn avif(bytes: &[u8], width: u32) -> Result<Vec<u8>, EncodeError> {
    let image = if bytes.starts_with(b"\x89PNG") {
        decode(PngDecoder::new(Cursor::new(bytes)).map_err(EncodeError::Decode)?)?
    } else {
        decode(JpegDecoder::new(Cursor::new(bytes)).map_err(EncodeError::Decode)?)?
    };
    let encoder = Encoder::new()
        .with_quality(QUALITY)
        .with_speed(SPEED)
        .with_num_threads(Some(1));
    let encoded = if image.color().has_alpha() {
        let mut image = image.into_rgba8();
        if image.width() != width {
            // Mixing neighbors has to weigh them by how visible they are, or
            // the color of invisible pixels bleeds into the edges.
            for pixel in image.pixels_mut() {
                let alpha = u16::from(pixel[3]);
                for channel in &mut pixel.0[..3] {
                    *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
            image = resize(image.into(), width).into_rgba8();
            for pixel in image.pixels_mut() {
                let alpha = u16::from(pixel[3]).max(1);
                for channel in &mut pixel.0[..3] {
                    *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        let pixels: Vec<_> = image.pixels().map(|p| RGBA8::from(p.0)).collect();
        encoder.encode_rgba(Img::new(&pixels, size(image.width()), size(image.height())))
    } else {
        let image = resize(image, width).into_rgb8();
        let pixels: Vec<_> = image.pixels().map(|p| RGB8::from(p.0)).collect();
        encoder.encode_rgb(Img::new(&pixels, size(image.width()), size(image.height())))
    };
    Ok(encoded.map_err(EncodeError::Encode)?.avif_file)
}

fn size(pixels: u32) -> usize {
    pixels as usize
}

fn decode(mut decoder: impl ImageDecoder) -> Result<DynamicImage, EncodeError> {
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(EncodeError::TooLarge);
    }
    // Both are optional extras. A damaged one is no reason to give up.
    let profile = decoder.icc_profile().ok().flatten();
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(EncodeError::Decode)?;
    if let Some(profile) = profile {
        image = to_srgb(image, &profile);
    }
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

/// Converts from the color space of `profile`. Leaves the image as it is if
/// the profile is not one for RGB.
fn to_srgb(image: DynamicImage, profile: &[u8]) -> DynamicImage {
    let Ok(profile) = ColorProfile::new_from_slice(profile) else {
        return image;
    };
    let layout = if image.color().has_alpha() {
        Layout::Rgba
    } else {
        Layout::Rgb
    };
    let srgb = ColorProfile::new_srgb();
    let options = TransformOptions::default();
    let Ok(transform) = profile.create_transform_8bit(layout, &srgb, layout, options) else {
        return image;
    };
    if layout == Layout::Rgba {
        let from = image.to_rgba8();
        let mut to = from.clone();
        match transform.transform(&from, &mut to) {
            Ok(()) => to.into(),
            Err(_) => image,
        }
    } else {
        let from = image.to_rgb8();
        let mut to = from.clone();
        match transform.transform(&from, &mut to) {
            Ok(()) => to.into(),
            Err(_) => image,
        }
    }
}

fn resize(image: DynamicImage, width: u32) -> DynamicImage {
    if image.width() == width {
        return image;
    }
    let height = u64::from(image.height()) * u64::from(width) / u64::from(image.width().max(1));
    image.resize_exact(width, (height as u32).max(1), FilterType::Lanczos3)
}

#[cfg(test)]
mod tests {
    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
    use image::{ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;
    use crate::read_info;

    #[test]
    fn encodes_photos_and_transparency() {
        let photo = RgbImage::from_fn(200, 100, |x, y| Rgb([x as u8, y as u8, 90]));
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg).encode_image(&photo).unwrap();
        let logo = RgbaImage::from_fn(200, 100, |x, _| Rgba([255, 0, 0, (x > 100) as u8 * 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&logo, 200, 100, image::ExtendedColorType::Rgba8)
            .unwrap();
        for file in [jpeg, png] {
            for width in [200, 80] {
                let encoded = avif(&file, width).unwrap();
                let info = read_info(Cursor::new(&encoded)).unwrap();
                assert_eq!((info.width, info.height), (width, width / 2));
                // The same input always gives the same file, or its name and
                // the cache would mean nothing.
                assert_eq!(encoded, avif(&file, width).unwrap());
            }
        }
    }

    #[test]
    fn damaged_and_tiny_images_do_not_panic() {
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg)
            .encode_image(&RgbImage::new(40, 30))
            .unwrap();
        // Like browsers, the decoder shows what it has of a JPEG.
        for end in 0..jpeg.len() {
            let _ = avif(&jpeg[..end], 1);
        }
        for (width, height) in [(1, 1), (1, 9), (9, 1), (300, 1)] {
            let mut png = Vec::new();
            RgbaImage::new(width, height)
                .write_with_encoder(PngEncoder::new(&mut png))
                .unwrap();
            assert!(avif(&png, width).is_ok(), "{width}x{height}");
            assert!(avif(&png[..png.len() / 2], width).is_err());
        }
    }

    #[test]
    fn refuses_a_bomb() {
        // 60,000 by 60,000 pixels in 100 bytes.
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&[0; 3], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        png[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        // The checksum of the header, or it would fail for another reason.
        let mut crc = flate2::Crc::new();
        crc.update(&png[12..29]);
        png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        assert!(matches!(avif(&png, 480), Err(EncodeError::TooLarge)));
    }
}
