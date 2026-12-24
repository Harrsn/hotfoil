# 0007: Images, fonts and compression

**Status:** accepted, December 2026

## Which image formats

The roadmap said AVIF and WebP. The only maintained WebP encoder in Rust is lossless, and the usual one is a C library, which would end the promise of a build with nothing but `cargo`.

**A. AVIF, with the original as the fallback.** Every current browser reads AVIF. An older one gets the original file.
**B. AVIF and WebP through libwebp.** Somewhat smaller files for browsers from before 2024, for a C compiler in every build.

A. The encoder is `ravif`, which is Rust throughout. Its assembly needs NASM and made it 1.5 times as fast in our measurement (2.8 instead of 4.2 seconds for a 1920-pixel image on one core), so it stays off. The cache matters far more.

## What happens to an image

- Widths of 480, 960 and 1920 pixels, never above the original. Files under 10 KB, animations and vectors are left alone.
- If the largest AVIF is not smaller than the original, the page offers none. Flat graphics are often smaller as PNG.
- The `<img>` keeps its own address, so its file is not stored twice. Everything made from it is in `/_hotfoil/`, named by a hash of its content and settings, and can be cached forever.
- Metadata is dropped, which includes where a photo was taken. Rotation is applied, and colors are converted to sRGB.
- An `<img>` without a known size is an error. It would make the page jump, and nobody notices that on their own fast connection.

Development serves originals, because encoding takes seconds.

## `<picture>` and `height: auto`

Both can break an author's CSS: `<picture>` puts an element between a flexbox and its image, and a `height` attribute keeps an image at full height when CSS makes it narrower. Two rules undo that: `:where(picture){display:contents}` and `:where(img){height:auto}`. `:where` has no specificity, so any rule in the site wins. They are written only into pages that need them.

## The cache

`.hotfoil/cache` in the site directory, with a file for each result, named by the BLAKE3 hash of everything it depends on. It can be deleted at any time, and HotFoil never deletes from it itself: switching between two branches should not encode everything again.

## Compression

Brotli at its highest setting, and gzip. Zstandard was planned as well, but Brotli makes smaller files of text and every browser takes it. Zstandard is faster to compress, which does not matter for files compressed once.

`hotfoil build --compress` writes `.br` and `.gz` files for servers that can use them. It is an option because it takes longer than the rest of the build.

## New dependencies

| Crate | For | Notes |
|---|---|---|
| `ravif` | AVIF | Brings `rav1e`, the largest part of the binary at 1.6 MB |
| `image` | Reading JPEG and PNG, resizing | Only those two formats |
| `moxcms` | Color profiles | Already part of `image` |
| `brotli`, `flate2` | Compression | |
| `blake3` | Names and cache keys | Chosen in ADR 0003; without its C and assembly code |

The binary grew from 2.1 to 7.9 MB. The budget is 15 MB.
