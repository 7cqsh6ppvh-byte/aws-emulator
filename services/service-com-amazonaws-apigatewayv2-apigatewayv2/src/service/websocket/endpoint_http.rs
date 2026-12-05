// SPDX-License-Identifier: CC0-1.0

//! What a core-owned SOCKET of this service answers an ordinary HTTP request with: this
//! emulator's own front door, on that socket's port.
//!
//! THREE sockets of this service are reached by plain HTTP requests, and all three are served
//! here so one implementation decides how such a request is read, bounded and handed on:
//!
//! * a WEBSOCKET api's own socket, for every request on it that is NOT an opening handshake
//!   ([`super::transport`]) — handed to the router exactly as it arrived;
//! * the socket a CUSTOM DOMAIN NAME is reached at
//!   ([`crate::service::domain_name_socket`]) — RE-ADDRESSED first, at the record's own name
//!   carried in the reserved data-plane path namespace for an invoke of an HTTP api, and at the
//!   api and stage the selected statement names for a request of another plane;
//! * the socket every HTTP api's `ApiEndpoint` is published on
//!   ([`crate::service::invoke_plane_socket`]) — handed on as it arrived, the api named by the
//!   reserved data-plane path the endpoint was published under.
//!
//! # Why a socket serves plain HTTP at all
//!
//! The address that socket landed on is the api's WHOLE `ApiEndpoint` — "the URI of the
//! API … the stage name is typically appended to this URI to form a complete path to a
//! deployed API stage" (`Api$ApiEndpoint`) — and a WebSocket api's endpoint carries two
//! things, not one: the RFC 6455 opening handshake a client dials
//! ([`super::transport`]), and the `@connections` management API a BACKEND calls to push
//! to, report on and close a connection, which AWS publishes on that same endpoint
//! (`https://{api-id}.execute-api.{region}.amazonaws.com/{stage}/@connections/{id}`, the
//! URL `ApiGatewayManagementApi`'s own callers are configured with).
//!
//! A socket that read every connection as a handshake answered the second kind with
//! nothing at all: the WebSocket implementation finds no `Sec-WebSocket-Key` to accept,
//! writes no status line, and the connection is closed — which every SDK classifies as a
//! retryable transport failure, so the single most common `@connections` outcome ("this
//! connection is gone") became a retry storm instead of an immediate `410`. Whatever the
//! verdict, a `@connections` request is answered with a complete HTTP response.
//!
//! # What is served here
//!
//! The transport is this module's; the ANSWER is not. A request accepted here is handed to
//! the router serving the call that opened the listener
//! ([`::smithy_server_runtime::EmbeddedEmulator::http_connector`]) — by default exactly as it
//! arrived: method, target, headers and body unchanged, so the signature the client computed
//! over them still verifies and the service the router resolves is the one that models the
//! path. `@connections` is modelled by `ApiGatewayManagementApi`, which claims that path space
//! (this service deliberately does not: `super::super::data_plane::CONNECTIONS_SEGMENT`),
//! so that is the service that answers, from the connection registry this api's socket
//! registers its connections in.
//!
//! A socket whose address stands for something the request's own target does not name hands a
//! [`Readdress`] instead: that reading decides, per request, the URI and `Host` the router is
//! asked about — which is how a custom domain name's socket places a request on the record it
//! stands for, and how a path no statement of it answers to is refused here with no service
//! asked at all.
//!
//! Before the dispatch, the transport-safety decisions the core makes for its own HTTP
//! listeners are applied from the core's own predicates — the `Host` allowlist that guards
//! against DNS rebinding, and the browser (`Origin` / `Sec-Fetch-Site`) reading, which is made
//! for every request and refuses one a browser sent from another site wherever the address may
//! be addressed at something other than an api's own data plane ([`Arrival`]) — and the request
//! is read under one deadline, one body ceiling and one allowance for the bodies being read at
//! once, all the core's, so a slow or oversized caller cannot hold a connection permit open —
//! and a request that finds that allowance taken waits its turn rather than being answered a
//! status of this endpoint's own, because how many OTHER requests this process is answering is
//! no part of what the addressed resource's records say about this one ([`in_flight`]).
//!
//! And every answer written here names its fields in the CANONICAL HTTP spelling (see
//! [`serve_readdressed`]), because every address served here is one a client dials rather than
//! this emulator's front door.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ::bytes::Bytes;
use ::emulator_server::{listener_caps, BrowserVerdict, ListenerConn, RemoteOrigins};
use ::http_body_util::{BodyExt as _, Full, Limited};
use ::smithy_server_runtime::EmbeddedEmulator;
use ::tokio::sync::{OwnedSemaphorePermit, Semaphore};
use aws_smithy_runtime_api::client::http::HttpConnector;
use aws_smithy_runtime_api::http::Request as RtRequest;
use aws_smithy_types::body::SdkBody;

