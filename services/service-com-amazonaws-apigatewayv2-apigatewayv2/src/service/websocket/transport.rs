// SPDX-License-Identifier: CC0-1.0

//! The SOCKET a WEBSOCKET api is served on: the core-owned listener its `ApiEndpoint`
//! announces, the RFC 6455 opening handshake it completes, and the frames it then carries.
//!
//! A WebSocket api cannot be served through the emulator's front door: that door serves ONE
//! buffered request per call, and the seams a service is given (`Service::can_handle`,
//! `Service::override_operation`, `Service::override_routing_error`) take an already-buffered
//! request and return a buffered response, so nothing there can switch a connection to
//! another protocol and carry frames over it. What a WebSocket api needs is a socket, which
//! is exactly what the core lends a service for a resource with a native protocol:
//! `engine.listeners().tcp_plaintext(handler)` binds it on the operator-chosen interface
//! (loopback by default), assigns the port, caps the connections and severs them when the
//! handle is dropped, and hands this module each accepted connection's byte stream. The
//! address it reports is what the api announces as its `ApiEndpoint`, so the URI a caller
//! hands a WebSocket client library is one that client can reach
//! ([`crate::state::websocket_transport`]).
//!
//! # What this module does with a connection, in order
//!
//! 1. ENCRYPTION, negotiated in band. The socket is handed over plaintext and the first byte
//!    says what the client opened with: a TLS record is handed to the core's own TLS server
//!    and everything after it is read decrypted, while an HTTP method is read as it stands
//!    (the tree's one reading of that, [`::service_common::in_band_tls`]). So ONE announced
//!    address serves both the `wss://` a client of AWS dials and the `ws://` a client that
//!    does not verify a self-signed certificate dials, and the service never touches a key
//!    or a certificate.
//! 2. The HANDSHAKE's own bytes, read here before the WebSocket implementation sees them:
//!    the decision this connection needs is AWAITED — the `$connect` route's integration
//!    and the authorizer in front of it are each a Lambda invocation — while that
//!    implementation's handshake callback is synchronous, so the request head is read and
//!    parsed first ([`Offer`], by the maintained `httparse`), the decision is made, and
//!    every byte read is then REPLAYED to the implementation, which derives
//!    `Sec-WebSocket-Accept` and writes `101 Switching Protocols` ([`admission`]). Nothing
//!    about the protocol is hand-written here. A connection request that was REFUSED switches
//!    no protocol: it is answered the ordinary HTTP response that refusal is, and the
//!    connection is then ended ORDERLY — the answer flushed, the close stated, the peer's
//!    remaining bytes consumed — so the client reads the refusal and then an end of stream
//!    rather than a reset that discards it ([`super::conclusion`], which every way this plane
//!    ends a connection goes through).
//!    A request that is NOT an opening handshake is served as the ordinary HTTP it is
//!    ([`super::endpoint_http`]): this socket is the api's whole `ApiEndpoint`, and the
//!    `@connections` management API is published at that same endpoint.
//! 3. The FRAMES, each dispatched to the route the api's `RouteSelectionExpression` selects
//!    and answered by that route's integration PERFORMED ([`super::integration`]), and each
//!    frame pushed TO the connection written back over the same socket, in frames of at most
//!    the api's frame quota ([`frames_of`]). A message this plane
//!    does NOT serve is classified before any route is selected, and refused with the close
//!    its refusal carries rather than reaching a backend ([`refused`]): a client data frame
//!    that is not text, and a message past the frame quota ([`MAX_FRAME_BYTES`]) or the
//!    per-message ceiling ([`MAX_MESSAGE_BYTES`]).
//! 4. The CLOSE, which invokes the `$disconnect` route's integration and ends the
//!    connection's record: from then on its `ConnectionId` addresses a connection that no
//!    longer exists.
//!
//! Every answer is computed from this service's own records — the api, its stage, the
//! configuration that stage's deployment froze — read under the one shared store lock, and
//! never while an integration is awaited; the authorization the connection request's route
//! carries is applied by the SAME rule the service endpoint applies it by
//! ([`super::connect_authorization`]), over a credential verified by the SAME authenticator
//! ([`crate::service::invoke::sigv4_authentication`]) — the handle this socket was opened with
//! reaches the emulator serving it, which is what the credentials a signature is checked against
//! are read off.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ::emulator_server::{ListenerConn, NativeHandler, TlsUpgrader};
use ::futures_util::{SinkExt, StreamExt};
use ::service_com_amazonaws_apigatewaymanagementapi_apigatewaymanagementapi::state as connections;
use ::service_common::in_band_tls::{negotiated, Prefixed};
use ::smithy_server_runtime::{EmbeddedEmulator, ServiceIdentity};
use ::tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use ::tokio::sync::mpsc::{channel, Receiver, Sender};
use ::tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use ::tokio_tungstenite::tungstenite::protocol::frame::coding::{CloseCode, Data, OpCode};
use ::tokio_tungstenite::tungstenite::protocol::frame::Frame;
use ::tokio_tungstenite::tungstenite::protocol::CloseFrame;
use ::tokio_tungstenite::tungstenite::{Error as SocketError, Message};

use super::event::{Call, Connection};
use super::{access_logs, dispatch, event, integration, request_model};
// What the credential a connection request's caller presented came to, which an `AWS_IAM`
// `$connect` route needs to know: the one reading of that question in this crate.
use crate::service::invoke::sigv4_authentication::Credential;
// The `AWS/ApiGateway` series this stage publishes about the traffic it serves: a frame
// carried over this socket leaves no response a later caller can read, so the connections,
// the messages, the backend latency and the failures are reported there as they happen.
use crate::service::metrics::{self, CallOutcome, CloudWatchState, StageMetrics};
use crate::state::ComAmazonawsApigatewayv2Apigatewayv2State as ServiceStore;

/// The member a gateway frame carries its reason under: the two members it names the call by
/// are the WEBSOCKET plane's own, spelled once in
/// [`super::super::data_plane::websocket_gateway_body`], which every gateway answer on this
/// plane is worded by.
const FRAME_MESSAGE_MEMBER: &str = "message";

/// Open the socket `api_id`'s WebSocket data plane is served on and remember it, answering
/// the `host:port` it landed on — the authority that api's `ApiEndpoint` announces.
///
/// The core owns the socket, the interface, the port and the connection caps; this hands it
/// the handler and stores the returned handle in the service's own state, which is what keeps
/// the port open for as long as the api exists. `Err` when this service was mounted on an
/// engine with no listener surface, or when the core could not bind: the caller then answers
/// that rather than announcing an address nothing serves.
///
/// `callback` is the in-process transport this api's routes are performed over — the handle
/// the operation that mints the api is given (`OperationContext::callback`), kept for the
/// socket's whole life because a frame arriving on it has no request and no context of its
/// own, and a route's integration is a call into the service that owns the backend.
///
/// `identity` is this service's own vended identity, which the context a credential presented to
/// this socket is verified under names — the service's, not the request's, so it is the same
/// identity a named invoke's context carries.
pub async fn open_for_api<Eng: Send + Sync + 'static>(
    engine: &Eng,
    callback: EmbeddedEmulator,
    identity: ServiceIdentity,
    api_id: &str,
) -> Result<String, String> {
    let shared = (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .ok_or_else(|| "this emulator's engine has no listener surface".to_string())?;
    let state = crate::state::service_state(engine)
        .ok_or_else(|| "this emulator's engine does not carry this service's store".to_string())?;
    let listeners = shared.listeners();
    let registry = connections::registry(engine).ok_or_else(|| {
        "this emulator's engine does not carry the WebSocket connection registry".to_string()
    })?;
    let handler = StageSocket {
        state: state.clone(),
        registry: registry.clone(),
        api_id: api_id.to_string(),
        served_by: ServedBy {
            callback,
            identity,
            // The stores the principal a presented credential speaks for is resolved in,
            // taken from the engine here because a connection arriving on this socket has
            // no engine handle of its own.
            principals: crate::service::authorization::PrincipalStores::of(engine),
        },
        // The CloudWatch store this api's stages publish their own `AWS/ApiGateway` series
        // to. `None` on an engine carrying no CloudWatch: the data plane then serves every
        // call as it does otherwise and nothing is published.
        metrics: metrics::cloudwatch_state(engine),
        // The core's own TLS server, for a client that dialled `wss://`. A core that cannot
        // prepare it leaves this `None`, and such a client is then refused at the first byte
        // rather than being answered in the clear.
        upgrader: listeners.tls_upgrader().ok(),
    };
    let listener = listeners
        .tcp_plaintext(handler)
        .await
        .map_err(|error| format!("the api's WebSocket socket could not be opened: {error}"))?;
    let authority = state
        .lock()
        .websocket_transport
        .remember_listener(api_id, Arc::new(listener));
    // The address this socket landed on is the api's whole `ApiEndpoint`, and the
    // `@connections` management API is published at that same endpoint, so the registry is
    // told which address serves this api's connections: a call made THERE addresses exactly
    // the connections established there, and another api's live id is `GoneException` on it.
    connections::serve_connections_at(&registry, &authority);
    tracing::info!(%api_id, %authority, "opened a WebSocket api's data-plane socket");
    Ok(authority)
}

/// The handler the core hands each connection accepted on ONE api's socket.
///
/// It carries the shared store (so every connection reads the same records the control plane
/// writes), the WebSocket CONNECTION REGISTRY the `@connections` management API serves (so a
/// connection this socket carries is the connection that API reports), and the api its
/// socket belongs to — the api is known from the socket itself, so no host or path has to
/// name it.
struct StageSocket {
    state: ::engine::ServiceState<ServiceStore>,
    registry: ::engine::ServiceState<connections::ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    api_id: String,
    served_by: ServedBy,
    /// The store the stage's own `AWS/ApiGateway` series are appended to, or `None` when this
    /// emulator carries no CloudWatch.
    metrics: Option<::engine::ServiceState<CloudWatchState>>,
    upgrader: Option<TlsUpgrader>,
}

/// The EMULATOR this socket is served by, as a connection's decision reads it.
///
/// Both halves come from the operation that OPENED the socket and are kept for its whole life,
/// because a connection arriving on it has no request and no context of its own: the in-process
/// transport a route's integration is performed over, and this service's own vended identity,
/// which the context a presented credential is verified under names
/// ([`crate::service::invoke::sigv4_authentication`]). One value, so the two cannot come from
/// different emulators.
#[derive(Clone)]
struct ServedBy {
    callback: EmbeddedEmulator,
    identity: ServiceIdentity,
    /// The stores WHO a presented credential speaks for is resolved in
    /// ([`crate::service::authorization::PrincipalStores`]), so the principal a connection's
    /// calls are reported as is the one an operation of this emulator would resolve for the
    /// same credential.
    principals: crate::service::authorization::PrincipalStores,
}

impl ServedBy {
    /// WHO the credential this handshake presented speaks for, as every call of the connection
    /// reports it — `None` for a handshake that presented none, and for one whose credential
    /// resolved no principal of this emulator.
    ///
    /// Asked only of a credential that AUTHENTICATED, by the caller: the identity a call is
    /// attributed to is the one whose secret signed the handshake.
    fn caller_identity(&self, head: &::http::request::Parts) -> Option<event::CallerIdentity> {
        // The context the credential store is reached through, built from the head read off
        // the wire and this service's own vended identity — the same one the verification of
        // that credential is made under
        // ([`crate::service::invoke::sigv4_authentication::credential_presented_to_a_socket`]).
        let ctx = ::smithy_server_runtime::OperationContext::new(
            head,
            &self.identity,
            self.callback.clone(),
        );
        crate::service::invoke::sigv4_authentication::caller_identity(
            head,
            &self.principals,
            Some(ctx.credential_store()),
        )
    }

    /// The sentence IAM refuses the invoke of `route_arn` by the principal this handshake's
    /// credential speaks for with, or `None` when the policies in force on it allow it.
    ///
    /// Asked through this crate's one reading of that decision
    /// ([`crate::service::invoke::iam_invoke_authorization`]), of the STORES this socket was
    /// opened with: the surface holds no engine handle and no request context, so the stores
    /// and the context built from the head that was read are what the records are reached
    /// through — and a credential therefore decides the same thing here as at the endpoint
    /// the router names an operation for.
    fn invoke_withheld(
        &self,
        head: &::http::request::Parts,
        route_arn: &str,
    ) -> Option<String> {
        let ctx = ::smithy_server_runtime::OperationContext::new(
            head,
            &self.identity,
            self.callback.clone(),
        );
        let access_key_id =
            crate::service::invoke::sigv4_authentication::presented_access_key_id(head)
                .unwrap_or_default();
        crate::service::invoke::iam_invoke_authorization::withheld_in(
            &self.principals,
            ctx.credential_store(),
            &access_key_id,
            route_arn,
        )
    }
}

impl NativeHandler for StageSocket {
    fn serve(&self, conn: ListenerConn) -> Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        // Owned clones before the future: the core's handler contract hands back a `'static`
        // future, so nothing may borrow `&self` across it.
        let state = self.state.clone();
        let registry = self.registry.clone();
        let api_id = self.api_id.clone();
        let served_by = self.served_by.clone();
        let metrics = self.metrics.clone();
        let upgrader = self.upgrader.clone();
        Box::pin(async move {
            serve_connection(state, registry, api_id, served_by, metrics, upgrader, conn).await;
        })
    }
}

