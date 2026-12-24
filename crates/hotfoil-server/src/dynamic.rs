//! Requests that are not answered from a table.
//!
//! The server only passes them on. What answers them is in another crate, so
//! that a server without it stays small.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;

use http_body_util::{Either, Full};
use hyper::body::Bytes;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Response, StatusCode};

use crate::respond::Body;

/// Answers the requests for one address.
pub type Dynamic = Arc<
    dyn Fn(DynamicRequest) -> Pin<Box<dyn Future<Output = DynamicResponse> + Send>> + Send + Sync,
>;

/// A request with everything that came with it.
#[derive(Clone, Debug)]
pub struct DynamicRequest {
    /// Any method at all.
    pub method: Method,
    /// Without the query.
    pub path: String,
    /// Without the question mark, and empty if there is none.
    pub query: String,
    /// As they were sent.
    pub headers: HeaderMap,
    /// At most as large as [`DynamicRoute::max_body`].
    pub body: Bytes,
    /// Who sent it.
    pub client: IpAddr,
    /// The site, for example `https://example.com`.
    pub origin: String,
}

/// An answer.
#[derive(Clone, Debug)]
pub struct DynamicResponse {
    /// The status.
    pub status: StatusCode,
    /// Those that follow from the body are added.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
    /// Something for whoever runs the server.
    pub log: Option<String>,
}

impl DynamicResponse {
    /// An answer without headers.
    #[must_use]
    pub fn new(status: StatusCode, body: String) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: body.into(),
            log: None,
        }
    }

    pub(crate) fn into_response(self) -> Response<Body> {
        let len = self.body.len();
        let mut response = Response::new(Either::Left(Full::new(self.body)));
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers;
        let headers = response.headers_mut();
        // These describe the connection or the body, which is ours.
        for name in [
            header::CONNECTION,
            header::TRANSFER_ENCODING,
            header::CONTENT_LENGTH,
        ] {
            headers.remove(name);
        }
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
        response
    }
}

/// An address that is answered by code.
#[derive(Clone)]
pub struct DynamicRoute {
    /// Exactly this path.
    pub path: String,
    /// The largest body that is accepted, in bytes.
    pub max_body: usize,
    /// What answers.
    pub answer: Dynamic,
}

impl std::fmt::Debug for DynamicRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicRoute")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
