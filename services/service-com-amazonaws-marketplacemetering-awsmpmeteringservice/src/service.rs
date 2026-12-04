// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-marketplacemetering-awsmpmeteringservice` service: how it claims requests and how it words the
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

use ::service_common::submitted_collections::StatedClauseTable;
use smithy_server_runtime::{http, ErasedOperation, OperationRoutingTable, Refusal, Refused, Service};
use std::sync::Arc;

/// Whether the caller is metering from a platform this service meters from, and the sentences
/// the two operations that require one refuse it with.
pub mod caller_platform;

/// How a `@required` member the request submitted EMPTY is refused.
pub mod required_members;

/// The facts this service states about its own boundary constraint clauses.
pub mod submitted_collections;

/// The `com-amazonaws-marketplacemetering-awsmpmeteringservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The two operations whose input declares a bounded COLLECTION member, each served
    /// through the shared pass that lets a clause about such a member quote the collection the
    /// request carried ([`::service_common::submitted_collections::StatedClauseTable`]). Keyed
    /// by the routing key the protocol resolves — the key the generated table uses — and built
    /// from the SAME shared engine, so a wrapped operation reads and writes the one store.
    /// Held on the service because [`Service::override_operation`] hands back a borrow of
    /// `self`.
    stated_clauses: OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        let mut stated_clauses = StatedClauseTable::new(submitted_collections::stated_clause());
        stated_clauses
            .quoting(crate::ops::batch_meter_usage::BatchMeterUsage::new(
                Arc::clone(&engine),
            ))
            .quoting(crate::ops::meter_usage::MeterUsage::new(Arc::clone(&engine)));
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            stated_clauses: stated_clauses.finish(),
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
        // This service signs as `aws-marketplace` — a signing name it SHARES with
        // every other AWS Marketplace-family service (Catalog, Reporting, Deployment,
        // Discovery, Agreement, Entitlement), each serving its own endpoint
        // (`metering.marketplace` here). The router's routing key comes from the SigV4
        // credential scope first, so all of them resolve to `aws-marketplace` and
        // matching on the signing name ALONE makes every one of them claim every
        // request — which the router answers `500 AmbiguousService`.
        //
        // So the claim is narrowed to this service's own modelled wire surface, by the
        // one rule `service-common` states for every service under a shared signing
        // name. This model is `awsJson1_1`, an RPC protocol: every operation posts to
        // `/` and the target service is named out of band, in
        // `X-Amz-Target: AWSMPMeteringService.<OperationName>` (`OPERATIONS.md`). Its
        // path space is therefore `/` — which EVERY RPC peer under this signing name
        // posts to, and which the generated `ROUTE_PATH_SEGMENTS` does not even publish
        // for this model (it carries no `smithy.api#http` binding at all, so the list
        // is EMPTY: "no constraint") — so `claims_request` claims a request only when
        // the service that target NAMES is this one. A request carrying no such target
        // names no operation of this service, so it is not this service's traffic.
        service_common::claims_request(
            parts,
            self.entry.identity().signing_name(),
            crate::ROUTE_PATH_SEGMENTS,
            Some(self.entry.identity().shape_id()),
        )
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Serve the two operations whose input declares a bounded collection member through
        // the shared pass that lets a clause about such a member state the collection the
        // request carried. The routing DECISION is not overridden: the key is resolved by the
        // model's own protocol, and a request this table does not hold — the two operations
        // that declare no such member, where the pass could never produce a clause — is
        // declined here so the generated routing table serves it exactly as it did.
        let operation = self.definition().protocol().routing_key(req).ok()?;
        self.definition().routing_table().get(operation)?;
        self.stated_clauses.get(operation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        stated_refusal(refusal)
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

/// The expressions this service publishes as the model declares them, anchors included.
///
/// A `@pattern` clause quotes the expression the API publishes for the member's SHAPE, and one
/// API publishes both forms: the expression inside the whole-value pair for one shape, and the
/// model's own text for another. Which it is cannot be read off the text — both are spelled
/// `^…$` in the model — so it is reference data about the shape, keyed by the expression and
/// holding for every member that targets it.
///
/// The rows are the expressions whose refusals are recorded with the model's own text: the one
/// a tag's two members share (`smithy_query(query="shape", shape="Tag")`: `TagKey` and
/// `TagValue` carry the same `@pattern`), and the one every `ProductCode` member targets
/// (`smithy_query(query="shape", shape="ProductCode")`, the shape `RegisterUsage`,
/// `MeterUsage`, `BatchMeterUsage` and `ResolveCustomer` all name). Every other expression of
/// this service is quoted with the pair dropped, which is the shared default.
const PUBLISHED_AS_DECLARED: &[&str] = &[
    r"^[a-zA-Z0-9+ -=._:\/@]+$",
    r"^[-a-zA-Z0-9/=:_.@]*$",
];

/// How a clause of this service quotes the expression a `@pattern` requirement names.
fn quoted_expression(expression: &str) -> String {
    ::service_common::validation::unanchored_unless_published_as_declared(
        expression,
        PUBLISHED_AS_DECLARED,
    )
}

/// `refusal` stated the way this service states a boundary constraint refusal, or `None` for a
/// refusal that is not one (an unauthenticated caller keeps the framework's 403 and wording).
///
/// The envelope is the framework's and is not restated: same HTTP 400, same
/// `ValidationException` code, same `N validation error(s) detected: ` prefix, same
/// `Value '<value>' at '<member path>' failed to satisfy constraint: <requirement>` clause,
/// same member paths and the same requirement sentences. What this service states is the
/// RENDERING of two of that clause's interpolated slots, each a value a client matches
/// verbatim:
///
/// * the VALUE slot for a COLLECTION whose `@length` a request broke: a list is quoted as the
///   wire rendering of what the request carried (`[]` for an empty list, `{}` for an empty
///   map), never as the walk's own `<n> items` / `<n> entries` summary — text no caller sent.
///   This seam is handed the violations and not the request they were found in, so the
///   collections it can state are the ones that summary determines completely; a summary of
///   any other size needs the request's own elements, which is what the per-operation pass in
///   `EmulatedService::new` states for the two operations that declare such a member
///   ([`submitted_collections`]).
/// * the REQUIREMENT slot for a `@pattern`: the expression is quoted as the API publishes it
///   ([`quoted_expression`]) — without the `^` / `$` the model wraps it in to turn Smithy's
///   find into a whole-value match, except for the shapes this service publishes the model's
///   own text for ([`PUBLISHED_AS_DECLARED`]), so a client that lifts the expression out of
///   the message and re-validates locally gets the one the API documents. The CHECK is
///   unchanged: it still runs the model's pattern as written.
///
/// Both renderings are shared by every service on a JSON protocol (this one answers
/// awsJson1_1), so both are reached in `service-common` rather than spelled here, and they
/// cover every constrained member of every operation this service models — not the members a
/// recording happened to break.
fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let stated = violations
        .iter()
        .cloned()
        .map(::service_common::validation_message::quoting_an_empty_submitted_collection)
        .collect();
    ::service_common::validation_message::aws_validation_refusal_with(
        &Refusal::Invalid(stated),
        quoted_expression,
    )
}