/// WHAT the socket this endpoint is serving stands for, which is what decides what a request
/// a browser sent from ANOTHER SITE is answered here — the one thing this reading governs. The
/// reading itself is made for every request, with the core's own predicate, and every request
/// is read for it again by the router this endpoint hands it to, for every request that names
/// an operation there.
///
/// The core refuses such a request on its own HTTP listeners, and so does that router. One
/// class of request is deliberately exempt from the refusal at this emulator's front door, and
/// it is the only class some of these addresses carry: an invoke of an HTTP api's stage, which
/// `crate::service` leaves unnamed for exactly such a request and answers from its routing
/// seam, where the api's own `CorsConfiguration` decorates whatever the gateway answers. CORS
/// governs what a BROWSER may do with an ANSWER, not which requests a gateway accepts, so an
/// address that carries nothing else must not turn such a request away itself: doing so answers
/// a refusal no api's configuration had any say in, and makes every leg of that configuration —
/// the grant, its absence, the preflight, the body the route's function returns — unreachable.
/// Such a request is never served SILENTLY: the record of it names the reading that would
/// otherwise have refused it ([`refused_before_dispatch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// Every request this address carries is an invoke of an api of this account, because the
    /// socket's own record has already resolved it to one — the published `ApiEndpoint`, whose
    /// path names the api ([`crate::service::invoke_plane_socket`]), and a custom domain name,
    /// whose api mapping names the api and the stage
    /// ([`crate::service::domain_name_socket`]); anything else is refused by that record
    /// before this point. So a request a browser sent from another site is SERVED here, and
    /// recorded as having been — the api's records answer it and the api's
    /// `CorsConfiguration` decides the decoration of the answer.
    ApiDataPlane,
    /// Whatever the client addressed may arrive, modelled operations included — the
    /// `@connections` space of ApiGatewayManagementApi is published on a WEBSOCKET api's own
    /// endpoint ([`super::transport`]), and a published portal serves a website
    /// ([`crate::service::portal_socket`]) — so a request a browser sent from another site is
    /// refused here as it is on a core HTTP listener.
    WhateverIsAddressed,
}

/// Speak HTTP/1.1 on one accepted connection until the client closes it, answering each
/// request from this emulator's router — each handed on exactly as it arrived.
///
/// `conn` is the connection with its encryption already negotiated and the bytes already
/// read off it replayed ([`::service_common::in_band_tls`]), so the request this reads is
/// the one the client sent.
///
/// HTTP/1.1 only, as the emulator's own front door offers: every request here is fully
/// buffered, so nothing relies on HTTP/2 streaming, and a client that expects an interim
/// `100 Continue` for a large body gets one. The header-read deadline is the core's, so a
/// client that opens a connection and dribbles a request line cannot hold the connection
/// permit the core issued for it.
pub async fn serve(callback: EmbeddedEmulator, conn: ListenerConn) {
    serve_readdressed(callback, conn, None, Arrival::WhateverIsAddressed).await;
}

/// Where one request this endpoint accepted is handed to the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Addressed {
    /// Exactly as it arrived — target, `Host` and every other header unchanged.
    AsSent,
    /// At `uri`, with `host` as the request's `Host`: the socket's own address stands for
    /// something the client's target does not name, so the request is re-addressed at what it
    /// stands for before any service is asked about it.
    At { uri: String, host: String },
    /// Nowhere: this endpoint answers it itself with `status` and `message`, in the
    /// `{"message": …}` envelope every answer of this service's data planes carries
    /// ([`refusal`]), and no service is asked about it.
    Refused(u16, &'static str),
}

