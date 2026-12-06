// SPDX-License-Identifier: CC0-1.0

//! The HTTP/1.1 WIRE one domain's published address answers on: how a request accepted on
//! that address becomes a request this plane serves, and what bounds it.
//!
//! The OpenSearch data plane IS an HTTP endpoint — "the domain-specific endpoint used to
//! submit index, search, and data upload requests" — so what a client opens to the address a
//! domain publishes ([`super::publish`]) is a TLS connection it then speaks HTTP/1.1 on. The
//! socket, the interface it is bound on, the TLS it is terminated with, the connection cap and
//! the idle timeout are the CORE's (`engine.listeners().tcp`); the framing on the decrypted
//! stream is the `hyper` server's; and what each framed request is answered with is this
//! plane's own reading of the domain's records
//! ([`crate::service::domain_rest::serve_published`]).
//!
//! # What bounds one address
//!
//! A cluster ADMITS the requests a client sends it concurrently — several `_bulk` batches
//! loaded from several threads is what every bulk ingest pipeline does, and each of them is
//! answered — so a request that arrives while this address is already reading as many bodies
//! as it reads at once WAITS for its turn rather than being shed: the in-flight permit is
//! acquired with a wait, inside the one request deadline. The cap and the deadline are the
//! core's own ([`in_flight`], [`request_deadline`]), so what the bodies in flight hold at once
//! is the in-flight cap times the body ceiling, exactly as it is on a core HTTP listener —
//! while a client that indexes from more than one thread is served instead of losing its
//! writes.
//!
//! A request the whole deadline could not even find a permit for is the one load this address
//! sheds, and it is shed the way the ENGINE sheds load: the modelled JSON envelope of a
//! rejected execution, at the status that envelope carries, so a client's retry and backoff
//! can classify it.
//!
//! The transport-safety decisions in front of all that are the core's own predicates, read
//! from the core rather than restated here, so this address and a core HTTP listener decide
//! them alike: the `Host` a request may carry (the DNS-rebinding guard), the WebSocket upgrade
//! nothing serves, and the cross-site browser request no emulator address serves. CORS is
//! owned here too — the preflight is answered before the domain is read, and no answer carries
//! an `Access-Control-*` header this address did not set.
//!
//! # The CREDENTIAL, in front of the cluster
//!
//! The core hands this socket's requests straight to this handler, so the credential check the
//! router performs for every front-door request is performed HERE, before anything of the
//! domain is read: the request as it arrived is handed to the one decision that owns it
//! ([`crate::service::domain_rest::credential_refusal`]), which verifies it against the
//! credentials the emulator serving it holds, and credential material that emulator does not
//! accept — a key it never minted, a signature that key's secret did not produce, a session
//! token that is not that credential's own — is refused `403` here and reaches no index. A
//! request presenting NO credential material is refused by nothing on this address, exactly as
//! it is refused by nothing at the front door: it reaches the cluster, which is what decides a
//! caller that speaks for nobody — the domain's own access policy, and its fine-grained access
//! control where that is switched on.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ::bytes::Bytes;
use ::emulator_server::{listener_caps, ListenerConn};
use ::http_body_util::{BodyExt as _, Full, Limited};
use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Serve HTTP/1.1 on one accepted connection until the client closes it, answering each
/// request out of the records of the domain this address belongs to.
///
/// HTTP/1.1 only, which is what an OpenSearch client speaks and what the emulator's own front
/// door offers: every request is fully buffered, so nothing relies on HTTP/2 streaming. The
/// header-read deadline is the core's, so a client that dribbles a request line holds the
/// connection no longer than one request may take.
pub(super) async fn serve<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    domain_name: String,
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    conn: ListenerConn,
) {
    let io = ::hyper_util::rt::TokioIo::new(conn);
    let service = ::hyper::service::service_fn(move |request: ::http::Request<_>| {
        let engine = Arc::clone(&engine);
        let domain_name = domain_name.clone();
        let callback = callback.clone();
        async move {
            // A panic anywhere behind this address — in the dispatch machinery or in the
            // surface the request reaches — is CONTAINED here and answered as the
            // protocol-shaped internal failure, exactly as the endpoint a control call
            // arrives on answers one: a single client cannot take the connection, the
            // listener or the process down with it.
            let facts = ::emulator_server::RequestFacts::from_request(&request);
            Ok::<_, ::std::convert::Infallible>(
                ::emulator_server::contain_panics(
                    facts,
                    answer(engine, domain_name, callback, request),
                )
                .await,
            )
        }
    });
    if let Err(error) = ::hyper::server::conn::http1::Builder::new()
        .timer(::hyper_util::rt::TokioTimer::new())
        .header_read_timeout(request_deadline())
        .serve_connection(io, service)
        .await
    {
        // A connection the client dropped, or a request this emulator could not frame, ends
        // here and takes nothing else with it: the next connection is served normally.
        ::tracing::debug!(
            %error,
            "a connection to a published domain address ended before its response"
        );
    }
}

