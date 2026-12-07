// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-iotdataplane-iotmoonrakerservice` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. The default returns `None`, so every request resolves through the
//!   generated routing table. Return `Some(op)` to route one yourself.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. The default returns `None`, keeping the framework's
//!   wording. See the inline note on that method for how to reword.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## The media type a shadow document is announced with
//!
//! The data plane answers a request whose response body is a shadow state document
//! with `content-type: application/json`: the body IS a JSON document, and a client
//! or proxy decides whether to decode it from that header. On the wire that document
//! is the `JsonDocument` blob these operations bind as their `@httpPayload`
//! (`smithy_query(query="shape", shape="GetThingShadowResponse,UpdateThingShadowResponse,DeleteThingShadowResponse,JsonDocument")`),
//! and restJson1's generic default for a bound blob — `application/octet-stream` —
//! describes opaque bytes, not a JSON document. `override_protocol` below therefore
//! serves a protocol that is the model's restJson1 in every respect except one: a
//! response whose `@httpPayload` is this service's `JsonDocument` shape is announced
//! as `application/json`. Every other response, including the blob members
//! `GetRetainedMessage` carries in its JSON body, keeps exactly what the model's
//! protocol produces.
//!
//! ## The authorization decision in front of every operation
//!
//! AWS answers the IAM decision at the layer in FRONT of a service, before the request's
//! own shape is looked at, so every request this service serves passes through
//! [`AuthorizationGate`] first: a caller whose identity-based policies do not allow
//! `iot:<OperationName>` on the resource the request addresses is refused
//! `ForbiddenException` (HTTP 403) and the call performs nothing — no message is
//! published, no rule runs and no shadow moves ([`authorization`]). `override_operation`
//! is the only seam that can run ahead of the framework's deserialize -> validate ->
//! handle walk, which is why the gate is picked there; every request it does not refuse
//! is served by the modelled operation the request's own routing key names.
//!
//! ## The caller every request this plane serves carries
//!
//! AWS publishes ONE host for an account's data endpoint and serves these REST routes on it to
//! two callers: an API caller, which signs its request with a credential of the account and is
//! governed by that identity's IAM policies ([`authorization`]), and a DEVICE, whose X.509
//! client certificate is the principal, which presents no SigV4 credential at all and is
//! governed by the IoT policies attached to that principal ([`device_routes`]). A device call
//! names no service in any of the three signals the framework resolves one from, so
//! `can_handle` claims it on the ROUTE this model binds — the way AWS dispatches a REST
//! request that carries nothing naming a service — and the decision in front of it is the IoT
//! policies', not IAM's.
//!
//! This emulator cannot authenticate the certificate itself: the core terminates every TLS
//! handshake with a server configuration built with no client authentication, so no
//! certificate is requested and none reaches a handler. A device call therefore presents no
//! principal, no policy is in effect for it and it is refused — but it is refused BY this
//! plane, on authorization grounds, having published nothing, rather than answered as a
//! request that addresses no service at all.
//!
//! ## How a request the front door refuses is worded
//!
//! A request the framework refuses before any handler runs — a value outside a modelled
//! bound, a `@required` member that is absent, a value its modelled type cannot read — is
//! worded by this plane itself, and the whole of that is [`input_validation`]: the error
//! class and the sentence are chosen at `override_refusal` and over the rendered response,
//! because that seam is handed the violations alone. The names this plane addresses a
//! resource by each have their own fixed sentence there, every value an operation weighs for
//! itself is stated in that operation's own sentence, and every failure body it answers
//! carries the `traceId` member beside `message`.
//!
//! ## The page a listing is asked for
//!
//! One bound the model declares is not a bound on the REQUEST: the largest page the
//! named-shadow listing answers. A request asking for a bigger page is served that page
//! rather than refused, which the framework's walk cannot do once the model's own bound has
//! refused it — so the page is read off the request and capped ahead of the walk
//! ([`page_bounds`]), in the one seam that runs there.
//!
//! ## The topic a message request names
//!
//! An MQTT topic name is HIERARCHICAL, and the two routes that address a message by its topic
//! carry that whole name as the last element of their path — so a request names its topic in
//! everything after the collection segment, however many levels the name has. The model spells
//! those labels non-greedily, which the framework's matcher reads as exactly one segment, so
//! the name is collapsed into that one segment ahead of the walk ([`topic_routes`]), in the
//! same seam, and routing, validation, the authorization decision and the handler all read the
//! topic the caller named.
//!
//! ## A request line this plane routes nowhere
//!
//! A method a URI does not bind, and a path no route covers, are a client's mistake about the
//! API's shape rather than a gap in this emulator: such a request is answered 404 in this
//! plane's own envelope ([`unrouted_requests`]) at `override_routing_error`, the seam the
//! framework reaches for a request that named no operation.

