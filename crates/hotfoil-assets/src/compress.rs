//! Compressing text once, when it is published, instead of on every request.

use std::io::{self, Write};

/// Compresses with Brotli at its highest setting.
///
/// # Errors
///
/// Never fails in practice, because it only writes to memory.
pub fn brotli(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len() / 4);
    let params = brotli::enc::BrotliEncoderParams {
        quality: 11,
        size_hint: bytes.len(),
        ..Default::default()
    };
    brotli::BrotliCompress(&mut &*bytes, &mut out, &params)?;
    Ok(out)
}

/// Compresses with gzip, for the few clients that do not know Brotli.
///
/// # Errors
///
/// Never fails in practice, because it only writes to memory.
pub fn gzip(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let out = Vec::with_capacity(bytes.len() / 3);
    // The header has no time in it, so the same input gives the same output.
    let mut encoder = flate2::write::GzEncoder::new(out, flate2::Compression::best());
    encoder.write_all(bytes)?;
    encoder.finish()
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn round_trips() {
        let text = "<p>knot</p>".repeat(1000);
        for text in ["", "a", &text] {
            let mut back = Vec::new();
            let packed = brotli(text.as_bytes()).unwrap();
            brotli::BrotliDecompress(&mut &packed[..], &mut back).unwrap();
            assert_eq!(back, text.as_bytes());

            back.clear();
            let packed = gzip(text.as_bytes()).unwrap();
            flate2::read::GzDecoder::new(&packed[..])
                .read_to_end(&mut back)
                .unwrap();
            assert_eq!(back, text.as_bytes());
        }
    }
}