/// How a socket decides [`Addressed`] for one request: read from the request's own head, per
/// request, so a record written after the connection was opened still decides it.
pub(crate) type Readdress = Arc<dyn Fn(&::http::request::Parts) -> Addressed + Send + Sync>;

/// [`serve`], with each request re-addressed by `readdress` before the router is asked, and
/// `arrival` saying what the socket being served stands for.
pub(crate) async fn serve_readdressed(
    callback: EmbeddedEmulator,
    conn: ListenerConn,
    readdress: Option<Readdress>,
    arrival: Arrival,
) {
    let io = ::hyper_util::rt::TokioIo::new(conn);
    let service = ::hyper::service::service_fn(move |request: ::http::Request<_>| {
        let callback = callback.clone();
        let readdress = readdress.clone();
        async move {
            // A panic anywhere behind this address — in the dispatch machinery or in the
            // handler of whichever service claims the request — is CONTAINED here and
            // answered as the protocol-shaped internal failure, exactly as the endpoint a
            // control call arrives on answers the same request: one caller cannot take the
            // connection, the listener or the process down with it, and the next request is
            // served normally.
            let facts = ::emulator_server::RequestFacts::from_request(&request);
            Ok::<_, ::std::convert::Infallible>(
                ::emulator_server::contain_panics(
                    facts,
                    answer(callback, readdress, arrival, request),
                )
                .await,
            )
        }
    });
    if let Err(error) = ::hyper::server::conn::http1::Builder::new()
        .timer(::hyper_util::rt::TokioTimer::new())
        .header_read_timeout(request_deadline())
        // Every field name of every answer written here goes out in its CANONICAL,
        // hyphen-separated spelling — `Content-Type`, `Content-Length`,
        // `Configuration-Version` — which is the spelling an HTTP endpoint puts on the wire
        // and the name a client that reads a response's field names AS RECEIVED looks a value
        // up under. A field name is case-insensitive (RFC 9110 §5.1), so this changes no
        // field's meaning; what it changes is the bytes such a client sees, and an answer
        // whose media type arrived spelled `content-type` is one that client finds no media
        // type in at all. Every address served here is one a client DIALS — an api's own
        // endpoint, a custom domain name, the published api data plane — rather than this
        // emulator's front door, whose encoder writes the names as they are held: normalised
        // to lower case.
        .title_case_headers(true)
        .serve_connection(io, service)
        .await
    {
        // A connection the client dropped, or a request this emulator could not frame, ends
        // here and takes nothing else with it: the next connection is served normally.
        ::tracing::debug!(
            %error,
            "a request on a core-owned socket of this service ended before its response"
        );
    }
}

/// How many request BODIES this endpoint reads at once, which is what bounds the memory the
/// bodies in flight on it hold: the core's own HTTP in-flight cap, one permit per request that
/// carries a body, taken before a byte of it is read and released when the answer is written.
///
/// One allowance for the whole process rather than one per api, so the bytes being read at
/// once do not grow with the number of apis that hold a socket — and therefore an allowance a
/// request of ANOTHER api, of another resource and of another client competes for, which is
/// why a request that finds it taken WAITS for its turn ([`answer`]) instead of being answered
/// anything: what this bounds is how much is read at once, and how many requests this process
/// happens to be answering is nothing the addressed resource's own records say about the
/// request.
fn in_flight() -> Arc<Semaphore> {
    static IN_FLIGHT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(IN_FLIGHT.get_or_init(|| Arc::new(Semaphore::new(listener_caps::MAX_HTTP_INFLIGHT))))
}

/// How long one request on this endpoint may take, from its first header byte to the
/// answer: the core's own HTTP request deadline, so the endpoint bounds a request exactly
/// as the core's HTTP listeners do.
fn request_deadline() -> Duration {
    Duration::from_secs(listener_caps::HTTP_REQUEST_DEADLINE_SECS)
}

/// How many bytes of one request this endpoint reads: the core's per-connection ceiling.
fn body_ceiling() -> usize {
    usize::try_from(listener_caps::MAX_BYTES_PER_CONN).unwrap_or(usize::MAX)
}

