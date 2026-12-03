// SPDX-License-Identifier: CC0-1.0

//! The HTTP an ADDRESS of this emulator serves on one connection, and what one request on it
//! may take.
//!
//! This service answers HTTP at addresses of its own beside the emulator's front door: the
//! `host:port` one function URL is published on ([`super::function_url_endpoint`]), and the
//! endpoint of a service of this emulator as the execution environment serves it
//! ([`super::execution::guest_service_endpoint`], which a client library a deployment package
//! ships dials). Both answer the SAME way — the encryption is negotiated in band so one
//! address serves the `http://` and the `https://` a client may dial, HTTP/1.1 is
//! spoken on the decrypted stream until the client closes it, and every request's whole
//! response future is driven with panic containment — and both bound a request the same way,
//! by the core's own ceilings for its HTTP listeners: one permit per request in flight, taken
//! before a byte of a body is read, a ceiling on how much of a body is read at all, and a
//! deadline on the whole answer.
//!
//! What the two do NOT share is WHOSE TLS server answers a handshake and under which
//! certificate ([`Negotiation`]), because the two addresses are dialled by different names.
//!
//! So that scaffolding is stated and APPLIED once, here, and each address supplies only what it
//! answers a request with ([`serve`], which hands it the request's fields and the body it
//! read): the two cannot then drift on a bound, on the framing of a connection or on panic
//! containment. Nothing about an answer is decided here — except the three an address never
//! reaches, which this module answers itself: a request it has no permit for, one whose body is
//! larger than it reads, and one whose answer outlasts the deadline.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use ::bytes::Bytes;
use ::emulator_server::{listener_caps, ListenerConn, RequestFacts, TlsUpgrader};
use ::http_body_util::{BodyExt as _, Limited};
use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// WHOSE TLS server answers a handshake opened on one of this service's addresses, and under
/// WHICH certificate — the one thing the two addresses do not share.
///
/// An address a client of this emulator reaches by the `host:port` the CORE published for it
/// is answered by the core's own TLS server, which presents the one certificate every listener
/// of this process presents ([`Self::ByTheCore`]). The API endpoint inside the execution
/// environment is reached by a service's own endpoint HOST instead — a client library the
/// deployment package ships resolves that host and then verifies it against the certificate it
/// is answered with — so that address presents a certificate issued for the name the client
/// asked for ([`Self::ForTheNameAsked`]).
///
/// Either way the encryption is negotiated IN BAND by the tree's one reading of such a
/// connection ([`::service_common::in_band_tls`]): the connection's first byte says whether
/// the client opened with a handshake or with a request in the clear, so one address serves
/// both schemes.
pub(crate) enum Negotiation {
    /// The core's own TLS server, as the listener's owner obtained it; `None` where this
    /// process could prepare none.
    ByTheCore(Option<TlsUpgrader>),
    /// A TLS server of this service presenting a certificate for the server name the client
    /// asked for ([`super::execution::guest_endpoint_identity`]); `None` where this process
    /// could prepare none.
    ForTheNameAsked(Option<Arc<::rustls::ServerConfig>>),
}

impl Negotiation {
    /// The connection with its encryption negotiated, and `None` when there is nothing to
    /// serve on it: a client that sent nothing, a read that failed, and a handshake that did
    /// not complete.
    async fn negotiated(self, conn: ListenerConn) -> Option<ListenerConn> {
        match self {
            Self::ByTheCore(upgrader) => {
                ::service_common::in_band_tls::negotiated(conn, upgrader).await
            }
            Self::ForTheNameAsked(presented) => {
                ::service_common::in_band_tls::negotiated_presenting(conn, presented).await
            }
        }
    }
}

/// How many request BODIES this service reads at once across every address it answers at: the
/// core's own HTTP in-flight cap, one permit per request, taken before a byte of a body is
/// read and released when the answer is written.
///
/// ONE semaphore for the whole service, because a caller chooses how many addresses exist —
/// how many function URLs are created, how many connections a run opens — and each one would
/// otherwise raise the peak again. A request that finds no permit is shed, which is what the
/// core's own HTTP listener answers such a request.
fn in_flight() -> Arc<Semaphore> {
    static IN_FLIGHT: ::std::sync::OnceLock<Arc<Semaphore>> = ::std::sync::OnceLock::new();
    Arc::clone(IN_FLIGHT.get_or_init(|| Arc::new(Semaphore::new(listener_caps::MAX_HTTP_INFLIGHT))))
}

/// How long one request on such an address may take, from its first field byte to the answer:
/// the core's own HTTP request deadline, so an address of this service and a core listener
/// bound a request alike.
fn request_deadline() -> Duration {
    Duration::from_secs(listener_caps::HTTP_REQUEST_DEADLINE_SECS)
}

/// How many bytes of one request such an address reads: the core's per-connection ceiling.
fn body_ceiling() -> usize {
    usize::try_from(listener_caps::MAX_BYTES_PER_CONN).unwrap_or(usize::MAX)
}