use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Refusal, Refused,
    Service,
};
use std::sync::Arc;

/// Whether IAM lets the principal a request speaks for perform the action it asks for, taken
/// in front of every operation of this service ([`AuthorizationGate`]).
pub mod authorization;

/// The DEVICE half of this plane: the routes a thing's own client addresses, which name no
/// service and present no SigV4 credential, and the IoT policies that decide them
/// ([`device_routes`]).
pub mod device_routes;

/// How this plane words a request the framework refused before any handler ran, and the
/// envelope every failure it answers is completed in ([`input_validation`]).
pub mod input_validation;

/// The page a listing is asked for, where the largest page the service answers is a ceiling
/// on the page rather than a bound on the request ([`page_bounds`]).
pub mod page_bounds;

/// The MQTT topic a request names in its path, which spans the whole remaining path because
/// a topic name is hierarchical ([`topic_routes`]).
pub mod topic_routes;

/// What this plane answers a request whose method and URI it binds to no operation
/// ([`unrouted_requests`]).
pub mod unrouted_requests;

use aws_smithy_runtime_api::http::{Request as WireRequest, Response as WireResponse};
use aws_smithy_schema::{Schema, ShapeType};
use aws_smithy_schema_server::{ProtocolError, ServerProtocol};

/// The media type the data plane announces for a shadow state document.
const JSON_DOCUMENT_MEDIA_TYPE: &str = "application/json";

/// Every output shape of this service whose `@httpPayload` member targets the
/// `JsonDocument` shape.
///
/// Source: `smithy_query(query="shape", shape="GetThingShadowResponse,
/// UpdateThingShadowResponse,DeleteThingShadowResponse,JsonDocument")` — each
/// declares the single member `payload` with `target: JsonDocument`,
/// `httpPayload: true`, `type: blob`, and `JsonDocument` is a `blob`. No other
/// operation of this service binds a `@httpPayload` in its output
/// (`smithy_query(query="digest")` lists all 11), so this is the complete set. The
/// set is recorded as output shapes because a runtime `Schema` member carries its
/// target's TYPE but not its target's shape id, so `JsonDocument` cannot be told
/// from any other blob at serialize time.
const JSON_DOCUMENT_PAYLOAD_OUTPUTS: &[&str] = &[
    "DeleteThingShadowResponse",
    "GetThingShadowResponse",
    "UpdateThingShadowResponse",
];

/// True when this output shape's response body is a `JsonDocument` — a
/// `@httpPayload` blob member on one of the shapes [`JSON_DOCUMENT_PAYLOAD_OUTPUTS`]
/// names. Both halves are required: the shape must be one the model gives a
/// `JsonDocument` payload, and the schema it is serialized against must still bind
/// that payload as a blob.
fn carries_json_document(output_schema: &Schema) -> bool {
    let id = output_schema.shape_id();
    if id.namespace() != "com.amazonaws.iotdataplane"
        || !JSON_DOCUMENT_PAYLOAD_OUTPUTS.contains(&id.shape_name())
    {
        return false;
    }
    output_schema
        .members()
        .iter()
        .any(|member| member.http_payload().is_some() && member.shape_type() == ShapeType::Blob)
}