/// Answer one request made to a core-owned socket of this service.
async fn answer(
    callback: EmbeddedEmulator,
    readdress: Option<Readdress>,
    arrival: Arrival,
    request: ::http::Request<::hyper::body::Incoming>,
) -> ::http::Response<Full<Bytes>> {
    let (parts, body) = request.into_parts();
    // WHERE this request goes, decided from its own head before a byte of its body is read:
    // a socket that stands for something the target does not name re-addresses it, and a
    // request that socket answers for nothing at all is refused here.
    let addressed = match readdress.as_ref().map(|readdress| readdress(&parts)) {
        Some(Addressed::Refused(status, message)) => return refusal(status, message),
        Some(addressed) => addressed,
        None => Addressed::AsSent,
    };
    if let Some(refused) = refused_before_dispatch(&parts, &addressed, arrival) {
        return refused;
    }
    // The in-flight allowance bounds the BODIES being read ([`in_flight`]), so it is one
    // request carrying a body takes and one carrying none does not: a request that declares no
    // body reads nothing past its head, and the connections this socket holds at once are
    // already the core's own bound on those.
    //
    // A request that carries a body and finds the allowance taken WAITS for its turn, inside
    // the one request deadline below. It is never answered a refusal of this endpoint's own
    // for it: the allowance is one every api of this account, every other resource served on a
    // socket of this service and every other client in this process compete for, so answering
    // a status because it was taken would make what one request is answered depend on how many
    // OTHERS this process happened to be answering in the same instant — and the addressed
    // resource's own records (its stage, its route, the rate that route's settings publish)
    // would have had no say in it. Waiting keeps the read bounded and leaves the answer to
    // those records; a request that cannot be served inside the deadline earns the same
    // timeout a slow one does.
    let declares_a_body = declares_a_body(&parts);
    // The body ceiling and the deadline are the core's: a request is read only up to what
    // one connection may carry, and waiting for the allowance, reading it and answering it
    // together may not outlast one request deadline.
    let limited = Limited::new(body, body_ceiling());
    let served = ::tokio::time::timeout(request_deadline(), async move {
        // Held for the whole read and dispatch, and released with it.
        let _permit: Option<OwnedSemaphorePermit> = if declares_a_body {
            in_flight().acquire_owned().await.ok()
        } else {
            None
        };
        let Ok(collected) = limited.collect().await else {
            return plain(PAYLOAD_TOO_LARGE, BODY_TOO_LARGE);
        };
        dispatched(&callback, parts, &addressed, collected.to_bytes()).await
    })
    .await;
    served.unwrap_or_else(|_| plain(REQUEST_TIMEOUT, REQUEST_TIMED_OUT))
}

/// Whether `parts` declares a request BODY at all: a framing field says one follows
/// (`Content-Length` above zero, or any `Transfer-Encoding`), and a request carrying neither
/// field carries no body (RFC 9112 §6).
///
/// What the in-flight allowance bounds is the bytes being read ([`in_flight`]), so this is what
/// decides whether a request takes one of it: a `GET` of a route, a preflight and a bodyless
/// `DELETE` read nothing past the head the connection already carries.
fn declares_a_body(parts: &::http::request::Parts) -> bool {
    if parts.headers.contains_key(::http::header::TRANSFER_ENCODING) {
        return true;
    }
    parts
        .headers
        .get(::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .is_some_and(|length| length > 0)
}

/// Hand one request to this emulator's own router and answer what it answers.
///
/// For [`Addressed::AsSent`], method, target, headers and body all travel UNCHANGED — the
/// `Host` field included — so the signature the client computed over them still verifies and
/// the service the router resolves from the SigV4 signing name and the modelled path is the
/// one the API belongs to. Nothing re-addresses such a request: a `@connections` call is
/// already addressed at the path its own service models.
///
/// For [`Addressed::At`], the target and the `Host` are the ones the socket resolved and every
/// other header is the client's own; the body is re-framed by this leg, so the framing headers
/// of the request it arrived in do not travel.
async fn dispatched(
    callback: &EmbeddedEmulator,
    parts: ::http::request::Parts,
    addressed: &Addressed,
    body: Bytes,
) -> ::http::Response<Full<Bytes>> {
    let Some(forwarded) = forwarded(parts, addressed, body) else {
        return plain(BAD_REQUEST, MALFORMED_REQUEST);
    };
    let answered = match callback.http_connector().call(forwarded).await {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a request on a core-owned socket of this service reached no service of this \
                 emulator"
            );
            return plain(UNPLACEABLE, NOT_ANSWERED);
        }
    };
    let mut builder = ::http::Response::builder().status(answered.status().as_u16());
    for (name, value) in answered.headers().iter() {
        builder = builder.header(name, value);
    }
    let body = Bytes::from(
        answered
            .into_body()
            .bytes()
            .map(<[u8]>::to_vec)
            .unwrap_or_default(),
    );
    builder
        .body(Full::new(body.clone()))
        .unwrap_or_else(|_| ::http::Response::new(Full::new(body)))
}

