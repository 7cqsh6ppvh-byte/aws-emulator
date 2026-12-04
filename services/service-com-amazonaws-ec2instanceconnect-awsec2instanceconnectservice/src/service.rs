// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice` service: how it claims requests and how it words the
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
//!   generated routing table. Here it serves each operation through
//!   [`modelled_refusal`], so a request the model's own rules refuse is stated as this
//!   service's modelled error; the wrapper hands on every request it does not refuse, so
//!   the generated operation is still what serves one.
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

mod boundary_refusal;
mod modelled_refusal;

use std::collections::HashMap;
use std::sync::Arc;

use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};

/// The `com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// One wrapper per operation, each stating a refusal of the model's own rules as this
    /// service's modelled `InvalidArgsException` rather than leaving it to the framework's
    /// own envelope (see [`modelled_refusal`]). Keyed by the operation name the generated
    /// routing table uses, and holding no engine and no operation instance: a request a
    /// wrapper does not refuse is served by the generated operation itself.
    modelled_refusals: HashMap<&'static str, Box<dyn ErasedOperation>>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine),
            modelled_refusals: modelled_refusal::modelled_refusal_table::<Eng>(),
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
        // Serve the request through this service's own refusal wrapper for the operation
        // the model's routing key names, so a request the model's own rules refuse is
        // answered as the modelled `InvalidArgsException` — serialised as that shape, so the
        // reason reaches the caller on the member the model declares for it
        // (`modelled_refusal`). The wrapper hands on every request it does not refuse, so
        // what SERVES a request is still the generated operation, and a routing key no
        // wrapper is registered under resolves through the generated table as before.
        let key = self
            .entry
            .wire_protocol(req)
            .protocol()
            .routing_key(req)
            .ok()?;
        self.modelled_refusals.get(key).map(Box::as_ref)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        match refusal {
            // EC2 Instance Connect states a request whose values break the model's own
            // rules as its modelled `InvalidArgsException` ("One of the parameters is not
            // valid.", HTTP 400) — the same error its handlers raise for a constraint they
            // enforce themselves — so WHICH layer caught the violation cannot change the
            // code a client branches on. Both the code and the message are replaced: the
            // message is the framework's own validation envelope, which is the wording the
            // recorded answer carries ("1 validation error detected: Value '…' at '…'
            // failed to satisfy constraint: …").
            //
            // Such a refusal is normally SERIALISED as the modelled shape before the walk
            // reaches here, by `modelled_refusal`, because only the modelled shape puts the
            // reason on the member the model declares. This rewording stays as the backstop
            // for a refusal that was not serialisable as that shape: it keeps the error code
            // a client branches on, whatever the envelope.
            Refusal::Invalid(violations) => Some(Refused {
                code: "InvalidArgsException".to_string(),
                message: crate::state::invalid_args_message(violations)
                    .unwrap_or_else(|| "One of the parameters is not valid.".to_string()),
            }),
            // Authentication is the framework's own refusal, and this service models no
            // error that restates it: keep the framework's wording and its 403.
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
}