/// The `com-amazonaws-iotdataplane-iotmoonrakerservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with the FRONT DOOR's refusal of a DEVICE call worded as this
    /// plane's own authorization refusal ([`device_routes::DeviceCallDefinition`]): the
    /// authentication layer reaches such a call before the gate does, and its verdict is about
    /// a SigV4 credential a device call never presents.
    entry: device_routes::DeviceCallDefinition<crate::ServiceDefinition<Eng>>,
    /// THE AUTHORIZATION GATE every request of this service passes through, which serves the
    /// modelled operation the request named once IAM permits the action
    /// ([`AuthorizationGate`]).
    gate: AuthorizationGate<Eng>,
}

/// THE GATE every request this service serves passes through, as an operation the dispatch
/// path can run: whether IAM permits the ACTION the request named
/// ([`authorization::authorize`]).
///
/// The order is AWS's: authorization is decided by the IAM layer in FRONT of the service, so it
/// is answered before anything about the request's own resource is resolved, let alone
/// deserialized or constraint-checked. A request it does not refuse is handed to the modelled
/// operation the request named, through the envelope wrapper that completes what the walk
/// renders ([`input_validation::REFUSAL_ENVELOPE`], which resolves the same routing table), so
/// it is served by exactly the centralized deserialize -> validate -> handle walk every other
/// request takes: the gate changes WHICH refusal comes first, not whether the modelled
/// constraints are enforced.
///
/// It names no operation of its own, because the operation is the routing key the request
/// carries: ONE gate stands in front of all of this service's operations, and the action it
/// judges is that key under AWS IoT Core's own IAM prefix.
pub struct AuthorizationGate<Eng> {
    /// The same shared engine the entry constructed each operation from, so the decision reads
    /// the account's own IAM and STS stores rather than a second copy of them.
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> AuthorizationGate<Eng> {
    /// A gate on the shared engine.
    fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for AuthorizationGate<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r WireRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, WireResponse> {
        Box::pin(async move {
            // The operation the request named, read exactly as dispatch reads it: the routing
            // key this service's protocol resolves from the request line. It is the ACTION the
            // IAM decision is about, and the key the modelled operation is wired under.
            //
            // Read off the request as the WALK will read it: the hierarchical MQTT topic a
            // message request names is collapsed into the one path segment the model's own
            // label stands at first, so this request routes, validates and is authorized as
            // the topic the caller named ([`topic_routes`]). A request that already routes is
            // served exactly as it arrived, and so is every request that names no topic.
            let collapsed = match svc.definition().protocol().routing_key(req) {
                Ok(_key) => None,
                Err(_unrouted) => topic_routes::collapsed_topic_label(req),
            };
            let req: &WireRequest = collapsed.as_ref().unwrap_or(req);
            let Ok(operation) = svc.definition().protocol().routing_key(req) else {
                // `override_operation` picks this gate only for a request whose key resolves,
                // so this is unreachable; answered as the request naming no modelled
                // operation, which is what it would be.
                return unrouted_requests::not_found_response(req);
            };
            // The resource the request ADDRESSES, in the Region it was signed for, which is
            // the Region segment of the ARN a statement about it names. The Region is read the
            // way the registry beside this plane reads it, so a thing or a topic is named by
            // the ARN that service mints for the same request.
            let resource = authorization::judged_resource(
                &::service_com_amazonaws_iot_awsiotservice::state::request_region(ctx.parts()),
                operation,
                ::service_common::request_path(req.uri()),
            );
            // IAM's decision, taken before the operation reads or writes anything. A refused
            // request never reaches the delegate, so it publishes nothing and moves nothing.
            // The answer states no reason — see [`authorization`] — so the sentence IAM
            // refused with goes to this service's own log instead.
            //
            // WHICH decision is taken is decided by WHO the request is from, as AWS decides
            // it: a call presenting a SigV4 credential speaks for an identity of the account
            // and is governed by that identity's IAM policies, while a DEVICE call presents
            // none — its principal is the client certificate of its mutual-TLS connection —
            // and is governed by the IoT policies in effect for that principal
            // ([`device_routes`]). Both are refused the same way, because both are the one
            // answer this plane is recorded to give a call it is not authorized to perform.
            let refused = if device_routes::is_device_call(ctx.parts()) {
                device_routes::authorized(&*self.engine, ctx.parts(), operation, &resource)
                    .err()
                    .map(|denial| denial.reason)
            } else {
                authorization::authorize(&*self.engine, ctx, operation, &resource)
                    .err()
                    .map(|denial| denial.reason)
            };
            if let Some(reason) = refused {
                ::tracing::debug!(
                    operation,
                    reason = %reason,
                    "an iot data plane request was refused by the policies in effect for its caller"
                );
                return authorization::refusal_response();
            }
            // The modelled operation the request named, served through the wrapper that
            // completes the envelope this plane writes every failure in: it resolves the
            // same routing table this gate would, so the whole deserialize -> validate ->
            // handle walk, every handler's answer and every modelled status stay the
            // framework's ([`input_validation`]).
            //
            // The one thing read off the request first is the PAGE a listing is asked for,
            // where the largest page the operation answers is a ceiling on the page rather
            // than a bound on the request ([`page_bounds`]): such a request is served the
            // page the listing answers, and every other request is served exactly as it
            // arrived.
            match page_bounds::capped_page_size(operation, req) {
                Some(capped) => {
                    input_validation::REFUSAL_ENVELOPE
                        .run(svc, &capped, ctx)
                        .await
                }
                None => input_validation::REFUSAL_ENVELOPE.run(svc, req, ctx).await,
            }
        })
    }

    /// `None`, NOT an empty list: the request is still signed as the operation the MODEL names,
    /// so wrapping every operation in this gate changes which schemes sign none of them.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: device_routes::DeviceCallDefinition::new(crate::ServiceDefinition::new(
                Arc::clone(&engine),
            )),
            gate: AuthorizationGate::new(engine),
        }
    }
}

