// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-sns-amazonsimplenotificationservice` service: how it claims requests and how it words the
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
//! This file uses three of them: `override_operation` and `override_routing_error`
//! to add the `<RequestId>` element to every awsQuery error document (below), and
//! `override_refusal` to keep a `@sensitive` member's value out of a validation
//! refusal.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## The awsQuery error document
//!
//! SNS speaks awsQuery, whose error document is
//! `<ErrorResponse><Error>…</Error><RequestId>…</RequestId></ErrorResponse>`: the
//! `<RequestId>` is a sibling of `<Error>`, OUTSIDE it, so no error shape's members
//! can carry it and the framework's error serializer — which writes only the error
//! shape's own members, inside `<Error>` — cannot either. It is a property of the
//! RESPONSE, not of the error, so this file adds it where every response this
//! service answers with passes: [`WithRequestId`], the wrapper
//! `override_operation` hands the router in place of each modelled operation, and
//! `override_routing_error` for the one failure that names no operation at all.
//!
//! ## The Region a request was addressed to
//!
//! Amazon SNS is reached through a REGIONAL endpoint, and an account reaches a Region only
//! once that Region is turned on for it. A request addressed to a Region the account has not
//! turned on is therefore refused ahead of every operation, in [`WithRequestId`] — the one
//! layer every request this service claims passes through — rather than in a handler: it is a
//! fact of the endpoint the request reached and not of the operation it named. Which Regions
//! are on for the account is the Account API's own state, read through
//! [`crate::state::region_opt_in`]; what is held to it is a CLIENT's request, so the call one
//! emulated service makes into this one in-process is not (see
//! [`addresses_a_region_the_account_cannot_use`]).

use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, OperationContext, Refusal, Refused, Service,
};
use std::collections::HashMap;
use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use aws_smithy_types::body::SdkBody;

/// The two halves of a constraint refusal's clause that only the REQUEST can state, and
/// the operations served through them.
mod constraint_refusals;

/// The closing tag of the awsQuery error document, and the only marker that tells
/// an error response apart from a success envelope (whose own request id already
/// sits in `<ResponseMetadata>`).
const ERROR_RESPONSE_CLOSE: &str = "</ErrorResponse>";

/// The closing tag of the error element the request id is a SIBLING of: what sits
/// between it and [`ERROR_RESPONSE_CLOSE`] is the only place a `<RequestId>` of
/// this document can be.
const ERROR_ELEMENT_CLOSE: &str = "</Error>";

/// The element an awsQuery error document carries beside `<Error>`.
const REQUEST_ID_ELEMENT: &str = "<RequestId>";

/// The header AWS reports the same id in, so a client correlating on the header
/// and one reading the document see one value.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The input members this service's model marks `@sensitive`, spelled the way a
/// validation path spells them (lowerCamel, as
/// `aws_smithy_schema_server::constraints::path::member` builds it).
///
/// Source: `smithy_query(query="operation", operation="CreateSMSSandboxPhoneNumber,
/// VerifySMSSandboxPhoneNumber,DeleteSMSSandboxPhoneNumber,Publish,
/// CheckIfPhoneNumberIsOptedOut,OptInPhoneNumber", model_path=
/// "services/service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/\
/// com-amazonaws-sns-amazonsimplenotificationservice.json")`: every one of them
/// reports `"sensitive": true` on its phone-number member — `PhoneNumber` on four,
/// `phoneNumber` on two, and a validation path spells both `phoneNumber`. They are
/// also the only input members of this service that both carry the trait and carry
/// a constraint to fail. An entry added here comes from that same query, never from
/// one request's shape.
const SENSITIVE_MEMBER_PATHS: &[&str] = &["phoneNumber"];

/// Whether `path` names, or sits under, a member the model marks `@sensitive`: a
/// value held under a sensitive member is sensitive too, so any segment naming one
/// redacts the clause.
fn is_sensitive_path(path: &str) -> bool {
    path.split('.')
        .any(|segment| SENSITIVE_MEMBER_PATHS.contains(&segment))
}

