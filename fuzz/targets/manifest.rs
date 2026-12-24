//! Reads what a client sends to deploy.
#![no_main]

use hotfoil_deploy::{Manifest, PublicKey, ReleaseId, SecretKey};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(manifest) = Manifest::from_json(bytes) {
        for (path, _) in manifest.files() {
            assert!(path.starts_with('/') && !path.contains("/.."));
        }
        let json = manifest.to_json().unwrap();
        assert_eq!(Manifest::from_json(&json), Ok(manifest));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let _ = text.parse::<SecretKey>();
        if let Ok(key) = text.parse::<PublicKey>() {
            let _ = key.verify(text, text);
        }
        if let Ok(id) = text.parse::<ReleaseId>() {
            assert_eq!(id.to_string(), text);
        }
    }
});