/// Speak HTTP/1.1 on one accepted connection until the client closes it, answering each
/// request with `answer` — which is handed the request's own fields and the body this module
/// read for it, inside every bound above.
///
/// The encryption is negotiated in band first, so the one address serves both schemes a client
/// may dial, under the TLS server `negotiation` names; a connection whose first bytes are a
/// handshake that cannot be completed is one the address never saw. HTTP/1.1 only, as the
/// emulator's own front door offers and as an SDK client speaks: every request is fully
/// buffered, so nothing relies on HTTP/2 streaming.
///
/// `answered` names the address in the one diagnostic this module writes — a connection the
/// client dropped, or a request this emulator could not frame, ends there and takes nothing
/// else with it.
pub(crate) async fn serve<Answer, Answered, Body>(
    conn: ListenerConn,
    negotiation: Negotiation,
    answered: &'static str,
    answer: Answer,
) where
    Answer: Fn(::http::request::Parts, Bytes) -> Answered + Clone + Send + 'static,
    Answered: Future<Output = ::http::Response<Body>> + Send + 'static,
    Body: ::hyper::body::Body<Data = Bytes> + From<Bytes> + Send + 'static,
    <Body as ::hyper::body::Body>::Error: Into<Box<dyn ::std::error::Error + Send + Sync>>,
{
    let Some(conn) = negotiation.negotiated(conn).await else {
        return;
    };
    let io = ::hyper_util::rt::TokioIo::new(conn);
    let service = ::hyper::service::service_fn(move |request: ::http::Request<_>| {
        let answer = answer.clone();
        async move { Ok::<_, ::std::convert::Infallible>(within_the_bounds(request, answer).await) }
    });
    if let Err(error) = ::hyper::server::conn::http1::Builder::new()
        .timer(::hyper_util::rt::TokioTimer::new())
        .header_read_timeout(request_deadline())
        .serve_connection(io, service)
        .await
    {
        ::tracing::debug!(%error, "a connection to {answered} ended before its response");
    }
}

/// Answer ONE request inside every bound an address of this service answers under: a permit
/// taken before a byte of the body is read and held until the answer is written, the ceiling on
/// how much of that body is read, and the deadline the whole answer has to be ready within.
///
/// A panic anywhere behind the address — in the dispatch machinery or in the handler of the
/// operation the request reaches — is CONTAINED here and answered as the protocol-shaped
/// internal failure, exactly as the endpoint a call from outside this process arrives on
/// answers the same request: one client cannot take the connection, the listener or the process
/// down with it.
async fn within_the_bounds<Answer, Answered, Body>(
    request: ::http::Request<::hyper::body::Incoming>,
    answer: Answer,
) -> ::http::Response<Body>
where
    Answer: Fn(::http::request::Parts, Bytes) -> Answered + Send + 'static,
    Answered: Future<Output = ::http::Response<Body>> + Send + 'static,
    Body: From<Bytes> + Send + 'static,
{
    let facts = RequestFacts::from_request(&request);
    // One permit per request IN FLIGHT, taken BEFORE a byte of the body is read. A request
    // that finds none is shed, which is what the core's own HTTP listener answers such a
    // request with.
    let Ok(permit) = in_flight().try_acquire_owned() else {
        return stated(SERVICE_UNAVAILABLE, SERVER_BUSY);
    };
    let (parts, body) = request.into_parts();
    let limited = Limited::new(body, body_ceiling());
    let served = ::tokio::time::timeout(request_deadline(), async move {
        // Held for the whole read and the answer, and released with them.
        let _permit: OwnedSemaphorePermit = permit;
        let Ok(collected) = limited.collect().await else {
            return stated(PAYLOAD_TOO_LARGE, BODY_TOO_LARGE);
        };
        ::emulator_server::contain_panics(facts, answer(parts, collected.to_bytes())).await
    })
    .await;
    served.unwrap_or_else(|_| stated(GATEWAY_TIMEOUT, REQUEST_TIMED_OUT))
}

/// The statuses this module answers the three requests no address reaches with.
const SERVICE_UNAVAILABLE: u16 = 503;
const PAYLOAD_TOO_LARGE: u16 = 413;
const GATEWAY_TIMEOUT: u16 = 504;

/// ... and what each of them states, as the plain sentence a client reads off the connection.
const SERVER_BUSY: &str = "this emulator is serving as many requests as it reads at once";
const BODY_TOO_LARGE: &str = "the request is larger than this address reads";
const REQUEST_TIMED_OUT: &str = "the request was not answered in time";

/// One answer this module writes itself, for a request no address reached: a plain sentence
/// under its status.
fn stated<Body: From<Bytes>>(status: u16, stated: &'static str) -> ::http::Response<Body> {
    let body = || Body::from(Bytes::from_static(stated.as_bytes()));
    ::http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(body())
        .unwrap_or_else(|_| ::http::Response::new(body()))
}