/// The error code the query protocols name a declared-bound refusal with (`query`
/// in `vendor/smithy-server-runtime/src/pre_dispatch.rs`). Repeated here because
/// [`Refused`] replaces the code and the message TOGETHER, and only the message
/// changes below: a client branches on the code, so it must be the one it would
/// have seen.
///
/// It is the code for a value that failed a DECLARED BOUND and for nothing else.
/// A refusal the framework describes with the same `Refusal::Invalid` but renders
/// under another code — an absent required member, which travels as a codec error
/// and renders as `MalformedInput` — must not be reworded here, and
/// [`without_sensitive_values`] declines any refusal that carries one.
const BOUND_REFUSAL_CODE: &str = "ValidationError";

/// The code SNS names a refusal of the member that ADDRESSES the resource a call acts on
/// with: the `awsQueryError` code of the modelled `InvalidParameterException`
/// (`smithy_query(query="operation", operation="ListSubscriptionsByTopic")` reports
/// `awsQueryError {code: InvalidParameter, httpResponseCode: 400}`), which is the error a
/// generated client maps back to that exception.
const ADDRESSED_MEMBER_REFUSAL_CODE: &str = "InvalidParameter";

/// How SNS states that a required member carried no value at all: `Invalid parameter:`,
/// the member as the request spells it, and the reason. Fixed text around the one
/// variable part, which is the member name.
fn no_value_for_required_parameter(member: &str) -> String {
    format!("Invalid parameter: {member} Reason: no value for required parameter")
}

/// The refusal this service answers a member that ADDRESSES the resource a call acts on
/// with, or `None` when no violation is about such a member.
///
/// The ARN member is the one SNS resolves BEFORE anything else about a request — it names
/// the resource the call acts on, and the account that resource belongs to — so a fault in
/// it is reported by the service itself, as the modelled `InvalidParameter`, rather than by
/// the generic validation layer in front of it. Two faults reach that resolution:
///
/// * the member carried no value at all ([`no_value_for_required_parameter`]);
/// * the value it carried is not an ARN, which is the service's OWN parse of it
///   ([`crate::state::arn_refusal`] — the same reading every operation that resolves an ARN
///   performs, so an empty value and a value of too few elements are refused with the
///   structural reason the parse gives rather than for the declared length of the member).
///
/// An ARN-SHAPED value is left to the declared rules of the input: it parses, so the
/// resolution has nothing to report about it, and a value past the member's declared
/// maximum is a constraint violation of the request like any other.
fn addressed_member_refusal(violations: &[Violation]) -> Option<Refused> {
    violations.iter().find_map(|violation| {
        let member = crate::state::account_resolution::arn_member_of_path(&violation.path)?;
        let message = match violation.kind {
            ViolationKind::MissingRequiredMember => no_value_for_required_parameter(member),
            _ => crate::state::arn_refusal(member, violation.value.as_deref()?)?,
        };
        Some(Refused {
            code: ADDRESSED_MEMBER_REFUSAL_CODE.to_string(),
            message,
        })
    })
}

