//! What is known about the files that pages refer to.

use std::collections::{BTreeSet, HashMap};

use hotfoil_syntax::closest;

use crate::escape;

/// The images and fonts of a site, by the address that sources use for them.
///
/// The compiler does not read files, so whoever calls it describes them here.
#[derive(Clone, Debug, Default)]
pub struct Assets {
    images: HashMap<String, Result<Image, String>>,
    fonts: HashMap<String, String>,
}

/// An image and the smaller versions of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The widths and addresses of AVIF versions. Can be empty.
    pub avif: Vec<(u32, String)>,
}

/// A problem with the address of an image, and how to fix it.
pub(crate) type ImageProblem = (String, Option<String>);

impl Assets {
    /// Adds an image at an address such as `/photo.jpg`.
    pub fn add_image(&mut self, url: String, image: Image) {
        self.images.insert(url, Ok(image));
    }

    /// Adds an image that turned out to be unusable. It is reported wherever
    /// it is used.
    pub fn add_unreadable_image(&mut self, url: String, reason: String) {
        self.images.insert(url, Err(reason));
    }

    /// Adds a font at an address such as `/inter.woff2`, and the address that
    /// it is published at.
    pub fn add_font(&mut self, url: String, published: String) {
        self.fonts.insert(url, published);
    }

    /// Finds the image that `src` refers to. `None` is one that this site does
    /// not have, such as one on another site.
    pub(crate) fn image(&self, src: &str) -> Result<Option<(&str, &Image)>, ImageProblem> {
        // Without escapes, the address and the file have the same name.
        if !src.starts_with('/') || src.starts_with("//") || src.contains('%') {
            return Ok(None);
        }
        let path = src.split(['?', '#']).next().unwrap_or(src);
        match self.images.get_key_value(path) {
            Some((url, Ok(image))) => Ok(Some((url, image))),
            Some((_, Err(reason))) => Err((format!("cannot use `public{path}`: {reason}"), None)),
            None => {
                let mut names: Vec<_> = self.images.keys().map(String::as_str).collect();
                names.sort_unstable();
                let help = match path.strip_prefix("/public/") {
                    Some(path) => Some(format!(
                        "`public` is not part of the address, so write `/{path}`"
                    )),
                    None => closest(path, &names).map(|close| format!("did you mean `{close}`?")),
                };
                Err((format!("there is no image `public{path}`"), help))
            }
        }
    }

    /// The address at which a font is published.
    pub(crate) fn font(&self, url: &str) -> Option<&str> {
        self.fonts.get(url).map(String::as_str)
    }
}

/// What a piece of HTML needs from the rest of its page because of its images.
#[derive(Clone, Debug, Default)]
pub(crate) struct Images {
    /// Their addresses in the sources.
    pub(crate) used: BTreeSet<String>,
    /// Whether any got its size from the file.
    pub(crate) sized: bool,
    /// Whether any was put into a `<picture>`.
    pub(crate) pictures: bool,
}

impl Images {
    pub(crate) fn merge(&mut self, other: &Self) {
        self.used.extend(other.used.iter().cloned());
        self.sized |= other.sized;
        self.pictures |= other.pictures;
    }

    /// The rules that make the additions invisible to the author's CSS. They
    /// have no specificity, so any other rule wins.
    ///
    /// Without the first, `width: 50%` would keep the full height, because the
    /// attribute counts as well. Without the second, an image in a flexbox
    /// would no longer be one of its items.
    pub(crate) fn styles(&self) -> String {
        let mut css = String::new();
        if self.sized {
            css.push_str(":where(img){height:auto}");
        }
        if self.pictures {
            css.push_str(":where(picture){display:contents}");
        }
        css
    }
}

/// Opens a `<picture>` with the AVIF versions of an image that is shown at most
/// `width` pixels wide. `sizes` is what the author wrote.
pub(crate) fn open_picture(
    out: &mut String,
    image: &Image,
    sizes: Option<&str>,
    width: u32,
    is_lazy: bool,
) {
    out.push_str("<picture><source type=\"image/avif\" srcset=\"");
    let mut separator = "";
    for (width, url) in &image.avif {
        out.push_str(separator);
        escape::attribute(out, url);
        out.push_str(&format!(" {width}w"));
        separator = ", ";
    }
    out.push_str("\" sizes=\"");
    if let Some(sizes) = sizes {
        escape::attribute(out, sizes);
    } else {
        // By the time a lazy image loads, the browser knows how wide it is.
        // Browsers without `auto` skip it.
        if is_lazy {
            out.push_str("auto, ");
        }
        out.push_str(&format!("(max-width:{width}px) 100vw, {width}px"));
    }
    out.push_str("\">");
}

/// The missing one of two sides, in proportion.
pub(crate) fn proportional(known: u32, side: u32, other: u32) -> u32 {
    let scaled = u64::from(known) * u64::from(other);
    let side = u64::from(side.max(1));
    u32::try_from((scaled + side / 2) / side)
        .unwrap_or(u32::MAX)
        .max(1)
}
