// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-networkfirewall-networkfirewall-20201112` service: how it claims requests and how it words the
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
//!   generated routing table. Return `Some(op)` to route one yourself. THIS service
//!   hands back a LAYER over that same table (`served_operation`), which serves the
//!   operation the model names and adds the two rules that need the request or the whole
//!   response: the per-operation fact `override_refusal` reads back, and the member a
//!   modelled error carries its text in.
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

use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};
use std::sync::Arc;

/// How this service words a boundary refusal. Private: it is reached through
/// `override_refusal` below, not by a caller.
mod validation;

/// Which member of an error body this service reports a failure's text in. Private: it is
/// reached from the operation wrapper below, which sees the whole rendered response.
mod error_message_member;

/// Which operation this task is serving, for the one refusal rule that is a fact about the
/// operation rather than about the constraint. Private: it is reached through
/// `override_operation` and `override_refusal` below.
mod served_operation;

/// The `com-amazonaws-networkfirewall-networkfirewall-20201112` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    ///
    /// Mounting this service also records it as what decides the packets crossing this
    /// engine's firewall endpoints
    /// ([`crate::state::packet_inspection::register_as_the_endpoint_packet_filter`]): the
    /// firewalls, their policies and their rule groups are this service's records, and the
    /// component that CARRIES a packet to an endpoint named as a route target reads the verdict
    /// out of that register rather than holding a copy of the rules.
    pub fn new(engine: Arc<Eng>) -> Self {
        crate::state::packet_inspection::register_as_the_endpoint_packet_filter(&*engine);
        Self {
            entry: crate::ServiceDefinition::new(engine),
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
        // Serve the operation the generated routing table names, through the layer that
        // carries the one per-operation fact this service's refusal wording needs into
        // `override_refusal` and reports a modelled error's text in the member this
        // service's error shapes declare (see `served_operation`, whose wrapper and scope are
        // `service_common::restated_refusal`'s). The routing decision itself is NOT
        // overridden: the key is resolved by the model's own protocol, and a request the table
        // cannot serve is declined here so the framework's routing-error path stays exactly as
        // it was.
        ::service_common::restated_refusal::routes(self.definition(), req)
            .then_some(&served_operation::SERVED_OPERATION_LAYER as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // This endpoint refuses a value that cannot be one of its resource REFERENCES — an
        // ARN that cannot be one of its resource ARNs, or, on an operation acting on a
        // resource that already exists, a name that cannot be a resource name — as the
        // malformed reference it is, with the modelled error its handlers answer the same
        // defect with; that body's text reaches the caller in the `Message` member this
        // model declares through `error_message_member`. Otherwise it states the refusal
        // without the VALUE the caller sent, reports a constraint declared on the ELEMENTS
        // of a collection member at that member with the element shape's whole constraint
        // set, quotes a `@pattern` without the anchor that opens it, and enumerates an
        // enumerated type's value set as the service states it. See `validation`, which owns
        // those rules; the envelope, the member paths and every requirement sentence stay the
        // framework's, as does the error code, restated there because this seam replaces the
        // code and the message together.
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
}


