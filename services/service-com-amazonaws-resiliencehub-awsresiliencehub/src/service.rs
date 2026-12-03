// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-resiliencehub-awsresiliencehub` service: how it claims requests and how it words the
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
//! Two of those seams are taken here for ONE fact about this service's wire: WHERE a
//! failure names its error shape ([`error_type_locator`]). `restJson1` conveys it in the
//! `x-amzn-errortype` header, so the body of a failure carries the error shape's own
//! modelled members and nothing else — and that discriminator belongs to the RESPONSE
//! rather than to any modelled shape, so no handler can write it. It is therefore
//! corrected at the two layers every failure of this service is rendered by: the PROTOCOL
//! the modelled sequence runs through (`override_protocol`), for what an operation
//! answers, and the generated DEFINITION's own renderers (`definition`), for a failure no
//! operation produced — including the routing failure `override_routing_error` defers to.

/// Where a failure of this service names its error shape, and the two wrappers that keep
/// every layer answering the same way.
pub mod error_type_locator;

use error_type_locator::{ServedErrorBodyDefinition, ServedErrorBodyRestJson};
use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};
use std::sync::Arc;

/// Whether the request these `parts` came from matches this service's SigV4 signing name
/// AND the URI path space its own model publishes (`crate::ROUTE_PATH_SEGMENTS`, derived
/// from the model's `smithy.api#http` URIs at build time — one literal first segment per
/// operation, e.g. `/list-apps`, `/describe-app`).
///
/// `emulator_server::can_handle_based_on_route_key_and_path` is the agent-immutable owner
/// of that rule, and it is CALLED here rather than re-implemented: the request's route key
/// must match this service's signing name AND its first URI path segment must be one of
/// the segments passed, by exact segment equality. The shim is the same one
/// `appconfig`, `appconfigdata`, `ivs` and `ivsrealtime` use, and it keeps this crate's
/// dependency set — and so the workspace lock file every concurrent change rewrites —
/// untouched.
///
/// The helper takes a whole `http::Request` while [`Service::can_handle`] is handed only
/// the request's parts, so the two things it reads — the URI and the headers — are
/// re-presented to it as a bodiless request. It reads neither the body nor the method, so
/// nothing it decides on is missing.
fn claims_route_key_and_own_path(parts: &http::request::Parts) -> bool {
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

/// The `com-amazonaws-resiliencehub-awsresiliencehub` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with the error renderers IT owns answering a failure the way
    /// this service's wire does ([`error_type_locator`]): a pre-dispatch refusal, a
    /// routing failure, a transport failure detected up front.
    entry: ServedErrorBodyDefinition<crate::ServiceDefinition<Eng>>,
    /// The codec the modelled sequence runs through, so the failure an OPERATION answers
    /// is rendered the same way. Held in a field because `override_protocol` hands back a
    /// borrow of it.
    protocol: ServedErrorBodyRestJson,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: ServedErrorBodyDefinition::new(crate::ServiceDefinition::new(engine)),
            protocol: ServedErrorBodyRestJson::new(),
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
        // This service signs as `resiliencehub` — a signing name it SHARES with the V2
        // Resilience Hub endpoint (`services/service-com-amazonaws-resiliencehubv2-\
        // ngrhservicecore`, `aws.auth#sigv4` name `resiliencehub`, the same
        // `endpointPrefix`). The router resolves a request's routing key from the SigV4
        // credential scope first, so both services see the same key, and claiming on the
        // signing name ALONE makes BOTH claim every request — which the router refuses as
        // `500 AmbiguousService` (in an awsJson envelope, which no restJson1 client can
        // parse) instead of serving either.
        //
        // AWS separates the two by API version in the URI path, which is what this claim
        // uses: this model is `restJson1` with each operation bound under its own literal
        // first segment (`/list-apps`, `/create-resiliency-policy`, …), so the generated
        // `ROUTE_PATH_SEGMENTS` names them all and the claim is the route key AND one of
        // them, leaving the V2 `/v2/…` space to V2 alone.
        claims_route_key_and_own_path(parts)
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

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // The codec the modelled sequence runs through: this model's own `restJson1`,
        // with the body of a failure carrying the error shape's modelled members and
        // nothing else ([`error_type_locator`]). Everything else about the sequence —
        // request deserialization, the whole success path, every status and header — is
        // the framework's own.
        Some(&self.protocol)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // This service does not state a constraint violation in the common AWS
        // framework form that counts the errors and names the member: a value the
        // model's own regular expression for its member does not admit is reported
        // as a bracketed constraint report, one entry per violated member, naming
        // the expression and the value — whichever operation and whichever member
        // carried it. `crate::state::pattern_constraint_report` is where that
        // report is built; it answers `None` for every other kind of violation, so
        // those keep the framework's wording, which is what this service's
        // handler-side refusals state too.
        //
        // The CODE is restated with the message, because a message without its
        // matching code is worse than leaving both alone: this service models
        // `ValidationException` (HTTP 400) as the client-input error of every
        // operation, and that is the code the framework's own default names here.
        let Refusal::Invalid(violations) = refusal else {
            // An authentication refusal is the framework's 403 to word, not ours.
            return None;
        };
        let message = crate::state::pattern_constraint_report(violations)?;
        Some(Refused {
            code: crate::state::VALIDATION_EXCEPTION_CODE.to_string(),
            message,
        })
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