/// Serve one accepted connection: negotiate encryption, decide the handshake, complete (or
/// refuse) it, then carry frames until either side closes.
// The handshake callback's `Err` is the REFUSAL RESPONSE the WebSocket implementation writes
// (`http::Response<Option<String>>`), which is that dependency's own signature and is large
// by the `http` crate's measure. Boxing it is not available: the callback's type is the one
// `accept_hdr_async_with_config` takes.
#[allow(clippy::result_large_err)]
async fn serve_connection(
    state: ::engine::ServiceState<ServiceStore>,
    registry: ::engine::ServiceState<connections::ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    api_id: String,
    served_by: ServedBy,
    metrics: Option<::engine::ServiceState<CloudWatchState>>,
    upgrader: Option<TlsUpgrader>,
    conn: ListenerConn,
) {
    let callback = served_by.callback.clone();
    let Some(mut conn) = negotiated(conn, upgrader).await else {
        return;
    };
    // The request head is read HERE, before the WebSocket implementation sees it, because
    // the decision below is AWAITED; every byte read is replayed to that implementation, so
    // the handshake it completes is the one the client sent. See the module docs.
    let Some(head) = request_head(&mut conn).await else {
        // Bytes that are no request head at all are still ANSWERED, and the connection is
        // then ended orderly: a client that reads no status line cannot tell a refusal from
        // an address that serves nothing ([`super::conclusion`]).
        super::conclusion::answered_plain(
            conn,
            super::endpoint_http::BAD_REQUEST,
            super::endpoint_http::MALFORMED_REQUEST,
        )
        .await;
        return;
    };
    let Some(offer) = Offer::of(&head) else {
        tracing::debug!(%api_id, "a connection opened with no readable HTTP request head");
        let conn: ListenerConn = Box::new(Prefixed::new(head, conn));
        super::conclusion::answered_plain(
            conn,
            super::endpoint_http::BAD_REQUEST,
            super::endpoint_http::MALFORMED_REQUEST,
        )
        .await;
        return;
    };
    if !offer.is_opening_handshake() {
        // Not a handshake: this socket is the api's whole `ApiEndpoint`, and the
        // `@connections` management API is published at that same endpoint, so the request
        // is served as the ordinary HTTP it is — with every byte already read replayed, so
        // the HTTP implementation reads the request the client sent. Whatever the verdict,
        // such a request is ANSWERED rather than dropped.
        let conn: ListenerConn = Box::new(Prefixed::new(head, conn));
        super::endpoint_http::serve(callback, conn).await;
        return;
    }
    // One id for the CONNECTION REQUEST, minted by this socket: the event the `$connect`
    // route's integration is handed reports it, and so does the stage's access-log record of
    // the same call.
    let request_id = crate::service::invoke::proxy_event::mint_request_id();
    // And one id for the CONNECTION itself, minted before the connection request is served
    // because the event that serves it carries the id: `$connect` is where a handler learns
    // the id it will later address the client by. The connection AWS mints for a handshake it
    // then REFUSES is minted too — the refusal names it ([`Refusal::rendered`]) — so it is
    // minted here, ahead of every step that can refuse.
    let connection_id = state.lock().websocket_transport.mint_connection_id();
    let started = Instant::now();
    let decision = admission(
        &state,
        &served_by,
        metrics,
        &api_id,
        &offer,
        &connection_id,
        &request_id,
    )
    .await;
    let (admitted, refusal) = match &decision.outcome {
        Ok(admitted) => (Some(admitted.clone()), None),
        Err(refusal) => (None, Some(refusal.clone())),
    };
    let logged_refusal = refusal.clone();
    let conn: ListenerConn = Box::new(Prefixed::new(head, conn));
    // The subprotocol the api SELECTED for this connection, which the `101` names beside the
    // accept value (RFC 6455 §4.2.2). Taken before the handshake is completed because the
    // callback that writes the answer is synchronous.
    let negotiated = admitted
        .as_ref()
        .and_then(|admitted| admitted.subprotocol.clone());
    // The connection a REFUSED handshake was answered on, kept until this call's own record
    // has been written: what the client still writes on it is consumed last
    // ([`super::conclusion::drained`]), because that ends only when the client closes its own
    // half and nothing of the call may wait on a client that does not.
    let mut refused_on: Option<ListenerConn> = None;
    let completed = match refusal {
        // A REFUSED connection request switches no protocol, so what the client is answered
        // is the ordinary HTTP response that refusal is — written here, on the connection it
        // arrived on, whose close is then STATED rather than the connection dropped
        // ([`super::conclusion`]): the answer has to still be there to read when the client
        // reads it.
        Some(refusal) => {
            refused_on = Some(
                super::conclusion::answered(
                    conn,
                    refusal.rendered(&connection_id, &request_id),
                )
                .await,
            );
            None
        }
        // An ADMITTED one is completed by the WebSocket implementation, which derives
        // `Sec-WebSocket-Accept` from the key the client offered and writes the `101`.
        None => {
            let decide = move |_request: &HandshakeRequest,
                               response: HandshakeResponse|
             -> Result<HandshakeResponse, ErrorResponse> {
                Ok(naming_subprotocol(response, negotiated.as_deref()))
            };
            match ::tokio_tungstenite::accept_hdr_async_with_config(
                conn,
                decide,
                Some(socket_limits()),
            )
            .await
            {
                Ok(socket) => Some(socket),
                Err(error) => {
                    // A client that did not complete the handshake at all.
                    tracing::debug!(
                        %api_id,
                        %error,
                        "a WebSocket opening handshake was not completed"
                    );
                    None
                }
            }
        }
    };
    // The STAGE's record of the connection request, written once the client has been answered
    // — the status of the ROUTE that served the call is part of it: the status the `$connect`
    // route's response carried where that route admitted the client, and the refusal's own
    // status where the connection request was refused. The `101` of a completed opening
    // handshake is the TRANSPORT's switch-protocols status and is no route's response, so it
    // is never what this record reports. A handshake that resolved no stage of this api
    // resolved no `AccessLogSettings` either, and leaves no record.
    if let Some(connection) = decision.connection.as_ref() {
        let status = match (&logged_refusal, &admitted) {
            (Some(refusal), _) => Some(refusal.status),
            (None, Some(accepted)) => Some(accepted.connect_status),
            (None, None) => None,
        };
        access_logs::delivered(
            &state,
            &callback,
            connection,
            &access_logs::Served {
                call: Call::Connect,
                route_key: dispatch::CONNECT_ROUTE_KEY.to_string(),
                request_id: request_id.clone(),
                status,
                response_length: logged_refusal
                    .as_ref()
                    .and_then(|refusal| refusal.body_length(&connection_id, &request_id)),
                latency: access_logs::latency_since(started),
                error_message: logged_refusal.as_ref().and_then(Refusal::logged_message),
            },
        )
        .await;
    }
    let (Some(socket), Some(accepted)) = (completed, admitted) else {
        // A refused connection request is over: what its client still has to say is consumed
        // now, so the socket is closed with nothing unread in it.
        if let Some(mut conn) = refused_on {
            super::conclusion::drained(&mut conn).await;
        }
        return;
    };
    carry_frames(state, registry, callback, accepted, socket).await;
}

/// The status the `$connect` ROUTE's response carries when no integration named one: an api
/// with NO `$connect` route has nothing to serve the connection request with and nothing to
/// refuse it, so the route execution simply succeeded — `200`, "the request succeeded"
/// (RFC 9110 §15.3.1).
const ROUTE_SUCCEEDED_STATUS: u16 = 200;

/// The field a client OFFERS its subprotocols in and a server names the one it SELECTED in:
/// "Sec-WebSocket-Protocol" (RFC 6455 §4.1, §4.2.2).
const SEC_WEBSOCKET_PROTOCOL: &str = "sec-websocket-protocol";

