// SPDX-License-Identifier: CC0-1.0

//! The `execute-api` WEBSOCKET data plane: how an RFC 6455 OPENING HANDSHAKE addressed to
//! a stage of a WebSocket api is recognised, and what it is answered with.
//!
//! A WebSocket api is reached over a SOCKET, and the socket it is served on is this api's
//! own: [`transport`] opens one per WebSocket api through the core
//! (`engine.listeners()`), completes the handshake on it, and carries the frames that
//! follow, and the address it landed on is what that api announces as its `ApiEndpoint`
//! ("the stage name … appended to this URI to form a complete path to a deployed API
//! stage", `Api$ApiEndpoint`). A client that dials the announced address therefore reaches
//! the api's data plane in full — `101 Switching Protocols`, then frames dispatched to the
//! route the api's `RouteSelectionExpression` selects ([`dispatch`]).
//!
//! THIS module serves the other address the same handshake can arrive at: the emulator's
//! own SERVICE endpoint, where a client that rewrote the announced URI onto the endpoint it
//! is already talking to ends up. No service claimed such a request before, so the front
//! door could resolve no target service for it and answered `404` `UnknownService` — an
//! "this API does not exist" shape for an endpoint this very service told the caller to
//! use, and one no WebSocket client can act on: it cannot tell a missing data plane from a
//! stage that was never deployed. So this module is the second half of
//! [`crate::service::EmulatedService`]: the claim ([`claims_parts`], read by
//! `Service::can_handle`) and the serving ([`serve`], reached from
//! `Service::override_routing_error` — a handshake names no modelled operation, and it
//! carries no credential whose verification could change the answer). It is a pure READ of
//! this service's own records: a handshake changes nothing here, and every status it answers
//! is computed from the api's and the stage's stored state.
//!
//! # What it resolves, in order
//!
//! 1. the request is an RFC 6455 opening handshake ([`Handshake::is_opening`]) and does not
//!    address the `@connections` space, which belongs to ApiGatewayManagementApi;
//! 2. it addresses an api THIS service holds whose `ProtocolType` is `WEBSOCKET`
//!    ([`resolve`]) — by the api id in an `execute-api` host, by the api id a rewritten
//!    endpoint carries in the path (`/_aws/execute-api/{api-id}/{stage}`, the marker the
//!    HTTP data plane reads too), or, for a handshake whose host names no api (the
//!    emulator's own endpoint, or a custom domain fronting the api), by the stage segment of
//!    its path;
//! 3. that api holds a stage the path names, and that stage has a deployment released to
//!    it; a step that resolves nothing is `403` `{"message":"Forbidden"}`, which is what
//!    API Gateway answers for an api id it does not serve and for a stage that has no
//!    deployment (the `execute-api` status taxonomy the REST data plane already states,
//!    `service-com-amazonaws-apigateway-backplanecontrolservice/src/service/invoke.rs`);
//! 3b. the `DisableExecuteApiEndpoint` that stage's DEPLOYMENT froze has not turned this
//!    endpoint off. While it has, the endpoint upgrades nothing and every handshake made at
//!    it is refused `403` before the authorizer or the connection request's own backend is
//!    read ([`default_endpoint_refusal`]) — and a stage keeps answering exactly as it did
//!    until a deployment released after the member changed is the one IT serves
//!    ([`super::data_plane::serves_default_endpoint_as_deployed`]);
//! 4. the AUTHORIZATION of the route that serves the connection request is applied before
//!    anything that route fronts ([`connect_authorization`]): a route whose
//!    `AuthorizationType` is `AWS_IAM` ("for using AWS IAM permissions",
//!    `Route$AuthorizationType`) needs a caller that presents a credential, so a handshake
//!    carrying none is `403` `{"message":"Missing Authentication Token"}` and one whose
//!    credential did not authenticate where this emulator could verify it is `403`
//!    `{"message":"Forbidden"}`, both with nothing of the route reached — the
//!    same question the HTTP plane asks of an `AWS_IAM` route's caller
//!    ([`super::invoke::sigv4_authentication`]); and when that route's
//!    `AuthorizationType` names an `Authorizer` of the api, every one of that authorizer's
//!    `IdentitySource` expressions must be "present in the request, not null, and
//!    non-empty" — "only when this is true does the authorizer invoke the authorizer
//!    Lambda function. Otherwise, it returns a 401 Unauthorized response without calling
//!    the Lambda function" (`Authorizer$IdentitySource`) — so a handshake missing one is
//!    `401` `{"message":"Unauthorized"}`, and a route naming an authorizer the api does
//!    not hold is a configuration this endpoint cannot serve, `500`
//!    `{"message":"Internal server error"}`. Past that precondition the authorizer's own
//!    function decides, and a DENY is `403` ([`connect_authorizer`]). A route whose type is
//!    `NONE` is "open access", which is what AWS serves such a handshake anonymously under;
//! 5. the CONNECTION REQUEST itself is served by the `$connect` route's integration,
//!    PERFORMED ([`integration`]), and the handshake completes only on a `2xx` reply: a reply
//!    outside `2xx` refuses the handshake with the status that integration answered and the
//!    body it answered, because `$connect` is where a backend admits or refuses a client,
//!    while a `$connect` route that can serve the connection request no reply AT ALL — one
//!    targeting no integration, and one bound to an integration that invokes no backend to
//!    decide with (`MOCK`, the loopback type) — is `500`
//!    `{"message":"Internal server error"}`
//!    ([`dispatch::admission`], the same rule the api's own socket applies).
//!
//! # What it does not do, and what it answers instead
//!
//! A handshake that every step above let through would be answered `101 Switching
//! Protocols` — and is, on the api's own socket ([`transport`]). On THIS endpoint it is
//! answered the ADDRESS of that socket: `307` with the `Location` field naming the api's
//! announced URI with the stage this handshake addressed appended
//! ([`apis_socket_location`]), and the sentence [`NO_WEBSOCKET_TRANSPORT_MESSAGE`] in the
//! body for whoever reads it.
//!
//! The emulator's front door serves one BUFFERED request per call — `emulator_server`'s
//! production listener hands each request to the router and writes the one response it
//! answers with, and the only seams a service is given (`Service::override_operation`,
//! `Service::override_routing_error`) take an already-buffered request and return a
//! buffered response. Nothing in that path can hand the connection's byte stream to a
//! service, so a `101` answered HERE would promise a session nothing can carry: the client
//! would see the upgrade succeed and then read EOF on its first frame, and a connection id
//! minted for it would be addressable while no socket existed. That is a fabricated success.
//! What this endpoint CAN do is say where the session is: a client that follows the field
//! re-makes its handshake on the api's own socket and gets the real `101` there, with the
//! connection request behind it and the frames after it, so nothing of the session is
//! promised by an address that does not carry one. The answer is TEMPORARY (`307`) because
//! the address is this process's: the port the core assigned that api's listener.
//!
//! An authorizer's own ALLOW/DENY decision and the connection request's own backend reply are
//! each an invocation of a Lambda function, which is AWAITED, while
//! `Service::override_routing_error` is a SYNCHRONOUS seam handed a buffered request. Both are
//! still obtained: the router NAMES a handshake an operation ([`serve_with_transport`]), which
//! carries the in-process transport they are performed over, and the one handshake left to the
//! synchronous seam performs them over the transport this service remembered ([`serve`]) — the
//! way the HTTP data plane performs a route's integration from that same seam. So no status
//! answered here is one chosen for want of a decision, and what the records alone decide is
//! only ever the answer for a handshake that reached no transport at all.

