//! Serves sites from memory: [`DevServer`] while someone works on one, and
//! [`Server`] in production.
//!
//! Requests are answered from an immutable table, never by joining a URL onto
//! a filesystem path.

mod acme;
mod clock;
mod dev;
mod idle;
mod log;
mod metrics;
mod public;
mod release;
mod respond;
mod server;
mod site;
mod tls;

pub use acme::Acme;
pub use dev::{DevServer, Publisher};
pub use hyper::StatusCode;
pub use hyper::header::{HeaderName, HeaderValue};
pub use log::{Level, Log};
pub use public::{PublicFile, PublicFileError, public_files};
pub use release::Release;
pub use respond::Redirect;
pub use server::{Host, Server, ServerConfig, ServerHandle, Tls};
pub use site::Site;
