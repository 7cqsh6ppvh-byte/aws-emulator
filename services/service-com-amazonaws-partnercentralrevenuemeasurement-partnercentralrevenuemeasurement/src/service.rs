// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-partnercentralrevenuemeasurement-partnercentralrevenuemeasurement` service: how it claims requests and how it words the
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

use smithy_server_runtime::{
    http, ErasedOperation, Refusal, Refused, Service,
};
use std::sync::Arc;

/// The enumerated types this service lists in an order of its own, as
/// `(the values the model declares, the values this service states)`.
///
/// A constraint refusal reports the set a member admits, and the order it is
/// listed in is the SERVICE's: `TenancyModel`'s refusal lists `SINGLE_TENANT`
/// first where the schema presents `MULTI_TENANT` first. Only the ORDER is
/// stated here — which values a member admits is the enum the member targets,
/// and the clause around the set stays the framework's.
const STATED_ENUM_VALUE_SETS: &::service_common::validation_message::StatedEnumValueSets<
    'static,
> = &[(
    &["MULTI_TENANT", "SINGLE_TENANT"],
    &["SINGLE_TENANT", "MULTI_TENANT"],
)];

/// The `com-amazonaws-partnercentralrevenuemeasurement-partnercentralrevenuemeasurement` emulated service: the generated [`ServiceDefinition`] plus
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
    pub fn new(engine: Arc<Eng>) -> Self {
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
        // name — OR, when the caller presented a SigV4-family credential that
        // names no service, one whose `rpcv2Cbor` URI names this service's own
        // shape.
        //
        // The framework's resolver reads an `AWS4-HMAC-SHA256` credential scope,
        // then an `X-Amz-Target`, then a service-naming endpoint host. A signed
        // request to this service can match none of the three: `rpcv2Cbor` has
        // no `X-Amz-Target` (it names its operation in the URI), a client
        // pointed at this emulator reaches it on a host that names no service,
        // and a request signed with SigV4A (`AWS4-ECDSA-P256-SHA256`, the scheme
        // this service's model lists FIRST) carries a credential scope with no
        // Region field, which that reader does not parse. Such a request
        // resolves to NO key, so a signing-name-only claim leaves it unclaimed —
        // and the router answers `404 UnknownService` in its own awsJson
        // envelope, which is not decodable by any client of a service whose
        // single declared protocol is `rpcv2Cbor`. The protocol names its target
        // service in the URI, so that is what this service reads it from —
        // through the ONE reader `service-common` states that rule with, which
        // `service_common::claims_request` reads the same path with.
        //
        // The claim is not authentication and replaces none: the router
        // authenticates the request it routed, so a claimed request whose
        // signature does not verify is still refused — in THIS service's
        // envelope rather than the router's. `tests/all/revenue_attribution.rs`
        // asserts that with request authentication on.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            // Only the `rpcv2Cbor` form may claim an otherwise unattributed
            // request, and only when it names THIS service's shape: a request
            // that names another service's is left to that service, and one
            // presenting no credential at all keeps reaching whatever the
            // framework's own routing decides for it.
            None => ::service_common::rpc_v2_cbor_claim::claims_unattributed_rpc_v2_cbor_route(
                parts,
                self.entry.identity().shape_id(),
            ),
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Return `Some(op)` to serve a request the model's routing key cannot name
        // correctly; `None` (the default) lets the generated routing table resolve
        // it. `req` is the whole request, so a decision that depends on the body —
        // the `Action` form field on a query protocol, say — is reachable here.
        let _ = req;
        None
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an
        // absent required member, or a value outside a declared bound) to let
        // this service reword it. AWS answers such a request `400
        // ValidationException` with the envelope `N validation error(s)
        // detected: Value '<value>' at '<member path>' failed to satisfy
        // constraint: <requirement>` — which is the envelope the framework
        // already renders, except for two renderings this service's own
        // refusals show:
        //
        // * AWS quotes a `@pattern` requirement WITHOUT the anchors the model
        //   wraps a whole-value match in, which `service-common`'s single
        //   statement of the AWS envelope restates;
        // * it lists an enumerated type's value set in the order the SERVICE
        //   publishes it, which is not always the order the schema presents
        //   ([`STATED_ENUM_VALUE_SETS`]).
        //
        // Everything else — the member paths, the count prefix, every other
        // requirement and the error code — stays the framework's, so the two
        // cannot drift.
        //
        // `None` for anything that is not a constraint refusal, so an
        // unauthenticated caller keeps the framework's own 403.
        let stated = match refusal {
            Refusal::Invalid(violations) => Refusal::Invalid(
                violations
                    .iter()
                    .map(|violation| {
                        ::service_common::validation_message::in_stated_enum_order(
                            violation,
                            STATED_ENUM_VALUE_SETS,
                        )
                    })
                    .collect(),
            ),
            other => other.clone(),
        };
        ::service_common::validation_message::aws_validation_refusal(&stated)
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