/// How many request BODIES the published addresses of this process read at once: the core's
/// own HTTP in-flight cap, one permit per request, taken before a byte of a body is read and
/// released when the answer is written.
///
/// One cap over every domain's address rather than one per address, so what the bodies in
/// flight hold at once is bounded by this process's own figure however many domains a store
/// holds. It is WAITED for, never demanded ([`answer`]).
fn in_flight() -> Arc<Semaphore> {
    static IN_FLIGHT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(
        IN_FLIGHT.get_or_init(|| Arc::new(Semaphore::new(listener_caps::MAX_HTTP_INFLIGHT))),
    )
}

/// How long one request on this address may take, from its first field byte to the answer:
/// the core's own HTTP request deadline.
fn request_deadline() -> Duration {
    Duration::from_secs(listener_caps::HTTP_REQUEST_DEADLINE_SECS)
}

/// How many bytes of one request body this address reads: the core's per-connection ceiling.
fn body_ceiling() -> usize {
    usize::try_from(listener_caps::MAX_BYTES_PER_CONN).unwrap_or(usize::MAX)
}

/// Answer one request accepted on a domain's published address.
///
/// The body is read under ONE in-flight permit and a byte ceiling, and the whole answer under
/// the request deadline.
async fn answer<Eng: Send + Sync + 'static>(
    engine: Arc<Eng>,
    domain_name: String,
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    request: ::http::Request<::hyper::body::Incoming>,
) -> ::http::Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    if let Some(refused) = refused_before_the_domain(&parts) {
        return refused;
    }
    // The in-flight permit is WAITED for rather than demanded: a cluster admits the requests a
    // client sends it concurrently, so a batch that arrives while this address is already
    // reading its maximum takes its turn — and only a request that could not be taken at all
    // within one deadline is shed, with the envelope the engine sheds load in.
    let acquired =
        ::tokio::time::timeout(request_deadline(), Arc::clone(&in_flight()).acquire_owned()).await;
    let Ok(Ok(permit)) = acquired else {
        return rejected_execution();
    };
    let limited = Limited::new(body, body_ceiling());
    let served = ::tokio::time::timeout(request_deadline(), async move {
        // Held for the whole read and the whole answer, and released with them.
        let _permit: OwnedSemaphorePermit = permit;
        let Ok(collected) = limited.collect().await else {
            return plain(413, BODY_TOO_LARGE);
        };
        let mut builder = ::http::Request::builder()
            .method(parts.method.clone())
            .uri(parts.uri.clone());
        if let Some(fields) = builder.headers_mut() {
            *fields = parts.headers.clone();
        }
        let Ok(received) = builder.body(collected.to_bytes().to_vec()) else {
            return plain(400, NOT_A_REQUEST);
        };
        // The CREDENTIAL, in front of the cluster: material this emulator does not accept is
        // refused by the layer that owns credentials and reaches no index, as it is at the
        // front door. A request presenting none is decided by the cluster below.
        if let Some(refused) =
            crate::service::domain_rest::credential_refusal(&received, Some(&callback))
        {
            return owning_cors(refused);
        }
        let answered = crate::service::domain_rest::serve_published(
            &*engine,
            &domain_name,
            &received,
            Some(&callback),
        )
        .await;
        owning_cors(answered)
    })
    .await;
    served.unwrap_or_else(|_| plain(408, REQUEST_TIMED_OUT))
}

/// The refusals this address decides itself, before any record of the domain is read: the
/// transport-safety checks the core applies to its OWN HTTP listeners, taken from the core's
/// own predicates so this address and a core listener decide them alike, and the CORS
/// preflight the core answers for a handler rather than passing on. `None` lets the request
/// through to the domain.
fn refused_before_the_domain(
    parts: &::http::request::Parts,
) -> Option<::http::Response<Full<Bytes>>> {
    let sent = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok());

    // HTTP/1.1 requires a `Host`, and without an authority the rebinding guard cannot be run
    // at all, so a request carrying none is refused rather than served: this fails CLOSED,
    // exactly as the core's own HTTP listener does.
    let Some(host) = sent("host").or_else(|| parts.uri.host()) else {
        return Some(plain(421, HOST_REQUIRED));
    };
    // The addresses of the interface this emulator's listeners are bound on, which is the
    // interface this socket is bound on and the host form the published address carries. Any
    // other host is one somebody else's resolver decided, which is what the rebinding guard
    // refuses.
    if !::service_common::data_plane_addressing::host_names_the_bound_interface(host) {
        return Some(plain(421, HOST_NOT_ALLOWED));
    }
    if ::emulator_server::is_websocket_upgrade(
        sent("connection"),
        sent("upgrade"),
        sent(":protocol"),
    ) {
        return Some(plain(501, NO_WEBSOCKETS));
    }
    if let ::emulator_server::BrowserVerdict::Forbid(reason) =
        ::emulator_server::classify_browser_request(
            sent("origin"),
            sent("sec-fetch-site"),
            // This address is the emulator's own, reached from the machine it runs on: the
            // same default a core HTTP listener carries, which admits no remote origin.
            &::emulator_server::RemoteOrigins::SameOriginOnly,
            false,
        )
    {
        return Some(plain(403, reason));
    }
    // The CORS preflight is answered here and never reaches the domain, as the core answers it
    // for a handler of its own listeners: no origin is allowlisted on this address, so the
    // answer grants nothing.
    if parts.method == ::http::Method::OPTIONS {
        return Some(
            ::http::Response::builder()
                .status(204)
                .header(::http::header::VARY, VARY_ORIGIN)
                .body(Full::new(Bytes::new()))
                .unwrap_or_else(|_| ::http::Response::new(Full::new(Bytes::new()))),
        );
    }
    None
}

