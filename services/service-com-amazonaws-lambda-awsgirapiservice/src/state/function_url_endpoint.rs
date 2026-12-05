// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS one function URL is published on, and the listener that answers there.
//!
//! `FunctionUrlConfig$FunctionUrl` is "the HTTP URL endpoint for your function", handed to a
//! caller to FETCH. AWS puts the identity of that endpoint in its HOST
//! (`<url-id>.lambda-url.<region>.on.aws`), and that is what every consumer of a published
//! endpoint relies on: a consumer carries a HOST and supplies the request path itself — a
//! CloudFront `Origin$DomainName`, an API Gateway integration's host, an operator's
//! `curl https://<host>/<path>` — so an address whose identity lives in a path segment
//! resolves to nothing for them.
//!
//! So each function URL gets a listener of the EMULATOR's own, opened through the core
//! (`engine.listeners().tcp_plaintext(..)`, which owns the socket and the bind interface),
//! and the URL is announced at the `host:port` that listener answers on: ONE listener per
//! function URL, so the ADDRESS identifies the URL and nothing else has to be carried
//! alongside it. A name under a zone this emulator does not serve would resolve to nothing on
//! the machine it runs on, and the emulator's own shared endpoint names no function URL at
//! all.
//!
//! A client reaches that address over HTTP or over HTTPS — a function URL is "a dedicated
//! HTTP(S) endpoint" — so both are served at the one address: the connection's first byte
//! says which the client opened with, and a TLS record is handed to the core's own TLS server
//! before the request is read ([`::service_common::in_band_tls`], so this service never
//! touches a key or a certificate).
//!
//! The listener is the ADDRESS, not the data plane: everything a request to a function URL is
//! answered BY — the stored configuration, the `AuthType` the emulator verifies the caller's
//! signature under, the function's own resource policy, the CORS answer and the invocation
//! itself — stays in [`crate::service::function_url`], which serves the same request however
//! it was addressed. So the handler here hands the request it accepts to that one plane,
//! through the in-process transport this emulator reaches itself over, AS THE CLIENT ADDRESSED
//! IT: the same method, the same `Host`, the same request target and the same body
//! ([`forwarded`]). This hop is an address handing over a request, not a request of its own —
//! the host, the path and the query are what the caller's SigV4 signature is computed over, and
//! the emulator verifies that signature on the leg this hop hands it, so a leg re-addressed
//! anywhere else is a request no correctly signed caller can be admitted by. They are also what
//! the plane reads the addressed function URL and the path WITHIN it off
//! ([`crate::state::function_url`], which resolves this address by the AUTHORITY the URL was
//! published on and the announced value a client followed verbatim).
//!
//! An address OUTLIVES the configuration published on it, as a function URL's own host does:
//! the handle is held on the store under the url id
//! ([`crate::state::ComAmazonawsLambdaAwsgirapiserviceState::function_url_endpoints`]), so a
//! client reading an endpoint whose configuration was deleted is told it is not admitted
//! rather than that nothing is there. Dropping the handle closes the port, and that happens
//! when the room it holds is needed
//! ([`crate::state::ComAmazonawsLambdaAwsgirapiserviceState::make_room_for_a_function_url_endpoint`]).
//!
//! The address it answers at is recorded engine-wide as one THIS service answers at
//! ([`::service_common::published_data_planes`]) and withdrawn when the port closes. Nobody
//! can read a service off a `host:port`, so that record is what lets anything else placing a
//! request addressed there resolve it to this service.
//!
//! # Which clients an address admits
//!
//! This address is the emulator's own loopback port, so a page the developer's browser visits
//! can send requests to it. Every request is therefore put through the core's own browser
//! check before the plane sees it, against the origins the URL's own `Cors$AllowOrigins`
//! names — a statement made through the CONTROL plane, which no browser reaches — so a
//! request a browser sent from another site is refused unless the configuration admits that
//! origin, and a URL configured with no CORS settings admits none, which is the core's own
//! default.
//!
//! # How an answer is framed, and when its bytes go out
//!
//! The FRAMING of an answer is this listener's to decide, because the connection the answer is
//! written to is: it is the function URL's own `InvokeMode` ([`Framing`]), read off the same
//! records the plane serves the request from. A URL that streams its answer has no length to
//! announce when the headers go out, so its body is written in chunks and carries no
//! `Content-Length`; a buffered URL announces the length of the whole body.
//!
//! So is WHEN those bytes go out. "RESPONSE_STREAM – Your function streams payload results as
//! they become available" (`InvokeMode`), so the answer of such a URL is written to the client
//! as the handler writes it rather than once the run has ended: this address OFFERS to deliver
//! the answer live and names that offer on the leg it hands over, and the bytes arrive beside
//! that leg ([`super::live_answer`]) — they cannot ride it, because the in-process transport
//! carries one whole response and a body still being written is not one. A request that began
//! no live answer is served the plane's own whole response, exactly as before.

use std::future::Future;
use std::pin::Pin;

use ::bytes::Bytes;
use ::emulator_server::{
    BrowserVerdict, ListenerConn, RemoteOrigins, ResourceListener, TlsUpgrader,
};
use ::smithy_server_runtime::EmbeddedEmulator;
use aws_smithy_runtime_api::client::http::HttpConnector;
use aws_smithy_runtime_api::http::Request as RtRequest;
use aws_smithy_types::body::SdkBody;

use super::ComAmazonawsLambdaAwsgirapiserviceState as ServiceState;

/// The bounds and the connection scaffolding every address of this service answers under,
/// stated and applied once ([`super::in_process_http_plane`]).
use super::in_process_http_plane::serve;