// What the STAGE logs about each call a connection makes: the access-log record its own
// `AccessLogSettings` ask for, rendered from the `$context` of that call and delivered to the
// destination the stage names.
pub mod access_logs;
// How a connection of the api's own socket ENDS: the answer it is given before it does, and
// the orderly close that follows — so a client reads the answer and then an end of stream
// rather than a transport error.
pub mod conclusion;
pub mod connect_authorizer;
pub mod dispatch;
// What the api's own socket answers a request on it that is NOT an opening handshake: the
// address that socket landed on is the api's whole `ApiEndpoint`, and the `@connections`
// management API is published at that same endpoint, so an ordinary HTTP request made there
// is answered by this emulator's own front door rather than dropped.
pub mod endpoint_http;
pub mod event;
pub mod integration;
// What a NON-PROXY (`AWS`) integration of a WebSocket route relays to its backend and reads
// back: the request template the call selects, the pass-through behaviour of a call no
// template keys, and the response template the backend's answer is mapped through.
pub mod non_proxy;
// The DATA MAPPING `Integration$RequestParameters` applies to a WebSocket call, which the
// event above states after it: the member is a mapping from a request parameter of the call
// (or a quoted static value) onto an integration request parameter, and this module is the
// one reader of it.
pub mod parameters;
// The schema a message served by a route has to satisfy: the `Model` the route's
// `RequestModels` names, and the refusal a frame that does not satisfy it earns.
pub mod request_model;
pub mod transport;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::http;

// The readings this data plane SHARES with the HTTP one ([`super::invoke`]): the invoke
// endpoint's host and path, the identity-source lookup, and the `{"message": …}` envelope
// every answer is rendered in. One owner, so the two planes cannot disagree about them.
use super::data_plane::{
    addresses_connections, api_id_of_host, authority_of, first_segment, header_of, json_response,
    path_of, presents_identity_source, query_of, query_parameters, FORBIDDEN_MESSAGE,
    FORBIDDEN_STATUS, MISSING_AUTHENTICATION_TOKEN_MESSAGE, UNAUTHORIZED_MESSAGE,
    UNAUTHORIZED_STATUS, UNPLACEABLE_STATUS,
};
// What the credential a connection request PRESENTED came to, which is what an `AWS_IAM`
// `$connect` route needs to know about its caller: the one reading of that question in this
// crate, shared with the HTTP plane's own `AWS_IAM` routes.
use super::invoke::sigv4_authentication::Credential;
use crate::state::{Api, ComAmazonawsApigatewayv2Apigatewayv2State, Stage};

/// The `RouteKey` of the route a WebSocket api serves the CONNECTION REQUEST with — the
/// opening handshake this module answers.
///
/// A reserved route key of the WebSocket protocol rather than a value the model
/// enumerates (`RouteKey` is an unconstrained string): AWS documents `$connect` as the
/// route "API Gateway invokes when a client connects to your API", which is why the
/// authorization configured on it is what decides a handshake. The other two reserved keys
/// (`$disconnect`, `$default`) are reached over an ESTABLISHED socket, which this endpoint
/// never establishes — the api's own socket does ([`transport`]). Re-exported from the one
/// place the control plane holds the reserved keys.
use crate::state::route_request_parameters::CONNECT_ROUTE_KEY;

/// The `Connection` field token that asks for a protocol upgrade (RFC 6455 §4.1).
const UPGRADE_TOKEN: &str = "upgrade";

/// The `Upgrade` field value that names the WebSocket protocol (RFC 6455 §4.1).
const WEBSOCKET_PROTOCOL: &str = "websocket";

/// The header carrying the client's nonce, "a base64-encoded value that, when decoded, is
/// 16 bytes in length" (RFC 6455 §4.1). Its presence is what distinguishes an opening
/// handshake from any other upgrade request.
const SEC_WEBSOCKET_KEY: &str = "sec-websocket-key";

/// Why a handshake is not COMPLETED at this emulator's own SERVICE endpoint, stated to a
/// developer in one sentence beside the address it is sent to instead: the distinction they
/// need first is "this endpoint cannot switch a connection" rather than "the stage is
/// misconfigured". See the module docs.
pub const NO_WEBSOCKET_TRANSPORT_MESSAGE: &str =
    "NO_WEBSOCKET_TRANSPORT: this emulator's front door serves one buffered request per \
     call and cannot switch a connection to the WebSocket protocol, so an RFC 6455 opening \
     handshake made HERE is answered with the address that completes it: the api's own \
     socket, which carries its frames, is the one its ApiEndpoint announces";

/// [`NO_WEBSOCKET_TRANSPORT_MESSAGE`] naming the address the handshake is sent to, so a
/// developer who made it against the service endpoint reads where it was sent.
fn switch_address_message(location: &str) -> String {
    format!("{NO_WEBSOCKET_TRANSPORT_MESSAGE}: {location}")
}

/// The status an admitted handshake earns here: `307`, which names another address for THIS
/// request and "does not allow the method to be changed" (RFC 9110 §15.4.8), so the client's
/// `GET` and every handshake field it carried are re-made at the address below. Temporary
/// because that address is this process's — the port the core assigned the api's listener —
/// so nothing may remember it past this api's life.
const SWITCH_ADDRESS_STATUS: u16 = 307;

/// The field the answer names that address in (RFC 9110 §10.2.2).
const LOCATION_FIELD: &str = "location";

/// The sentence [`UNPLACEABLE_STATUS`] carries for a WEBSOCKET api.
const INTERNAL_MESSAGE: &str = "Internal server error";

/// The parts of a request this data plane reads: the method, the host and path it is
/// addressed at, and the three handshake fields of RFC 6455 §4.1.
///
/// One reader for BOTH request shapes the seams are handed — `http::request::Parts` in
/// `Service::can_handle` and the runtime-API request everywhere else — so the claim and the
/// serve cannot disagree about what a request addresses.
#[derive(Debug, Clone, Copy)]
pub struct Handshake<'r> {
    method: &'r str,
    host: &'r str,
    path: &'r str,
    connection: Option<&'r str>,
    upgrade: Option<&'r str>,
    key: Option<&'r str>,
}

impl<'r> Handshake<'r> {
    /// The reading of the request parts `Service::can_handle` is handed.
    pub fn of_parts(parts: &'r http::request::Parts) -> Self {
        Self {
            method: parts.method.as_str(),
            host: header_of(&parts.headers, "host")
                .or_else(|| parts.uri.authority().map(http::uri::Authority::as_str))
                .unwrap_or_default(),
            path: parts.uri.path(),
            connection: header_of(&parts.headers, "connection"),
            upgrade: header_of(&parts.headers, "upgrade"),
            key: header_of(&parts.headers, SEC_WEBSOCKET_KEY),
        }
    }

    /// The reading of the runtime-API request, which carries its URI as a string.
    pub fn of_request(req: &'r RtRequest) -> Self {
        Self {
            method: req.method(),
            host: req
                .headers()
                .get("host")
                .or_else(|| authority_of(req.uri()))
                .unwrap_or_default(),
            path: path_of(req.uri()),
            connection: req.headers().get("connection"),
            upgrade: req.headers().get("upgrade"),
            key: req.headers().get(SEC_WEBSOCKET_KEY),
        }
    }

    /// The reading of a handshake read off a SOCKET, whose request head this service parsed
    /// itself ([`transport`]) rather than received as a built request.
    ///
    /// The same six fields, so one rule ([`Self::is_opening`]) decides what an opening
    /// handshake is wherever the bytes came from.
    pub(crate) fn of_fields(
        method: &'r str,
        host: &'r str,
        path: &'r str,
        connection: Option<&'r str>,
        upgrade: Option<&'r str>,
        key: Option<&'r str>,
    ) -> Self {
        Self {
            method,
            host,
            path,
            connection,
            upgrade,
            key,
        }
    }