/// `response` — the `101 Switching Protocols` the WebSocket implementation wrote — naming the
/// subprotocol this connection was established under, when one was negotiated.
///
/// RFC 6455 §4.2.2 has the server state the selected subprotocol in `Sec-WebSocket-Protocol`,
/// and a client that offered any reads that field to learn which of them it is speaking: one
/// that finds none treats the handshake as not following its offer. A connection established
/// under no subprotocol names none, which is what the field being absent says.
fn naming_subprotocol(
    mut response: HandshakeResponse,
    subprotocol: Option<&str>,
) -> HandshakeResponse {
    let Some(selected) = subprotocol else {
        return response;
    };
    match ::http::HeaderValue::from_str(selected) {
        Ok(value) => {
            response
                .headers_mut()
                .insert(::http::header::SEC_WEBSOCKET_PROTOCOL, value);
        }
        // A token no header value can carry is one this answer cannot state; the connection
        // is still established, under no subprotocol.
        Err(error) => tracing::debug!(
            %error,
            "the connection request's reply named a subprotocol that cannot be sent as a \
             header value, so the handshake names none"
        ),
    }
    response
}

/// The subprotocol an opening handshake is answered with: the one the CONNECTION REQUEST's
/// own reply named, among those the client offered.
///
/// `$connect` is where the api chooses: a client offers its subprotocols in the handshake
/// (RFC 6455 §4.1), the gateway hands that offer to the `$connect` route's integration as part
/// of the connection request's event, and the subprotocol that reply names in its
/// `Sec-WebSocket-Protocol` field is the one the `101` is answered with. An api whose reply
/// names none selects none, and so does one naming a token the client did not offer — "the
/// value ... MUST be one of the elements of the client's Sec-WebSocket-Protocol field"
/// (RFC 6455 §4.2.2), so a selection outside the offer is not one a client can be answered.
fn negotiated_subprotocol(
    offered: &[String],
    reply_fields: &[(String, String)],
) -> Option<String> {
    let mut selected = reply_fields
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(SEC_WEBSOCKET_PROTOCOL))
        .flat_map(|(_, value)| subprotocol_tokens(value));
    selected.find(|token| offered.contains(token))
}

/// The subprotocol tokens one field value lists: "1#token" (RFC 6455 §4.1), the
/// comma-separated list a field of this kind carries (RFC 9110 §5.6.1).
fn subprotocol_tokens(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// The bytes of one HTTP request HEAD, read up to and including the blank line that ends it,
/// or `None` for a client that sent none within [`MAX_HEAD_BYTES`].
///
/// Reading stops at the end of the head, and whatever arrived in the same chunk is kept in
/// the answer: the caller replays every byte read, so a client that sent more behind its
/// handshake loses none of it.
async fn request_head(conn: &mut ListenerConn) -> Option<Vec<u8>> {
    /// The blank line that ends an HTTP request head (RFC 9112 §2.1).
    const HEAD_TERMINATOR: &[u8] = b"\r\n\r\n";
    let mut head: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    while head.len() < MAX_HEAD_BYTES {
        match conn.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
        }
        if head
            .windows(HEAD_TERMINATOR.len())
            .any(|window| window == HEAD_TERMINATOR)
        {
            return Some(head);
        }
    }
    None
}

/// How many bytes of request head this data plane reads before giving up on a client.
///
/// Stated here rather than left to a default, so the bound a caller's bytes are buffered
/// under is citable: it is what stands between one local caller and the host's memory, since
/// the head is read into a buffer sized by what that caller sent. It is far above the few
/// hundred bytes of an RFC 6455 opening handshake, and above the 8 KiB of request line and
/// fields a server is conventionally held to.
const MAX_HEAD_BYTES: usize = 16 * 1024;

/// How many header fields of one opening handshake are read. Well above the handful a
/// WebSocket client sends; a client that sends more is not served at all, rather than served
/// from a part of what it said.
const MAX_HEADER_FIELDS: usize = 96;

/// The OPENING HANDSHAKE as this data plane reads it: what it addressed, and what it said.
///
/// Parsed by the maintained HTTP/1 parser (`httparse`, the one the WebSocket implementation
/// itself reads a handshake with), so no request grammar is written here.
#[derive(Debug, Clone)]
struct Offer {
    /// The method the request line names, kept because what distinguishes an opening
    /// handshake from an ordinary request begins with it (RFC 6455 §4.1: a `GET`).
    method: String,
    /// The request target as written: the path, and any query string after it.
    target: String,
    /// Every header field, under the name the client sent it with, with ONE ENTRY PER FIELD
    /// LINE it carried (`super::super::data_plane::FieldValues`). The spelling is KEPT
    /// because it is what the event reports (`super::event`), and every lookup here is
    /// case-insensitive instead.
    headers: crate::service::data_plane::FieldValues,
}

impl Offer {
    /// The handshake `head` states, or `None` when those bytes are no complete HTTP request.
    fn of(head: &[u8]) -> Option<Self> {
        let mut fields = [::httparse::EMPTY_HEADER; MAX_HEADER_FIELDS];
        let mut request = ::httparse::Request::new(&mut fields);
        if !matches!(
            request.parse(head),
            Ok(::httparse::Status::Complete(_consumed))
        ) {
            return None;
        }
        let target = request.path?.to_string();
        let method = request.method?.to_string();
        let mut headers: crate::service::data_plane::FieldValues = BTreeMap::new();
        for field in request.headers.iter() {
            let Ok(value) = std::str::from_utf8(field.value) else {
                continue;
            };
            // A field the client repeated keeps BOTH of its values, under the spelling it
            // first used: the field lines are what the request carried.
            match headers
                .iter_mut()
                .find(|(name, _)| name.eq_ignore_ascii_case(field.name))
            {
                Some((_, held)) => held.push(value.trim().to_string()),
                None => {
                    headers.insert(field.name.to_string(), vec![value.trim().to_string()]);
                }
            }
        }
        Some(Self {
            method,
            target,
            headers,
        })
    }

    /// Whether these bytes are an RFC 6455 OPENING HANDSHAKE, by the one reading of that
    /// question this service has ([`super::Handshake::is_opening`]) — so the socket and the
    /// service endpoint cannot disagree about what a handshake is. Everything else on this
    /// socket is an ordinary HTTP request ([`super::endpoint_http`]).
    fn is_opening_handshake(&self) -> bool {
        let host = self.header(::http::header::HOST.as_str()).unwrap_or_default();
        let connection = self.header("connection");
        let upgrade = self.header("upgrade");
        let key = self.header(super::SEC_WEBSOCKET_KEY);
        super::Handshake::of_fields(
            &self.method,
            &host,
            self.path(),
            connection.as_deref(),
            upgrade.as_deref(),
            key.as_deref(),
        )
        .is_opening()
    }

    /// The value this handshake carries for the header `name`, read case-insensitively as a
    /// header name is.
    fn header(&self, name: &str) -> Option<String> {
        event::field(&self.headers, name)
    }

    /// The path the handshake addressed, with its query string removed.
    fn path(&self) -> &str {
        super::super::data_plane::path_of(&self.target)
    }

    /// Every subprotocol this handshake OFFERED, in the order the client listed them: the
    /// tokens of its `Sec-WebSocket-Protocol` field (RFC 6455 §4.1), which is what the api's
    /// own selection has to be one of ([`negotiated_subprotocol`]).
    fn offered_subprotocols(&self) -> Vec<String> {
        self.header(SEC_WEBSOCKET_PROTOCOL)
            .map(|offered| subprotocol_tokens(&offered))
            .unwrap_or_default()
    }

    /// This handshake as the request HEAD every reader of a request takes: the method, the
    /// request target as written, and each header FIELD LINE it carried, under the spelling the
    /// client sent it with.
    ///
    /// It is what the credential an `AWS_IAM` route requires of its caller is verified over
    /// ([`super::super::invoke::sigv4_authentication::credential_presented_to_a_socket`]): a
    /// SigV4 signature covers the method, the target and the signed header fields — the `Host`
    /// among them — so the head has to carry them exactly as they arrived.
    ///
    /// `None` for a head the `http` types will not build, which is a request no signature could
    /// have been computed over either.
    fn head(&self) -> Option<::http::request::Parts> {
        let mut builder = ::http::Request::builder()
            .method(self.method.as_str())
            .uri(&self.target);
        for (name, values) in &self.headers {
            for value in values {
                builder = builder.header(name, value);
            }
        }
        Some(builder.body(()).ok()?.into_parts().0)
    }
}

/// The largest MESSAGE a client may send over a WEBSOCKET api, in bytes: the 128 KiB
/// per-message ceiling an API Gateway WebSocket api enforces on the way in, which is also the
/// modelled maximum of a payload pushed the other way (`PostToConnection$Data`,
/// `@length(max: 131072)`).
///
/// It is a ceiling of the GATEWAY, not of the implementation that reads the socket: a message
/// past it — a fragmented message whose ASSEMBLED payload goes past it included — reaches no
/// route and is answered with the close that states the ceiling ([`refused`],
/// [`CloseCode::Size`]).
const MAX_MESSAGE_BYTES: usize = 131_072;

/// The largest FRAME an API Gateway WebSocket api carries, in bytes: the 32 KiB it publishes as
/// its frame quota, so a message at [`MAX_MESSAGE_BYTES`] is fragmented and no single frame may
/// be larger. It bounds BOTH directions of the socket: a client frame past it is refused with
/// the same close the ceiling carries, and the reader is what stops at it, while a message this
/// end sends is split into frames of at most this many bytes ([`frames_of`]).
const MAX_FRAME_BYTES: usize = 32 * 1024;

/// How many bytes of ASSEMBLED fragments this socket's reader buffers for one message before
/// it stops reading: twice [`MAX_MESSAGE_BYTES`].
///
/// It sits ABOVE the gateway's own per-message ceiling on purpose. A message that passes that
/// ceiling is REFUSED BY THE GATEWAY, with the close that states the ceiling, and a refusal
/// the client reads is one written over a socket whose bytes were read in full — so the reader
/// must not be the thing that stops first for a message only a little past the ceiling. What
/// is left here is the backstop that stands between one local caller and the host's memory,
/// since a message is read into a buffer sized by what that caller sent; it is stated rather
/// than left to the WebSocket implementation's own default, so the bound a caller's bytes are
/// buffered under is citable and survives a dependency bump.
const READ_CEILING_BYTES: usize = 2 * MAX_MESSAGE_BYTES;