/// The protocol this service answers modeled requests in: the model's restJson1,
/// with the one media-type correction the module docs state.
///
/// It is implemented on the service itself because the model-derived protocol it
/// delegates to is owned by the generated entry and reached by reference
/// (`self.entry.protocol()`), and [`Service::override_protocol`] hands back a borrow
/// of `&self` — so there is one protocol instance, the generated one, and no second
/// route table to drift from the model.
impl<Eng: Send + Sync + 'static> ServerProtocol for EmulatedService<Eng> {
    type Request = WireRequest;
    type Response = WireResponse;

    fn protocol_id(&self) -> &aws_smithy_schema::ShapeId {
        self.entry.protocol().protocol_id()
    }

    fn routing_key<'a>(&self, request: &'a WireRequest) -> Result<&'a str, ProtocolError> {
        self.entry.protocol().routing_key(request)
    }

    fn deserialize_input<'a>(
        &self,
        request: &'a WireRequest,
        input_schema: &Schema,
    ) -> Result<Box<dyn aws_smithy_schema::serde::ShapeDeserializer + 'a>, ProtocolError> {
        self.entry
            .protocol()
            .deserialize_input(request, input_schema)
    }

    fn serialize_output(
        &self,
        output: &dyn aws_smithy_schema::serde::SerializableStruct,
        output_schema: &Schema,
        operation_name: &str,
        success_status: u16,
    ) -> Result<WireResponse, ProtocolError> {
        let mut response = self.entry.protocol().serialize_output(
            output,
            output_schema,
            operation_name,
            success_status,
        )?;
        // The body the protocol just wrote is the `JsonDocument` payload verbatim, so
        // only the media type announcing it changes — never the bytes, the status or
        // any other header.
        if carries_json_document(output_schema) {
            response
                .headers_mut()
                .insert("content-type", JSON_DOCUMENT_MEDIA_TYPE);
        }
        Ok(response)
    }

    fn serialize_error(
        &self,
        error: &dyn aws_smithy_schema::serde::SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<WireResponse, ProtocolError> {
        // A modelled failure carries no `@httpPayload`: it is the protocol's JSON
        // error envelope, which already announces `application/json`.
        self.entry
            .protocol()
            .serialize_error(error, error_schema, error_code, http_status)
    }

    fn serialize_event_stream_message(
        &self,
        event_type: &str,
        is_exception: bool,
        event: &dyn aws_smithy_schema::serde::SerializableStruct,
        event_schema: &Schema,
    ) -> Result<WireResponse, ProtocolError> {
        self.entry.protocol().serialize_event_stream_message(
            event_type,
            is_exception,
            event,
            event_schema,
        )
    }
}

