// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-omics-omics` service: how it claims requests and how it words the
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
//! A sixth seam, `override_protocol`, is the one this service DOES take: every timestamp
//! member of this model declares `@timestampFormat("date-time")`, so each instant it
//! reports is an RFC 3339 string rather than the protocol's default epoch-seconds number.
//!
//! `override_refusal` is taken too, and its whole body is [`validation`]: the two renderings
//! this service's constraint-violation messages differ from the framework's by are stated
//! there, for a constraint CLASS rather than for an operation or a member.
//!
//! `override_operation` is taken for the two reasons stated in [`data_plane`]: a refusal of
//! this API's READ/WRITE DATA PLANE is worded differently from a control plane's, which the
//! member path a refusal carries cannot tell apart, and the reads whose body is a stored
//! file's bytes are labelled with the media type this API's storage endpoint announces
//! rather than with the one the payload's blob implies ([`payload_media_type`]). It is NOT a
//! re-route — the operation served is the one the generated routing table names.

use smithy_server_runtime::{
    http, ErasedOperation, Refusal, Refused, Service,
};
use std::sync::Arc;

/// Which of this API's planes is serving the request, and the layer that puts it in scope.
mod data_plane;

/// The media type a read answering with a stored file's bytes labels that body with.
mod payload_media_type;

/// How a request the framework refused before any handler ran is worded.
mod validation;

/// The `com-amazonaws-omics-omics` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// This service's wire protocol, built ONCE here because
    /// [`Service::override_protocol`] hands back a borrow of it.
    protocol: service_common::date_time_json::DateTimeRestJson,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine),
            protocol: service_common::date_time_json::DateTimeRestJson::new(),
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
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // read with the protocol THIS REQUEST is served in — the same resolution the layer's
        // own run performs — so the request this claims and the operation it delegates to
        // cannot drift apart. The operation it names is the one served: the layer runs that
        // very walk with the served operation in scope, so this service's refusal wording
        // can be the data plane's own, and owns ONE response header, the media type a stored
        // file's bytes are labelled with (see [`data_plane`]). Only this API's data plane is
        // claimed; every control-plane key resolves to `None` here, so every other request
        // walks the generated table exactly as before.
        let definition = self.definition();
        let key = definition.wire_protocol(req).protocol().routing_key(req).ok()?;
        (data_plane::serves_the_data_plane(key) && definition.routing_table().get(key).is_some())
            .then_some(&data_plane::DATA_PLANE_LAYER as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it. The whole choice lives in `validation`, which keeps the
        // modelled `ValidationException` code the message travels with and restates only
        // the renderings this service's own refusals differ from the framework's by.
        validation::refused(refusal)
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
        // Every timestamp member of this model declares
        // `@timestampFormat("date-time")` — a sequence store's `creationTime` and
        // `updateTime`, an upload's `creationTime`, a run's `startTime` and `stopTime`,
        // a job's `completionTime` — so every instant this service reports is an RFC
        // 3339 string rather than the protocol's default epoch-seconds number, and a
        // date-time string a request carries for one of them is read back the same way.
        // `tests/all/response_member_wire_form.rs` reads that claim off the shipped model, so a
        // member that later declared another format would fail there rather than go out
        // in the wrong form. The codec is otherwise the model's own `restJson1`.
        Some(&self.protocol)
    }
}