/// How many bytes may wait on the WRITE side of one socket before the implementation stops
/// buffering: the depth of the pushes queued for a connection
/// ([`connections::CONNECTION_PUSH_DEPTH`]) times the largest payload one carries, so a
/// client that stops reading cannot pin more than the queue it is already bounded by.
const MAX_WRITE_BUFFER_BYTES: usize = connections::CONNECTION_PUSH_DEPTH * MAX_MESSAGE_BYTES;

/// The explicit size bounds every socket of this data plane is read and written under; see
/// the constants above.
fn socket_limits() -> ::tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    ::tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(READ_CEILING_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES))
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_WRITE_BUFFER_BYTES)
}

/// What the handshake resolved: the CONNECTION it offered, as every event of that
/// connection reports it, and the publisher of the serving stage's own metric series.
#[derive(Debug, Clone)]
struct Admitted {
    connection: Connection,
    /// The status the `$connect` ROUTE answered the connection request with — the status its
    /// integration's reply named, or [`ROUTE_SUCCEEDED_STATUS`] where the api holds no such
    /// route for an integration to serve — which is the status the stage's access-log record
    /// of that call reports.
    connect_status: u16,
    /// Where every later call of this connection is reported: the stage that admitted it is
    /// the stage its frames are counted under, so the publisher resolved for the handshake is
    /// carried on rather than resolved again per frame.
    metrics: StageMetrics,
    /// The subprotocol this connection was established under: the one the `$connect` route's
    /// reply selected among those the client offered ([`negotiated_subprotocol`]), which the
    /// `101` names. `None` when the connection speaks no subprotocol.
    subprotocol: Option<String>,
}

/// How a handshake this endpoint does not complete is answered: an HTTP status, and the
/// body the client reads with it.
#[derive(Debug, Clone)]
struct Refusal {
    status: u16,
    /// What the client reads: `Gateway` for a refusal the GATEWAY states, which carries the
    /// `{"message": …}` body API Gateway's own endpoint answers with, and `Backend` for one
    /// the connection request's own integration decided, which carries that integration's
    /// own body — "the response body is the $connect integration's own body bytes".
    body: RefusalBody,
}

/// The two bodies a refused handshake can carry; see [`Refusal::body`].
#[derive(Debug, Clone)]
enum RefusalBody {
    Gateway(String),
    Backend(Option<String>),
}

impl Refusal {
    /// A refusal the GATEWAY states, with the sentence it words it in.
    fn gateway(status: u16, message: &str) -> Self {
        Self {
            status,
            body: RefusalBody::Gateway(message.to_string()),
        }
    }

    /// A refusal the CONNECTION REQUEST's own integration decided: its status, and its own
    /// body relayed to the client.
    ///
    /// The body travels only when the integration's bytes are text, which is what an HTTP
    /// refusal body is and what the handshake implementation writes; a reply that is not
    /// text is answered with the status alone rather than with bytes altered to fit.
    fn from_backend(status: u16, body: Option<Vec<u8>>) -> Self {
        Self {
            status,
            body: RefusalBody::Backend(body.and_then(|bytes| String::from_utf8(bytes).ok())),
        }
    }

    /// The handshake refusal as the RFC 6455 implementation writes it: the status, and the
    /// body with the media type that body is. A status the `http` crate does not build is
    /// answered as the internal failure it is.
    ///
    /// A refusal the GATEWAY states names the call it refused — the connection the handshake
    /// would have opened, and the id of the request — in the envelope every gateway answer on
    /// this plane carries ([`gateway_frame`]). One the connection request's own integration
    /// decided carries that integration's bytes instead, so nothing is added to them.
    fn rendered(&self, connection_id: &str, request_id: &str) -> ErrorResponse {
        let mut response = ::http::Response::builder().status(self.status);
        let body = match &self.body {
            RefusalBody::Gateway(message) => {
                response = response.header(
                    "content-type",
                    super::super::data_plane::JSON_CONTENT_TYPE,
                );
                Some(gateway_frame(message, connection_id, request_id))
            }
            // The integration's own bytes, relayed as it returned them: nothing here says
            // what they are, so no media type is stated for them.
            RefusalBody::Backend(body) => body.clone(),
        };
        // How many bytes of body follow the head, which is what a client reads the body AT
        // ALL by: a refusal of an upgrade is an ordinary HTTP response, and a response whose
        // body's length is neither declared nor delimited is a body no client can read —
        // "a sender MUST NOT send a Content-Length header field … unless the message's
        // framing is known" turned the other way round (RFC 9112 §6). Without it a WebSocket
        // client reports the refusal with no body, so the sentence it carries, and the ids of
        // the call it names, reach nobody.
        if let Some(body) = body.as_deref() {
            response = response.header(::http::header::CONTENT_LENGTH, body.len());
        }
        response.body(body).unwrap_or_else(|_| {
            ::http::Response::builder()
                .status(super::super::data_plane::UNPLACEABLE_STATUS)
                .body(None)
                .expect("500 with no body builds")
        })
    }

    /// How many bytes the client read with this refusal, which is what the stage's record
    /// reports as the length of what it was answered with.
    fn body_length(&self, connection_id: &str, request_id: &str) -> Option<usize> {
        self.rendered(connection_id, request_id)
            .body()
            .as_ref()
            .map(String::len)
    }

    /// The sentence this refusal was worded in, as `$context.error.message` reports it: the
    /// gateway's own for a refusal it stated, and the `message` member of the body for one
    /// the connection request's integration decided — which is where an integration that
    /// refuses a client words its reason.
    fn logged_message(&self) -> Option<String> {
        match &self.body {
            RefusalBody::Gateway(message) => Some(message.clone()),
            RefusalBody::Backend(body) => ::serde_json::from_str::<::serde_json::Value>(
                body.as_deref().unwrap_or_default(),
            )
            .ok()
            .as_ref()
            .and_then(|document| document.get(FRAME_MESSAGE_MEMBER))
            .and_then(|message| message.as_str().map(str::to_string)),
        }
    }
}