/// How this service words a request the framework refused before any handler ran.
///
/// Two classes, told apart by WHICH layer of SNS judges the request:
///
/// 1. the member that addresses the resource is absent, or carries a value that is not an
///    ARN — resolved by the service itself, so it answers its own modelled
///    `InvalidParameter` ([`addressed_member_refusal`]);
/// 2. anything else the declared rules of the input reject — a value outside a bound, a
///    member absent from a shape the service has no resource to resolve from — is a
///    constraint violation of the REQUEST, stated in the validation layer's own
///    `<n> validation error(s) detected: …` sentence under the code the query protocol's
///    validation layer names ([`BOUND_REFUSAL_CODE`]). That code is the whole point of
///    the arm: a body the service could not READ at all is a different failure
///    (`MalformedInput`), and a request whose members were read and then judged must not
///    be reported as one.
///
/// The clauses of the second class are the framework's own, through the tree's shared
/// renderer, with the halves a clause states ABOUT THE REQUEST decided here: a
/// `@sensitive` member's value is lifted out of its clause ([`is_sensitive_path`]), and a
/// constraint broken by one ELEMENT of a list is stated at the list member quoting the
/// whole list — which only the request can answer, so `lists` carries it (keyed by the
/// member path the clause is stated at) for the seam that HAS the request
/// ([`constraint_refusals`]) and is empty for [`Service::override_refusal`], which does
/// not. `input_schemas` are the operation input shapes the element constraint sets are
/// read off, and are empty for the same reason: that seam is not told which operation the
/// violations came from, so a grouped clause it cannot ground in the model keeps the
/// framework's own per-element text.
///
/// A `@pattern` is quoted as the MODEL writes the expression, anchors included, which is
/// what this service's recorded refusals state.
fn stated_refusal(
    refusal: &Refusal,
    input_schemas: &[&'static Schema],
    lists: &HashMap<String, String>,
) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    if let Some(refused) = addressed_member_refusal(violations) {
        return Some(refused);
    }
    let stated =
        ::service_common::validation_message::aws_validation_refusal_over_elements_quoting_withholding(
            refusal,
            input_schemas,
            str::to_string,
            |member| lists.get(member).cloned(),
            is_sensitive_path,
        )?;
    Some(Refused {
        code: BOUND_REFUSAL_CODE.to_string(),
        message: stated.message,
    })
}

/// `resp` with the `<RequestId>` element an awsQuery error document carries, when
/// it is such a document and does not already have one.
///
/// Every other response is returned untouched: a success envelope already carries
/// its request id inside `<ResponseMetadata>`, and a body that is not an
/// `<ErrorResponse>` document has nowhere this element belongs.
fn with_request_id(mut resp: RtResponse) -> RtResponse {
    let Some(bytes) = resp.body().bytes() else {
        return resp;
    };
    let Ok(body) = std::str::from_utf8(bytes) else {
        return resp;
    };
    // The LAST occurrence: every interpolated value in the document is XML-escaped,
    // so the closing tag cannot appear inside one, and anchoring on the last keeps
    // that true of any document the framework adds around it later.
    let Some(close) = body.rfind(ERROR_RESPONSE_CLOSE) else {
        return resp;
    };
    // Only the SIBLING position counts as "already has one": a `<RequestId>`
    // somewhere inside `<Error>` (a member of some future error shape, say) is a
    // different element and does not answer for this one.
    let siblings = match body[..close].rfind(ERROR_ELEMENT_CLOSE) {
        Some(error_end) => &body[error_end..close],
        None => &body[..close],
    };
    if siblings.contains(REQUEST_ID_ELEMENT) {
        return resp;
    }
    let request_id = crate::state::new_request_id();
    let mut document = String::with_capacity(body.len() + request_id.len() + 24);
    document.push_str(&body[..close]);
    document.push_str(REQUEST_ID_ELEMENT);
    document.push_str(&request_id);
    document.push_str("</RequestId>");
    document.push_str(&body[close..]);
    *resp.body_mut() = SdkBody::from(document);
    // Dropped rather than fatal if the HTTP layer cannot carry it: the document
    // already states the id, and a header is not worth failing a modelled error for.
    let _ = resp.headers_mut().try_insert(REQUEST_ID_HEADER, request_id);
    resp
}