/// The headers the forwarded leg does not copy from the client's request.
///
/// `transfer-encoding` describes the framing of the connection the request ARRIVED on, which
/// this leg does not speak: the body is handed over whole. Everything else the client sent
/// travels on under the name it sent it under — the `Host` and `content-length` included,
/// because a client signs the headers it chooses to sign and a header named in its
/// `SignedHeaders` that the leg does not carry cannot re-sign to the signature it sent; the
/// body handed over is the same bytes, so the length it declared still describes it.
///
/// The BROWSER-SET headers are not copied either, and for a different reason: they are the
/// browser's own classification of the request it sent to THIS address, which is where that
/// classification is read and the request admitted or refused
/// ([`refused_before_the_plane`]). The leg below is this emulator calling itself, not a
/// browser calling anything, and a leg carrying them is one the emulator's own front door
/// refuses as a cross-site browser request — for a request this address has already admitted.
/// The one value the plane still needs, the client's `Origin`, is what its CORS answer is
/// built from, so it travels under the reserved name of this emulator's own below.
///
/// That reserved name is in this list as well, and it is the one entry here that is about the
/// CLIENT rather than about the connection: the value under it is this module's reading of the
/// request's `Origin`, so a header of that name the client sent itself is dropped rather than
/// carried — otherwise a caller would choose the origin the plane answers CORS for.
///
/// The name this address names its own OFFER to deliver an answer live under
/// ([`super::live_answer::LIVE_ANSWER_HEADER`]) is here for that same reason: the offer is this
/// address's, made per request, so a header of that name a client sent is dropped rather than
/// carried and no caller can name an offer it did not make.
const HEADERS_NOT_FORWARDED: [&str; 7] = [
    "transfer-encoding",
    "origin",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    CLIENT_ORIGIN_HEADER,
    super::live_answer::LIVE_ANSWER_HEADER,
];

/// The reserved name the client's `Origin` is forwarded under, read by the plane that answers
/// the CORS half of a function URL request.
pub const CLIENT_ORIGIN_HEADER: &str = "x-amz-emulator-function-url-origin";

/// One function URL's published address, and the handle that keeps it open.
pub struct FunctionUrlEndpoint {
    /// The `host:port` of the socket itself, which is the address this listener is dialable
    /// at.
    authority: String,
    /// The url id of the ONE function URL this listener was opened for, which is the first
    /// label of every NAME that URL is announced under
    /// (`crate::state::function_url::announced_function_url`).
    url_id: String,
    /// The engine-wide record of which service answers at [`Self::authority`], withdrawn when
    /// this handle is dropped.
    published: Option<::service_common::published_data_planes::PublishedPlanes>,
    /// The listener itself. Never read: it is held because dropping it closes the port.
    _listener: ResourceListener,
}

/// Withdraws the engine-wide record with the port: the listener closes when this handle is
/// dropped, so nothing answers at that address any more and a caller addressed there must not
/// be routed as though something did.
impl Drop for FunctionUrlEndpoint {
    fn drop(&mut self) {
        if let Some(published) = &self.published {
            published.withdraw(&self.authority);
        }
    }
}

/// Written by hand rather than derived: the handle holds a core `ResourceListener`, which is
/// a live socket and carries no `Debug`. What is diagnosable is the address it announced.
impl ::std::fmt::Debug for FunctionUrlEndpoint {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("FunctionUrlEndpoint")
            .field("authority", &self.authority)
            .finish_non_exhaustive()
    }
}

impl FunctionUrlEndpoint {
    /// The `host:port` of the socket opened for this function URL.
    #[must_use]
    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// Whether `host` is one of the addresses this function URL is published at: the socket's
    /// own `host:port`, and a function URL ENDPOINT HOST naming THIS url id
    /// (`crate::state::function_url::function_url_id_of_host`, which admits only the zones this
    /// service publishes in) — which is what every value
    /// `crate::state::function_url::announced_function_url` composes for this URL is, whichever
    /// of them a client was handed.
    ///
    /// Both are addresses of this emulator's own choosing rather than anything a client wrote:
    /// the socket's host is the core's bind, and the name's first label is the url id this
    /// service minted as 32 hexadecimal digits of a random UUID. The socket authority is
    /// compared WHOLE and case-insensitively, exactly as the leg carries it on and as the plane
    /// resolves the URL by: the port is part of an address, because one address per function
    /// URL is the point of this listener.
    #[must_use]
    pub fn answers_at(&self, host: &str) -> bool {
        self.authority.eq_ignore_ascii_case(host)
            || crate::state::function_url::function_url_id_of_host(host)
                .is_some_and(|url_id| url_id.eq_ignore_ascii_case(&self.url_id))
    }
}