/// The request the router is handed, or `None` for one that does not render as a request the
/// router can be handed at all.
fn forwarded(
    parts: ::http::request::Parts,
    addressed: &Addressed,
    body: Bytes,
) -> Option<RtRequest> {
    let (uri, host) = match addressed {
        // Refused before this point ([`answer`]); nothing is forwarded for it.
        Addressed::Refused(_, _) => return None,
        Addressed::AsSent => {
            let forwarded = ::http::Request::from_parts(parts, SdkBody::from(body));
            return RtRequest::try_from(forwarded).ok();
        }
        Addressed::At { uri, host } => (uri, host),
    };
    let mut builder = ::http::Request::builder()
        .method(parts.method.clone())
        .uri(uri)
        .header(::http::header::HOST, host);
    for (name, value) in parts.headers.iter() {
        if HEADERS_NOT_FORWARDED.contains(&name.as_str()) {
            continue;
        }
        builder = builder.header(name, value);
    }
    RtRequest::try_from(builder.body(SdkBody::from(body)).ok()?).ok()
}

/// The headers a RE-ADDRESSED request does not copy from the client's own.
///
/// `Host` is the socket's own address, which the re-addressed request replaces with the one
/// the socket resolved, and the two framing headers describe a body this leg re-frames itself.
const HEADERS_NOT_FORWARDED: [&str; 3] = ["host", "content-length", "transfer-encoding"];

/// The transport-safety refusals the core applies to its own HTTP listeners, applied here
/// from the core's own predicates so this endpoint and a core listener decide them alike:
/// the `Host` allowlist (the DNS-rebinding guard a browser needs) and the browser check.
/// `None` lets the request through to the router.
///
/// The `Host` ALLOWLIST is applied only where the socket's address is the one a client
/// addresses it by — a WebSocket api's own endpoint ([`Addressed::AsSent`]), where a `Host`
/// that is not this emulator's address names nothing this endpoint serves. A socket whose
/// address STANDS FOR a name of the customer's own ([`Addressed::At`], a custom domain name) is
/// dialled under that name: its `Host` is the domain a caller pointed at the address, which no
/// allowlist of this emulator's addresses can hold, and what decided the request is the
/// RECORD that socket serves rather than the host field.
///
/// The BROWSER reading is made for EVERY request here, with the core's own predicate, and what
/// differs is what is done with a verdict that says a browser sent the request from another
/// site. Where the address may be addressed at something other than an api's own data plane
/// ([`Arrival::WhateverIsAddressed`]) — a `@connections` call, a portal's website — such a
/// request is refused, exactly as a core HTTP listener refuses it. Where the socket's own record
/// has already resolved the request to an invoke of an api of this account
/// ([`Arrival::ApiDataPlane`]) it is SERVED and SAID SO at a level a developer running this
/// emulator sees, naming the reading that would otherwise have refused it: that class is the
/// one this emulator's front door already serves the same way, and the one an api's
/// `CorsConfiguration` exists for, so refusing it here would answer a refusal no api's
/// configuration had any say in; [`Arrival`] states the whole rule. Either way the router this
/// endpoint hands the request to makes the same reading itself for every request that NAMES AN
/// OPERATION there, so a modelled operation reached through any of these addresses is refused
/// exactly as it is at the front door.
///
/// The WebSocket refusal those listeners carry has no place here: an upgrade request on
/// this socket is the handshake it serves ([`super::transport`]), and it never reaches this
/// module.
fn refused_before_dispatch(
    parts: &::http::request::Parts,
    addressed: &Addressed,
    arrival: Arrival,
) -> Option<::http::Response<Full<Bytes>>> {
    let header = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok());

    // HTTP/1.1 requires a `Host`, and without an authority the rebinding guard cannot be
    // run at all, so a request carrying none is refused rather than served: this fails
    // CLOSED, exactly as the core's own HTTP listener does.
    let Some(host) = header("host").or_else(|| parts.uri.host()) else {
        return Some(plain(MISDIRECTED_REQUEST, HOST_REQUIRED));
    };
    if matches!(addressed, Addressed::AsSent)
        && !host_allowed(::service_common::data_plane_addressing::host_only(host))
    {
        return Some(plain(MISDIRECTED_REQUEST, HOST_NOT_ALLOWED));
    }
    if let BrowserVerdict::Forbid(reason) = ::emulator_server::classify_browser_request(
        header("origin"),
        header("sec-fetch-site"),
        // This endpoint's address is this emulator's, reached from the machine it runs on:
        // the same default a core HTTP listener carries, which admits no remote origin.
        &RemoteOrigins::SameOriginOnly,
        false,
    ) {
        if arrival == Arrival::ApiDataPlane {
            // Served rather than refused — and never silently: this address carries nothing
            // but an invoke of an api of this account, whose own `CorsConfiguration` is what
            // decides the answer's `Access-Control-*` decoration, so the record says what was
            // read and what was done with it.
            ::tracing::info!(
                %reason,
                method = %parts.method,
                target = %parts.uri,
                "serving a request a browser sent from another site: this address carries only \
                 an api's own data plane, so the api's records answer it and its CORS \
                 configuration decides what decorates the answer"
            );
            return None;
        }
        return Some(plain(FORBIDDEN, reason));
    }
    None
}

