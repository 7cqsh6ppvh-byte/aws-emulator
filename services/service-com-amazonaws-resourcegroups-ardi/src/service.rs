// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-resourcegroups-ardi` service: how it claims requests and how it words the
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
//!   but named no modeled operation. This service answers it itself: such a
//!   request names no action for the layer ahead of the service to authorize, so
//!   it is refused as an authorization failure rather than as an operation this
//!   emulator has yet to write (see that method, and `unauthorizable_request`).
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.

use aws_smithy_runtime_api::http::{Response as RtResponse, StatusCode};
use aws_smithy_schema_server::{Violation, ViolationKind};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{
    http, ErasedOperation, OperationRoutingTable, Refusal, Refused, Service,
};
use std::sync::Arc;

mod error_message_member;
mod stated_error_bodies;
mod tag_map_clauses;

/// The `com-amazonaws-resourcegroups-ardi` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The same modelled operations the generated table holds, each wrapped so that the
    /// error bodies it answers with are the ones this service answers with
    /// ([`stated_error_bodies`]). Keyed by the routing key the protocol resolves — the key
    /// the generated table uses — and built from the SAME shared engine, so a wrapped
    /// operation reads and writes the one store.
    stated_error_bodies: OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            stated_error_bodies: stated_error_bodies::stated_error_bodies(&engine),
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
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — wrapped so that every error body
        // reports its text in the member this model declares
        // ([`error_message_member`]). A key the model does not name resolves to `None`
        // here exactly as it does in the generated table, so the router's routing-error
        // path is unchanged.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.stated_error_bodies.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // Resource Groups words a request that violates the model's own rules — an
        // absent required member, a value outside a declared length, pattern or
        // range — as `BadRequestException`: "The request includes one or more
        // parameters that violate validation rules." (the model's own documentation
        // of that error). The framework's default code here is
        // `ValidationException`, which this service never returns, so the code is
        // replaced.
        //
        // The MESSAGE is the shared AWS wording of the constraint envelope — the
        // framework's own envelope, member paths and requirements, with the renderings
        // AWS differs from the framework in: a `@pattern` requirement is quoted as the
        // expression the SERVICE validates against ([`as_this_service_names_it`]) and
        // without the whole-value anchors the model wraps it in, a clause about a value
        // this service does not quote states no value at all ([`states_no_value`]), and a
        // constraint one of a tag MAP's VALUES broke is stated once at the map member over
        // that value shape's whole declared set ([`tag_map_clauses`]). Nothing about the
        // envelope, the paths or the other requirements is spelled here, so this service
        // cannot drift from the others stating the same sentence.
        //
        // An authentication refusal keeps the framework's wording: the emulator, not
        // this service, decides how a caller is refused.
        match refusal {
            Refusal::Invalid(violations) => {
                let stated = Refusal::Invalid(
                    violations.iter().map(as_this_service_names_it).collect(),
                );
                Some(Refused {
                    code: BAD_REQUEST_EXCEPTION.to_string(),
                    message:
                        ::service_common::validation_message::aws_validation_refusal_over_collections_withholding_violations(
                            &stated,
                            ::service_common::validation::unanchored,
                            states_no_value,
                            tag_map_clauses::tag_map_value_clause,
                        )
                        .map(|stated| stated.message)
                        .unwrap_or_else(|| BAD_REQUEST_MESSAGE.to_string()),
                })
            }
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated routing
        // table resolved it. The framework's default for a `rest` service is a 501
        // `NotImplemented`, which reads as "this emulator has not written that
        // operation yet"; for THIS endpoint that is the wrong claim, because the
        // request named no operation of the model AT ALL — a method on a path the
        // model binds to another method, or a path the model binds to nothing.
        //
        // Resource Groups authorizes a request before it dispatches it, and the action
        // it authorizes is derived from the request's method and URI: a request those
        // cannot place on one of the model's operations carries no action to authorize,
        // so the layer ahead of the service refuses it as that authorization failure
        // ([`unauthorizable_request`]) rather than reporting on what this emulator
        // implements. It is the SAME answer for every such request, whatever method and
        // path it carried, which is why nothing of `req` is read.
        //
        // This says nothing about an operation nobody has written: a request that DOES
        // name one is routed to it and answered by its handler.
        let _ = req;
        Some(unauthorizable_request())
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

/// The MODELLED error this service answers a request that violates its input shape with:
/// `BadRequestException`, documented as "The request includes one or more parameters that
/// violate validation rules." — exactly this refusal class, and the code every operation of
/// this service declares for it.
const BAD_REQUEST_EXCEPTION: &str = "BadRequestException";

/// What this service says when the refusal carries no violation to state at all — the
/// modelled shape's own sentence, since there is no member to name.
const BAD_REQUEST_MESSAGE: &str =
    "The request includes one or more parameters that violate validation rules.";

/// Whether the clause for `violation` states no value — true for a `@pattern` requirement,
/// where this service's refusals report the expression the member's value had to match and
/// not the value that missed it, true for a member the request did not carry at all, where
/// the clause has no submitted value to quote, and false for every other constraint class,
/// whose clauses do quote the value the request carried.
///
/// It is asked about the VIOLATION rather than about a member path because the answer is a
/// property of the constraint CLASS rather than of one member: the same member quotes its
/// value for a `@range` or `@length` requirement and withholds it for a `@pattern` one
/// (`service_common::validation_message::aws_validation_refusal_withholding_violations`).
/// An ABSENT member is the same decision read off the request rather than off the value:
/// there is no value at that path, so the clause opens `Value at '<member>' …` and not with
/// the `null` token the framework writes in a value's place.
fn states_no_value(violation: &Violation) -> bool {
    matches!(
        violation.kind,
        ViolationKind::Pattern(_) | ViolationKind::MissingRequiredMember
    )
}

/// The error code a request this endpoint cannot place on one of its operations is refused
/// with: the authorization layer in front of this service derives the action to authorize
/// from the request's method and URI, so a request it cannot place names no action and what
/// it answers is an authorization failure. That layer's own class — not one this model
/// declares, because the refusal is made before the request reaches the service at all — is
/// what a client reads out of `x-amzn-errortype`.
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// The whole sentence that refusal carries: fixed text, naming neither the method, the URI
/// nor any operation, because the layer got far enough to look for an action and no further.
const UNAUTHORIZABLE_REQUEST: &str = "Unable to determine service/operation name to be authorized";

/// The status it carries: the request was not authorized, so it is not a report that this
/// emulator has yet to implement something.
const UNAUTHORIZABLE_REQUEST_STATUS: u16 = 403;

/// The media type that refusal's body carries: this service speaks `restJson1`, and the
/// refusal is made ahead of any operation, so it is written here rather than through a
/// modelled error shape.
const JSON_MEDIA_TYPE: &str = "application/json";

/// The refusal of a request that reached this service's endpoint but names no operation of
/// its model: HTTP 403 with the authorization layer's own class and fixed sentence.
///
/// The body carries the one `Message` member and nothing else: the text goes where every
/// other failure of this service carries it ([`error_message_member`]), and the SHAPE is the
/// authorization layer's rather than one this model declares, so there is no modelled
/// discriminator to name — `restJson1` resolves the class from the `x-amzn-errortype` header.
/// The sentence is a constant, so nothing of the request is echoed back into it.
fn unauthorizable_request() -> RtResponse {
    let mut document = ::serde_json::Map::new();
    document.insert(
        error_message_member::MODELLED_MESSAGE_MEMBER.to_string(),
        UNAUTHORIZABLE_REQUEST.into(),
    );
    let body = ::serde_json::Value::Object(document).to_string();
    let mut response = RtResponse::new(
        StatusCode::try_from(UNAUTHORIZABLE_REQUEST_STATUS)
            .expect("the status is a constant of this module"),
        SdkBody::from(body),
    );
    response.headers_mut().insert("content-type", JSON_MEDIA_TYPE);
    response
        .headers_mut()
        .insert("x-amzn-errortype", ACCESS_DENIED_EXCEPTION);
    response
}

/// The ARN segments this service's own validator writes WIDER than its published model
/// does, as (what the model declares, what the service names) pairs.
///
/// A Resource Groups ARN admits the service's non-production stages in its service segment
/// and a region prefix of up to four letters, neither of which the published model spells:
/// the model writes `resource-groups` and `[a-z]{2}` where the service validates
/// `resource-groups(-(test|beta|gamma))?` and `[a-z]{2,4}`. A refusal therefore quotes
/// those segments as the service names them.
///
/// A segment is a property of the EXPRESSION rather than of one shape, one member or one
/// request, so the rule holds for every ARN pattern of this model — `TagSyncTaskArn`,
/// `GroupArn`, `GroupArnV2`, `GroupStringV2`, `ApplicationArn` — and for every operation
/// that takes a member reaching one. The CHECK is unaffected: it is still the model's
/// pattern as written, so only the quoting changes.
const NAMED_BY_THE_SERVICE: [(&str, &str); 2] = [
    (":resource-groups:", ":resource-groups(-(test|beta|gamma))?:"),
    (r"[a-z]{2}(-[a-z]+)+-\d{1}", r"[a-z]{2,4}(-[a-z]+)+-\d{1}"),
];

/// `violation` as this service states it: a `@pattern` requirement carrying the expression
/// the SERVICE validates against ([`NAMED_BY_THE_SERVICE`]), and every other violation
/// untouched.
///
/// Only the expression moves. The member path, the value half, the requirement's wording,
/// the anchor rendering and the envelope all stay with the one place that writes them, so
/// this service cannot word a requirement differently from any other.
fn as_this_service_names_it(violation: &Violation) -> Violation {
    let ViolationKind::Pattern(declared) = &violation.kind else {
        return violation.clone();
    };
    let mut stated = declared.clone();
    for (model_names, service_names) in NAMED_BY_THE_SERVICE {
        stated = stated.replace(model_names, service_names);
    }
    Violation {
        kind: ViolationKind::Pattern(stated),
        ..violation.clone()
    }
}