    /// Whether this is an RFC 6455 opening handshake: a `GET` whose `Connection` field
    /// includes the `Upgrade` token, whose `Upgrade` field names `websocket`, and which
    /// carries a non-empty `Sec-WebSocket-Key`.
    ///
    /// Each field is a comma-separated token list compared case-insensitively, as RFC 6455
    /// §4.1 requires ("a |Connection| header field that includes the token "Upgrade"",
    /// "an |Upgrade| header field containing the value "websocket", treated as an
    /// ASCII case-insensitive value"), so `keep-alive, Upgrade` and `WebSocket` are the
    /// same handshake a client library sends.
    pub fn is_opening(&self) -> bool {
        self.method.eq_ignore_ascii_case("GET")
            && self
                .connection
                .is_some_and(|field| has_token(field, UPGRADE_TOKEN))
            && self
                .upgrade
                .is_some_and(|field| has_token(field, WEBSOCKET_PROTOCOL))
            && self.key.is_some_and(|key| !key.trim().is_empty())
    }

    /// Whether the path addresses the `@connections` space of ApiGatewayManagementApi, in
    /// either of the two forms that service's callers use: with the stage prefix its
    /// endpoint carries (`/{stage}/@connections/{id}`) and without it.
    fn addresses_connections(&self) -> bool {
        addresses_connections(self.path)
    }
}

/// What a handshake addresses, as this service's records resolve it: the api, the stage
/// name the path carries, and that api's stage of that name when it holds one.
#[derive(Debug)]
struct Resolved<'s> {
    api: &'s Api,
    stage_name: String,
    stage: Option<&'s Stage>,
}

/// The WEBSOCKET api and stage `handshake` addresses, or `None` when it addresses none
/// this service holds.
///
/// Two addressings resolve, because a client reaches this emulator at a different host
/// than it reaches AWS at:
///
/// * the host's first label names the api, which is the addressing `Api$ApiEndpoint`
///   documents. A host that IS an `execute-api` endpoint but whose api id this service
///   does not hold resolves to nothing at all — that host belongs to another api (an API
///   Gateway REST api is reached on the same host shape and its own service claims it), so
///   reading its path as one of THIS service's stages would make two services claim one
///   request;
/// * a host that names no api at all — the emulator's own endpoint, which a WebSocket
///   client points at because `{api-id}.execute-api.{region}.amazonaws.com` resolves
///   nowhere on the machine it runs on, or a custom domain fronting the api — is resolved
///   by the stage segment of its path, the only part of such a handshake that names a
///   deployed stage. This is the same host-independent claim ApiGatewayManagementApi makes
///   over its own `@connections` path space. When two WebSocket apis hold a stage of that
///   name the request names no ONE api, so nothing is resolved rather than one of them
///   guessed at.
///
/// An api whose `ProtocolType` is not `WEBSOCKET` is never resolved: an upgrade request to
/// an HTTP api's stage is an ordinary HTTP request to that api's routes, which is that
/// api's data plane and not this handshake.
fn resolve<'s>(
    store: &'s ComAmazonawsApigatewayv2Apigatewayv2State,
    handshake: &Handshake<'_>,
) -> Option<Resolved<'s>> {
    if handshake.addresses_connections() {
        return None;
    }
    // LOCAL-ENDPOINT style first, because its marker is unambiguous on any host: a client
    // that resolves `{api-id}.execute-api.{region}.amazonaws.com` nowhere rewrites the
    // endpoint it was given into the emulator's own, carrying the api id in the path ahead
    // of the stage (`/_aws/execute-api/{api-id}/{stage}`). It is the SAME marker the HTTP
    // data plane reads, through that plane's one reading of it
    // ([`super::invoke::local_endpoint_path`]).
    if let Some((api_id, stage_path)) = super::invoke::local_endpoint_path(handshake.path) {
        let api = store
            .apis
            .get(api_id.as_ref())
            .filter(|api| is_websocket(api))?;
        // The path already names the api, so a path that names no stage of it is still
        // this api's to answer: an endpoint that serves nothing (`403`).
        let stage_name = first_segment(stage_path).unwrap_or_default();
        return Some(Resolved {
            api,
            stage_name: stage_name.to_string(),
            stage: api.stages.get(stage_name),
        });
    }
    let stage_name = first_segment(handshake.path);
    match api_id_of_host(handshake.host) {
        Some(api_id) => {
            let api = store
                .apis
                .get(api_id.as_ref())
                .filter(|api| is_websocket(api))?;
            // The host already names the api, so a path that names no stage of it is
            // still this api's to answer: an endpoint that serves nothing (`403`), not a
            // request this service cannot place.
            let stage_name = stage_name.unwrap_or_default();
            Some(Resolved {
                api,
                stage_name: stage_name.to_string(),
                stage: api.stages.get(stage_name),
            })
        }
        None => {
            let stage_name = stage_name?;
            let mut carrying = store
                .apis
                .values()
                .filter(|api| is_websocket(api) && api.stages.contains_key(stage_name));
            let api = carrying.next()?;
            if carrying.next().is_some() {
                return None;
            }
            Some(Resolved {
                api,
                stage_name: stage_name.to_string(),
                stage: api.stages.get(stage_name),
            })
        }
    }
}

/// The STAGE a handshake that arrived on ONE api's own socket names — the address that api
/// announced, where the api is the socket rather than anything the request carries.
///
/// Two spellings reach that address, and both name a stage the same way the service endpoint
/// reads it ([`resolve`]): the path's first segment (`/{stage}`, what a client hands a
/// WebSocket library), and the endpoint MARKER a client that rewrote the announced URI into a
/// path carries (`/_aws/execute-api/{api-id}/{stage}`, the one reading of it being the HTTP
/// data plane's, [`super::invoke::local_endpoint_path`]). A marker naming ANOTHER api than
/// the one this socket serves names no stage of it, which is an address that serves nothing.
///
/// `pub(crate)` because the socket ([`transport`]) is the one caller: the service endpoint has
/// the whole store to resolve against, while a socket already knows its api.
pub(crate) fn stage_on_the_apis_socket(api_id: &str, path: &str) -> Option<String> {
    if let Some((marked, stage_path)) = super::invoke::local_endpoint_path(path) {
        if marked.as_ref() != api_id {
            return None;
        }
        return Some(first_segment(stage_path).unwrap_or_default().to_string());
    }
    Some(first_segment(path).unwrap_or_default().to_string())
}

/// Whether this api speaks the WebSocket protocol: `ProtocolType` is an enum of exactly
/// `HTTP | WEBSOCKET` (`smithy_query(query="shape", shape="ProtocolType")`).
fn is_websocket(api: &Api) -> bool {
    api.protocol_type == crate::state::WEBSOCKET_PROTOCOL_TYPE
}

/// The refusal a handshake made at an api's DEFAULT endpoint owes when the DEPLOYMENT the
/// stage it names serves froze that endpoint off, or `None` for a stage that still serves on
/// it ([`super::data_plane::serves_default_endpoint_as_deployed`]).
///
/// `403` `{"message":"Forbidden"}`, the same answer the endpoint gives for an api or a stage
/// it does not serve: an upgrade the endpoint does not accept is REFUSED rather than upgraded,
/// and is refused before the authorizer or the connection request's own backend is read, so
/// nothing behind the stage is reached through an endpoint that serves none of it.
fn default_endpoint_refusal(
    api: &Api,
    deployed: &crate::state::DeployedConfiguration,
    connection_id: &str,
    request_id: &str,
) -> Option<RtResponse> {
    if super::data_plane::serves_default_endpoint_as_deployed(deployed) {
        return None;
    }
    tracing::debug!(
        api_id = %api.api_id,
        "this stage serves a deployment whose default execute-api endpoint is disabled, so it \
         upgrades nothing"
    );
    Some(gateway_refusal(
        FORBIDDEN_STATUS,
        FORBIDDEN_MESSAGE,
        connection_id,
        request_id,
    ))
}