/// Open the listener one function URL is served on, and report the address it answers at — or
/// `None` when this engine vends no listeners, in which case the caller falls back to the
/// address the emulator's own endpoint carries.
///
/// `callback` is the handle into the emulator this request is running within
/// (`ctx.callback()`), which is how a request the listener accepts reaches the data plane: the
/// listener is not a second emulator, it is a second ADDRESS of this one.
pub async fn open_function_url_endpoint<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: EmbeddedEmulator,
    url_id: &str,
) -> Option<FunctionUrlEndpoint> {
    let shared = (engine as &dyn ::std::any::Any).downcast_ref::<::engine::InMemoryEngine>()?;
    let listeners = shared.listeners();
    let handler = FunctionUrlFrontDoor {
        url_id: url_id.to_string(),
        state: shared.state::<ServiceState>(),
        callback,
        // The core's own TLS server, lent to this plaintext listener so the `https://` half
        // of the address is terminated by the core rather than here. A listener this emulator
        // could prepare none for serves the `http://` half alone.
        upgrader: listeners.tls_upgrader().ok(),
    };
    // Opened on a task of its OWN, so a runtime that cannot bind a socket at all — one built
    // with no IO driver, which is what a host that drives this emulator in process may hand a
    // request — leaves this create without an address of its own instead of taking the
    // request down with it: the join answers `Err`, this answers `None`, and the caller falls
    // back to the address the emulator's own endpoint carries.
    let opened = ::tokio::spawn(async move { listeners.tcp_plaintext(handler).await.ok() }).await;
    let listener = opened.ok().flatten()?;
    let authority = ::service_common::data_plane_addressing::listener_authority(&listener);
    // An address nobody can read the service off — it is a `host:port`, not an endpoint
    // hostname — so the one record of WHICH service answers there is the engine-wide one,
    // written here and withdrawn when the port closes.
    let published = ::service_common::published_data_planes::PublishedPlanes::of(shared);
    if let Some(published) = &published {
        published.publish(&authority, crate::ROUTE_KEY);
    }
    Some(FunctionUrlEndpoint {
        authority,
        url_id: url_id.to_string(),
        published,
        _listener: listener,
    })
}

/// Serves ONE function URL's published address: it hands every request it accepts to this
/// service's own function URL plane, over the in-process transport, and answers with what
/// that plane answered.
struct FunctionUrlFrontDoor {
    url_id: String,
    /// This service's store, read for the origins the URL's CORS settings admit.
    state: ::engine::ServiceState<ServiceState>,
    callback: EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
}

impl ::emulator_server::NativeHandler for FunctionUrlFrontDoor {
    /// One call per accepted connection. The handles are cloned into the connection's own
    /// future, which is what the core's `'static` handler contract asks for.
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(serve_connection(
            self.url_id.clone(),
            self.state.clone(),
            self.callback.clone(),
            self.upgrader.clone(),
            conn,
        ))
    }
}

/// Speak HTTP/1.1 on one accepted connection until the client closes it, answering each
/// request from this service's own function URL plane.
///
/// The connection, the in-band encryption and the panic containment are the scaffolding every
/// address of this service serves through ([`super::in_process_http_plane::serve`]); what is
/// this address's own is the answer below.
async fn serve_connection(
    url_id: String,
    state: ::engine::ServiceState<ServiceState>,
    callback: EmbeddedEmulator,
    upgrader: Option<TlsUpgrader>,
    conn: ListenerConn,
) {
    serve(
        conn,
        super::in_process_http_plane::Negotiation::ByTheCore(upgrader),
        "a function URL address",
        move |parts, body| {
            let url_id = url_id.clone();
            let state = state.clone();
            let callback = callback.clone();
            async move { answer(url_id, state, callback, parts, body).await }
        },
    )
    .await;
}

/// Answer one request to the published address of the function URL this listener was opened
/// for: the plane's own answer, reached over the in-process transport.
///
/// `parts` and `body` are the request as the scaffolding above read it, inside every bound it
/// applies ([`super::in_process_http_plane::serve`]).
async fn answer(
    url_id: String,
    state: ::engine::ServiceState<ServiceState>,
    callback: EmbeddedEmulator,
    parts: ::http::request::Parts,
    body: Bytes,
) -> ::http::Response<AnswerBody> {
    if let Some(refused) = refused_before_the_plane(&parts, &state, &url_id) {
        return refused;
    }
    // How the plane's answer is FRAMED on this connection, which is the function URL's own
    // `InvokeMode` ([`framing_of`]): read before the invocation, off the same records the plane
    // serves the request from.
    let framing = framing_of(&state, &url_id);
    let Some(mut forwarded) = forwarded(parts, body) else {
        return generated(BAD_REQUEST, UNREADABLE_REQUEST);
    };
    // A URL whose answer is written in chunks is one whose bytes "become available" as the
    // handler writes them, so this address OFFERS to deliver that answer live and names the
    // offer on the leg it hands over ([`super::live_answer`]). The in-process transport the
    // leg travels on carries one whole response, so the bytes travel beside it: nothing of a
    // live answer can ride a hop whose body is already complete when its answer is framed.
    let offered = (framing == Framing::InChunks).then(super::live_answer::offered);
    if let Some(offered) = &offered {
        forwarded
            .headers_mut()
            .insert(super::live_answer::LIVE_ANSWER_HEADER, offered.id().to_string());
    }
    // Served HERE and not on a task of its own, so everything the plane reads about the
    // CONNECTION this request arrived on — the address it came from
    // (`::service_common::dialable_data_planes::connected_from`), which the event attributes
    // the call to — is read inside the task serving that connection, exactly as it was when
    // this address awaited the whole answer.
    let mut serving = Box::pin(callback.http_connector().call(forwarded));
    let Some(mut offered) = offered else {
        return from_the_plane(serving.await, framing);
    };
    let begun = ::tokio::select! {
        begun = offered.head() => begun,
        // The plane answered before any byte was written: a refusal, a buffered answer, or a
        // run that wrote nothing at all.
        served = serving.as_mut() => return from_the_plane(served, framing),
    };
    match begun {
        Some((status, headers)) => {
            // The answer's head goes out now and its body is written as the run writes it, so
            // what is left of the leg — the rest of the run, and the bookkeeping of the
            // invocation it is — is driven to its end on a task of its own. That task is the
            // rest of THIS request's own answer and ends when the plane answers it, which is
            // bounded however long the handler runs (`crate::state::run_invocation` gives up
            // on a run past its own ceiling). The answer it reaches is the one every other
            // caller of the plane reads; this client has already been told what the handler
            // wrote.
            ::tokio::spawn(async move {
                drop(serving.await);
            });
            written_as_it_happens(status, &headers, offered, framing)
        }
        // Nothing was handed over: this request's answer is the plane's own, whole.
        None => from_the_plane(serving.await, framing),
    }
}

