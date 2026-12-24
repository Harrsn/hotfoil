//! What a release is, where releases are kept, and who may add one.
//!
//! This crate does not speak HTTP. The server receives deploys and the
//! command-line tool sends them, and both use what is here.

mod files;
mod manifest;
mod sign;
mod store;

pub use files::{PublicFile, PublicFileError, content_type, public_files};
pub use manifest::{File, Hash, MAX_MANIFEST_BYTES, Manifest, ManifestError};
pub use sign::{KeyError, MAX_CLOCK_SKEW, PublicKey, SecretKey, message};
pub use store::{
    MAX_BLOB_BYTES, Preview, ReleaseId, ReleaseInfo, Retention, Store, StoreError, Upload,
};
