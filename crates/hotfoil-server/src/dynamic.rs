//! Requests that are not answered from a table.
//!
//! The server only passes them on. What answers them is in another crate, so
//! that a server without it stays small.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Either, Full};
use hyper::body::Bytes;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Response, StatusCode};
use tokio::sync::{Semaphore, SemaphorePermit};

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
            HeaderName::from_static("keep-alive"),
            header::TRANSFER_ENCODING,
            header::UPGRADE,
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

/// All the memory that the bodies of requests can take at the same time, in
/// bytes. Without a limit, a few clients with many requests could use up all
/// that the machine has.
pub(crate) const MAX_BODIES: usize = 128 * 1024 * 1024;
/// How long a client can take to send a body.
pub(crate) const BODY_TIMEOUT: Duration = Duration::from_secs(60);

/// Reads all of a body. It counts against `memory` until the permit is gone.
/// The error is the status to answer with.
pub(crate) async fn read_body<'m, B>(
    body: &mut B,
    limit: usize,
    memory: &'m Semaphore,
    timeout: Duration,
) -> Result<(Bytes, Option<SemaphorePermit<'m>>), StatusCode>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
{
    let read = async {
        let mut whole = Vec::new();
        let mut held: Option<SemaphorePermit<'m>> = None;
        while let Some(frame) = body.frame().await {
            // It was cut off, so what is there may mean something else.
            let frame = frame.map_err(|_| StatusCode::BAD_REQUEST)?;
            let Ok(part) = frame.into_data() else {
                continue;
            };
            if whole.len() + part.len() > limit {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let permit = u32::try_from(part.len())
                .ok()
                .and_then(|len| memory.try_acquire_many(len).ok())
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            match &mut held {
                Some(held) => held.merge(permit),
                None => held = Some(permit),
            }
            whole.extend_from_slice(&part);
        }
        Ok((whole.into(), held))
    };
    tokio::time::timeout(timeout, read)
        .await
        .unwrap_or(Err(StatusCode::REQUEST_TIMEOUT))
}

/// An address that is answered by code.
#[derive(Clone)]
pub struct DynamicRoute {
    /// Exactly this path.
    pub path: String,
    /// The largest body that is accepted, in bytes. More than 128 MB never
    /// fit, because that is what all bodies together can have.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_bodies_are_given_up() {
        let memory = Semaphore::new(100);
        let (mut sender, mut body) = http_body_util::channel::Channel::<Bytes>::new(1);
        sender.send_data(Bytes::from_static(b"some")).await.unwrap();
        let read = read_body(&mut body, 10, &memory, Duration::from_millis(50));
        let status = read.await.map(|_| ()).unwrap_err();
        assert_eq!(status, StatusCode::REQUEST_TIMEOUT);
        assert_eq!(memory.available_permits(), 100);
    }
}
