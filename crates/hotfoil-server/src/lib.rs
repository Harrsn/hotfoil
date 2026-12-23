//! Serves compiled sites from memory.
//!
//! Requests are answered from an immutable route table, never by joining a URL
//! onto a filesystem path. Phase 1 has the development server only.

mod dev;
mod public;
mod site;

pub use dev::{DevServer, Publisher};
pub use public::{PublicFile, PublicFileError, public_files};
pub use site::Site;