/// The plane's own WHOLE answer, as this address writes it to the client: the status and every
/// header the framing carries on ([`carried_to_the_client`]), and the body the leg answered
/// with.
///
/// `served` is what the leg handed over answered: a leg the transport refused is answered as
/// the request this address could not have served — the plane is this same process, so that is
/// no answer about a function URL.
fn from_the_plane(
    served: Result<::aws_smithy_runtime_api::http::Response<SdkBody>, impl ::std::error::Error>,
    framing: Framing,
) -> ::http::Response<AnswerBody> {
    let Ok(response) = served else {
        return generated(BAD_GATEWAY, NO_PLANE);
    };
    let status = response.status().as_u16();
    let mut answer = ::http::Response::builder().status(status);
    for (name, value) in response.headers().iter() {
        if !carried_to_the_client(name, framing) {
            continue;
        }
        answer = answer.header(name, value);
    }
    let body = Bytes::from(
        response
            .into_body()
            .bytes()
            .map(<[u8]>::to_vec)
            .unwrap_or_default(),
    );
    answer
        .body(AnswerBody::framed(body.clone(), framing))
        .unwrap_or_else(|_| ::http::Response::new(AnswerBody::framed(body, framing)))
}

/// The answer a run is still WRITING, as this address writes it to the client: the head the
/// handler's answer began with, and a body written from the handover as each write arrives
/// ([`AnswerBody::as_it_is_written`]).
///
/// The headers are the ones the head named, under the same reading every other answer of this
/// address carries ([`carried_to_the_client`]) — so a live answer announces no length either,
/// which it cannot: the bytes still to come have not been written yet.
fn written_as_it_happens(
    status: u16,
    headers: &[(String, String)],
    offered: super::live_answer::Awaited,
    framing: Framing,
) -> ::http::Response<AnswerBody> {
    let mut answer = ::http::Response::builder().status(status);
    for (name, value) in headers {
        if !carried_to_the_client(name, framing) {
            continue;
        }
        answer = answer.header(name, value);
    }
    let body = AnswerBody::as_it_is_written(offered);
    answer.body(body).unwrap_or_else(|_| {
        // A header the handler announced that no response can carry: the plane answers such a
        // run as the unusable response it is, so this address says the same rather than
        // writing a head it could not build.
        generated(BAD_GATEWAY, NO_PLANE)
    })
}

/// How the body of one answer is FRAMED on the wire, which is what a client tells a streaming
/// function URL from a buffered one by.
///
/// `InvokeMode` gives "BUFFERED – … Invocation results are available when the payload is
/// complete" against "RESPONSE_STREAM – Your function streams payload results as they become
/// available": an answer whose bytes become available as the handler writes them has no length
/// to announce when its headers go out, so its body is written in chunks and announces none,
/// while a buffered answer announces the length of the whole body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// The body's length is announced: the whole of it is known before it is written.
    Announced,
    /// It is not announced: the body is written in chunks, as a streamed answer's bytes become
    /// available.
    InChunks,
}

/// How the answer to a request to the function URL `url_id` is framed: the mode that URL
/// SERVES IN decides it ([`crate::state::FunctionUrlConfigRecord::served_invoke_mode`]), read
/// out of this store. A url id this store holds no configuration for frames as the documented
/// default does — such a request is answered by nothing of the function anyway.
fn framing_of(state: &::engine::ServiceState<ServiceState>, url_id: &str) -> Framing {
    let streams = url_config(state, url_id, |config| {
        config.served_invoke_mode() == crate::service::function_url::INVOKE_MODE_RESPONSE_STREAM
    })
    .unwrap_or(false);
    if streams {
        Framing::InChunks
    } else {
        Framing::Announced
    }
}

/// Whether the header `name` of the plane's answer travels on to the client under `framing`.
///
/// `content-length` is the one header the framing decides: a body written in chunks announces
/// no length at all, and the value the in-process leg put on the answer describes the body it
/// buffered for THAT hop rather than the framing of this connection. Every other header the
/// plane answered with is the function's or the endpoint's own and travels on.
fn carried_to_the_client(name: &str, framing: Framing) -> bool {
    framing == Framing::Announced || !name.eq_ignore_ascii_case(CONTENT_LENGTH)
}

/// The header a response announces its body's length in, which only an answer whose length is
/// announced carries ([`carried_to_the_client`]).
const CONTENT_LENGTH: &str = "content-length";

/// The body of one answer this address writes to a client's connection: its bytes, and whether
/// their length is announced ([`Framing`]).
///
/// A body whose length is announced reports it as its exact size, which is what the HTTP stack
/// writes `Content-Length` from; one framed in chunks reports no size at all, so that stack
/// writes it in chunks and announces no length.
///
/// A body being WRITTEN is the second kind and the reason the first cannot serve every answer:
/// its bytes arrive from the run that is writing them ([`super::live_answer`]), so each one is
/// written to the connection as it arrives and the body ends when the run does.
enum AnswerBody {
    /// A body this process holds WHOLE: the bytes still to be written, taken when the one
    /// frame of this body is yielded, and how the body is framed.
    Held {
        /// The bytes still to be written.
        remaining: Option<Bytes>,
        /// How this body is framed.
        framing: Framing,
    },
    /// A body still being WRITTEN by the run that answers this request: each write is one
    /// frame, written as it arrives.
    AsItIsWritten(super::live_answer::Awaited),
}

