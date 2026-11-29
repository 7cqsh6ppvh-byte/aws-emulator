// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-geoplaces-placesservice` service: how it claims requests and how it words the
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
//!   generated routing table. This service returns `Some(op)` for every modelled
//!   operation, serving each through the `validation::ModelledValidation` front so
//!   a refused input is stated in the modelled `ValidationException`.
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
//! # How this service refuses a request on its input constraints
//!
//! Every modelled operation is served through the [`validation::ModelledValidation`]
//! front, so a member outside a modelled constraint is answered in this service's
//! own `ValidationException` — `Message`, `Reason` and `FieldList` together —
//! rather than in the framework's generic refusal body, which can carry only a
//! message. See the `validation` module for why that has to happen in front of the
//! generated walk.

mod validation;

use smithy_server_runtime::{
    http, ErasedOperation, Operation, Refusal, Refused, Service,
};
use std::collections::HashMap;
use std::sync::Arc;

/// The `com-amazonaws-geoplaces-placesservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// One [`validation::ModelledValidation`] per operation this service declares,
    /// keyed by the routing key the model names the operation by, so a refused
    /// input is answered in the modelled `ValidationException` whichever operation
    /// it was sent to.
    validation_front: HashMap<&'static str, Box<dyn ErasedOperation>>,
}

/// Put one [`validation::ModelledValidation`] per operation into the front, keyed
/// by that operation's own modelled `NAME`.
///
/// A macro so the list is one line per operation and every entry is built the same
/// way: the key is read off the operation's `impl Operation`, never spelled out, so
/// an operation cannot be registered under a key the router will not resolve.
macro_rules! validation_front {
    ($($op:ty),+ $(,)?) => {{
        let mut front: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
        $(
            front.insert(
                <$op as Operation>::NAME,
                Box::new(validation::ModelledValidation::<$op>(
                    ::std::marker::PhantomData,
                )) as Box<dyn ErasedOperation>,
            );
        )+
        front
    }};
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine),
            // EVERY operation the model binds: an input constraint is a shape
            // fact, so the operation a refused request happened to name changes
            // nothing about how the refusal is stated.
            validation_front: validation_front![
                crate::ops::autocomplete::Autocomplete<Eng>,
                crate::ops::geocode::Geocode<Eng>,
                crate::ops::get_place::GetPlace<Eng>,
                crate::ops::reverse_geocode::ReverseGeocode<Eng>,
                crate::ops::search_nearby::SearchNearby<Eng>,
                crate::ops::search_text::SearchText<Eng>,
                crate::ops::suggest::Suggest<Eng>,
            ],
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
        // Every modelled operation is served through its `ModelledValidation`
        // front, so a request whose input violates a modelled constraint is
        // refused in this service's own `ValidationException` — with the `Reason`
        // and `FieldList` the model marks @required — instead of the framework's
        // generic refusal body, which carries neither. A request with no violation
        // falls through the front to the generated walk unchanged; a routing key
        // this service does not model resolves here to `None`, as it must, so the
        // routing error is still the entry's.
        let routing_key = self.entry.wire_protocol(req).protocol().routing_key(req).ok()?;
        self.validation_front
            .get(routing_key)
            .map(::std::convert::AsRef::as_ref)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) BEFORE any
        // handler runs. geo-places words such a refusal the way its handlers do:
        // the modeled `ValidationException`, and a message naming the member at
        // fault and the rule it broke — never the generic constraint-validator
        // sentence, which no geo-places response carries. The one place that
        // wording lives is `crate::state`, so a refusal found at the boundary and
        // the same refusal found in a handler read alike.
        //
        // This is the second line of defence, not the main one: a violation on a
        // request the model names an operation for is answered by
        // `validation::ModelledValidation` in the modelled shape before the walk
        // gets here, because `Refused` is a code and a message and so cannot carry
        // the `Reason` and `FieldList` the model requires. What still reaches here
        // is a refusal that front declined — a request whose routing key names no
        // modelled operation, say — so the wording stays single-homed either way.
        match refusal {
            Refusal::Invalid(violations) if !violations.is_empty() => Some(Refused {
                code: "ValidationException".to_string(),
                message: violations
                    .iter()
                    .map(|violation| crate::state::violation_message(violation, None))
                    .collect::<Vec<_>>()
                    .join("; "),
            }),
            // An unauthenticated caller is not an input-validation failure, and a
            // refusal this crate cannot describe structurally keeps the
            // framework's wording.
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
