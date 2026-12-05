// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-databasemigrationservice-amazondmsv20160101` service: how it claims requests and how it words the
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
//! A sixth seam, `override_protocol`, is one this service DOES take: the model declares
//! `@timestampFormat("date-time")` on one of its two timestamp shapes, so the members that
//! resolve to it travel as RFC 3339 strings while every other timestamp keeps the
//! `awsJson1_1` epoch-seconds form (see [`date_time_members`]).
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.

/// The order DMS states an enum's value set in when it refuses a value outside it, which
/// is the service's own rather than the model's declaration order.
mod enum_value_sets;

/// Which timestamp members of this model carry the `date-time` form it declares for them,
/// which the protocol this file serves supplies.
pub mod date_time_members;

use smithy_server_runtime::{
    http, ErasedOperation, Refusal, Refused, Service, Violation, ViolationKind,
};
use std::sync::Arc;

/// The error code DMS answers a parameter whose VALUE it will not accept with — including
/// an enum member outside the set its shape admits.
///
/// This service's model declares the shape nowhere (it is in no operation's `errors`), yet
/// DMS answers a rejected parameter value with it, so the code is named here rather than
/// taken from a modelled error. The handler-side path to the same code is
/// [`crate::scaffolded::Scaffolded::invalid_parameter_value`], so a value DMS rejects at
/// the request boundary and one a handler rejects carry the one code.
const INVALID_PARAMETER_VALUE_EXCEPTION: &str = "InvalidParameterValueException";

/// The requirement an enum violation states: WHICH values the shape admits, listed in the
/// order DMS states that enum's set in.
///
/// That order is a property of the SERVICE and not of the model — it is neither the
/// model's declaration order nor a sort of the values — so an enum this service publishes
/// an order for ([`enum_value_sets::published_order`]) is stated in it, whichever member
/// carried the value and whichever operation it was sent to. A set no order is published
/// for is stated as it was presented, which is the only order the emulator has a source
/// for.
fn stated_enum_value_set(allowed: &[String]) -> Vec<String> {
    let presented: Vec<&str> = allowed.iter().map(String::as_str).collect();
    let stated: &[&str] = match enum_value_sets::published_order(&presented) {
        Some(published) => published,
        None => &presented,
    };
    stated.iter().map(|value| (*value).to_string()).collect()
}

/// `violations` with every enum violation's value set re-stated in the order DMS lists
/// that enum's set in, or `None` when any of them is NOT an out-of-set enum member.
///
/// `None` declines the whole refusal, leaving the framework's own code and wording in
/// place: this service has a recorded code and a stated order for the enum class alone, so
/// a length, range, pattern, uniqueness or absent-member refusal keeps what the framework
/// answers for it. [`ViolationKind`] is `#[non_exhaustive]`, so a class added upstream is
/// declined here too rather than silently reworded.
fn enum_violations(violations: &[Violation]) -> Option<Vec<Violation>> {
    if violations.is_empty() {
        return None;
    }
    violations
        .iter()
        .map(|violation| match &violation.kind {
            ViolationKind::EnumValue(allowed) => Some(Violation {
                kind: ViolationKind::EnumValue(stated_enum_value_set(allowed)),
                ..violation.clone()
            }),
            _ => None,
        })
        .collect()
}

/// The `com-amazonaws-databasemigrationservice-amazondmsv20160101` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// This service's wire protocol, built ONCE here because
    /// [`Service::override_protocol`] hands back a borrow of it.
    protocol: ::service_common::date_time_json::DateTimeAwsJson,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine),
            protocol: ::service_common::date_time_json::DateTimeAwsJson::aws_json_1_1_for_members(
                date_time_members::DATE_TIME_MEMBERS,
            ),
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
        // Return `Some(op)` to serve a request the model's routing key cannot name
        // correctly; `None` (the default) lets the generated routing table resolve
        // it. `req` is the whole request, so a decision that depends on the body —
        // the `Action` form field on a query protocol, say — is reachable here.
        let _ = req;
        None
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // DMS answers a member whose value is outside the set its enum shape admits as a
        // PARAMETER-VALUE fault rather than as a generic validation failure: the code is
        // `InvalidParameterValueException` (HTTP 400, as the framework already answers),
        // which is also the code a handler of this service refuses a rejected parameter
        // value with. The clause keeps the envelope AWS words every constraint refusal in
        // — `N validation error(s) detected: Value '<value>' at '<path>' failed to satisfy
        // constraint: …` — with the admitted values listed in the order this service
        // states that enum's set in ([`stated_enum_value_set`]).
        //
        // Every other refusal class, and an authentication refusal, keeps the framework's
        // own code and wording: this service has no recorded answer for them.
        match refusal {
            Refusal::Invalid(violations) => Some(Refused {
                code: INVALID_PARAMETER_VALUE_EXCEPTION.to_string(),
                message: ::aws_smithy_schema_server::envelope(&enum_violations(violations)?)?,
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

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // The model's own `awsJson1_1` in every respect but one: a timestamp member whose
        // model declares the `date-time` form is read and written as that STRING rather than
        // as the protocol's epoch-seconds number, which is the form the model declares for
        // the members that declare no format. Which members those are is
        // [`date_time_members`]; the correction itself is the workspace's one reading of the
        // rule.
        Some(&self.protocol)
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