/// Whether a request's `Host` names the interface this socket was bound on, by the rule a
/// core HTTP listener applies: a loopback `Host` on the default loopback bind (which is
/// what guards a browser against DNS rebinding), the operator's own address when they bound
/// a routable one, and any `Host` on a wildcard bind — there the operator exposed the port
/// deliberately and no single address names it.
///
/// `pub(crate)` because the OPENING HANDSHAKE arriving on the same socket owes the same
/// reading ([`super::transport`]), and a native listener gets neither of the core's own
/// request-level readings made for it.
pub(crate) fn host_allowed(host: &str) -> bool {
    if ::emulator_server::is_loopback_host(host) {
        return true;
    }
    let Ok(bound) = ::emulator_server::bind_address_from_env() else {
        return false;
    };
    bound.is_unspecified()
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|named| named == bound)
}

/// The statuses this module answers itself, for a request that never reached the router.
/// [`MISDIRECTED_REQUEST`] is `pub(crate)` for the handshake that owes the same answer; see
/// [`HOST_NOT_ALLOWED`], and [`BAD_REQUEST`] for the bytes the handshake half of this socket
/// cannot read a request out of either; see [`MALFORMED_REQUEST`].
pub(crate) const BAD_REQUEST: u16 = 400;
const FORBIDDEN: u16 = 403;
const REQUEST_TIMEOUT: u16 = 408;
const PAYLOAD_TOO_LARGE: u16 = 413;
pub(crate) const MISDIRECTED_REQUEST: u16 = 421;
const UNPLACEABLE: u16 = 500;

/// What this endpoint answers a request whose `Host` is not the address it serves.
///
/// `pub(crate)` with [`MISDIRECTED_REQUEST`]: the opening handshake on this same socket
/// answers the same reading, in the `{"message": …}` envelope its refusals carry
/// ([`super::transport`]), so the sentence is stated once.
pub(crate) const HOST_NOT_ALLOWED: &str = "This endpoint does not serve that host.\n";

/// What it answers a request that names no host at all, which no HTTP/1.1 request may.
const HOST_REQUIRED: &str = "This endpoint requires the host it is addressed by.\n";

/// What it answers a request carrying more than one connection may.
const BODY_TOO_LARGE: &str = "This request is larger than this endpoint accepts.\n";

