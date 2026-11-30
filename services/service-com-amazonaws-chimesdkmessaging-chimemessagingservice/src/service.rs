// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-chimesdkmessaging-chimemessagingservice` service: how it claims requests and how it words the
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

/// This service's own `aws.api#service$endpointPrefix`, the name that identifies it
/// among the six services that sign as `chime`.
///
/// Source: `smithy_query(query="service_info",
/// model_path="services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/\
/// smithy-model/com-amazonaws-chimesdkmessaging-chimemessagingservice.json")` —
/// `awsService.endpointPrefix`.
const OWN_ENDPOINT_PREFIX: &str = "messaging-chime";

/// The `com-amazonaws-chimesdkmessaging-chimemessagingservice` emulated service: the generated [`ServiceDefinition`] plus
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
        // This service signs as `chime` — a signing name it SHARES with the five other
        // Amazon Chime services in this workspace, each of which serves its OWN endpoint
        // (`chime`, `identity-chime`, `media-pipelines-chime`, `meetings-chime`,
        // `voice-chime`). The router resolves a request's routing key from the SigV4
        // credential scope first, so all six see the key `chime`: claiming on the signing
        // name alone makes every one of them a claimant for every one of the others'
        // requests, and the router — which refuses rather than guesses — answers
        // `500 AmbiguousService` for ALL of it, including this service's own
        // `/channel-flows` and `/channels` traffic.
        //
        // So the claim is keyed on what identifies ONE service: the endpoint the request
        // addresses, and failing that this model's own URI path space. That rule, and the
        // readers for the path spaces the family shares, live once in `service-common`.
        //
        // The one shared space this model publishes is `/app-instances`, where it binds
        // only the streaming-configuration sub-space; the app-instance resource itself
        // belongs to the Chime SDK Identity endpoint. (`/tags` is shared by five of the
        // six: a request that names no endpoint is served by the family's declared
        // tagging owner, and this service serves that space at its OWN endpoint from the
        // same shared ARN-keyed tag directory, so both answer alike — see
        // `chime_family`.)
        service_common::chime_family::claims_chime_family_request(
            parts,
            OWN_ENDPOINT_PREFIX,
            crate::ROUTE_PATH_SEGMENTS,
            |parts| {
                service_common::chime_family::addresses_app_instance_streaming_configurations(
                    parts.uri.path(),
                )
            },
        )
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
        // service reword it. Everything about the envelope this service answers is
        // already the framework's — HTTP 400, the `ValidationException` code, the
        // `N validation error(s) detected: ` prefix, the member paths and every
        // requirement clause — so the whole body below is the two RENDERINGS that
        // envelope's interpolated slots take, stated once in `service-common` for
        // every service on a JSON protocol (this one answers restJson1) rather than
        // spelled here. See [`stated_refusal`].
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

/// `refusal` stated the way this service states a boundary constraint refusal, or `None`
/// for a refusal that is not one (an unauthenticated caller keeps the framework's 403 and
/// its wording).
///
/// The envelope is the framework's and is NOT restated here: same HTTP 400, same
/// `ValidationException` code, same `N validation error(s) detected: ` prefix, same
/// `Value '<value>' at '<member>' failed to satisfy constraint: <requirement>` clause, same
/// member paths and same requirement sentences. What this service states is the RENDERING
/// of two of that clause's interpolated slots, and each is a value a client matches on
/// verbatim:
///
/// * the REQUIREMENT slot for a `@pattern`: the expression is quoted as the API publishes
///   it, WITHOUT the `^` / `$` the model wraps it in to turn Smithy's find into a
///   whole-value match. That pair is how a model spells "the whole value matches", not part
///   of the character grammar the service publishes, so a client that lifts the expression
///   out of the message and re-validates locally gets the one the API documents rather than
///   a doubly anchored one. The CHECK is unchanged: it still runs the model's pattern as
///   written, anchors included.
/// * the VALUE slot for a COLLECTION whose `@length` a request broke: a list or a map is
///   quoted as the wire rendering of the collection the request carried (`[]` for an empty
///   list, `{}` for an empty map), never as the walk's own `<n> items` / `<n> entries`
///   summary of it — text no caller sent and no client can match the submitted value
///   against. This seam is handed the violations and not the request they were found in, so
///   the collections it can state are the ones that summary determines completely, which is
///   the shared rule for this layer; a summary of any OTHER size needs the request's own
///   elements, and the clause then names the member and the requirement and quotes nothing,
///   which is the one thing that slot can report about a collection it cannot render.
///
/// Both renderings are shared by every service on a JSON protocol (this one answers
/// restJson1), so both are reached in `service-common` rather than spelled here, and they
/// cover every constrained member of every operation this service models — not the members
/// a recording happened to break.
fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let stated = violations
        .iter()
        .cloned()
        .map(::service_common::validation_message::quoting_an_empty_submitted_collection)
        .collect();
    ::service_common::validation_message::aws_validation_refusal(&Refusal::Invalid(stated))
}