/// A refusal this plane's GATEWAY states about one connection request: the status, the
/// sentence, and the two members that name the call — the connection the handshake would have
/// opened and the id of the request — which is the envelope every gateway answer of a WEBSOCKET
/// api carries ([`super::data_plane::websocket_gateway_body`]), the refusal written on the
/// api's own socket included ([`transport`]).
fn gateway_refusal(
    status: u16,
    message: &str,
    connection_id: &str,
    request_id: &str,
) -> RtResponse {
    super::data_plane::websocket_json_response(status, message, connection_id, request_id)
}

/// Whether THIS service serves the request these parts came from as a WebSocket opening
/// handshake — the data-plane half of `Service::can_handle`.
///
/// Narrowed to a handshake against an api this service HOLDS, read from the one shared
/// store, so nothing is claimed that this service cannot answer about, and so the api ids
/// it minted are the only ones it claims a host for.
pub fn claims_parts<Eng: Send + Sync + 'static>(engine: &Eng, parts: &http::request::Parts) -> bool {
    claims(engine, &Handshake::of_parts(parts))
}

/// [`claims_parts`] for the runtime-API request the routing-error seam is handed.
pub fn claims_request<Eng: Send + Sync + 'static>(engine: &Eng, req: &RtRequest) -> bool {
    claims(engine, &Handshake::of_request(req))
}

/// Whether this data plane serves `handshake`.
fn claims<Eng: Send + Sync + 'static>(engine: &Eng, handshake: &Handshake<'_>) -> bool {
    if !handshake.is_opening() {
        return false;
    }
    crate::state::service_state(engine)
        .is_some_and(|state| resolve(&state.lock(), handshake).is_some())
}

/// Serve one RFC 6455 opening handshake addressed to a WebSocket api's stage from a seam that
/// is handed NO request context of its own — `Service::override_routing_error`, which answers
/// the one handshake the front door would refuse itself (a cross-site one), and which
/// therefore carries no transport the connection request's backend could be reached over.
///
/// Free-standing and reached with the ONE shared engine, the way the REST data plane's
/// `serve` is, so the claim above and this answer read the same store.
///
/// Every step is the one [`serve_with_transport`] applies, the two AWAITED ones included: the
/// `$connect` route's authorizer and that route's own integration are performed over the
/// transport this service REMEMBERED ([`crate::state::invoke_transport`]), which is how the
/// HTTP data plane performs a route's integration from this same seam
/// ([`super::invoke::serve_without_transport`]). So what a handshake earns here is the status
/// the api's configuration and its backends give it, and never one chosen because this seam
/// could not ask.
///
/// A handshake that reached NO transport at all — one made before this service was ever handed
/// one, or on a runtime that cannot drive it while this thread waits — is answered from the
/// api's records alone, which refuse exactly the configurations that can produce no reply for
/// the connection request and let every other one through ([`dispatch::Admission`]).
pub fn serve<Eng: Send + Sync + 'static>(engine: &Eng, req: &RtRequest) -> RtResponse {
    let offered = match offered_handshake(engine, req, None) {
        Ok(offered) => offered,
        Err(answered) => return *answered,
    };
    let socket = apis_socket_location(&offered, req);
    // The two ids every gateway answer about this connection request names it by, kept here
    // because the decision below is performed on the offer itself.
    let connection_id = offered.connection.connection_id.clone();
    let request_id = offered.request_id.clone();
    let refusal = match seam_transport(engine, &offered) {
        Some((callback, handle, permit)) => {
            let decided = super::invoke::awaited(&handle, async move {
                refused_by_the_decision(&callback, offered).await
            });
            drop(permit);
            match decided {
                Some(refusal) => *refusal,
                None => {
                    // The task panicked or was cancelled, so the connection request has no
                    // decision at all; the reason stays in this emulator's own log.
                    tracing::warn!(
                        "the task serving this connection request produced no answer for the \
                         handshake"
                    );
                    Some(gateway_refusal(
                        UNPLACEABLE_STATUS,
                        INTERNAL_MESSAGE,
                        &connection_id,
                        &request_id,
                    ))
                }
            }
        }
        None => refused_by_the_records(&offered),
    };
    // A connection request nothing refused is one this endpoint cannot answer `101` to, so it
    // is answered the address that can. See the module docs.
    refusal.unwrap_or_else(|| switch_to_the_apis_socket(&socket))
}

/// The transport this seam performs a connection request over and the runtime it is awaited
/// on, with the permit that bounds how many such waits exist at once — or `None` when this
/// seam reached none of the three, which is a handshake nothing of its backend can decide.
///
/// The transport is the one this service REMEMBERED ([`crate::state::invoke_transport`]) and
/// the permit is the HTTP data plane's own ([`super::invoke`]), so a chain that comes back
/// round through either seam is cut at the same number of laps.
fn seam_transport<Eng: Send + Sync + 'static>(
    engine: &Eng,
    offered: &OfferedHandshake,
) -> Option<(
    ::smithy_server_runtime::EmbeddedEmulator,
    ::tokio::runtime::Handle,
    super::invoke::IntegrationPermit,
)> {
    let remembered = crate::state::service_state(engine)
        .and_then(|state| state.lock().invoke_transport.held());
    let (Some(callback), Some(handle)) = (remembered, super::invoke::drivable_runtime()) else {
        tracing::warn!(
            api_id = %offered.connection.api_id,
            stage = %offered.connection.stage_name,
            "this WebSocket handshake was served from a seam with no request context of its \
             own and this service reached no transport to serve the connection request over"
        );
        return None;
    };
    let Some(permit) = super::invoke::IntegrationPermit::claim() else {
        tracing::warn!(
            api_id = %offered.connection.api_id,
            stage = %offered.connection.stage_name,
            "as many connection requests and route integrations are in flight from this seam \
             as it performs at once, so this one was not performed"
        );
        return None;
    };
    Some((callback, handle, permit))
}

/// The refusal the api's RECORDS ALONE owe this handshake, or `None` for a connection request
/// they do not refuse.
///
/// What the records refuse is a `$connect` route that can serve the connection request no
/// reply at all: one targeting no integration, and one bound to an integration that invokes no
/// backend to decide the connection with — see [`dispatch::admission`]. A route that fronts a
/// BACKEND is not refused here: the decision is that backend's, and giving the gateway's
/// configuration-fault status to a configuration API Gateway serves would make a correctly
/// configured Lambda-backed `$connect` indistinguishable from one this endpoint cannot serve
/// at all.
fn refused_by_the_records(offered: &OfferedHandshake) -> Option<RtResponse> {
    match &offered.admission {
        dispatch::Admission::Refused(reason) => {
            tracing::info!(
                api_id = %offered.connection.api_id,
                stage = %offered.connection.stage_name,
                %reason,
                "refusing a WebSocket opening handshake: the connection request's route can \
                 serve it no reply"
            );
            Some(gateway_refusal(
                UNPLACEABLE_STATUS,
                INTERNAL_MESSAGE,
                &offered.connection.connection_id,
                &offered.request_id,
            ))
        }
        dispatch::Admission::Admitted | dispatch::Admission::BackendDecides => None,
    }
}