/// Whether this opening handshake is completed, from the api's own records and from what the
/// connection request's own backend answered.
///
/// The steps, in the order API Gateway applies them, with the two readings a core HTTP
/// listener makes for every request on one of its own ports in front of them
/// ([`addressing_refusal`], which this socket makes itself because it is a native listener):
/// the `Host` names the interface this socket was bound on, and the browser-set fields say the
/// handshake was not made FROM ANOTHER SITE — where the origin THIS address is addressed by is
/// its own, so the handshake a WebSocket client library makes about the very address it dialled
/// is served, and the api's own records decide it.
///
/// 1. the path names a stage THIS api holds, and that stage has a deployment released to it;
///    a step that resolves nothing is `403` `{"message":"Forbidden"}`, which is what the
///    `execute-api` endpoint answers for a stage it does not serve;
/// 2. the `DisableExecuteApiEndpoint` that stage's DEPLOYMENT froze has not turned this
///    endpoint off — this socket is the DEFAULT endpoint the api announces, so a stage serving
///    a deployment released while the member was set refuses every handshake on it `403`
///    `{"message":"Forbidden"}`, and a stage keeps answering as it did until a deployment
///    released after the member changed is the one IT serves
///    ([`super::super::data_plane::serves_default_endpoint_as_deployed`]);
/// 3. the AUTHORIZATION the `$connect` route carries is applied before anything that route
///    fronts ([`super::connect_authorization`]): a handshake that presents no credential to a
///    route whose `AuthorizationType` is `AWS_IAM` is `403`
///    `{"message":"Missing Authentication Token"}` and one whose credential did not
///    AUTHENTICATE against the emulator this socket was opened by is `403`
///    `{"message":"Forbidden"}`,
///    a handshake missing an identity source is
///    `401` `{"message":"Unauthorized"}` with the authorizer never invoked, and past that
///    precondition the authorizer's own function decides — a DENY is `403`
///    ([`super::connect_authorizer`]), and what it ALLOWS travels with the connection into
///    every later call's event;
/// 4. the CONNECTION REQUEST is served by the `$connect` route's integration, PERFORMED///    ([`super::integration`]), and the handshake completes only on a `2xx` reply. A reply
///    OUTSIDE `2xx` refuses the handshake with the status that integration answered and the
///    body it answered, because `$connect` is where a backend admits or refuses a client; a
///    reply naming no status, or none at all, is the gateway's own `500`.
///
/// The connection's own id is minted BEFORE the connection request is served, because the
/// event that request is served with carries it: `$connect` is where a handler learns the
/// id it will later address the client by. It is minted by the caller ([`serve_connection`]),
/// which is what lets a refusal before any stage resolved name the connection too.
///
/// Every step from 1 on is also METERED on the stage it resolved ([`metrics`]): the connection
/// request is one message of the stage, the `$connect` route's integration counts the message
/// it was sent, the integration that served it reports how long it took, and a connection
/// request that was not admitted earns the ONE error class its refusal names — a `4xx` the
/// client was refused with is a client error, a backend that gave no usable answer is an
/// integration error, and anything else that stopped the route is an execution error.
///
/// Nothing holds the store lock while a backend is awaited: every record the decision needs
/// is read under one lock and owned from then on.
async fn admission(
    state: &::engine::ServiceState<ServiceStore>,
    served_by: &ServedBy,
    metrics_store: Option<::engine::ServiceState<CloudWatchState>>,
    api_id: &str,
    offer: &Offer,
    connection_id: &str,
    request_id: &str,
) -> Decided {
    let callback = &served_by.callback;
    if let Some(refusal) = addressing_refusal(offer) {
        return Decided::refused(None, refusal);
    }
    // What a route of this api that REQUIRES a credential of its caller gets on this surface: the
    // handshake's own head, verified against the emulator this socket was opened by, through the
    // one reading of that question this crate has — so a correctly signed connection request is
    // admitted here exactly as it is at the endpoint the router names an operation for, and a
    // forged one is refused at both ([`super::super::invoke::sigv4_authentication`]).
    let credential = match offer.head() {
        Some(head) => super::super::invoke::sigv4_authentication::credential_presented_to_a_socket(
            &head,
            &served_by.identity,
            callback,
        ),
        // A head that cannot be rebuilt at all carries no signature anything could verify, which
        // is the verdict a surface that verifies nothing owes.
        None => super::super::invoke::sigv4_authentication::credential_where_nothing_can_verify(
            Some(callback),
        ),
    };
    // And WHO that credential speaks for, which every call of the connection reports under
    // `requestContext.identity`: read once, here, from the only call a client signs. A
    // credential that did not authenticate names nobody — the principal a call is attributed
    // to is the one whose secret signed the handshake.
    let caller_identity = (credential == Credential::Authenticated)
        .then(|| offer.head())
        .flatten()
        .and_then(|head| served_by.caller_identity(&head));
    // The stage this handshake names, read the way the service endpoint reads it: the path's
    // first segment, or the stage behind the endpoint marker a client that rewrote the
    // announced URI into a path carries. A marker naming another api names no stage of this
    // one, which is an address that serves nothing — the empty name below resolves to no
    // stage, so `offered` refuses it `403` exactly as an unknown stage name is refused.
    let stage_name = super::stage_on_the_apis_socket(api_id, offer.path()).unwrap_or_default();
    let offered = match offered(
        state,
        api_id,
        &stage_name,
        offer,
        connection_id,
        credential,
        caller_identity,
        |route_arn: &str| {
            offer
                .head()
                .as_ref()
                .and_then(|head| served_by.invoke_withheld(head, route_arn))
        },
    ) {
        Ok(offered) => offered,
        Err(refusal) => return Decided::refused(None, refusal),
    };
    // A refusal from here on is METERED, so the publisher is built before the step that can
    // refuse: a handshake refused before a stage of the api resolved belongs to no stage and
    // is counted under none.
    let metrics = StageMetrics::new(metrics_store, api_id, &stage_name);
    let per_route_connect = offered.per_route_connect;
    let route = per_route_connect.as_deref();
    // The connection request reached a deployed stage, which is one message of that stage;
    // `ConnectCount` is published below, where the `$connect` route's integration is sent it.
    metrics.message(route);
    // The refusal that route's own AUTHORIZATION owes by itself, read with the records above
    // and answered here so it is metered on the stage it was refused at — by the status the
    // client was refused with, as every other refusal of a connection request is.
    if let Some((status, message)) = offered.unauthorized {
        metrics.served(route, refused_connection(status));
        return Decided::refused(
            Some(offered.connection),
            Refusal::gateway(status, message),
        );
    }
    let mut connection = offered.connection;
    if let Some((authorizer, identity)) = offered.authorizer {
        match super::connect_authorizer::decided(callback, &connection, &authorizer, &identity)
            .await
        {
            Ok(decided) => {
                connection.authorizer_context = decided.context;
                connection.authorizer_principal = decided.principal_id;
            }
            Err((status, message)) => {
                // Metered by the status the client was refused with: an authorizer that
                // DENIED the client refused the CLIENT (a `4xx`), while one this
                // configuration could not run at all is a route that did not execute.
                metrics.served(route, refused_connection(status));
                return Decided::refused(
                    Some(connection),
                    Refusal::gateway(status, message),
                );
            }
        }
    }
    let admitted = |connection: Connection, connect_status: u16, subprotocol: Option<String>| {
        Admitted {
            connection,
            metrics: metrics.clone(),
            connect_status,
            subprotocol,
        }
    };
    let Some(connect) = offered.connect else {
        // No `$connect` route: there is nothing to refuse the connection, and no integration
        // was sent the connection request — and so nothing selected a subprotocol either.
        metrics.served(route, CallOutcome::Served);
        return Decided::admitted(admitted(connection, ROUTE_SUCCEEDED_STATUS, None));
    };
    // The connection request IS sent to the `$connect` route's integration from here.
    metrics.connect_dispatched(route);
    let began = Instant::now();
    let performed =
        integration::perform(callback, &connection, &connect, &Call::Connect, request_id).await;
    match performed {
        Ok(answered) if dispatch::is_success_status(answered.status_code.as_deref()) => {
            metrics.integration_latency(route, began.elapsed());
            metrics.served(route, CallOutcome::Served);
            // The status that reply NAMED is the status the route answered the connection
            // request with, and so the status the stage's record of the call reports: a
            // `$connect` route's own answer, exactly as a message's route's answer is the
            // status that message's record reports.
            let status = dispatch::reply_status(answered.status_code.as_deref())
                .unwrap_or(ROUTE_SUCCEEDED_STATUS);
            // And the subprotocol that same reply SELECTED, among the ones this handshake
            // offered: the connection request is where an api chooses one.
            let subprotocol =
                negotiated_subprotocol(&offer.offered_subprotocols(), &answered.headers);
            Decided::admitted(admitted(connection, status, subprotocol))
        }
        Ok(answered) => {
            // The STATUS the integration answered is what the handshake is refused with, and
            // the body it answered is what the client reads: a `$connect` route is where a
            // backend admits or refuses a client, so its own answer is the refusal rather
            // than a status this gateway chose. A reply naming no status at all names no
            // decision, which is the gateway's own `500`.
            let status = dispatch::reply_status(answered.status_code.as_deref());
            tracing::info!(
                %api_id,
                stage = %stage_name,
                status = ?answered.status_code,
                "refusing a WebSocket handshake: the connection request's integration did \
                 not reply successfully"
            );
            // The integration ANSWERED — it refused the client rather than failing — so the
            // call has a latency to report, and the refusal is metered by the status that
            // reached the client.
            metrics.integration_latency(route, began.elapsed());
            let refusal = match status {
                Some(status) => {
                    metrics.served(route, refused_connection(status));
                    Refusal::from_backend(status, answered.payload)
                }
                None => {
                    // The reply named no decision at all, so there was nothing the gateway
                    // could read it as: the integration answered the invocation and still
                    // left the call unanswerable.
                    metrics.served(route, CallOutcome::IntegrationError);
                    internal_server_error()
                }
            };
            Decided::refused(Some(connection), refusal)
        }
        Err(unserved) => {
            tracing::warn!(
                %api_id,
                stage = %stage_name,
                ?unserved,
                "refusing a WebSocket handshake: the connection request's integration \
                 produced no reply"
            );
            // A backend that ANSWERED the invocation — however unusable its answer — took the
            // time this reports, and one that was never reached has no latency to report.
            if unserved.answered() {
                metrics.integration_latency(route, began.elapsed());
            }
            // Metered in the ONE class the reason names: an integration that was reached and
            // gave no usable answer is the integration's own failure, and every other reason
            // is a route that did not execute.
            metrics.served(route, unserved.metered_as());
            Decided::refused(Some(connection), internal_server_error())
        }
    }
}

/// What a handshake came to, and what the gateway knows about the connection request it was:
/// the outcome the client is answered with, and the CONNECTION the api's records resolved for
/// it, which is what the stage's own record of the call is written from.
///
/// The connection is reported for a refusal too, because a refused connection request is a
/// call the stage LOGS: only a handshake that resolved no deployed stage of this api resolves
/// no connection at all, and such a handshake reaches no `AccessLogSettings` either.
#[derive(Debug, Clone)]
struct Decided {
    connection: Option<Connection>,
    outcome: Result<Admitted, Refusal>,
}

impl Decided {
    /// A handshake every step let through.
    fn admitted(admitted: Admitted) -> Self {
        Self {
            connection: Some(admitted.connection.clone()),
            outcome: Ok(admitted),
        }
    }

    /// A handshake refused at the step `refusal` carries, with what the gateway had resolved
    /// about the connection request by then.
    fn refused(connection: Option<Connection>, refusal: Refusal) -> Self {
        Self {
            connection,
            outcome: Err(refusal),
        }
    }
}

/// What a CONNECTION REQUEST that was not admitted ended in, by the status the client was
/// refused with — ONE class, never two: a `4xx` says the client's own request was refused
/// (the `$connect` integration that answered one deliberately denied the client, and so did
/// the authorization in front of it), and a refusal the client reads as a server error says
/// the route that serves the connection request did not execute to a successful end.
fn refused_connection(status: u16) -> CallOutcome {
    if super::super::data_plane::is_client_error_status(status) {
        CallOutcome::ClientError
    } else {
        CallOutcome::ExecutionError
    }
}

/// What the handshake OFFERED, read out of the store under one lock: the connection it would
/// establish, the authorizer decision its `$connect` route still owes, that route's
/// integration to perform, and whether the serving stage publishes per-route series for it.
#[derive(Debug, Clone)]
struct Offered {
    connection: Connection,
    authorizer: Option<super::OwedDecision>,
    connect: Option<integration::Selected>,
    per_route_connect: Option<String>,
    /// The refusal the connection request's AUTHORIZATION owes by itself — the handshake
    /// missing an identity source, and a route whose authorizer the api does not hold — which
    /// is answered by the caller rather than here, because a refusal of a resolved stage is
    /// METERED on that stage ([`admission`]).
    unauthorized: Option<super::HandshakeRefusal>,
}

/// Read everything the decision needs out of the store, or the refusal a step that resolves
/// nothing owes.
///
/// `credential` is the verdict on the caller of a route that requires one, read by the caller
/// from the handshake's own head and the emulator this socket was opened by
/// ([`super::super::invoke::sigv4_authentication::credential_presented_to_a_socket`]), and
/// `invoke_withheld` is the IAM decision about the route that credential then asks to invoke,
/// taken by the caller for the same reason: the records it needs are reached through the
/// stores this socket was opened with ([`ServedBy::invoke_withheld`]).
#[allow(clippy::too_many_arguments)]
fn offered(
    state: &::engine::ServiceState<ServiceStore>,
    api_id: &str,
    stage_name: &str,
    offer: &Offer,
    connection_id: &str,
    credential: Credential,
    caller_identity: Option<event::CallerIdentity>,
    invoke_withheld: impl Fn(&str) -> Option<String>,
) -> Result<Offered, Refusal> {
    let store = state.lock();
    let Some((api, stage, deployed)) = integration::deployed(&store, api_id, stage_name) else {
        // The api was deleted between the handshake arriving and now (its socket is
        // closing), or the path named no stage of it, or that stage has no deployment
        // released to it: an endpoint that serves nothing.
        tracing::debug!(
            %api_id,
            stage = %stage_name,
            "a handshake named no deployed stage of this api"
        );
        return Err(forbidden());
    };
    // This socket IS the api's DEFAULT `execute-api` endpoint — its address is the one the
    // api's `ApiEndpoint` announces — so it upgrades nothing for a stage whose DEPLOYMENT
    // froze that endpoint off: the handshake is refused `403` `{"message":"Forbidden"}` HERE,
    // under the same lock the stage was read and before the authorizer or the `$connect`
    // integration, so a client learns at once that the endpoint is off rather than waiting on
    // a backend nothing should have called
    // ([`super::super::data_plane::serves_default_endpoint_as_deployed`]).
    if !super::super::data_plane::serves_default_endpoint_as_deployed(deployed) {
        tracing::debug!(
            %api_id,
            stage = %stage_name,
            "a handshake reached a stage serving a deployment whose default execute-api \
             endpoint is disabled"
        );
        return Err(forbidden());
    }
    let authorization = super::connect_authorization(
        api,
        stage,
        deployed,
        |name: &str| offer.header(name),
        &offer.target,
        credential,
        invoke_withheld,
    );
    let (authorizer, unauthorized) = match authorization {
        Ok(authorizer) => (authorizer, None),
        Err(refusal) => (None, Some(refusal)),
    };
    Ok(Offered {
        connection: Connection {
            api_id: api_id.to_string(),
            stage_name: stage_name.to_string(),
            connection_id: connection_id.to_string(),
            region: api.region.clone(),
            connected_at: SystemTime::now(),
            headers: offer.headers.clone(),
            query_parameters: super::super::data_plane::query_parameter_values(&offer.target),
            stage_variables: stage.stage_variables.clone(),
            // Filled in by the authorizer's own decision, when a route names one.
            authorizer_context: None,
            authorizer_principal: None,
            caller_identity,
        },
        authorizer,
        connect: integration::select_route_key(deployed, dispatch::CONNECT_ROUTE_KEY),
        // Whether the stage this handshake addressed publishes a per-route series for the
        // route that serves a connection request, read under this same lock.
        per_route_connect: metrics::publishes_per_route(stage, dispatch::CONNECT_ROUTE_KEY)
            .then(|| dispatch::CONNECT_ROUTE_KEY.to_string()),
        unauthorized,
    })
}

