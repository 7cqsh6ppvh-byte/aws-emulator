// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice` service: how it claims requests and how it words the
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
//! Six opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. Here it answers the SAME two modelled operations under the SAME
//!   model-derived keys, each wrapped in [`unenforced_member_patterns::Relaxed`], so a
//!   request the framework's constraint walk would refuse only for a character class this
//!   service does not apply is served instead of refused.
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
//! - `override_protocol` — the codec the modelled sequence reads and answers in.
//!   Here it is this endpoint's own `restJson1`, whose success document states
//!   every body member of the output shape ([`stated_output_members`]).
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.

use smithy_server_runtime::{
    http, ErasedOperation, ErasedServiceDefinition, OperationRoutingTable, Refusal, Refused,
    Service,
};
use service_common::front_door::FrontDoorTable;
use std::sync::Arc;

/// Which of the model's requirements the layer ahead of this service applies, and how it
/// words a body that breaks one.
pub mod body_rejection;
/// How this data plane words a `ChannelARN` it cannot serve — the one wording both
/// routes and this file's boundary refusal state.
pub mod channel_refusal;
/// Where a failure of this endpoint names its error shape, and which shape each layer names
/// there.
pub mod error_type_locator;
/// What the body of a failure this endpoint answers carries, and where it names its error
/// shape.
pub mod rest_json_error_body;
/// Which members a success document of this endpoint states, and what it states for one the
/// service has no value for.
pub mod stated_output_members;
/// The modelled requirements this service declares and does not apply.
pub mod unenforced_member_patterns;
/// The socket a signaling channel's peers meet on: the channel's own WebSocket data
/// plane, which no buffered request-and-response seam can carry.
pub mod wss;

use channel_refusal::INVALID_ARGUMENT;
use rest_json_error_body::{ServedErrorBody, ServedErrorBodyDefinition};
use unenforced_member_patterns::Relaxed;

/// Whether this service serves the request these `parts` came from.
///
/// `emulator_server::can_handle_based_on_route_key_and_path` is the agent-immutable
/// owner of this rule, and it is CALLED here rather than re-implemented: the request's
/// routing key must match this service's signing name AND its first URI path segment
/// must be one the generated, model-derived `ROUTE_PATH_SEGMENTS` declares, by exact
/// segment equality.
///
/// That path conjunct is what separates services sharing one SigV4 signing name. FIVE
/// emulated services sign as `kinesisvideo` and are addressed by that one endpoint
/// prefix — this signaling endpoint, the Kinesis Video control plane, Media, Archived
/// Media and WebRTC Storage — so the routing key alone matches all five and the
/// router, which refuses rather than guesses, answers `500 AmbiguousService` for ALL
/// of them: a code no AWS model carries. Their modelled path spaces are DISJOINT at
/// the first segment (`v1` here; `createStream`/`listTagsForStream`/… in the control
/// plane; `getMedia` in Media; `getClip`/`getHLSStreamingSessionURL`/`listFragments`
/// in Archived Media; `joinStorageSession` in WebRTC Storage), which is exactly the
/// case this framework discriminator exists for.
///
/// The helper takes a whole `http::Request` while [`Service::can_handle`] is handed
/// only the request's parts, so the two things it reads — the URI and the headers —
/// are re-presented to it as a bodiless request. It reads neither the body nor the
/// method, so nothing it decides on is missing.
fn can_handle_parts(parts: &http::request::Parts) -> bool {
    let Ok(mut request) = http::Request::builder()
        .uri(parts.uri.clone())
        .body(bytes::Bytes::new())
    else {
        return false;
    };
    *request.headers_mut() = parts.headers.clone();
    emulator_server::can_handle_based_on_route_key_and_path(
        &request,
        crate::ROUTE_KEY,
        crate::ROUTE_PATH_SEGMENTS,
    )
}

