// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-location-locationservice` service: how it claims requests and how it words the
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
//!   generated routing table. This service DOES take it, and not to re-route:
//!   it serves the very operation that table names, wrapped so a request a
//!   modelled constraint refuses is answered in this model's own
//!   `ValidationException` (see [`modelled_refusals`]).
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
//! A sixth seam, `override_protocol`, is the one this service DOES take: it serves the
//! model's `restJson1` codec with every timestamp in the ISO 8601 `date-time` form this
//! model's only timestamp shape declares, in both directions (see
//! [`date_time_timestamps`]), with a collection member whose recorded answer omits it when
//! it is empty left out of the body (see [`omitted_empty_collections`]), with an answer
//! whose status carries no content framed as carrying none (see [`no_content_answers`]), and
//! with the media type of a rendered JSON document announced as this service announces it
//! (see [`announced_media_type`]).
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.

use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};
use std::sync::Arc;

/// How a timestamp is read from, and written to, the JSON wire — the one difference from
/// the model's own `restJson1` codec this service takes.
pub mod date_time_timestamps;

/// Which answers of this service carry no content, and where their status and their framing
/// come from — both `service_common`'s, named here once.
pub(crate) mod no_content_answers;

/// How a failure of this service names its error shape in the `x-amzn-errortype` response
/// header, and why that name carries nothing beside it.
pub mod error_type_locator;

/// The media type this service ANNOUNCES on an answer carrying a rendered JSON document:
/// the document's own, declared with the character set its bytes are encoded in.
pub mod announced_media_type;

/// The response collection members this service does not serialize at all when they hold
/// nothing, and the shapes whose recorded answer omits them.
pub mod omitted_empty_collections;

/// How a request a MODELLED constraint refuses is answered: in this model's own
/// `ValidationException`, carrying the `reason` and `fieldList` that shape requires beside
/// its `message`, which the framework's pre-dispatch envelope has no member for.
pub mod modelled_refusals;

/// The `com-amazonaws-location-locationservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// This service's wire protocol, built ONCE here because
    /// [`Service::override_protocol`] hands back a borrow of it.
    protocol: date_time_timestamps::DateTimeRestJson,
    /// The same modelled operations the generated table holds, each wrapped so a request
    /// refused before its handler runs is answered in this model's own
    /// `ValidationException` ([`modelled_refusals`]). Keyed by the routing key the
    /// protocol resolves — the key the generated table uses — and built from the SAME
    /// shared engine, so a wrapped operation reads and writes the one store.
    in_modelled_envelope: smithy_server_runtime::OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        let in_modelled_envelope = modelled_refusals::in_modelled_envelope(&engine);
        Self {
            entry: crate::ServiceDefinition::new(engine),
            protocol: date_time_timestamps::DateTimeRestJson::new(),
            in_modelled_envelope,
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
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // NOT a re-route: the key is the one the generated table's own protocol
        // resolves, and the operation it names is the one served — wrapped so a
        // request refused for a modelled constraint is answered in this model's own
        // `ValidationException` rather than in the framework's pre-dispatch
        // envelope, which can carry no `reason` and no `fieldList`
        // ([`modelled_refusals`]). A key the model does not name resolves to `None`
        // here exactly as it does in the generated table, so the router's
        // routing-error path is unchanged.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.in_modelled_envelope.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound). This service
        // states a value outside a member's declared BOUND — its pattern, its
        // length, its range — as one sentence about
        // that member, the same form it words a refusal about a member whose value
        // has to come from a documented set, so that refusal is reworded here —
        // code and message together, since a client branches on the code. Every
        // other refusal keeps the framework's own wording: see
        // [`crate::state::refused_constraint`].
        //
        // [`modelled_refusals`] answers a constraint refusal in the modelled shape
        // before this seam is reached, so what is left here is the refusal that
        // reaches the framework's walk anyway — one whose modelled shape could not
        // be serialized — and it keeps the one sentence this service states for it.
        crate::state::refused_constraint(refusal)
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
        // This model declares one timestamp shape and it carries
        // `@timestampFormat("date-time")`, so every timestamp this service reads or
        // writes is an ISO 8601 string rather than the protocol's default epoch-seconds
        // number. The codec that applies it is otherwise the model's own `restJson1`.
        Some(&self.protocol)
    }
}