/// Every modelled operation of this service, answered through
/// [`with_request_id`].
///
/// One value serves them all: the operation a request names is resolved from the
/// request the same way the router resolves it, and `run` delegates to it, so this
/// wrapper adds the response element and decides nothing else — not routing, not
/// auth (its `auth_schemes` stays `None`, which defers to the modelled operation
/// the routing key names), and not the body.
///
/// The lookup happens twice per request — once in `override_operation`, which
/// hands this wrapper back only for a key the routing table answers, and once
/// here. That is deliberate and costs one `HashMap` probe: declining in
/// `override_operation` is what keeps a request naming no modelled action on the
/// ROUTER's own path (its routing-error answer, rendered before authentication)
/// rather than quietly moving it behind this wrapper.
struct WithRequestId<Eng: Send + Sync + 'static> {
    /// The shared engine, held so the gates in front of every operation — the request-rate
    /// budgets of [`crate::state::request_quota`] — reach this service's own store. The
    /// operations themselves reach it through the generated entry, which owns its own handle.
    engine: Arc<Eng>,
    /// The clause halves only the request can state, held because this is the layer that
    /// HAS the request ([`constraint_refusals`]): a request breaking a modelled constraint
    /// is refused here, in the same envelope and under the same wording the walk behind it
    /// would have used. Shared with the link-visit mounting, so a call a client posts and
    /// the same call written as a link are refused identically.
    clauses: Arc<constraint_refusals::StatedClauses>,
}

/// The answer this endpoint gives a request addressing an account it does not serve: the
/// awsQuery error document of the account-resolution refusal
/// ([`crate::state::account_resolution`]), in the same envelope every other refusal of
/// this service is stated in.
fn no_account_response() -> RtResponse {
    let body = aws_smithy_schema_server::query_error_body(
        false,
        crate::state::account_resolution::NO_ACCOUNT_CODE,
        crate::state::account_resolution::NO_ACCOUNT_MESSAGE,
    );
    let status = ::aws_smithy_runtime_api::http::StatusCode::try_from(
        crate::state::account_resolution::NO_ACCOUNT_STATUS,
    )
    .expect("the refusal's status is a valid constant");
    let mut resp = RtResponse::new(status, SdkBody::from(body));
    resp.headers_mut().insert("content-type", "text/xml");
    resp
}

/// The answer this endpoint gives a call past the published request quota of the operation it
/// names: the awsQuery error document of the throttling refusal
/// ([`crate::state::request_quota`]), in the same envelope every other refusal of this
/// service is stated in.
fn throttled_response() -> RtResponse {
    let body = aws_smithy_schema_server::query_error_body(
        false,
        crate::state::request_quota::THROTTLE_CODE,
        crate::state::request_quota::THROTTLE_MESSAGE,
    );
    let status = ::aws_smithy_runtime_api::http::StatusCode::try_from(
        crate::state::request_quota::THROTTLE_STATUS,
    )
    .expect("the refusal's status is a valid constant");
    let mut resp = RtResponse::new(status, SdkBody::from(body));
    resp.headers_mut().insert("content-type", "text/xml");
    resp
}

/// The answer this endpoint gives a request addressed to a Region the account has not turned
/// on: the awsQuery error document of the Region-admission refusal
/// ([`crate::state::region_opt_in`]), in the same envelope every other refusal of this
/// service is stated in.
fn region_not_enabled_response() -> RtResponse {
    let body = aws_smithy_schema_server::query_error_body(
        false,
        crate::state::region_opt_in::REGION_NOT_ENABLED_CODE,
        crate::state::region_opt_in::REGION_NOT_ENABLED_MESSAGE,
    );
    let status = ::aws_smithy_runtime_api::http::StatusCode::try_from(
        crate::state::region_opt_in::REGION_NOT_ENABLED_STATUS,
    )
    .expect("the refusal's status is a valid constant");
    let mut resp = RtResponse::new(status, SdkBody::from(body));
    resp.headers_mut().insert("content-type", "text/xml");
    resp
}

/// Whether `req` addresses an account this endpoint does not serve, and so is refused
/// before any operation of this service reads it.
fn addresses_another_account(req: &RtRequest, ctx: &OperationContext<'_>) -> bool {
    let Some(body) = req.body().bytes() else {
        // A body this process has not buffered is one no ARN could be read from; the
        // request then travels on to the operation, which judges what it can read.
        return false;
    };
    let region = crate::state::request_region(ctx.parts());
    crate::state::account_resolution::addresses_another_account(body, &region)
}

