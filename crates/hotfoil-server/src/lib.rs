//! Serves sites from memory: [`DevServer`] while someone works on one, and
//! [`Server`] in production.
//!
//! Requests are answered from an immutable table, never by joining a URL onto
//! a filesystem path.

mod acme;
mod clock;
mod deploy;
mod dev;
mod dynamic;
mod http3;
mod idle;
mod log;
mod metrics;
mod release;
mod respond;
mod server;
mod site;
mod tls;

/// Writes seconds since 1970 as `2026-12-23T21:51:04Z`.
#[must_use]
pub fn format_time(seconds: u64) -> String {
    clock::format(i64::try_from(seconds).unwrap_or(0))
}

pub use acme::Acme;
pub use deploy::{Deployable, authorization};
pub use dev::{DevServer, Publisher};
pub use dynamic::{Dynamic, DynamicRequest, DynamicResponse, DynamicRoute};
pub use hotfoil_deploy::{PublicFile, PublicFileError, public_files};
pub use hyper::StatusCode;
pub use hyper::header::{HeaderName, HeaderValue};
pub use log::{Level, Log};
pub use release::{LoadError, Release};
pub use respond::Redirect;
pub use server::{Host, Server, ServerConfig, ServerHandle, Source, Tls};
pub use site::Site;