/// The answer the domain's surface came to, with CORS owned by this address: every
/// `Access-Control-*` field is removed — this address allowlists no origin, so it grants none —
/// and the answer states that it varies by `Origin`, which is what a cache has to know.
fn owning_cors(answered: ::http::Response<Vec<u8>>) -> ::http::Response<Full<Bytes>> {
    let (mut parts, body) = answered.into_parts();
    let granted: Vec<::http::HeaderName> = parts
        .headers
        .keys()
        .filter(|name| name.as_str().starts_with("access-control-"))
        .cloned()
        .collect();
    for name in granted {
        parts.headers.remove(&name);
    }
    parts.headers.insert(
        ::http::header::VARY,
        ::http::HeaderValue::from_static(VARY_ORIGIN),
    );
    ::http::Response::from_parts(parts, Full::new(Bytes::from(body)))
}

/// What this address answers a request it could not take a permit for within one whole
/// deadline: the envelope the ENGINE states a rejected execution in, at the status it carries,
/// so a client's retry and backoff can classify it instead of meeting a body that belongs to
/// no protocol.
fn rejected_execution() -> ::http::Response<Full<Bytes>> {
    let body = ::serde_json::json!({
        "error": {
            "root_cause": [{ "type": REJECTED_EXECUTION, "reason": REJECTED_REASON }],
            "type": REJECTED_EXECUTION,
            "reason": REJECTED_REASON,
        },
        "status": REJECTED_STATUS,
    });
    let rendered = Bytes::from(::serde_json::to_vec(&body).unwrap_or_default());
    ::http::Response::builder()
        .status(REJECTED_STATUS)
        .header(::http::header::CONTENT_TYPE, "application/json")
        .header(::http::header::CONTENT_LENGTH, rendered.len().to_string())
        .header(::http::header::VARY, VARY_ORIGIN)
        .body(Full::new(rendered.clone()))
        .unwrap_or_else(|_| ::http::Response::new(Full::new(rendered)))
}

/// One answer of this address's own, for a request the domain's surface never saw. Plain text,
/// as the core's own HTTP listener answers the same four: none of them is an answer about a
/// domain, so none of them is written in the engine's own protocol.
fn plain(status: u16, message: &str) -> ::http::Response<Full<Bytes>> {
    let body = Bytes::from(message.to_string());
    ::http::Response::builder()
        .status(status)
        .header(::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(::http::header::CONTENT_LENGTH, body.len().to_string())
        .header(::http::header::VARY, VARY_ORIGIN)
        .body(Full::new(body.clone()))
        // Every argument is this function's own, so the builder cannot fail; answer a bare
        // status rather than panicking if it ever does.
        .unwrap_or_else(|_| {
            let mut response = ::http::Response::new(Full::new(body));
            *response.status_mut() = ::http::StatusCode::INTERNAL_SERVER_ERROR;
            response
        })
}

/// The engine's own error type for work it could not take on, and the sentence and status it
/// carries — the one load-shedding answer this address gives.
const REJECTED_EXECUTION: &str = "es_rejected_execution_exception";
const REJECTED_REASON: &str =
    "rejected execution: this address is serving as many requests as it can";
const REJECTED_STATUS: u16 = 429;

/// What every answer of this address states it varies by: the origin, which is what decides
/// whether a browser request is served at all.
const VARY_ORIGIN: &str = "origin";

/// What this address answers a request whose `Host` is not the address it serves.
const HOST_NOT_ALLOWED: &str = "This address does not serve that host.\n";

/// What it answers a request that names no host at all, which no HTTP/1.1 request may.
const HOST_REQUIRED: &str = "This address requires the host it is addressed by.\n";

/// What it answers a WebSocket upgrade, which this address does not serve.
const NO_WEBSOCKETS: &str = "This address does not serve WebSocket connections.\n";

/// What it answers a request carrying more bytes than one request may.
const BODY_TOO_LARGE: &str = "This request is larger than this address accepts.\n";

/// What it answers a request that did not finish within one request deadline.
const REQUEST_TIMED_OUT: &str = "This request took longer than this address allows.\n";

/// What it answers a request it could not read as one at all.
const NOT_A_REQUEST: &str = "This request could not be read.\n";

/// The future one accepted connection is served by, which is what the core's per-connection
/// handler contract asks for.
pub(super) type Served = Pin<Box<dyn Future<Output = ()> + Send>>;