/// Whether the Region `req` is addressed to is one this account has not turned on, and so is
/// refused before anything of the request is read
/// ([`crate::state::region_opt_in::region_is_enabled_for_account`]).
///
/// The opt-in is a fact of the account's own CREDENTIAL at a regional front door, so what is
/// held to it is a CLIENT's request. The call one emulated service makes INTO this one
/// in-process is not that: it is this process reaching its own store on behalf of a client it
/// already served elsewhere, presenting the emulator's own root credential — the same reason
/// no document of this account is in force on such a call
/// ([`crate::state::authorization`]). Nothing a client sends can claim to be one: the marker
/// is the chain-depth extension the framework stamps on every in-process callback, which an
/// external request carries none of ([`crate::state::authorization::is_in_process_call`]).
fn addresses_a_region_the_account_cannot_use<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
) -> bool {
    if crate::state::authorization::is_in_process_call(ctx) {
        return false;
    }
    let region = crate::state::request_region(ctx.parts());
    !crate::state::region_opt_in::region_is_enabled_for_account(
        engine,
        &region,
        ::std::time::SystemTime::now(),
    )
}

impl<Eng: Send + Sync + 'static> ErasedOperation for WithRequestId<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The REGION the request was addressed to is decided first of all: Amazon SNS is
            // reached through a REGIONAL endpoint, and a Region the account has not turned on
            // serves it nothing at all — every request addressed there is refused rather than
            // answered with an empty result, which is what lets a client tell "this Region is
            // not available to me" from "this Region holds nothing of mine". It belongs here
            // rather than in any one handler because it is a fact of the ENDPOINT the request
            // reached, not of the operation it named, and it is read before the quota below
            // because a request the endpoint does not serve at all performs nothing and
            // consumes nothing ([`crate::state::region_opt_in`]).
            if addresses_a_region_the_account_cannot_use(&*self.engine, ctx) {
                return with_request_id(region_not_enabled_response());
            }
            // The request RATE is decided next: a published quota is a property of
            // the endpoint the request reached rather than of any operation's own work, so a
            // call past it is refused before anything of the request is read and performs
            // nothing at all. The operation it names is the request's own routing key, which
            // is the name the quota is published per.
            if let Ok(operation) = svc.definition().protocol().routing_key(req) {
                let region = crate::state::request_region(ctx.parts());
                if crate::state::request_quota::is_throttled(&*self.engine, operation, &region) {
                    return with_request_id(throttled_response());
                }
            }
            // The account the request addresses is resolved BEFORE the operation reads
            // the request: an ARN of another account names no resource this endpoint can
            // resolve, and the refusal reports nothing about what the account it does
            // serve holds. It is applied here, once, because it is the layer in front of
            // every operation rather than a rule of any one of them.
            if addresses_another_account(req, ctx) {
                return with_request_id(no_account_response());
            }
            let definition = svc.definition();
            // A request that breaks a modelled constraint is refused BEFORE the operation
            // reads it, as the framework's own walk would refuse it — here, because the two
            // halves of a constraint clause that are facts about the REQUEST can only be
            // read where the request still is ([`constraint_refusals`]).
            if let Some(response) = self.clauses.refusal(definition, req) {
                return with_request_id(response);
            }
            let modeled = definition
                .protocol()
                .routing_key(req)
                .ok()
                .and_then(|key| definition.routing_table().get(key));
            match modeled {
                Some(op) => with_request_id(op.run(svc, req, ctx).await),
                // Unreachable through `override_operation`, which hands this
                // wrapper back only for a request the routing table answers:
                // state the protocol's own routing failure rather than panic.
                None => with_request_id(definition.routing_error_response(req)),
            }
        })
    }
}