/// The refusal a handshake's own ADDRESSING owes before anything of the api is read, or `None`
/// for one this address serves.
///
/// Two readings, and both are the ones a core HTTP listener makes for every request on one of
/// its own ports: this socket is a NATIVE listener, so the core makes neither for it and the
/// handler is where they live — exactly as the HTTP half of this same socket makes them
/// ([`super::endpoint_http`]).
///
/// 1. The `Host` the handshake was addressed by names the interface this socket was bound on
///    ([`super::endpoint_http::host_allowed`], the DNS-rebinding guard: a page that resolved a
///    name of its own to this address is addressing the socket by a name no bind of this
///    emulator answers). A handshake carrying no `Host` at all names no address to check and is
///    left to the browser reading below, which has no self-origin to admit and so admits no
///    origin.
/// 2. The BROWSER-SET fields say the handshake was not made from ANOTHER SITE. An RFC 6455
///    handshake is one of the few requests a page can make to a port on the developer's own
///    machine with no CORS preflight to stop it, and the frames it then carries are ones that
///    page may read, so those fields are read by the CORE'S OWN reading of them
///    (`emulator_server::classify_browser_request`) rather than by a second rule written here.
///    What this address admits is its OWN origin: a client library states, as the `Origin` of
///    its handshake, the very address it dialled — `https://<authority>` for the `wss://` URI
///    this api announced, `http://<authority>` for the `ws://` one — and a page served from
///    this address states the same, so both spellings of the handshake's own authority are the
///    self-origin the reading is made against. Every OTHER origin, the `null` one of a
///    sandboxed document included, is refused `403` `{"message":"Forbidden"}` before any record
///    of the api is read. The policy is the default one — no origin of another site reaches a
///    data plane — because nothing here is an operator knob.
///
/// A request carrying neither field is no browser's and is served, which is what lets an SDK,
/// a CLI and a test harness reach the api at all.
fn addressing_refusal(offer: &Offer) -> Option<Refusal> {
    let authority = offer
        .header(::http::header::HOST.as_str())
        .unwrap_or_default();
    let named = ::service_common::data_plane_addressing::host_only(&authority);
    if !named.is_empty() && !super::endpoint_http::host_allowed(named) {
        tracing::info!(
            host = %named,
            "refusing a WebSocket handshake addressed by a host this socket does not serve"
        );
        return Some(Refusal::gateway(
            super::endpoint_http::MISDIRECTED_REQUEST,
            super::endpoint_http::HOST_NOT_ALLOWED.trim_end(),
        ));
    }
    let origin = offer.header(::http::header::ORIGIN.as_str());
    let classification = offer.header("sec-fetch-site");
    // The origin this very address is addressed by, in both spellings of the scheme the one
    // announced socket serves: the handshake's own authority is what it admits, and the `Host`
    // it names is confined to this emulator's own bind by the reading above. ONE reading of
    // that, shared with every other data plane of this emulator that completes a handshake
    // ([`::service_common::data_plane_addressing::self_origin_handshake_verdict`]).
    let verdict = ::service_common::data_plane_addressing::self_origin_handshake_verdict(
        origin.as_deref(),
        classification.as_deref(),
        &authority,
    );
    match verdict {
        ::emulator_server::BrowserVerdict::Allow => {
            if origin.is_some() || classification.is_some() {
                // Served rather than refused, and never silently: the fields a browser sets
                // are on the record, so an operator reading this emulator's log sees which
                // handshake was admitted on the strength of this address being its own origin.
                tracing::info!(
                    ?origin,
                    ?classification,
                    "serving a WebSocket handshake made at this api's own address"
                );
            }
            None
        }
        ::emulator_server::BrowserVerdict::Forbid(reason) => {
            tracing::info!(
                %reason,
                ?origin,
                "refusing a WebSocket handshake a browser made from another site"
            );
            Some(forbidden())
        }
    }
}

/// `403` `{"message":"Forbidden"}`, the answer an `execute-api` endpoint gives for a stage it
/// does not serve.
fn forbidden() -> Refusal {
    Refusal::gateway(
        super::super::data_plane::FORBIDDEN_STATUS,
        super::super::data_plane::FORBIDDEN_MESSAGE,
    )
}

/// `500` `{"message":"Internal server error"}`, the answer a gateway gives for a call its
/// api's own configuration cannot be served from.
fn internal_server_error() -> Refusal {
    Refusal::gateway(super::super::data_plane::UNPLACEABLE_STATUS, INTERNAL_MESSAGE)
}

/// The sentence a `500` carries, as API Gateway words it.
const INTERNAL_MESSAGE: &str = "Internal server error";