/// The `com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with the error body of every response it renders itself — the
    /// front door's refusal of a body, this service's own wording for a refusal the framework
    /// raised, a routing failure, a transport failure — carrying the error shape's modelled
    /// members and nothing else ([`rest_json_error_body`]); which shape each of them names is
    /// [`error_type_locator`]'s.
    entry: ServedErrorBodyDefinition<crate::ServiceDefinition<Eng>>,
    /// The same two modelled operations, each served behind this endpoint's FRONT DOOR and,
    /// behind that door, in front of the framework's constraint walk ([`Relaxed`]) and then
    /// behind the layer that serves this endpoint's error body ([`ServedErrorBody`]) — keyed
    /// by the model-derived name the generated table itself is read by.
    front_door: OperationRoutingTable,
    /// The codec the modelled sequence of either operation reads and answers in: this
    /// endpoint's own `restJson1`, whose success document states every body member of the
    /// output shape ([`stated_output_members`]). Built once, here, because
    /// [`Service::override_protocol`] hands back a borrow of it.
    protocol: stated_output_members::StatedOutputRestJson,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    ///
    /// Each operation is ALSO constructed into [`Self::front_door`], through the shared
    /// wrapping loop (`service_common::front_door::FrontDoorTable`), so a body this
    /// endpoint's validator refuses is answered by that module's own wording — asked about
    /// the violations this endpoint APPLIES ([`body_rejection::applied_body_wording`]) — and
    /// a request whose violations are all requirements it does not apply reaches
    /// [`Relaxed`] behind the door and is served. Both tables hold one operation per
    /// modelled name; the wrapped one is what [`Service::override_operation`] answers from,
    /// so every request is served through it. Innermost of that stack is [`ServedErrorBody`],
    /// so each of the two operations' own answers — a success untouched, each modelled error —
    /// carries the error body this endpoint's wire carries ([`rest_json_error_body`]).
    pub fn new(engine: Arc<Eng>) -> Self {
        let mut front_door = FrontDoorTable::worded(body_rejection::applied_body_wording);
        front_door
            .serve(ServedErrorBody::new(Relaxed::new(
                crate::ops::get_ice_server_config::GetIceServerConfig::new(Arc::clone(&engine)),
            )))
            .serve(ServedErrorBody::new(Relaxed::new(
                crate::ops::send_alexa_offer_to_master::SendAlexaOfferToMaster::new(Arc::clone(
                    &engine,
                )),
            )));
        Self {
            entry: ServedErrorBodyDefinition::new(crate::ServiceDefinition::new(engine)),
            front_door: front_door.finish(),
            protocol: stated_output_members::StatedOutputRestJson::new(),
        }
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
        // Delegated to the framework's own predicate — see [`can_handle_parts`]: this
        // service's signing name (`kinesisvideo`) is shared with the Kinesis Video
        // control plane, Media, Archived Media and WebRTC Storage, so the claim is the
        // routing key AND the model-derived first URI path segment. Matching on the
        // signing name alone would have five services claim every `kinesisvideo`
        // request, which the router answers with 500 `AmbiguousService` instead of
        // serving any of them.
        can_handle_parts(parts)
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — wrapped in this endpoint's front
        // door, and inside it in the layer that serves a request the constraint walk would
        // refuse only for a requirement this endpoint does not apply
        // ([`unenforced_member_patterns`]). A key the model does not name resolves to `None`
        // here exactly as it does in the generated table, so the router's routing-error path
        // is unchanged.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.front_door.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // This service models no `ValidationException`, which is the code the framework
        // would otherwise name for a value that breaks a modelled constraint. Its own
        // error for that is `InvalidArgumentException` — "The value for this input
        // parameter is invalid" — which both operations declare, and which is what a
        // handler answers for the same class of bad input it checks itself (an ARN that
        // is not a signaling-channel ARN). Both the code and the message are replaced,
        // so a client branching on the code sees one code for one logical failure.
        //
        // An authentication refusal keeps the framework's wording: it is refused before
        // this service is reached, and the modelled `NotAuthorizedException` is the
        // authorization answer, not the authentication one.
        //
        // A value outside a member's modelled `@length`, or outside an enumerated type's
        // value set, is refused by the layer AHEAD of this service — the front door each
        // operation is served behind ([`body_rejection`]) — so what reaches this seam is a
        // refusal that door left to the layers behind it: a member the request omits, or a
        // body the codec itself could not read.
        //
        // Those keep this service's modelled wording, worded over the violations it APPLIES
        // alone, so a refusal never states a requirement this service does not apply
        // ([`unenforced_member_patterns`]) — and a `ChannelARN` outside the modelled ARN
        // expression reaches the handler, which refuses it in this service's own sentence
        // for that member.
        match refusal {
            Refusal::Invalid(violations) => Some(Refused {
                code: INVALID_ARGUMENT.to_string(),
                message: aws_smithy_schema_server::envelope(&unenforced_member_patterns::applied(
                    violations,
                ))
                .unwrap_or_else(|| "The value for this input parameter is invalid".to_string()),
            }),
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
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

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // The model's own `restJson1` in every respect but ONE: a success document states
        // every body member of the output shape, with JSON `null` for a member the service
        // has no value for ([`stated_output_members`]) — which is what this endpoint's wire
        // carries for an Alexa offer no connected master peer answered. Held in a field and
        // borrowed, as this seam requires; the request side, the status, the headers and
        // every modelled failure are the framework's own.
        Some(&self.protocol)
    }
}