/// A VISIT to one of the links this service hands a subscriber — the `SubscribeURL` of a
/// confirmation request, the `UnsubscribeURL` of a delivered notification — served as the
/// call that link writes ([`crate::state::visited_link`]).
///
/// It is served HERE rather than by the routing table because the model's routing key is the
/// `Action` of an awsQuery FORM BODY, which the `GET` a link is followed with carries none
/// of. The visit is turned into the POST of the same action and then served through
/// [`WithRequestId`] — the one path every other call of this API takes — so a call a client
/// posts and the same call written as a link are answered by the same operation, under the
/// same quota and the same account resolution.
///
/// One mounting per CALLER a link can be followed by ([`Self::anonymous`]), because what a
/// visit presents decides who is calling and not whether the call is served: both serve the
/// same rebuilt call through the same path.
struct VisitedLink<Eng: Send + Sync + 'static> {
    /// The serving path every other request of this service goes through.
    serving: WithRequestId<Eng>,
    /// Whether this mounting is the one for a visit presenting NO credential, which is served
    /// unsigned ([`Self::auth_schemes`]).
    anonymous: bool,
}

impl<Eng: Send + Sync + 'static> ErasedOperation for VisitedLink<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let Some(rebuilt) = crate::state::visited_link::as_form_request(req) else {
                // Unreachable through `override_operation`, which hands this back only for a
                // request that follows one of this service's links: state the protocol's own
                // routing failure rather than panic.
                return svc.definition().routing_error_response(req);
            };
            // The call is served as one ADDRESSED to the endpoint the link was written on —
            // the one of the region the resource it names belongs to — because this emulator
            // serves every region at one address while the link AWS mints carries the region
            // in its own host ([`crate::state::visited_link::addressed_region`]). A link
            // naming no ARN is served exactly where the request arrived.
            let addressed = crate::state::visited_link::addressed_region(req)
                .map(|region| {
                    crate::state::visited_link::addressed_at_the_endpoint_of(ctx.parts(), &region)
                });
            match addressed.as_ref() {
                Some(parts) => {
                    let ctx = OperationContext::new(parts, ctx.identity(), ctx.callback().clone());
                    self.serving.run(svc, &rebuilt, &ctx).await
                }
                None => self.serving.run(svc, &rebuilt, ctx).await,
            }
        })
    }

    /// `Some(&[])` for the visit presenting NO credential, and the model's own schemes for one
    /// that presents a credential.
    ///
    /// The credential-less visit is served unsigned because that is the caller these links
    /// exist for: they travel to a subscription's ENDPOINT, and its owner follows the address
    /// it was given ("to confirm the subscription, visit the SubscribeURL included in this
    /// message") holding no Amazon Web Services credential at all. A link this service mints
    /// and then refuses for want of a signature leads nowhere, which is why the sibling address
    /// a subscriber is handed declares the same thing ([`SigningCertificate::auth_schemes`]).
    ///
    /// A visit that DOES present one is the same call made by a client that signs what it sends
    /// — the one an `AuthenticateOnUnsubscribe` subscription's own link requires, "only the
    /// owner of the subscription or the topic's owner can unsubscribe, and an Amazon Web
    /// Services signature is required" (`Unsubscribe`) — so this mounting declares no scheme
    /// of its own for it and the framework verifies the signature it carries, exactly as it
    /// verifies the POST of the same call. Withholding a scheme here is what keeps the
    /// verification the front door's, so nothing about this mounting can serve an unverified
    /// credential.
    ///
    /// Neither widens anything: this mounting is reached only by a request that follows one of
    /// the two links this service minted ([`Service::can_handle`]), and what such a visit may
    /// then DO is the call's own to say — an unsubscribe of a subscription that requires
    /// authentication for deletion is refused by that operation
    /// ([`crate::ops::unsubscribe`]) for a requester that authenticated nobody, exactly as
    /// Amazon SNS refuses it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        if self.anonymous {
            return Some(&[]);
        }
        None
    }
}

/// The media type the signing certificate is served as: it is a PEM certificate file.
const CERTIFICATE_MEDIA_TYPE: &str = "application/x-pem-file";