/// `ServerProtocol` requires `Debug`; the generated entry is not `Debug`, so this
/// names the protocol being served rather than the service's internals.
impl<Eng: Send + Sync + 'static> std::fmt::Debug for EmulatedService<Eng> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmulatedService")
            .field("protocol", &self.entry.protocol().protocol_id())
            .field("json_document_payloads", &JSON_DOCUMENT_PAYLOAD_OUTPUTS)
            .field("action_prefix", &authorization::ACTION_PREFIX)
            .finish()
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        //
        // Beside it, the DEVICE half of this plane: a request that names no service at all
        // and addresses a route this model binds is a thing's own call on the account's data
        // endpoint, which carries no credential scope to name a service by
        // ([`device_routes`]). It is claimed on that route, as AWS dispatches a REST request
        // that names no service, and still authorized before any operation runs.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => device_routes::claims_device_route(parts, &self.entry),
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // THE AUTHORIZATION GATE, and the only seam it can run in: a request is authorized
        // before its shape is validated, because the framework's centralized walk is
        // deserialize -> validate -> handle and a handler therefore runs only AFTER
        // modelled-constraint enforcement, while AWS answers the IAM decision in front of all
        // of it ([`AuthorizationGate`]). NOT a re-route: the gate serves the very operation
        // the model's own routing key names, so a key the model does not name resolves to
        // `None` here exactly as it does in the generated table.
        //
        // The one request the table does not name that is still this service's is one where
        // the only thing in the way is the HIERARCHY of the MQTT topic it names: that label
        // spans the rest of the path, which the model's non-greedy spelling does not say
        // ([`topic_routes`]). It is claimed when the collapsed request line names an
        // operation, which is the very operation the gate then serves; every other
        // unroutable request is declined here exactly as the generated table declines it.
        if self.entry.protocol().routing_key(req).is_err() {
            let collapsed = topic_routes::collapsed_topic_label(req)?;
            self.entry.protocol().routing_key(&collapsed).ok()?;
        }
        Some(&self.gate as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this service
        // reword it. WHAT this plane states for each class of refusal, and the envelope
        // it completes the rendered answer in, are [`input_validation`] — the one place
        // that wording lives, because the body it chooses here is finished at the other
        // seam.
        //
        // The conditions a HANDLER reports are a different thing and keep their own
        // specific text (`crate::state` holds that catalog): they are the service's own
        // rules, not the front door's.
        input_validation::stated_refusal(refusal)
    }

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // Every response a modeled operation of this service produces is serialized
        // by the protocol returned here, so this is the one place the media type it
        // announces is decided. See the module docs: a shadow state document — the
        // `JsonDocument` blob these operations bind as their `@httpPayload` — is
        // announced `application/json`, and every other response is left exactly as
        // the model's restJson1 protocol renders it.
        Some(self)
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. A method a URI does not bind, and a path no route
        // covers, are a client's mistake about the API's shape rather than a gap in this
        // emulator, so this plane answers them 404 in its own envelope rather than taking
        // the framework's REST default of 501 `NotImplemented`
        // ([`unrouted_requests`]).
        Some(unrouted_requests::not_found_response(req))
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }
}