/// Carry one established connection: register it, dispatch every frame the client sends,
/// write every payload posted to it, invoke the `$disconnect` route when it ends, and forget
/// it.
///
/// Every message the connection carries is METERED on the stage that admitted it — each frame
/// the client sent, and each frame written back to it, a reply and an out-of-band push alike
/// (`MessageCount` is "the number of messages sent to the WebSocket API, either from or to the
/// client").
async fn carry_frames<S>(
    state: ::engine::ServiceState<ServiceStore>,
    registry: ::engine::ServiceState<connections::ComAmazonawsApigatewaymanagementapiApigatewaymanagementapiState>,
    callback: EmbeddedEmulator,
    accepted: Admitted,
    socket: ::tokio_tungstenite::WebSocketStream<S>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (pushes, mut pushed): (Sender<Vec<u8>>, Receiver<Vec<u8>>) =
        channel(connections::CONNECTION_PUSH_DEPTH);
    let connection = accepted.connection;
    let metrics = accepted.metrics;
    let api_id = connection.api_id.clone();
    // The id this connection was minted when the handshake was decided, which is the id the
    // `$connect` route's own event already reported.
    let connection_id = connection.connection_id.clone();
    // The connection EXISTS from here: it is registered in the registry the `@connections`
    // management API serves, with the ENDPOINT this api is reached at (so a `@connections`
    // call made at another api's endpoint does not address it) and the channel that makes a
    // `PostToConnection` to it a real delivery over this socket. The sender is handed over
    // rather than kept, and the registry's record is the only holder of it (a read of that
    // record copies what it reports, never the sender), so a `DeleteConnection` that removes
    // the record also ends this loop and closes the socket.
    let endpoint = state.lock().websocket_transport.authority(&api_id);
    let registered = connections::open_connection(
        &registry,
        connection_id.clone(),
        connections::Identity {
            source_ip: LOOPBACK_SOURCE_IP.to_string(),
            // What the client named itself as in its own handshake, and NOTHING for a client
            // that named nothing: the registry reports the member only where the handshake
            // carried one, so no value is invented for a field the client never sent.
            user_agent: connection.user_agent(),
        },
        SystemTime::now(),
        endpoint,
        Some(connections::LiveSocket::serving(pushes)),
    );
    if !registered {
        tracing::warn!(%api_id, %connection_id, "a minted ConnectionId was already registered");
        return;
    }
    tracing::info!(
        %api_id,
        stage = %connection.stage_name,
        %connection_id,
        "a WebSocket connection is open"
    );
    let (mut outgoing, mut incoming) = socket.split();
    // How the client ended the connection, for the `$disconnect` route's own event.
    let mut closed: Option<(Option<u16>, Option<String>)> = None;
    loop {
        ::tokio::select! {
            push = pushed.recv() => {
                let Some(frame) = push else {
                    // The registry dropped this connection's sender: a `DeleteConnection`
                    // removed the record (or the api's socket is closing), and "the
                    // connection is closed" is what that call does to the client. The
                    // close is stated to it rather than left to the socket being dropped,
                    // so a client library reports a NORMAL closure instead of an abnormal
                    // one it would otherwise retry through.
                    let _ = outgoing.send(Message::Close(Some(server_close()))).await;
                    break;
                };
                if !write_message(&mut outgoing, &frame).await {
                    break;
                }
                // A payload pushed to this connection is a message the api sent the client,
                // and it belongs to no route: it was posted out of band through the
                // `@connections` management API rather than dispatched to a route.
                metrics.message(None);
            }
            frame = incoming.next() => {
                let body = match frame {
                    Some(Ok(Message::Text(text))) => text.as_str().to_string(),
                    // A WEBSOCKET api carries TEXT messages: a client DATA frame of any
                    // other kind is a payload this plane does not serve, so it selects no
                    // route, reaches no integration, and ends the connection with the
                    // close RFC 6455 §7.4.1 states for "data within a message that it does
                    // not understand" (1003).
                    Some(Ok(Message::Binary(bytes))) => {
                        tracing::info!(
                            %api_id,
                            %connection_id,
                            payload_bytes = bytes.len(),
                            "refusing a client data frame that is not text"
                        );
                        refused(&mut outgoing, CloseCode::Unsupported, BINARY_UNSUPPORTED_REASON)
                            .await;
                        break;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        closed = Some(match frame {
                            Some(frame) => (
                                Some(u16::from(frame.code)),
                                Some(frame.reason.as_str().to_string()),
                            ),
                            None => (None, None),
                        });
                        // RFC 6455 §5.5.1: on receiving a Close frame "an endpoint MUST
                        // send a Close frame in response", and the closing handshake is
                        // what a client waits for before it reports the connection ended
                        // normally — a socket that simply stops is an abnormal close it
                        // would otherwise retry through. The implementation QUEUED that
                        // reply (echoing the status the client sent) when it read the
                        // client's frame; closing the write half is what writes it, so
                        // nothing about the protocol is stated here.
                        let _ = outgoing.close().await;
                        break;
                    }
                    // Ping, Pong and Frame are the protocol's own: the implementation answers
                    // a ping itself and nothing of the api serves them.
                    Some(Ok(_)) => continue,
                    // A message the reader itself stops at is one FRAME past the gateway's
                    // inbound frame quota ([`MAX_FRAME_BYTES`]), or fragments past the
                    // backstop the reader is given ([`READ_CEILING_BYTES`]): either way the
                    // bound that stopped it is the frame quota, which is what its close names
                    // ([`size_bound_exceeded_reason`]). The client reads why its message was
                    // refused instead of losing the connection with nothing said.
                    Some(Err(SocketError::Capacity(exceeded))) => {
                        tracing::info!(
                            %api_id,
                            %connection_id,
                            %exceeded,
                            "refusing a client message past the bounds this socket is read under"
                        );
                        refused(
                            &mut outgoing,
                            CloseCode::Size,
                            &size_bound_exceeded_reason(MAX_FRAME_BYTES),
                        )
                        .await;
                        break;
                    }
                    Some(Err(error)) => {
                        tracing::debug!(
                            %api_id,
                            %connection_id,
                            %error,
                            "a WebSocket connection failed while a frame was read"
                        );
                        break;
                    }
                    None => break,
                };
                // The per-message ceiling, which the GATEWAY enforces: a message whose
                // ASSEMBLED payload passes [`MAX_MESSAGE_BYTES`] reaches no route and ends
                // the connection with the close RFC 6455 §7.4.1 states for a message "too
                // big to process" (1009), worded as the gateway words THAT class
                // ([`MESSAGE_TOO_BIG_REASON`]) rather than as a frame past the quota: every
                // frame of such a message was inside the quota.
                if body.len() > MAX_MESSAGE_BYTES {
                    tracing::info!(
                        %api_id,
                        %connection_id,
                        payload_bytes = body.len(),
                        ceiling_bytes = MAX_MESSAGE_BYTES,
                        "refusing a client message past the per-message ceiling"
                    );
                    refused(&mut outgoing, CloseCode::Size, MESSAGE_TOO_BIG_REASON).await;
                    break;
                }
                let served =
                    served_frame(&state, &callback, &metrics, &connection, &body).await;
                if let Some(reply) = served.reply {
                    if !write_message(&mut outgoing, &reply).await {
                        break;
                    }
                    // The reply reached the client, which is one more message of the stage.
                    metrics.message(served.per_route.as_deref());
                }
                // The STAGE's record of the message, written once the client has been
                // answered: one record per route execution. It carries the call's `$context`
                // and the stage's format, never the frame's payload, and the frames that can
                // drive it are the ones this socket already reads under its own message and
                // frame ceilings ([`socket_limits`]) on a connection the core's listener cap
                // admitted.
                access_logs::delivered(&state, &callback, &connection, &served.logged).await;
            }
        }
    }
    // The SOCKET's close is STATED here, with whatever the loop last wrote flushed
    // ([`super::conclusion`]): a client reading its last answer reads it, and then the end of
    // stream, rather than a reset that discards it. What that client still has to say is
    // consumed at the very end, once this connection's own calls have been made, because
    // consuming ends only when the client closes its own half and the `$disconnect` route is
    // not left waiting on a client that keeps the socket open.
    let mut socket = match incoming.reunite(outgoing) {
        Ok(mut socket) => {
            super::conclusion::stated(socket.get_mut()).await;
            Some(socket)
        }
        Err(error) => {
            tracing::debug!(
                %api_id,
                %connection_id,
                %error,
                "a WebSocket connection's halves could not be rejoined, so its close was not \
                 stated"
            );
            None
        }
    };
    // The CLOSE is a call of this connection too: the `$disconnect` route's own integration
    // is invoked with it, before the connection's record goes, so a handler that reads the
    // registry still sees the connection it is being told about.
    let (status_code, reason) = closed.unwrap_or((None, None));
    let logged = disconnected(
        &state,
        &callback,
        &metrics,
        &connection,
        Call::Disconnect {
            status_code,
            reason,
        },
    )
    .await;
    // The STAGE's record of the close, which is the third route execution of a session that
    // ran.
    access_logs::delivered(&state, &callback, &connection, &logged).await;
    // The connection has ended: its record goes, so its id addresses a connection that no
    // longer exists — which is `GoneException` from each of the three `@connections`
    // operations. The id stays ISSUED, so it is never refused as one that never existed.
    connections::close_connection(&registry, &connection_id);
    tracing::info!(%api_id, %connection_id, "a WebSocket connection is closed");
    // And then nothing the client wrote is left unread on the socket, so it is not reset on its
    // way out: a client that comes back to the connection and only then writes — the frame it
    // had queued, its own close — is still being read when it does.
    if let Some(socket) = socket.as_mut() {
        super::conclusion::drained(socket.get_mut()).await;
    }
}

/// Invoke the `$disconnect` route's integration for a connection that has ended, if the
/// serving deployment holds such a route, and answer what the stage LOGS about the close.
///
/// "API Gateway invokes [the `$disconnect` route] when a client disconnects from your API",
/// and the close is a one-way call: nothing can be sent back over a socket that has ended, so
/// what the integration replied is logged and never answered. The call is a message of the
/// stage like the others, and the integration that served it reports how long it took.
///
/// The close is a route execution whether or not the api holds a `$disconnect` route, so it
/// is always reported for the stage's record; the status is the one that route's integration
/// produced, and none where nothing ran.
async fn disconnected(
    state: &::engine::ServiceState<ServiceStore>,
    callback: &EmbeddedEmulator,
    metrics: &StageMetrics,
    connection: &Connection,
    call: Call,
) -> access_logs::Served {
    let request_id = crate::service::invoke::proxy_event::mint_request_id();
    let started = Instant::now();
    let mut logged = access_logs::Served {
        call: call.clone(),
        route_key: dispatch::DISCONNECT_ROUTE_KEY.to_string(),
        request_id: request_id.clone(),
        status: None,
        response_length: None,
        latency: Duration::default(),
        error_message: None,
    };
    let selected = {
        let store = state.lock();
        integration::deployed(&store, &connection.api_id, &connection.stage_name).and_then(
            |(_api, stage, deployed)| {
                integration::select_route_key(deployed, dispatch::DISCONNECT_ROUTE_KEY).map(
                    |selected| {
                        let per_route = metrics::publishes_per_route(stage, &selected.route_key)
                            .then(|| selected.route_key.clone());
                        (selected, per_route)
                    },
                )
            },
        )
    };
    let Some((selected, per_route)) = selected else {
        logged.latency = access_logs::latency_since(started);
        return logged;
    };
    let route = per_route.as_deref();
    metrics.message(route);
    let began = Instant::now();
    match integration::perform(callback, connection, &selected, &call, &request_id).await {
        Ok(answered) => {
            logged.status = dispatch::reply_status(answered.status_code.as_deref());
            metrics.integration_latency(route, began.elapsed());
            metrics.served(route, CallOutcome::Served);
        }
        Err(unserved) => {
            tracing::info!(
                api_id = %connection.api_id,
                connection_id = %connection.connection_id,
                ?unserved,
                "the $disconnect route's integration produced no reply"
            );
            if unserved.answered() {
                metrics.integration_latency(route, began.elapsed());
            }
            metrics.served(route, unserved.metered_as());
        }
    }
    logged.latency = access_logs::latency_since(started);
    logged
}


/// The address a connection on a core-owned loopback listener comes from. The core does not
/// hand the handler the peer address, and every connection to a loopback listener comes from
/// loopback, so that is what a connection is attributed to.
const LOOPBACK_SOURCE_IP: &str = "127.0.0.1";

/// A pushed payload as the FRAMES it travels in: a TEXT message, which is what API Gateway
/// delivers a `PostToConnection` payload as — bytes that are not valid UTF-8 travel with each
/// invalid sequence replaced by the Unicode replacement character, as a text frame's payload
/// must be (RFC 6455 §5.6, "text frames … interpreted as UTF-8"), rather than being relayed as
/// a binary frame the client would read as a different kind of message.
///
/// A message whose payload passes the api's frame quota ([`MAX_FRAME_BYTES`]) is FRAGMENTED
/// over it, as RFC 6455 §5.4 has a sender split one message: the first frame carries the text
/// opcode and is not final, every later frame continues it, and the last one ends the message.
/// No frame carries more than the quota, so a client reading under that bound reads the whole
/// message instead of losing the connection to a frame larger than the api publishes. The
/// message is ONE message however many frames carried it, which is what the client reassembles
/// and what the stage counts.
fn frames_of(payload: &[u8]) -> Vec<Message> {
    let text = String::from_utf8_lossy(payload).into_owned();
    let bytes = text.as_bytes();
    // An EMPTY payload is one empty final frame: it is a message the client reads as the empty
    // string, not an absence of frames.
    let count = bytes.len().div_ceil(MAX_FRAME_BYTES).max(1);
    (0..count)
        .map(|index| {
            let start = index * MAX_FRAME_BYTES;
            let end = (start + MAX_FRAME_BYTES).min(bytes.len());
            let opcode = match index {
                0 => OpCode::Data(Data::Text),
                _ => OpCode::Data(Data::Continue),
            };
            Message::Frame(Frame::message(
                ::bytes::Bytes::copy_from_slice(&bytes[start..end]),
                opcode,
                index + 1 == count,
            ))
        })
        .collect()
}

/// Write ONE message to the client as the frames it travels in ([`frames_of`]), answering
/// whether every one of them reached the socket: a connection the rest of a message cannot be
/// written to is one this socket is done with.
async fn write_message<W>(outgoing: &mut W, payload: &[u8]) -> bool
where
    W: ::futures_util::Sink<Message> + Unpin,
{
    for frame in frames_of(payload) {
        if outgoing.send(frame).await.is_err() {
            return false;
        }
    }
    true
}

/// The close the GATEWAY states when it ends a connection the client did not close: the
/// normal closure of RFC 6455 §7.4.1 (1000, "the purpose for which the connection was
/// established has been fulfilled"), with no reason phrase — a `DeleteConnection` is an
/// ordinary end of the connection, not a protocol or policy failure.
fn server_close() -> CloseFrame {
    CloseFrame {
        code: CloseCode::Normal,
        reason: String::new().into(),
    }
}