/// The document published at the URL every delivered notification carries as its
/// `SigningCertURL`: the X.509 certificate that verifies the signature on that notification
/// ([`crate::state::notification_signature`]).
///
/// It is served HERE rather than by a modelled operation because it is not one: SNS
/// publishes the certificate as a plain document a subscriber fetches by URL, which the
/// model's routing key — the `Action` of an awsQuery form — cannot name. That is what
/// `override_operation` is for.
struct SigningCertificate;

impl ErasedOperation for SigningCertificate {
    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let (status, media_type, body) =
                match crate::state::notification_signature::published_certificate(req.uri()) {
                    Some(certificate) => (200, CERTIFICATE_MEDIA_TYPE, certificate.to_string()),
                    // A URL that names no certificate this process holds leads to no
                    // document, which is what a fetch of it is told.
                    None => (
                        404,
                        "text/plain",
                        "no such signing certificate".to_string(),
                    ),
                };
            let status = ::aws_smithy_runtime_api::http::StatusCode::try_from(status)
                .expect("the certificate response's status is a valid constant");
            let mut resp = RtResponse::new(status, SdkBody::from(body));
            resp.headers_mut().insert("content-type", media_type);
            resp
        })
    }

    /// `Some(&[])` — served to a caller presenting NO credential, because the document it
    /// answers is the PUBLIC half of this service's signing key: a subscriber verifying a
    /// delivered message fetches this URL as the plain `https` address the message named
    /// ("Retrieve the certificate … and extract the public key from it", Amazon SNS
    /// Developer Guide, "Verifying the signatures of Amazon SNS messages"), which is a fetch
    /// that carries no AWS credential at all. Nothing about the caller decides what this
    /// answers, and nothing private is in it — the private half is never read outside
    /// [`crate::state::notification_signature`].
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
}

