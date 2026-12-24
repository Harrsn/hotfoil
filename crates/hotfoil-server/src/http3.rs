//! HTTP/3. Everything above the connection is the same as for the others.

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use h3::error::Code;
use h3::server::RequestStream;
use http_body_util::BodyExt;
use hyper::body::{Buf, Bytes, Frame};
use hyper::{Method, Request};
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{Endpoint, IdleTimeout, TransportConfig, VarInt};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::server::{Client, HANDSHAKE_TIMEOUT, HEADER_TIMEOUT, Shared, handle};
use crate::server::{IDLE_TIMEOUT, MAX_HEADER_BYTES, MAX_STREAMS};

/// From this many connections on, a client first has to show that its address
/// is its own.
const BUSY: usize = 1000;
/// Responses are cut into pieces of this size, because the library copies
/// nothing until a piece is due.
const CHUNK: usize = 64 * 1024;

/// Binds UDP. `tls` is the configuration that the other versions use.
pub(crate) fn bind(address: SocketAddr, tls: &rustls::ServerConfig) -> io::Result<Endpoint> {
    let mut tls = tls.clone();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let tls = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut transport = TransportConfig::default();
    let idle = IdleTimeout::try_from(IDLE_TIMEOUT).map_err(io::Error::other)?;
    transport
        .max_idle_timeout(Some(idle))
        .max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS))
        // One for control and two for header compression, and some to ignore.
        .max_concurrent_uni_streams(VarInt::from_u32(8))
        .datagram_receive_buffer_size(None);
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(tls));
    config.transport_config(Arc::new(transport));
    Endpoint::server(config, address).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot listen on {address} for HTTP/3: {error}"),
        )
    })
}

/// Accepts connections until told to stop, then waits for the requests on
/// them. Whoever calls this limits how long that can take.
pub(crate) async fn run(
    endpoint: Endpoint,
    shared: Arc<Shared>,
    slots: Arc<Semaphore>,
    mut stopped: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    loop {
        let next = async {
            // The semaphore is never closed, so this always yields a slot.
            let slot = Arc::clone(&slots).acquire_owned().await;
            (slot, endpoint.accept().await)
        };
        let (slot, incoming) = tokio::select! {
            (slot, Some(incoming)) = next => (slot, incoming),
            _ = stopped.changed() => break,
            // Forgets those that are done.
            Some(_) = connections.join_next() => continue,
        };
        if endpoint.open_connections() > BUSY && !incoming.remote_address_validated() {
            // Fails only if the address is validated already.
            let _ = incoming.retry();
            continue;
        }
        let peer = incoming.remote_address();
        let Some(client) = Client::admit(&shared, peer.ip()) else {
            incoming.refuse();
            continue;
        };
        let stopped = stopped.clone();
        connections.spawn(async move {
            // Errors are the client leaving or sending nonsense.
            let accepted = async { incoming.await.ok() };
            let accepted = tokio::time::timeout(HANDSHAKE_TIMEOUT, accepted).await;
            if let Ok(Some(connection)) = accepted {
                serve(connection, &client, peer, stopped).await;
            }
            drop((client, slot));
        });
    }
    while connections.join_next().await.is_some() {}
    endpoint.wait_idle().await;
}

type Stream = h3_quinn::BidiStream<Bytes>;

async fn serve(
    connection: quinn::Connection,
    client: &Client,
    peer: SocketAddr,
    mut stopped: watch::Receiver<bool>,
) {
    let connection = h3_quinn::Connection::new(connection);
    let built = h3::server::builder()
        .max_field_section_size(u64::from(MAX_HEADER_BYTES))
        .build(connection)
        .await;
    let Ok(mut connection) = built else {
        return;
    };
    let mut requests = JoinSet::new();
    let mut is_stopping = false;
    loop {
        let accepted = tokio::select! {
            accepted = connection.accept() => accepted,
            _ = stopped.changed(), if !is_stopping => {
                is_stopping = true;
                // Tells the client to send new requests elsewhere.
                if connection.shutdown(0).await.is_err() {
                    break;
                }
                continue;
            }
            Some(_) = requests.join_next(), if !requests.is_empty() => {
                if is_stopping && requests.is_empty() {
                    break;
                }
                continue;
            }
        };
        let Ok(Some(resolver)) = accepted else {
            break;
        };
        let shared = Arc::clone(&client.shared);
        requests.spawn(async move {
            let resolved = tokio::time::timeout(HEADER_TIMEOUT, resolver.resolve_request()).await;
            if let Ok(Ok((request, stream))) = resolved {
                respond(&shared, request, stream, peer).await;
            }
        });
        if is_stopping && requests.is_empty() {
            break;
        }
    }
    while requests.join_next().await.is_some() {}
    if is_stopping {
        // Closing right away would discard what is still on its way.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn respond(
    shared: &Shared,
    request: Request<()>,
    stream: RequestStream<Stream, Bytes>,
    peer: SocketAddr,
) {
    let (mut sender, receiver) = stream.split();
    let is_head = request.method() == Method::HEAD;
    let mut request = request.map(|()| Received(receiver));
    let response = handle(shared, &mut request, peer.ip(), true).await;
    // Whatever was not read is not wanted any more.
    let Received(receiver) = request.body_mut();
    receiver.stop_sending(Code::H3_NO_ERROR);

    let (head, mut body) = response.into_parts();
    let head = hyper::Response::from_parts(head, ());
    if sender.send_response(head).await.is_err() {
        return;
    }
    while !is_head && let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            // Ending early has to look like an error, not like the end.
            sender.stop_stream(Code::H3_INTERNAL_ERROR);
            return;
        };
        let Ok(mut data) = frame.into_data() else {
            continue;
        };
        while !data.is_empty() {
            let piece = data.split_to(data.len().min(CHUNK));
            // A client that stops reading is caught here, because pings keep
            // its connection open.
            let sent = tokio::time::timeout(IDLE_TIMEOUT, sender.send_data(piece)).await;
            if !matches!(sent, Ok(Ok(()))) {
                sender.stop_stream(Code::H3_REQUEST_CANCELLED);
                return;
            }
        }
    }
    let _ = sender.finish().await;
}

/// The body of a request. An error looks like the end, and whoever needs the
/// whole body checks its hash.
struct Received(RequestStream<h3_quinn::RecvStream, Bytes>);

impl hyper::body::Body for Received {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(match ready!(self.0.poll_recv_data(context)) {
            Ok(Some(mut data)) => {
                let data = data.copy_to_bytes(data.remaining());
                Some(Ok(Frame::data(data)))
            }
            Ok(None) | Err(_) => None,
        })
    }
}