impl AnswerBody {
    /// The body `framing` says, carrying `bytes`.
    fn framed(bytes: Bytes, framing: Framing) -> Self {
        Self::Held {
            remaining: Some(bytes),
            framing,
        }
    }

    /// The body whose bytes the run answering this request is still writing, arriving over
    /// `offered`.
    fn as_it_is_written(offered: super::live_answer::Awaited) -> Self {
        Self::AsItIsWritten(offered)
    }
}

/// A body made of bytes alone announces its length: that is every answer this module makes of
/// its own, each of which is complete before it is written. The conversion is also what the
/// core's panic containment builds its answer with
/// ([`::emulator_server::contain_panics`]).
impl From<Bytes> for AnswerBody {
    fn from(bytes: Bytes) -> Self {
        Self::framed(bytes, Framing::Announced)
    }
}

impl ::hyper::body::Body for AnswerBody {
    type Data = Bytes;
    /// Nothing can fail while writing a body this process already holds whole, and a body
    /// still being written ends where the run writing it ended.
    type Error = ::std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut ::std::task::Context<'_>,
    ) -> ::std::task::Poll<Option<Result<::hyper::body::Frame<Bytes>, Self::Error>>> {
        match self.get_mut() {
            // One frame, which is the whole body; a body of no bytes yields none at all, so
            // nothing writes an empty chunk.
            Self::Held { remaining, .. } => ::std::task::Poll::Ready(
                remaining
                    .take()
                    .filter(|bytes| !bytes.is_empty())
                    .map(|bytes| Ok(::hyper::body::Frame::data(bytes))),
            ),
            // One frame per write of the handler, as it arrives: the stack writes each as a
            // chunk of its own, so the client reads the handler's writes as they happen.
            Self::AsItIsWritten(offered) => offered
                .poll_wrote(cx)
                .map(|written| written.map(|bytes| Ok(::hyper::body::Frame::data(bytes)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Held { remaining, .. } => remaining.is_none(),
            // Only the run that is writing it can say, and it has not.
            Self::AsItIsWritten(_) => false,
        }
    }

    fn size_hint(&self) -> ::hyper::body::SizeHint {
        match self {
            Self::Held {
                remaining,
                framing: Framing::Announced,
            } => ::hyper::body::SizeHint::with_exact(
                u64::try_from(remaining.as_ref().map_or(0, Bytes::len)).unwrap_or(u64::MAX),
            ),
            // No size: the length of a streamed answer is not known when its headers go out,
            // and for one still being written it cannot be.
            Self::Held { .. } | Self::AsItIsWritten(_) => ::hyper::body::SizeHint::default(),
        }
    }
}

/// The request the plane is handed for one client request: THE CLIENT'S OWN REQUEST — the
/// same method, the same `Host`, the same request target and the same body — carried over the
/// in-process transport instead of over the connection it arrived on.
///
/// Nothing about the address is rewritten, because this hop hands a request over rather than
/// making one of its own, and the address is what two things are read off. The caller's SigV4
/// signature is computed over the host, the path and the query it sent, and the emulator
/// verifies that signature on the leg handed to it — so a leg re-addressed anywhere else can
/// admit no correctly signed caller. And the plane resolves the addressed function URL and the
/// path WITHIN it from that same address ([`crate::state::function_url`]): the authority this
/// URL was published on names it, and the announced value a client followed verbatim names the
/// path within it.
///
/// `None` for a request this listener addresses nothing with: one whose target could walk out
/// from under the prefix a path addressing names this URL by ([`addresses_within_this_url`]),
/// one that names no host at all, and one that does not render as a request for the transport.
///
/// The host is the ADDRESS this listener published, not a value the caller steers the leg by:
/// a request naming any other host is refused before this is reached
/// ([`refused_before_the_plane`]), so the one endpoint this leg can reach is this service's own
/// function URL plane.
fn forwarded(parts: ::http::request::Parts, body: Bytes) -> Option<RtRequest> {
    if !addresses_within_this_url(parts.uri.path()) {
        return None;
    }
    // The request target as the client wrote it, byte for byte: the path and the query are
    // signed, so neither is re-encoded or normalized here.
    let target = parts
        .uri
        .path_and_query()
        .map(::http::uri::PathAndQuery::as_str)?;
    // The address the client dialled, which the leg is addressed at and which travels on as
    // the `Host` the client sent, below with every other header of its own. It is the one the
    // refusal above admitted: the authority this URL was published at, whole, port included.
    let host = addressed_authority(&parts)?;
    // `https`, because a function URL IS an HTTPS endpoint and both halves of this address
    // serve the same plane; no part of a SigV4 signature covers the scheme.
    let uri = format!("https://{host}{target}");
    let mut builder = ::http::Request::builder()
        .method(parts.method.clone())
        .uri(uri);
    for (name, value) in parts.headers.iter() {
        if HEADERS_NOT_FORWARDED.contains(&name.as_str()) {
            continue;
        }
        builder = builder.header(name, value);
    }
    // The client's `Origin`, under the reserved name of this emulator's own: the plane decides
    // the CORS answer from it, and this leg stays a request no browser sent. One value, this
    // module's own — a header of that name the client sent is not forwarded
    // ([`HEADERS_NOT_FORWARDED`]), so nothing a caller wrote decides that answer.
    if let Some(origin) = parts
        .headers
        .get(::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        builder = builder.header(CLIENT_ORIGIN_HEADER, origin);
    }
    let built = builder.body(SdkBody::from(body)).ok()?;
    RtRequest::try_from(built).ok()
}

/// The authority a request is addressed at: its `Host`, else the authority of an absolute-form
/// target — whole, so the port it names is part of it, because one address per function URL is
/// what this listener is.
///
/// The ONE reading of that value in this module, so the address the admission check compares
/// ([`published_at`]) and the address the leg is handed over at cannot differ.
fn addressed_authority(parts: &::http::request::Parts) -> Option<&str> {
    parts
        .headers
        .get(::http::header::HOST)
        .and_then(|host| host.to_str().ok())
        .or_else(|| {
            parts
                .uri
                .authority()
                .map(::http::uri::Authority::as_str)
        })
}

/// Whether the request path is one this listener may hand over, or one that could address
/// something other than the function URL this address was opened for.
///
/// A relative path reference (RFC 3986 `.` and `..` segments, percent-encoded or not) is
/// resolved by whoever resolves that target — so a client following the announced value of
/// this URL, whose own prefix is the reserved `/_aws/lambda-url/{url-id}` addressing, could
/// name a prefix above it with one. It is refused here instead: a client addresses an object
/// under a function URL, never a path above the URL it addressed.
///
/// The dot-segment reading is the workspace's one reading of it
/// ([`::service_common::data_plane_addressing::carries_a_dot_segment`]), so this address and
/// every other plane served on a reserved path refuse the same targets.
fn addresses_within_this_url(path: &str) -> bool {
    path.starts_with('/')
        && !::service_common::data_plane_addressing::carries_a_dot_segment(path)
}

/// The transport-safety refusals the core applies to its OWN HTTP listeners, applied here
/// from the core's own predicates so this address and a core listener decide them alike: the
/// WebSocket refusal and the browser check. `None` lets the request through to the plane.
///
/// The `Host` ALLOWLIST — the DNS-rebinding guard a browser needs — is this address's own, and
/// tighter than a core listener's: the only hosts admitted are the addresses this listener's one
/// function URL is published at ([`published_at`], over
/// [`FunctionUrlEndpoint::answers_at`]) — each of them this emulator's own choosing rather than
/// anything a client wrote: the socket's `host:port`, which the core's bind decided, and a
/// function URL endpoint host naming THIS url id, in one of the zones this service publishes in
/// (the zone AWS serves function URLs in and the loopback zone RFC 6761 reserves). The first
/// label of such a name is the url id, minted as 32 hexadecimal digits of a random UUID, so it
/// is not a name anything else arrives under by accident. The leg handed to the plane carries
/// the request as the client sent it ([`forwarded`]), so the host is what resolves the function
/// URL it reaches — a request naming any other host names no function URL of this service, and
/// is refused here rather than handed on with its path left to decide what it reaches.
///
/// The browser check runs against the origins the function URL's own `Cors$AllowOrigins`
/// names, carried by the core's own [`RemoteOrigins::Exact`] — read from this service's own
/// records and never from the request. A URL configured with no CORS settings names none,
/// which is the core's own default, admitting none.
///
/// The `allow_remote` the check is given is `true` because this address is a function URL's
/// data plane and nothing else: it invokes one function, never this emulator's control plane
/// or its administrative endpoint, which is what that flag keeps a configured remote origin
/// away from. That is what the two readings above between them enforce, now that the leg
/// travels unmodified: the `Host` must be an authority this URL was PUBLISHED at, and a
/// request to such an authority is resolved by the plane from the authority itself
/// ([`crate::state::function_url`]), which the service names the plane for ahead of its
/// routing table — so every path on this address is a path within this function URL, whatever
/// it spells, and no path can select an operation of this service's API or reach another
/// service's surface.
fn refused_before_the_plane(
    parts: &::http::request::Parts,
    state: &::engine::ServiceState<ServiceState>,
    url_id: &str,
) -> Option<::http::Response<AnswerBody>> {
    let header = |name: &str| parts.headers.get(name).and_then(|value| value.to_str().ok());

    // HTTP/1.1 requires a `Host`, and without an authority the rebinding guard cannot be run
    // at all, so a request carrying none is refused rather than served: this fails CLOSED,
    // exactly as the core's own HTTP listener does.
    let Some(host) = addressed_authority(parts) else {
        return Some(generated(MISDIRECTED_REQUEST, HOST_REQUIRED));
    };
    if !published_at(state, url_id, host) {
        return Some(generated(MISDIRECTED_REQUEST, HOST_NOT_ALLOWED));
    }
    if ::emulator_server::is_websocket_upgrade(
        header("connection"),
        header("upgrade"),
        header(":protocol"),
    ) {
        return Some(generated(NOT_IMPLEMENTED, NO_WEBSOCKETS));
    }
    if let BrowserVerdict::Forbid(reason) = ::emulator_server::classify_browser_request(
        header("origin"),
        header("sec-fetch-site"),
        &RemoteOrigins::Exact(admitted_origins(state, url_id)),
        true,
    ) {
        return Some(generated(FORBIDDEN, reason));
    }
    None
}

/// Whether `host` is one of the ADDRESSES the function URL `url_id` is published at, read off
/// the handle this store holds open for it ([`FunctionUrlEndpoint::answers_at`]): the socket's
/// own `host:port` and an endpoint host naming that url id.
fn published_at(
    state: &::engine::ServiceState<ServiceState>,
    url_id: &str,
    host: &str,
) -> bool {
    state
        .lock()
        .function_url_endpoints
        .get(url_id)
        .is_some_and(|endpoint| endpoint.answers_at(host))
}

/// The origins the function URL `url_id`'s own `Cors$AllowOrigins` admits, read out of this
/// store: the one statement about cross-origin access its configuration carries. Empty for a
/// URL this store no longer holds and for one configured with no CORS settings.
fn admitted_origins(state: &::engine::ServiceState<ServiceState>, url_id: &str) -> Vec<String> {
    url_config(state, url_id, |config| {
        config
            .cors
            .as_ref()
            .and_then(|cors| cors.allow_origins.clone())
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

/// What `read` makes of the configuration of the function URL `url_id`, or `None` for a url id
/// this store holds no configuration for.
///
/// The ONE lookup of a function URL's configuration in this module, so what the browser check
/// admits and how the answer is framed are read off the same record — the same one the plane
/// serves the request from.
fn url_config<T>(
    state: &::engine::ServiceState<ServiceState>,
    url_id: &str,
    read: impl FnOnce(&crate::state::FunctionUrlConfigRecord) -> T,
) -> Option<T> {
    let store = state.lock();
    store
        .functions
        .values()
        .flat_map(|function| function.url_configs.values())
        .find(|config| config.url_id == url_id)
        .map(read)
}

/// What this address answers a request whose `Host` is not the address it serves, or that
/// names none.
const MISDIRECTED_REQUEST: u16 = 421;

/// What it answers a WebSocket upgrade, which this address does not serve.
const NOT_IMPLEMENTED: u16 = 501;

/// What it answers a request a browser made cross-site.
const FORBIDDEN: u16 = 403;

/// What it answers a request it could not render as one for the plane at all.
const BAD_REQUEST: u16 = 400;

/// What it answers when the plane itself could not be reached.
const BAD_GATEWAY: u16 = 502;

/// The body of an answer for a request whose `Host` is not the address it serves.
const HOST_NOT_ALLOWED: &str = "This address does not serve that host.\n";

/// The body of an answer for a request that names no host at all, which no HTTP/1.1 request
/// may.
const HOST_REQUIRED: &str = "This address requires the host it is addressed by.\n";

/// The body of an answer for a WebSocket upgrade, which no function URL serves.
const NO_WEBSOCKETS: &str = "This address does not serve WebSocket connections.\n";

/// The body of an answer for a request this address could not read as one.
const UNREADABLE_REQUEST: &str = "This request could not be read as an HTTP request.\n";

/// The body of an answer for a request the plane never saw.
const NO_PLANE: &str = "This function URL could not be reached.\n";

/// One answer of this address's own, for a request the plane never saw. Plain text, and every
/// message is a constant of this module rather than anything built from the request.
///
/// Its length is announced: the whole of it is this module's own constant, known before a byte
/// of it is written.
fn generated(status: u16, message: &str) -> ::http::Response<AnswerBody> {
    let body = Bytes::from(message.to_string());
    ::http::Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(AnswerBody::framed(body.clone(), Framing::Announced))
        // Every argument is this function's own, so the builder cannot fail; answer a bare
        // status rather than panicking if it ever does.
        .unwrap_or_else(|_| {
            let mut response =
                ::http::Response::new(AnswerBody::framed(body, Framing::Announced));
            *response.status_mut() = ::http::StatusCode::BAD_GATEWAY;
            response
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the leg handed to the plane is the CLIENT'S OWN request — its method, its
    /// `Host`, its request target and its body — because the host, the path and the query are
    /// what the caller's signature covers and what the plane reads the addressed function URL
    /// and the path within it off.
    ///
    /// The rows span what the rule generalises over: the root, a path of several segments, a
    /// path carrying a query, a path spelled like another function URL's addressing, the
    /// announced value of a URL followed verbatim, and an encoded segment, which travels as
    /// written because it is signed as written.
    #[test]
    fn a_request_is_handed_to_the_plane_as_the_client_addressed_it() {
        let dialled_at = "127.0.0.1:8080";
        let cases: [(&str, &str); 6] = [
            ("the root", "/"),
            ("an object", "/items/one.json"),
            ("a path carrying a query", "/items?page=2&nonce=abc"),
            (
                "a path spelled like another URL's addressing",
                "/_aws/lambda-url/elsewhere/x",
            ),
            (
                "the announced value of this URL followed verbatim",
                "/_aws/lambda-url/0123456789abcdef0123456789abcdef/direct/ok?via=sigv4",
            ),
            ("an encoded segment", "/my%20items/one"),
        ];
        for (case, dialled) in cases {
            let request = ::http::Request::builder()
                .method("GET")
                .uri(format!("http://{dialled_at}{dialled}"))
                .header("host", dialled_at)
                .body(())
                .expect("a well-formed request");
            let (parts, ()) = request.into_parts();
            let forwarded = forwarded(parts, Bytes::new())
                .unwrap_or_else(|| panic!("case {case:?}: the request renders for the plane"));
            let uri = forwarded.uri().to_string();
            let expected = format!("https://{dialled_at}{dialled}");
            assert_eq!(
                uri, expected,
                "case {case:?}: expected the leg addressed at {expected:?}, got {uri:?}"
            );
            let carried = forwarded.headers().get("host");
            assert_eq!(
                carried,
                Some(dialled_at),
                "case {case:?}: expected the client's own host to travel on, got {carried:?}"
            );
        }
    }

    /// RULE: a request path that could walk out from under the prefix a path addressing names
    /// this function URL by is not forwarded at all — that prefix is the only thing such an
    /// addressing says which URL by. The dot-segment reading is the workspace's own, so what
    /// this address refuses is what every plane served on a reserved path refuses.
    ///
    /// The rows span WHERE the dot segment sits and HOW it is spelled — a leading, a middle
    /// and a trailing segment, a single dot, percent-encoded dots in either case, and a dot
    /// segment hidden behind an encoded separator — beside the paths that are still forwarded:
    /// a dot inside a name, a hidden file, the root, and a doubly-encoded dot segment, which
    /// is a literal segment to the one decoding this emulator makes of a target.
    #[test]
    fn a_path_that_could_leave_this_url_is_not_forwarded() {
        let cases: [(&str, &str, bool); 16] = [
            ("the root", "/", true),
            ("an object", "/items/one.json", true),
            ("a dot inside a segment", "/a..b/c", true),
            ("a hidden file", "/.well-known/x", true),
            ("three dots", "/.../x", true),
            ("an encoded space in a name", "/my%20items/one", true),
            ("a doubly-encoded dot segment, a literal segment", "/%252e%252e/x", true),
            ("a leading parent segment", "/../2015-03-31/functions", false),
            ("a parent segment in the middle", "/items/../../x", false),
            ("a trailing parent segment", "/items/..", false),
            ("a single dot segment", "/./items", false),
            ("a percent-encoded parent segment", "/%2e%2e/x", false),
            ("a percent-encoded parent segment, upper case", "/%2E%2E/x", false),
            ("a percent-encoded dot segment", "/%2e/x", false),
            ("a parent segment behind an encoded separator", "/items%2f..%2fx", false),
            ("a parent segment behind an encoded separator, upper case", "/items%2F..%2Fx", false),
        ];
        for (case, path, forwarded_on) in cases {
            let actual = addresses_within_this_url(path);
            assert_eq!(
                actual, forwarded_on,
                "case {case:?} ({path:?}): expected the path to be forwarded == \
                 {forwarded_on}, got {actual}"
            );
        }
    }

    /// The browser-set headers a request carried are not copied onto the forwarded leg — that
    /// leg is this emulator calling itself — while the client's `Origin` travels under the
    /// reserved name the plane reads its CORS answer from, with THIS module's reading of it as
    /// the only value: a header of that reserved name the client sent itself is dropped, so no
    /// caller chooses the origin the plane answers CORS for. The `content-length` the client
    /// declared travels on, because a client may have signed it and the body handed over is the
    /// same bytes.
    #[test]
    fn the_forwarded_leg_carries_the_origin_under_the_reserved_name_alone() {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("http://127.0.0.1:1/invoke")
            .header("host", "127.0.0.1:1")
            .header("origin", "https://page.example")
            .header("sec-fetch-site", "cross-site")
            .header("authorization", "AWS4-HMAC-SHA256 Credential=x")
            .header("content-length", "4")
            // The client's own attempt at the reserved name, which decides nothing.
            .header(CLIENT_ORIGIN_HEADER, "https://spoofed.example")
            .body(())
            .expect("a well-formed request");
        let (parts, ()) = request.into_parts();
        let forwarded = forwarded(parts, Bytes::from_static(b"body"))
            .expect("the request renders for the plane");
        for (case, name, expected) in [
            ("the browser's own classification", "sec-fetch-site", None),
            ("the client's origin", "origin", None),
            (
                "the origin under the reserved name",
                CLIENT_ORIGIN_HEADER,
                Some("https://page.example"),
            ),
            (
                "the caller's credential",
                "authorization",
                Some("AWS4-HMAC-SHA256 Credential=x"),
            ),
            ("the host the client dialled", "host", Some("127.0.0.1:1")),
            ("the length the client declared", "content-length", Some("4")),
        ] {
            let carried = forwarded.headers().get(name);
            assert_eq!(
                carried, expected,
                "case {case:?}: expected {name:?} to be {expected:?}, got {carried:?}"
            );
        }
    }

    /// RULE: the FRAMING of an answer is the function URL's own `InvokeMode`. A buffered URL's
    /// answer announces its length, so it reports an exact size and carries the
    /// `content-length` the plane's answer travelled with; a streaming URL's announces none, so
    /// it reports no size at all and that header is not carried.
    ///
    /// The rows span what the rule generalises over: the framing, the size of the body (none,
    /// one byte, many), and the headers an answer carries.
    #[test]
    fn a_streamed_answer_announces_no_length_and_a_buffered_one_announces_its_own() {
        use ::hyper::body::Body as _;

        // (case, the framing, the bytes, the size the body reports)
        let rows: &[(&str, Framing, &[u8], Option<u64>)] = &[
            ("a buffered answer", Framing::Announced, b"part-0;done", Some(11)),
            ("a buffered empty answer", Framing::Announced, b"", Some(0)),
            ("a buffered answer of one byte", Framing::Announced, b"x", Some(1)),
            ("a streamed answer", Framing::InChunks, b"part-0;done", None),
            ("a streamed empty answer", Framing::InChunks, b"", None),
            ("a streamed answer of one byte", Framing::InChunks, b"x", None),
        ];
        for (case, framing, bytes, expected) in rows {
            let body = AnswerBody::framed(Bytes::from(bytes.to_vec()), *framing);
            let announced = body.size_hint().exact();
            assert_eq!(
                announced, *expected,
                "case {case:?}: expected the announced length {expected:?}, got {announced:?}"
            );
        }

        // (case, the header, the framing, whether it reaches the client)
        let headers: &[(&str, &str, Framing, bool)] = &[
            ("the length of a buffered answer", "content-length", Framing::Announced, true),
            ("the length of a streamed answer", "content-length", Framing::InChunks, false),
            (
                "the length of a streamed answer, cased otherwise",
                "Content-Length",
                Framing::InChunks,
                false,
            ),
            ("the media type of a streamed answer", "content-type", Framing::InChunks, true),
            ("a cookie the handler set", "set-cookie", Framing::InChunks, true),
            ("the request id", "x-amzn-requestid", Framing::InChunks, true),
        ];
        for (case, name, framing, expected) in headers {
            let carried = carried_to_the_client(name, *framing);
            assert_eq!(
                carried, *expected,
                "case {case:?}: expected carried == {expected}, got {carried}"
            );
        }
    }
}