/// The `com-amazonaws-sns-amazonsimplenotificationservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// Held, not built per request: `override_operation` returns a reference to it.
    with_request_id: WithRequestId<Eng>,
    /// Held for the same reason: a visit to one of this service's links, presenting no
    /// credential.
    visited_link: VisitedLink<Eng>,
    /// The same, for a visit that presents one ([`VisitedLink::auth_schemes`]).
    signed_visited_link: VisitedLink<Eng>,
    /// Held for the same reason: the signing certificate's own answer.
    signing_certificate: SigningCertificate,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        // The key the notifications of this service are signed with is the SERVICE's own, so
        // it is generated here rather than on the publish that first needs it.
        crate::state::notification_signature::prepare_signing_key();
        // ONE table of the clause halves a constraint refusal reads back from the request,
        // built once and shared by every mounting that serves a modelled call.
        let clauses = Arc::new(constraint_refusals::stated_clauses::<Eng>());
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            with_request_id: WithRequestId {
                engine: Arc::clone(&engine),
                clauses: Arc::clone(&clauses),
            },
            visited_link: VisitedLink {
                serving: WithRequestId {
                    engine: Arc::clone(&engine),
                    clauses: Arc::clone(&clauses),
                },
                anonymous: true,
            },
            signed_visited_link: VisitedLink {
                serving: WithRequestId { engine, clauses },
                anonymous: false,
            },
            signing_certificate: SigningCertificate,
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
        // A fetch of the SIGNING CERTIFICATE this service publishes is this service's, when
        // it is the fetch that document exists for: the URL a delivered message carries is
        // handed to a SUBSCRIBER ([`crate::state::notification_signature`]), which follows it
        // with NO credential of its own — so neither a credential scope nor the host names
        // this service for the router, and the request would be claimed by nobody. The claim
        // is narrowed to exactly that request: this service's own published document path
        // (which no modelled operation of this API binds), presenting no credential, and
        // addressed to the emulator's own endpoint — the authority a served process
        // announces the document at ([`crate::state::notification_signature::announced_authority`]),
        // which names no service of its own. A credentialled request, and one addressed to
        // this service's own host, are claimed by the routing below as every other request of
        // this API is.
        if crate::state::notification_signature::addresses_certificate(
            parts.method.as_str(),
            &parts.uri.to_string(),
        ) && parts.headers.get(::http::header::AUTHORIZATION).is_none()
            && ::service_common::data_plane_addressing::reached_emulator_endpoint_of_parts(parts)
                .is_some()
        {
            return true;
        }
        // A VISIT to one of the links this service hands a subscriber is this service's for
        // the same reason and under the same narrowing: the URL travels to the ENDPOINT, whose
        // owner follows it, so nothing in the request names this service for the router when
        // the visit carries no credential of its own. Only a request that follows one of the
        // links this service MINTED is claimed ([`crate::state::visited_link::visits_a_link`]),
        // and only at the emulator's own endpoint — a link followed at this service's own host
        // is claimed by the routing below, as every other request of this API is. The method is
        // read first, so no request of any other shape is formatted for this question.
        //
        // A visit PRESENTING a credential is claimed here too, because where that credential
        // travels is not part of the call: one presented in a presigned QUERY names this
        // service nowhere else in the request, and a link this service minted that is answered
        // as a request for nothing leads nowhere whichever way it was followed. What the
        // credential decides is who is calling, and whether it is verified at all is the
        // mounting's own statement ([`VisitedLink::auth_schemes`]).
        if parts.method == ::http::Method::GET
            && crate::state::visited_link::visits_a_link(
                parts.method.as_str(),
                &parts.uri.to_string(),
            )
            && ::service_common::data_plane_addressing::reached_emulator_endpoint_of_parts(parts)
                .is_some()
        {
            return true;
        }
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
        // The signing certificate of the notifications this service delivers is a plain
        // document fetched by URL, which no modelled action names, so it is answered before
        // the routing table is consulted.
        if crate::state::notification_signature::addresses_certificate(req.method(), req.uri()) {
            return Some(&self.signing_certificate);
        }
        // A visit to one of the links this service hands a subscriber names its action in the
        // query string of a `GET`, which the model's routing key cannot read, so it is
        // answered as the call that link writes before the routing table is consulted —
        // however the visit presents a credential, because a client that signs what it sends
        // writes the same call: a query request travels by HTTP GET as well as by POST, and a
        // GET carries its action in the query string either way. WHICH mounting serves it is
        // what the credential decides: the one declaring no auth scheme for a visit presenting
        // none, and the one leaving the verification to the framework for a visit presenting
        // one ([`VisitedLink::auth_schemes`]).
        if crate::state::visited_link::visits_a_link(req.method(), req.uri()) {
            let anonymous = crate::state::visited_link::visits_a_link_with_no_credential(
                req.method(),
                req.uri(),
                req.headers().get(::http::header::AUTHORIZATION.as_str()),
            );
            if anonymous {
                return Some(&self.visited_link);
            }
            return Some(&self.signed_visited_link);
        }
        // Serve every modelled operation through [`WithRequestId`], which answers
        // from the generated routing table and then adds the `<RequestId>` element
        // the awsQuery error document carries beside `<Error>` — the one place every
        // response of every operation passes through, so no operation can answer an
        // error document without it. A request the routing table does not answer is
        // left to the router, which renders this service's own routing failure.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.entry.routing_table().get(key)?;
        Some(&self.with_request_id)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The framework refuses a request that fails a modelled rule before any handler
        // runs; which error SNS names such a refusal by depends on which of its layers
        // judged the request, and a `@sensitive` member's value is never reproduced in
        // the sentence. See [`stated_refusal`] — this seam holds no request, so the two
        // halves of a clause that are facts about the request are left unstated here and
        // stated in front of the operation ([`constraint_refusals`]).
        stated_refusal(refusal, &[], &HashMap::new())
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The protocol-correct default (query -> 400 InvalidAction text/xml), plus
        // the `<RequestId>` element every awsQuery error document carries: a request
        // that named no modelled action is answered with the same document shape as
        // one that named a modelled action and failed.
        Some(with_request_id(self.entry.routing_error_response(req)))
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