/// Refuse the client's MESSAGE: state the close its refusal carries and end the connection.
///
/// A message a WEBSOCKET api does not serve — one whose frame is not text, one past the
/// per-message ceiling or the frame quota — is refused with the RFC 6455 §7.4.1 status code of
/// that refusal (`1003` for data the endpoint does not accept, `1009` for a message too big to
/// process) and the sentence the gateway words it with, WRITTEN before the socket is let go: a
/// connection that merely stops tells a client nothing, so nothing keyed on the close code can
/// run. No route is selected and no integration is invoked for such a message.
async fn refused<W>(outgoing: &mut W, code: CloseCode, reason: &str)
where
    W: ::futures_util::Sink<Message> + Unpin,
{
    let _ = outgoing
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.to_string().into(),
        })))
        .await;
    // The write half is closed here rather than left to the socket being dropped, as the
    // closing handshake of a client's own close is ([`carry_frames`]).
    let _ = outgoing.close().await;
}

/// The sentence API Gateway words a refused client DATA FRAME's close with, carried in the
/// CLOSE frame's payload after the status code (RFC 6455 §5.5.1, "the body MAY contain … a
/// reason"): a frame whose opcode is not text carries no payload this plane serves.
const BINARY_UNSUPPORTED_REASON: &str = "Binary is not supported";

/// The sentence a single FRAME past the gateway's inbound frame quota is closed with, naming
/// the quota it went past: API Gateway words such a close `Max frame length of {bytes} has
/// been exceeded.`, where the number is [`MAX_FRAME_BYTES`] — the bound this socket applied,
/// never a number carried in the message.
fn size_bound_exceeded_reason(bound_bytes: usize) -> String {
    format!("Max frame length of {bound_bytes} has been exceeded.")
}

/// The sentence a MESSAGE whose assembled payload passes the per-message ceiling is closed
/// with: the fixed text API Gateway words that close with, which names no bound — every frame
/// of such a message was inside the frame quota and what was too big is the message.
const MESSAGE_TOO_BIG_REASON: &str = "Message too big";

/// What one frame is answered with, and what the stage LOGS about serving it.
///
/// Three answers, all from the configuration the stage deployed and from what the serving
/// route's integration replied ([`integration::perform`]):
///
/// * a message the api routes nowhere — no route's key is selected and there is no `$default`
///   route — is answered with the gateway's `Forbidden` frame;
/// * a message whose route's integration produced no reply is answered with the gateway's
///   `Internal server error` frame;
/// * a message served by a TWO-WAY route (one that declares a `RouteResponse`) is answered
///   with the payload that integration replied — the body a function returned, or what a
///   `MOCK` integration's selected response rendered. A route that declares none is one-way:
///   its integration still runs, and nothing is sent back.
///
/// Each of the three is METERED on the serving stage: the frame itself is one message, the
/// integration that served it reports how long it took, a message the api routes nowhere is a
/// client error, and a route whose integration produced no reply earns the ONE class that
/// reason names — the integration's own where the backend was reached and gave no usable
/// answer, and the route's execution otherwise. So is the fourth outcome, which answers the
/// client nothing: a frame whose stage no longer serves anything is a message of the stage
/// that it could not execute.
///
/// The store is read under one lock and released before the integration is performed — and
/// before anything is published, so no store of this service is held while the metric store is
/// written: one connection's backend must not stall another connection's frame.
async fn served_frame(
    state: &::engine::ServiceState<ServiceStore>,
    callback: &EmbeddedEmulator,
    metrics: &StageMetrics,
    connection: &Connection,
    body: &str,
) -> ServedFrame {
    let api_id = connection.api_id.as_str();
    let connection_id = connection.connection_id.as_str();
    // One id for THIS message, minted by the socket that carries it: the event its route's
    // integration is handed reports it, a gateway frame names it, and so does the stage's
    // access-log record of the call.
    let request_id = crate::service::invoke::proxy_event::mint_request_id();
    let started = Instant::now();
    let call = Call::Message(body.to_string());
    let answer = |reply: Option<Vec<u8>>,
                  route_key: &str,
                  per_route: Option<String>,
                  status: Option<u16>,
                  error_message: Option<String>| ServedFrame {
        logged: access_logs::Served {
            call: call.clone(),
            route_key: route_key.to_string(),
            request_id: request_id.clone(),
            status,
            response_length: reply.as_ref().map(Vec::len),
            latency: access_logs::latency_since(started),
            error_message,
        },
        reply,
        per_route,
    };
    let serving = {
        let store = state.lock();
        match integration::deployed(&store, api_id, &connection.stage_name) {
            None => Serving::Undeployed,
            Some((api, stage, deployed)) => match integration::select_message(api, deployed, body)
            {
                None => Serving::Unrouted,
                Some(selected) => {
                    // Whether this stage publishes a per-route series for the route that
                    // serves the frame, read under the same lock the route was selected under.
                    let per_route = metrics::publishes_per_route(stage, &selected.route_key)
                        .then(|| selected.route_key.clone());
                    Serving::Route(Box::new(selected), per_route)
                }
            },
        }
    };
    let (selected, per_route) = match serving {
        Serving::Undeployed => {
            tracing::info!(
                %api_id,
                %connection_id,
                "a WebSocket message reached a stage that no longer serves anything"
            );
            // The frame reached the api, so it is a message of the stage; nothing of the stage
            // could execute it, and the client is answered nothing.
            metrics.message(None);
            metrics.served(None, CallOutcome::ExecutionError);
            return answer(None, "", None, None, None);
        }
        Serving::Unrouted => {
            tracing::info!(%api_id, %connection_id, "a WebSocket message selected no route");
            // A message the api routes nowhere belongs to no route, and the frame it is
            // answered with states the client's own error.
            metrics.message(None);
            metrics.served(None, CallOutcome::ClientError);
            let frame = gateway_frame(
                super::super::data_plane::FORBIDDEN_MESSAGE,
                connection_id,
                &request_id,
            );
            return answer(
                Some(frame.into_bytes()),
                "",
                None,
                Some(super::super::data_plane::FORBIDDEN_STATUS),
                Some(super::super::data_plane::FORBIDDEN_MESSAGE.to_string()),
            );
        }
        Serving::Route(selected, per_route) => (*selected, per_route),
    };
    let route = per_route.as_deref();
    metrics.message(route);
    // The model the route declares for a message it serves is applied BEFORE the integration:
    // a frame that does not satisfy it is the client's own error, so the backend is not called
    // for it at all and the client reads the gateway's own refusal frame. The check runs with
    // no store lock held and off this worker ([`request_model::PendingCheck::rejected`]) — it
    // is bounded work a caller's own stored schema decides the shape of — and the reason stays
    // in this emulator's log.
    let owed = selected.request_model.clone();
    let rejected = match owed {
        Some(check) => {
            let model = check.model_name.clone();
            check.rejected(body.to_string()).await.map(|reason| (model, reason))
        }
        None => None,
    };
    if let Some((model, reason)) = rejected {
        tracing::info!(
            %api_id,
            %connection_id,
            route_key = %selected.route_key,
            %model,
            reason = %reason,
            "refusing a WebSocket message: its body does not satisfy the model its route \
             declares"
        );
        metrics.served(route, CallOutcome::ClientError);
        let frame = gateway_frame(
            request_model::INVALID_BODY_MESSAGE,
            connection_id,
            &request_id,
        );
        return answer(
            Some(frame.into_bytes()),
            &selected.route_key,
            per_route.clone(),
            Some(request_model::INVALID_BODY_STATUS),
            Some(request_model::INVALID_BODY_MESSAGE.to_string()),
        );
    }
    let began = Instant::now();
    let performed =
        integration::perform(callback, connection, &selected, &call, &request_id).await;
    match performed {
        Ok(answered) => {
            tracing::debug!(
                %api_id,
                %connection_id,
                route_key = %selected.route_key,
                two_way = selected.two_way,
                "a WebSocket message was served"
            );
            metrics.integration_latency(route, began.elapsed());
            metrics.served(route, CallOutcome::Served);
            let status = dispatch::reply_status(answered.status_code.as_deref());
            let reply = selected.two_way.then_some(answered.payload).flatten();
            answer(reply, &selected.route_key, per_route.clone(), status, None)
        }
        Err(unserved) => {
            tracing::info!(
                %api_id,
                %connection_id,
                ?unserved,
                "a WebSocket message's route produced no reply"
            );
            // Metered in the ONE class the reason names: a backend that was reached and gave
            // no usable answer is the integration's own failure, and a route the gateway
            // could not execute — a function that ended in an unhandled error included — is
            // the route's. A backend that ANSWERED the invocation took the time this reports,
            // whatever its answer was.
            if unserved.answered() {
                metrics.integration_latency(route, began.elapsed());
            }
            metrics.served(route, unserved.metered_as());
            let frame = gateway_frame(INTERNAL_MESSAGE, connection_id, &request_id);
            answer(
                Some(frame.into_bytes()),
                &selected.route_key,
                per_route.clone(),
                Some(super::super::data_plane::UNPLACEABLE_STATUS),
                Some(INTERNAL_MESSAGE.to_string()),
            )
        }
    }
}

/// What SERVES one frame, read out of the store under one lock: the route the api selected for
/// it and the route key the per-route series are published under when the stage asks for them,
/// or the reason no route serves it.
#[derive(Debug, Clone)]
enum Serving {
    /// The route that serves the frame, and `Some(route_key)` when its stage publishes
    /// per-route series for it. BOXED, because a route and its integration are far larger
    /// than the two reasons nothing serves the frame and would otherwise size this value for
    /// every one of them.
    Route(Box<integration::Selected>, Option<String>),
    /// The api routes the frame nowhere: no route's key is selected and it holds no `$default`
    /// route.
    Unrouted,
    /// The stage this connection was admitted on serves nothing any more — its deployment or
    /// its api is gone.
    Undeployed,
}

/// What serving one frame came to: the payload the client reads back where anything was sent,
/// the route it is attributed to when the serving stage publishes its per-route series (`None`
/// for the gateway's own frame, which belongs to no route), and what the stage LOGS about the
/// call.
#[derive(Debug)]
struct ServedFrame {
    reply: Option<Vec<u8>>,
    per_route: Option<String>,
    logged: access_logs::Served,
}

/// A frame the GATEWAY sends rather than a route: its reason, the connection it is about and
/// the id of the call, which is the shape API Gateway's own `Forbidden` and
/// `Internal server error` frames have — the same envelope a handshake this plane REFUSES is
/// worded in ([`Refusal::rendered`]).
fn gateway_frame(message: &str, connection_id: &str, request_id: &str) -> String {
    super::super::data_plane::websocket_gateway_body(message, connection_id, request_id)
}