/// What it answers a request that did not finish within one request deadline.
const REQUEST_TIMED_OUT: &str = "This request took longer than this endpoint allows.\n";

/// What it answers bytes that are no HTTP request the router can be handed at all.
///
/// `pub(crate)` with [`BAD_REQUEST`]: the opening-handshake half of this same socket answers
/// the same sentence for the same reason ([`super::transport`]), so it is stated once.
pub(crate) const MALFORMED_REQUEST: &str = "This request is not one this endpoint can serve.\n";

/// What it answers when the emulator's own front door did not answer the forwarded
/// request — an in-process fault rather than anything the caller sent.
const NOT_ANSWERED: &str = "This endpoint could not be served. Try again later.\n";

/// One answer the SOCKET decided for a request it re-addresses nowhere: the status it refused
/// the request with, in the `{"message": …}` envelope every answer of this service's data
/// planes carries — the socket's address belongs to a resource of this service, so a refusal
/// of its own is worded as that plane words one rather than as this module's plain text.
fn refusal(status: u16, message: &str) -> ::http::Response<Full<Bytes>> {
    let body = Bytes::from(
        ::serde_json::json!({ super::super::data_plane::MESSAGE_MEMBER: message }).to_string(),
    );
    ::http::Response::builder()
        .status(status)
        .header("content-type", super::super::data_plane::JSON_CONTENT_TYPE)
        .header("content-length", body.len().to_string())
        .body(Full::new(body.clone()))
        // Every argument is this function's own, so the builder cannot fail; answer a bare
        // status rather than panicking if it ever does.
        .unwrap_or_else(|_| {
            let mut response = ::http::Response::new(Full::new(body));
            *response.status_mut() = ::http::StatusCode::INTERNAL_SERVER_ERROR;
            response
        })
}

/// One answer of this module's own, for a request that never reached the router. Plain text
/// rather than a service envelope: which protocol an answer belongs in is the claiming
/// service's to decide, and no service was asked about this one.
fn plain(status: u16, message: &str) -> ::http::Response<Full<Bytes>> {
    let body = Bytes::from(message.to_string());
    ::http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .header("content-length", body.len().to_string())
        .body(Full::new(body.clone()))
        // Every argument is this function's own, so the builder cannot fail; answer a bare
        // status rather than panicking if it ever does.
        .unwrap_or_else(|_| {
            let mut response = ::http::Response::new(Full::new(body));
            *response.status_mut() = ::http::StatusCode::INTERNAL_SERVER_ERROR;
            response
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row: what a failing assertion calls it, the framing fields the request carries, and
    /// whether a body follows them.
    type Row = (&'static str, &'static [(&'static str, &'static str)], bool);

    /// RULE: a request declares a body exactly where a framing field says one follows — any
    /// `Transfer-Encoding`, or a `Content-Length` above zero — and a request carrying neither
    /// field carries none, so it takes nothing of the allowance that bounds the bodies being
    /// read at once.
    #[test]
    fn a_request_declares_a_body_only_where_a_framing_field_says_one_follows() {
        // The rows span the framing a request may carry: neither field (a route's `GET`, a
        // preflight), a zero length, a length above zero, a length no reader can take, and the
        // chunked framing that states no length at all.
        let cases: &[Row] = &[
            ("no framing field at all", &[], false),
            ("a zero content length", &[("content-length", "0")], false),
            ("a content length above zero", &[("content-length", "7")], true),
            (
                "a content length no reader can take",
                &[("content-length", "not a number")],
                false,
            ),
            (
                "chunked framing, which states no length",
                &[("transfer-encoding", "chunked")],
                true,
            ),
            (
                "chunked framing beside a zero length",
                &[("transfer-encoding", "chunked"), ("content-length", "0")],
                true,
            ),
        ];
        for (case, fields, expected) in cases {
            let mut request = ::http::Request::builder().method("POST").uri("/");
            for (name, value) in *fields {
                request = request.header(*name, *value);
            }
            let (parts, ()) = request.body(()).expect("a well-formed request").into_parts();
            let actual = declares_a_body(&parts);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected a declared body {expected}, got {actual}"
            );
        }
    }
}
