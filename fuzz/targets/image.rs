//! Reads the size of an image.
#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(info) = hotfoil_assets::read_info(Cursor::new(bytes)) {
        assert!(info.width > 0 && info.height > 0);
        for width in hotfoil_assets::avif_widths(&info, u64::MAX) {
            assert!(width > 0 && width <= info.width);
        }
    }
});