/// The answer an ADMITTED handshake earns on this endpoint: the ADDRESS that completes it —
/// the socket this api is served on — as a `307` a client re-makes its handshake at.
///
/// This endpoint cannot switch a connection to another protocol (see the module docs), and
/// the api's socket can, so what is answered here is where that socket is rather than a
/// refusal: a client that follows the field reaches the `101`, the connection request behind
/// it and the frames after it, all on the one address this api announces. The body still
/// states the reason in words, for a client that reads it rather than the field.
///
/// A `307` whose field could not be written would name no address at all, which is an answer
/// a client can act on even less than the refusal this replaced — so the field is written
/// FIRST, and an address this emulator could not state is the gateway's own `500` instead
/// ([`ApisSocket::location`] already keeps the one request-derived part of it out of the way).
fn switch_to_the_apis_socket(socket: &ApisSocket) -> RtResponse {
    // The stage's own address, not the whole field: the field carries the handshake's own
    // query string, which on this plane is where a presigned caller's credential travels
    // ([`super::invoke::sigv4_authentication`]), and a credential belongs in no log.
    tracing::info!(
        sent_to = %socket.stage_address,
        "sending a WebSocket opening handshake made on the service endpoint to the socket \
         this api's ApiEndpoint announces"
    );
    let mut answer = json_response(
        SWITCH_ADDRESS_STATUS,
        &switch_address_message(&socket.location),
        None,
    );
    if answer
        .headers_mut()
        .try_insert(LOCATION_FIELD, socket.location.clone())
        .is_err()
    {
        tracing::warn!(
            sent_to = %socket.stage_address,
            "this emulator could not state the address a WebSocket handshake made on the \
             service endpoint is served at"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    answer
}

/// Where a handshake made at this endpoint is sent: the api's own socket, in the two readings
/// the answer needs.
#[derive(Debug, Clone)]
struct ApisSocket {
    /// The api's announced socket with the stage this handshake addressed appended, and
    /// nothing of the request in it — the reading this emulator's own log records.
    stage_address: String,
    /// The address the CLIENT is sent to: [`Self::stage_address`] with the query string the
    /// handshake carried.
    location: String,
}

/// The address a handshake made at this endpoint is sent to: the api's announced socket, the
/// stage this handshake addressed, and the query string it carried.
///
/// "The stage name is typically appended to this URI to form a complete path to a deployed
/// API stage" (`Api$ApiEndpoint`), so the stage the handshake resolved is appended to the
/// announced URI as given; the query string travels with it because a connection request's
/// event reports it (`queryStringParameters`), so the re-made handshake has to carry what
/// the first one did.
///
/// That query string is the one part of the address the REQUEST decides, and a field value
/// cannot carry every byte a URI can (the typed field encoder refuses the control characters
/// of RFC 9110 §5.5). So it is weighed through that encoder here and DROPPED when it cannot be
/// stated: a client is then sent to the stage's address, which is this service's own records
/// and always statable, rather than to no address at all.
fn apis_socket_location(offered: &OfferedHandshake, req: &RtRequest) -> ApisSocket {
    let announced = offered.announced.trim_end_matches('/');
    let stage = offered.connection.stage_name.as_str();
    let stage_address = format!("{announced}/{stage}");
    let location = match query_of(req.uri()).filter(|query| !query.is_empty()) {
        Some(query) => {
            let carried = format!("{stage_address}?{query}");
            if ::http::HeaderValue::try_from(carried.as_str()).is_ok() {
                carried
            } else {
                tracing::info!(
                    sent_to = %stage_address,
                    "this handshake's query string cannot be stated as a field value, so the \
                     address it is sent to carries the stage alone"
                );
                stage_address.clone()
            }
        }
        None => stage_address.clone(),
    };
    ApisSocket {
        stage_address,
        location,
    }
}

/// Serve one opening handshake addressed at this emulator's own SERVICE endpoint WITH the
/// in-process transport the router hands an operation — so every refusal that is decided
/// before the upgrade is the one AWS answers, and not a status this endpoint chose because
/// it could not ask.
///
/// Two steps of [`serve`] are AWAITED, and they are the two a buffered request is enough for,
/// because API Gateway decides both BEFORE it answers the handshake:
///
/// * the `$connect` route's AUTHORIZER decides the connection ([`connect_authorizer`]), so a
///   policy that denies is `403` `{"message":"Forbidden"}` rather than a status chosen for
///   lack of a decision;
/// * the CONNECTION REQUEST's own integration is performed ([`integration`]), so a
///   `$connect` route whose function refuses the client is answered with the status and the
///   body that function returned.
///
/// Only the ADMITTED handshake still cannot be COMPLETED here: that one needs the `101` and
/// the socket behind it, which this seam cannot give (see the module docs), so it is answered
/// the address of the socket that can ([`switch_to_the_apis_socket`]).
pub async fn serve_with_transport<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &RtRequest,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> RtResponse {
    let offered = match offered_handshake(engine, req, Some(ctx)) {
        Ok(offered) => offered,
        Err(answered) => return *answered,
    };
    let socket = apis_socket_location(&offered, req);
    refused_by_the_decision(ctx.callback(), offered)
        .await
        .unwrap_or_else(|| switch_to_the_apis_socket(&socket))
}

/// Everything a handshake's answer needs from the REQUEST and from this service's STORE, read
/// under ONE lock and owned from then on — or the answer the records already give it.
///
/// Performing an integration is awaited, and no state guard may be held across an await, so
/// what the two awaited steps need is taken out of the store here and nothing of it is read
/// again. `Err` is the answer a step before them already settled: an api this endpoint no
/// longer serves, a stage it does not serve, an endpoint the stage's deployment turned off,
/// and the refusal the connection request's own AUTHORIZATION owes by itself. It is boxed
/// because a rendered response is a large value to move through a return.
/// `serving` is the context this handshake is being served under, and `None` for the seam that
/// carries none ([`serve`]): it is what the credential an `AWS_IAM` `$connect` route requires is
/// verified through ([`super::invoke::sigv4_authentication::credential`]).
fn offered_handshake<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &RtRequest,
    serving: Option<&::smithy_server_runtime::OperationContext<'_>>,
) -> Result<OfferedHandshake, Box<RtResponse>> {
    let handshake = Handshake::of_request(req);
    let Some(state) = crate::state::service_state(engine) else {
        return Err(Box::new(json_response(
            UNPLACEABLE_STATUS,
            INTERNAL_MESSAGE,
            None,
        )));
    };
    let mut store = state.lock();
    // One id per connection request, minted before the request is served because the
    // event that serves it carries the id — the connection AWS mints for a handshake it
    // then refuses is minted too, and names it in the refusal.
    let connection_id = store.websocket_transport.mint_connection_id();
    // And one id for the REQUEST itself, which every answer about this connection request
    // names it by: the event the `$connect` route's integration is handed reports it, and so
    // does each refusal below.
    let request_id = crate::service::invoke::proxy_event::mint_request_id();
    let refused = |status: u16, message: &str| {
        Box::new(gateway_refusal(status, message, &connection_id, &request_id))
    };
    let forbidden = || refused(FORBIDDEN_STATUS, FORBIDDEN_MESSAGE);
    // Unreachable through the claim, which resolves the same api from the same store; the
    // api can still have been deleted between the claim and now, which is an api this
    // endpoint no longer serves.
    let Some(resolved) = resolve(&store, &handshake) else {
        return Err(forbidden());
    };
    // A stage the api does not hold, and a stage with no deployment released to it, are
    // both an endpoint that serves nothing: `403` `{"message":"Forbidden"}`.
    let Some(stage) = resolved.stage else {
        tracing::debug!(
            api_id = %resolved.api.api_id,
            stage = %resolved.stage_name,
            "the WebSocket handshake names no stage of this api"
        );
        return Err(forbidden());
    };
    // What the stage serves is the configuration its deployment FROZE, so the connection
    // request is answered by the `$connect` route of that deployment and not by the api's
    // current routes.
    let served = stage
        .deployment_id
        .as_deref()
        .and_then(|deployment_id| resolved.api.deployments.get(deployment_id));
    let Some(deployment) = served else {
        tracing::debug!(
            api_id = %resolved.api.api_id,
            stage = %stage.stage_name,
            "the WebSocket handshake names a stage with no deployment released to it"
        );
        return Err(forbidden());
    };
    // The DEFAULT endpoint the handshake was made at serves nothing for a stage whose
    // deployment froze that endpoint off, so the upgrade is refused before the authorizer or
    // the connection request's own backend is reached.
    if let Some(refusal) = default_endpoint_refusal(
        resolved.api,
        &deployment.configuration,
        &connection_id,
        &request_id,
    ) {
        return Err(Box::new(refusal));
    }
    // A deployed stage: the handshake is authorized by the route that serves the connection
    // request, before anything that route fronts.
    let credential = super::invoke::sigv4_authentication::credential(req, serving);
    let authorization = connect_authorization(
        resolved.api,
        stage,
        &deployment.configuration,
        |name: &str| req.headers().get(name).map(str::to_string),
        req.uri(),
        credential,
        // WHETHER IAM allows this caller the invoke of the `$connect` route, decided through
        // the engine's own STS and IAM records and the credential store the request is being
        // served under. A seam carrying no context reaches no credential store to resolve a
        // key id in, and a request is only `Authenticated` there at all on an emulator that
        // verifies no signature anywhere.
        |route_arn: &str| {
            serving.and_then(|ctx| {
                super::invoke::iam_invoke_authorization::withheld(engine, ctx, req, route_arn)
            })
        },
    );
    let authorizer = match authorization {
        Ok(authorizer) => authorizer,
        Err((status, message)) => return Err(refused(status, message)),
    };
    // WHO the credential this handshake presented speaks for, which the connection request's
    // own event reports under `requestContext.identity` — the same reading the api's own
    // socket makes of the same credential
    // ([`crate::service::websocket::transport`]). `None` for a handshake presenting none, and
    // for the seam that carries no context at all, which reaches no credential store to
    // resolve a key id in.
    let caller_identity = (credential == Credential::Authenticated)
        .then(|| super::invoke::sigv4_authentication::parts_of(req))
        .flatten()
        .and_then(|parts| {
            let resolved = super::invoke::sigv4_authentication::presented_principal(
                &parts,
                &super::authorization::PrincipalStores::of(engine),
                serving.map(::smithy_server_runtime::OperationContext::credential_store),
            )?;
            Some(event::CallerIdentity {
                user_arn: resolved.arn,
                account_id: resolved.account,
                principal_id: resolved.user_id,
                access_key: super::invoke::sigv4_authentication::presented_access_key_id(&parts)?,
            })
        });
    Ok(OfferedHandshake {
        connection: event::Connection {
            api_id: resolved.api.api_id.clone(),
            stage_name: stage.stage_name.clone(),
            connection_id: connection_id.clone(),
            region: resolved.api.region.clone(),
            connected_at: ::std::time::SystemTime::now(),
            headers: super::data_plane::header_field_values(req.headers().iter()),
            query_parameters: super::data_plane::query_parameter_values(req.uri()),
            stage_variables: stage.stage_variables.clone(),
            authorizer_context: None,
            authorizer_principal: None,
            caller_identity,
        },
        authorizer,
        connect: integration::select_route_key(
            &deployment.configuration,
            dispatch::CONNECT_ROUTE_KEY,
        ),
        admission: dispatch::admission(&deployment.configuration),
        announced: resolved.api.api_endpoint.clone(),
        request_id,
    })
}

/// The refusal the two AWAITED steps of a handshake's answer produce, or `None` for a
/// connection request they ADMITTED.
///
/// `callback` is the in-process transport they are performed over: the one the request being
/// served carried ([`serve_with_transport`]), or the one this service remembered for a seam
/// that carries none ([`serve`]). Which of the two it is changes nothing about the answer,
/// which is the point of sharing this.
async fn refused_by_the_decision(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    offered: OfferedHandshake,
) -> Option<RtResponse> {
    let mut connection = offered.connection;
    let request_id = offered.request_id;
    // Taken by value, so the two awaited steps below may still fill in what the authorizer
    // decided about this connection while the refusals name it.
    let connection_id = connection.connection_id.clone();
    let refused =
        |status: u16, message: &str| gateway_refusal(status, message, &connection_id, &request_id);
    if let Some((authorizer, identity)) = offered.authorizer {
        match connect_authorizer::decided(callback, &connection, &authorizer, &identity).await {
            Ok(decided) => {
                connection.authorizer_context = decided.context;
                connection.authorizer_principal = decided.principal_id;
            }
            Err((status, message)) => return Some(refused(status, message)),
        }
    }
    // No `$connect` route: there is nothing to refuse the connection, and no integration was
    // sent the connection request.
    let connect = offered.connect?;
    match integration::perform(
        callback,
        &connection,
        &connect,
        &event::Call::Connect,
        // The id of this connection request, as the event the integration is handed
        // reports it: the same id every refusal below names the call by, so what the
        // integration was told and what the client reads are one id.
        &request_id,
    )
    .await
    {
        Ok(answered) if dispatch::is_success_status(answered.status_code.as_deref()) => None,
        Ok(answered) => {
            // The status the integration answered, and the body it answered with it.
            tracing::info!(
                api_id = %connection.api_id,
                stage = %connection.stage_name,
                status = ?answered.status_code,
                "refusing a WebSocket opening handshake: the connection request's \
                 integration did not reply successfully"
            );
            Some(refused_by_the_connection_request(
                &answered,
                &connection_id,
                &request_id,
            ))
        }
        Err(unserved) => {
            tracing::info!(
                api_id = %connection.api_id,
                stage = %connection.stage_name,
                ?unserved,
                "refusing a WebSocket opening handshake: the connection request's \
                 integration produced no reply"
            );
            // The client reads the gateway's own sentence for a connection request whose
            // route produced no reply, whichever reason it was.
            Some(refused(UNPLACEABLE_STATUS, INTERNAL_MESSAGE))
        }
    }
}

/// What a handshake at the service endpoint OFFERED, read out of the store under one lock;
/// see [`offered_handshake`].
struct OfferedHandshake {
    connection: event::Connection,
    authorizer: Option<OwedDecision>,
    connect: Option<integration::Selected>,
    /// What the api's RECORDS ALONE say about the connection request, for the seam that
    /// reached no transport to obtain the backend's own decision over
    /// ([`refused_by_the_records`]).
    admission: dispatch::Admission,
    /// The address this api IS reached at, for the refusal an admitted handshake earns here.
    announced: String,
    /// The id of this connection REQUEST, minted with the connection's own and named by every
    /// answer about it: the event the `$connect` route's integration is handed reports it, and
    /// so does each refusal the two awaited steps produce.
    request_id: String,
}

/// The answer a handshake the CONNECTION REQUEST refused earns: the status its integration
/// answered, and that integration's own body — "the response body is the $connect
/// integration's own body bytes" — relayed as the bytes it returned.
fn refused_by_the_connection_request(
    answered: &integration::Answered,
    connection_id: &str,
    request_id: &str,
) -> RtResponse {
    let Some(status) = dispatch::reply_status(answered.status_code.as_deref()) else {
        // A reply naming no status names no decision at all.
        return gateway_refusal(
            UNPLACEABLE_STATUS,
            INTERNAL_MESSAGE,
            connection_id,
            request_id,
        );
    };
    let body = answered.payload.clone().unwrap_or_default();
    let length = body.len().to_string();
    let mut response = RtResponse::new(
        ::aws_smithy_runtime_api::http::StatusCode::try_from(status).unwrap_or(
            ::aws_smithy_runtime_api::http::StatusCode::try_from(UNPLACEABLE_STATUS)
                .expect("500 is a valid status code"),
        ),
        ::aws_smithy_types::body::SdkBody::from(body),
    );
    let _ = response.headers_mut().try_insert("content-length", length);
    response
}

/// The AUTHORIZER a connection request's own route still owes a decision from, and the
/// identity-source VALUES that decision is about and is keyed by.
pub(crate) type OwedDecision = (crate::state::Authorizer, Vec<String>);

/// The refusal a step of the handshake owes by itself: a status and the sentence it carries.
pub(crate) type HandshakeRefusal = (u16, &'static str);

/// The DECISION the connection request's authorization is still owed, or the refusal its
/// precondition already owes.
///
/// The authorization of a route is applied before anything that route fronts, so this is what
/// makes a refusal observable before any backend is reached: nothing the `$connect` route
/// targets is reached by a handshake refused here. Three refusals are computed here:
///
/// * a route whose `AuthorizationType` is `AWS_IAM` — "AWS_IAM for using AWS IAM permissions"
///   (`Route$AuthorizationType`) — needs a caller that presents a credential, and the two ways
///   it may not are a different class to the client: a handshake carrying NO credential at all
///   has yet to authenticate anybody, which is `403`
///   `{"message":"Missing Authentication Token"}`
///   ([`super::data_plane::MISSING_AUTHENTICATION_TOKEN_MESSAGE`]), while one carrying a
///   credential that did not AUTHENTICATE where this emulator could verify it
///   ([`super::invoke::sigv4_authentication`]) is `403` `{"message":"Forbidden"}`, with the
///   class written to this emulator's log instead. It is the same question the HTTP plane's
///   `AWS_IAM` route
///   asks of its own caller, asked here through the same reading, so a connection request to a
///   route AWS admits nobody to unsigned is not admitted here either. A credential that DID
///   authenticate is then AUTHORIZED, which is the second decision AWS takes for such a route:
///   `execute-api:Invoke` on this route's own `execute-api` ARN, for the principal that
///   credential speaks for. The decision is `invoke_withheld`'s, because each addressing of
///   this plane reaches the records that answer it its own way
///   ([`super::invoke::iam_invoke_authorization`]), and a caller IAM does not allow is the
///   same `403` `{"message":"Forbidden"}` class;
/// * an authorizer-backed route ([`crate::state::authorizer_type_authorizing`] pairs its
///   `AuthorizationType` with an authorizer type)
///   whose `AuthorizerId` names no authorizer of this api cannot be served at all — the
///   decision has no configuration to come from — which is a fault of the api's
///   configuration and not of the caller: `500`. The writers of a route refuse that
///   association ([`crate::state::UNRESOLVED_AUTHORIZER_MESSAGE`]), so this is a store
///   that lost the authorizer some other way and not a route a caller can create;
/// * an authorizer whose `IdentitySource` list is not satisfied by the request is `401`,
///   and its Lambda is NOT invoked: "These parameters are used to perform runtime
///   validation … by verifying all of the identity-related request parameters are present
///   in the request, not null, and non-empty. Only when this is true does the authorizer
///   invoke the authorizer Lambda function. Otherwise, it returns a 401 Unauthorized
///   response without calling the Lambda function" (`Authorizer$IdentitySource`).
///
/// `Ok(None)` is a handshake no authorizer decides — the `$connect` route's
/// `AuthorizationType` is `NONE` ("open access", which is what AWS serves such a handshake
/// anonymously under), it is `AWS_IAM` and the caller's credential was accepted AND allowed
/// the invoke, or the deployment holds no such route at all. `Ok(Some)`
/// is the authorizer whose function has yet to run and the identity-source VALUES its
/// decision is about ("API Gateway uses the identity sources as the cache key"), which the
/// caller then obtains over the transport it serves the connection request over
/// ([`connect_authorizer::decided`]).
///
/// The route read is the one the stage's DEPLOYMENT froze
/// ([`crate::state::Deployment::configuration`]), so a stage pinned to an older deployment
/// is authorized by the `$connect` route as it stood then; the authorizer that route names
/// is the api's current record of it, which is where authorizer configuration lives.
///
/// `credential` is the verdict on what the handshake PRESENTED, read by the caller because each
/// addressing of this plane is handed the request in its own shape: the service endpoint has the
/// built request and, where it is serving one, the context whose authenticator verifies a
/// signature, while the api's own socket read the handshake off the wire and builds that context
/// from the head it read and the handle it was opened with
/// ([`super::invoke::sigv4_authentication::credential_presented_to_a_socket`]). Both reach the
/// SAME authenticator and the SAME credential store, so a credential decides the same thing
/// whichever address the handshake was made at.
///
/// The work this adds per handshake is bounded, and so is the PRODUCT of its two factors:
/// the route is found by one scan of the deployed routes, capped at
/// [`crate::state::MAX_ROUTES_PER_API`]; the request's query string is decoded ONCE into
/// [`query_parameters`], never once per identity source; and the identity sources then
/// looked up in it are capped at [`crate::state::MAX_IDENTITY_SOURCES_PER_AUTHORIZER`] by
/// the create that stored them.
pub(crate) fn connect_authorization<H, W>(
    api: &Api,
    stage: &Stage,
    deployed: &crate::state::DeployedConfiguration,
    header: H,
    uri: &str,
    credential: Credential,
    invoke_withheld: W,
) -> Result<Option<OwedDecision>, HandshakeRefusal>
where
    H: Fn(&str) -> Option<String>,
    W: Fn(&str) -> Option<String>,
{
    let Some(route) = deployed
        .routes
        .values()
        .find(|route| route.route_key == CONNECT_ROUTE_KEY)
    else {
        return Ok(None);
    };
    if route.authorization_type == super::invoke::AUTHORIZATION_AWS_IAM {
        return match credential {
            Credential::Authenticated => {
                // The credential names a principal, so the second decision follows:
                // `execute-api:Invoke` on the `$connect` route's own `execute-api` ARN — the
                // same resource a Lambda authorizer's policy document is matched against for
                // this route — for that principal. A caller IAM does not allow is the
                // forbidden class, with nothing the route fronts reached.
                let route_arn = super::invoke::request_authorizer::websocket_route_arn(
                    &api.region,
                    &api.api_id,
                    &stage.stage_name,
                    &route.route_key,
                );
                match invoke_withheld(&route_arn) {
                    None => Ok(None),
                    Some(withheld) => {
                        tracing::info!(
                            api_id = %api.api_id,
                            stage = %stage.stage_name,
                            route_key = %route.route_key,
                            route_arn = %route_arn,
                            refused = %withheld,
                            "refusing a WebSocket opening handshake: IAM does not allow its \
                             caller to invoke this AWS_IAM connection request's route"
                        );
                        Err((FORBIDDEN_STATUS, FORBIDDEN_MESSAGE))
                    }
                }
            }
            Credential::Absent => {
                tracing::info!(
                    api_id = %api.api_id,
                    stage = %stage.stage_name,
                    route_key = %route.route_key,
                    "refusing a WebSocket opening handshake: its AWS_IAM connection request \
                     presented no credential"
                );
                // A handshake carrying NOTHING to authenticate is the missing-token class,
                // not the forbidden one: the client has yet to sign its request at all
                // ([`super::data_plane::MISSING_AUTHENTICATION_TOKEN_MESSAGE`]).
                Err((FORBIDDEN_STATUS, MISSING_AUTHENTICATION_TOKEN_MESSAGE))
            }
            Credential::Unauthenticated(class) => {
                tracing::info!(
                    api_id = %api.api_id,
                    stage = %stage.stage_name,
                    route_key = %route.route_key,
                    refused = %class,
                    "refusing a WebSocket opening handshake: the credential its AWS_IAM \
                     connection request presented did not authenticate"
                );
                // A credential WAS presented and did not admit the call, which is the
                // forbidden class.
                Err((FORBIDDEN_STATUS, FORBIDDEN_MESSAGE))
            }
        };
    }
    if crate::state::authorizer_type_authorizing(&route.authorization_type).is_none() {
        // `NONE` is "open access", which is what AWS serves such a handshake anonymously
        // under, so it has no authorization this module can apply. The other type that
        // pairing names, `JWT`, cannot reach this data plane: a JWT authorizer is "supported
        // only for HTTP APIs" and `validate_authorizer_config` refuses one on a WEBSOCKET
        // api, so the identity-source rule below is only ever applied to the `REQUEST`
        // authorizers it is the rule for.
        return Ok(None);
    }
    let Some(authorizer) = route
        .authorizer_id
        .as_deref()
        .and_then(|authorizer_id| api.authorizers.get(authorizer_id))
    else {
        tracing::warn!(
            api_id = %api.api_id,
            route_key = %route.route_key,
            authorization_type = %route.authorization_type,
            authorizer_id = ?route.authorizer_id,
            "the connection request's route is authorized by an authorizer this api does \
             not hold"
        );
        return Err((UNPLACEABLE_STATUS, INTERNAL_MESSAGE));
    };
    let query_parameters = query_parameters(uri);
    let absent: Vec<&str> = authorizer
        .identity_source
        .iter()
        .filter(|identity_source| {
            !presents_identity_source(
                identity_source,
                &header,
                &query_parameters,
                &stage.stage_variables,
            )
        })
        .map(String::as_str)
        .collect();
    if !absent.is_empty() {
        tracing::info!(
            api_id = %api.api_id,
            stage = %stage.stage_name,
            authorizer_id = %authorizer.authorizer_id,
            absent = ?absent,
            "refusing a WebSocket opening handshake: an identity source of the connection \
             request's authorizer is absent, so the authorizer is not invoked"
        );
        return Err((UNAUTHORIZED_STATUS, UNAUTHORIZED_MESSAGE));
    }
    // Every identity source is there, so the authorizer's own function decides. The VALUES
    // travel with the decision, which is what it is cached under.
    let identity = authorizer
        .identity_source
        .iter()
        .map(|identity_source| {
            presented_identity(
                identity_source,
                &header,
                &query_parameters,
                &stage.stage_variables,
            )
        })
        .collect();
    Ok(Some((authorizer.clone(), identity)))
}

/// The VALUE the handshake presents for one identity source, as the cache key carries it.
///
/// The three request-bound spellings are read — a header, a query string parameter and a
/// stage variable, the parts `Authorizer$IdentitySource` names — and anything else presents
/// the empty value, which is what the precondition above already admitted it as (a context
/// parameter, which every call has).
fn presented_identity<H>(
    identity_source: &str,
    header: H,
    query_parameters: &std::collections::BTreeMap<String, String>,
    stage_variables: &std::collections::BTreeMap<String, String>,
) -> String
where
    H: Fn(&str) -> Option<String>,
{
    if let Some(value) =
        super::data_plane::identity_source_value(identity_source, header, query_parameters)
    {
        return value;
    }
    super::data_plane::parameter_name(
        identity_source.trim(),
        super::data_plane::STAGE_VARIABLE_IDENTITY_SOURCES,
    )
    .and_then(|name| stage_variables.get(name).cloned())
    .unwrap_or_default()
}

/// Whether a comma-separated HTTP field value carries `token`, compared
/// case-insensitively.
fn has_token(field: &str, token: &str) -> bool {
    field
        .split(',')
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(token))
}

#[cfg(test)]
mod tests {
    //! The pure rule this module owns that a wire test cannot vary cheaply: which request
    //! is an RFC 6455 opening handshake. The readings it SHARES with the HTTP data plane
    //! are pinned in [`super::super::data_plane`], and the served behaviour end to end in
    //! `tests/all/websocket_handshake_data_plane.rs`.

    use super::*;

    /// A handshake addressed at `host` with `path`, carrying the three fields of RFC 6455
    /// §4.1 as `connection` / `upgrade` / `key` spell them.
    fn handshake<'r>(
        method: &'r str,
        host: &'r str,
        path: &'r str,
        connection: Option<&'r str>,
        upgrade: Option<&'r str>,
        key: Option<&'r str>,
    ) -> Handshake<'r> {
        Handshake {
            method,
            host,
            path,
            connection,
            upgrade,
            key,
        }
    }

    #[test]
    fn only_an_rfc_6455_opening_handshake_is_one() {
        let key = Some("dGhlIHNhbXBsZSBub25jZQ==");
        let cases: &[(&str, bool, Handshake<'_>)] = &[
            (
                "the three fields a client library sends",
                true,
                handshake("GET", "host", "/prod", Some("Upgrade"), Some("websocket"), key),
            ),
            (
                "a Connection field carrying more than one token",
                true,
                handshake(
                    "GET",
                    "host",
                    "/prod",
                    Some("keep-alive, Upgrade"),
                    Some("WebSocket"),
                    key,
                ),
            ),
            (
                "the fields in lower case, as HTTP/1.1 allows",
                true,
                handshake("get", "host", "/prod", Some("upgrade"), Some("websocket"), key),
            ),
            (
                "no upgrade asked for: an ordinary GET on the stage path",
                false,
                handshake("GET", "host", "/prod", Some("keep-alive"), None, None),
            ),
            (
                "an upgrade to another protocol",
                false,
                handshake("GET", "host", "/prod", Some("Upgrade"), Some("h2c"), None),
            ),
            (
                "the handshake fields without a key",
                false,
                handshake("GET", "host", "/prod", Some("Upgrade"), Some("websocket"), None),
            ),
            (
                "an empty key",
                false,
                handshake("GET", "host", "/prod", Some("Upgrade"), Some("websocket"), Some("  ")),
            ),
            (
                "a POST carrying the handshake fields",
                false,
                handshake("POST", "host", "/prod", Some("Upgrade"), Some("websocket"), key),
            ),
        ];
        for (case, expected, request) in cases {
            assert_eq!(
                request.is_opening(),
                *expected,
                "case {case:?}: expected is_opening() to be {expected}, got {:?}",
                request
            );
        }
    }

    #[test]
    fn the_connections_path_space_is_not_a_stage_handshake() {
        let key = Some("dGhlIHNhbXBsZSBub25jZQ==");
        for path in [
            "/@connections/abc",
            "/prod/@connections/abc",
            "/@connections",
        ] {
            let request = handshake("GET", "host", path, Some("Upgrade"), Some("websocket"), key);
            assert!(
                request.addresses_connections(),
                "case {path:?}: the @connections space belongs to ApiGatewayManagementApi"
            );
        }
        for path in ["/prod", "/prod/connections/abc", "/@connectionsx/abc"] {
            let request = handshake("GET", "host", path, Some("Upgrade"), Some("websocket"), key);
            assert!(
                !request.addresses_connections(),
                "case {path:?}: expected a stage path, not the @connections space"
            );
        }
    }
}
