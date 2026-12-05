// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-pinpoint-pinpoint` service: how it claims requests and how it words the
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
//! ## Naming the request a failure answers
//!
//! Every exception shape of this model is a structure of TWO members, `Message` and
//! `RequestID` ("The unique identifier for the request or response.") —
//! `smithy_query(query="shape",shape="NotFoundException,BadRequestException,ForbiddenException,InternalServerErrorException,MethodNotAllowedException,PayloadTooLargeException,TooManyRequestsException")`
//! lists exactly those two on each of the seven — so every failure this service answers
//! names the request it answers in [`REQUEST_ID_MEMBER`] of its JSON error body.
//!
//! The id belongs to the RESPONSE and not to the resource the request named: it is a
//! correlation id a client logs and an SDK's retry and telemetry layers read, so it is
//! minted per response, carries nothing out of the request, and two failures never report
//! one id. Nothing a handler holds is it, and a request refused BEFORE any handler runs
//! (a missing required member, a value outside a modelled bound) or refused with no
//! handler to run at all (a path naming no modelled operation, a transport failure
//! detected up front) has no handler to set it — which is why it is reported at the
//! layers every response of this service passes through rather than per exception.
//!
//! The rule itself is not restated here: `service_common::query_error_envelope` owns it
//! for every emulated service, and this file chooses only the report this protocol takes
//! (the body member — restJson1 has no envelope element for the id) and wires it at the
//! two layers:
//!
//! * [`RequestIdReportedOperation`], the wrapper [`Service::override_operation`] hands the
//!   router in place of each modelled operation, covers every failure an operation answers
//!   — a modelled error, and a constraint refusal raised while that operation was being
//!   served;
//! * [`RequestIdEnvelopeDefinition::reporting`], the definition wrapper
//!   [`Service::definition`] hands back, covers a response NO operation produced: a
//!   routing failure, a transport failure detected up front, and a pre-dispatch
//!   authentication refusal.
//!
//! A SUCCESS is left exactly as the renderer wrote it: its body is the modelled output,
//! which states whatever the model declares for it. Nothing else about a failure changes
//! either — the status, the error code and every other byte of the body stay as the
//! renderer wrote them.
//!
//! ## How large a request this service reads
//!
//! Ahead of every layer above is the front door's size cap: a request whose HTTP body is
//! longer than [`MAX_REQUEST_CONTENT_LENGTH_BYTES`] is refused before it is deserialized,
//! before its input is validated and before any handler runs. The refusal belongs to that
//! layer rather than to this model — `service_common::front_door` owns its status, its media
//! type and its one sentence for every emulated service — so this file states only the cap
//! this endpoint publishes and wraps the one place every operation is served through in it
//! ([`ContentLengthCapped`]).
//!
//! ## The two readings in front of the operations
//!
//! Behind that cap, the one place every operation is served through carries two rules this
//! model's own wire needs, each in its own module:
//!
//! * [`stated_message_configuration`] — the message configuration a direct send does not
//!   state. The model marks it `@required` together with `@clientOptional`, so it is not a
//!   member the service requires of a request, while the framework refuses an absent
//!   `@required` body member before any handler runs.
//! * [`unreadable_enum_token`] — a token no enumerated type of this model accepts, which is
//!   a failure of the layer that READS the body rather than a broken constraint, and is
//!   answered with that layer's own sentence. Its two halves meet here: the words in
//!   [`Service::override_refusal`] below, and the position in the submitted document in the
//!   wrapper's own answer ([`with_request_id_and_token_position`]).
//!
//! A path no operation of this model is bound to, under a method no operation binds it
//! under, never reaches either: the layer in front of this service can name no action to
//! authorize for such a request, and [`Service::override_routing_error`] answers it with
//! that layer's refusal ([`unauthorizable_request`]).

use aws_smithy_runtime_api::http::{
    Request as RtRequest, Response as RtResponse, StatusCode,
};
use aws_smithy_types::body::SdkBody;
use service_common::front_door::ContentLengthCapped;
use service_common::query_error_envelope::{
    with_request_id_error_member_named, RequestIdEnvelopeDefinition,
};
use service_common::restated_refusal::RestatedRefusalOperation;
use smithy_server_runtime::{
    http, ErasedOperation, ErasedServiceDefinition, Refusal, Refused, Service,
};
use std::sync::Arc;

use aws_smithy_schema_server::constraints::ViolationKind;

/// How this service refuses a request body carrying a token no enumerated type of its
/// model accepts — the READING failure such a token is, rather than a broken constraint.
mod unreadable_enum_token;

/// The message configuration a direct send does not state, which this model marks as a
/// member the service does not require.
mod stated_message_configuration;

use stated_message_configuration::MessageConfigurationOptional;

/// The error shape this service answers a request it could not read with: the one
/// client-error shape of this model that every operation declares for a malformed
/// request (`smithy_query(query="operation",operation="SendOTPMessage")` lists
/// `BadRequestException` at HTTP 400).
const BAD_REQUEST_SHAPE: &str = "BadRequestException";

/// The Smithy member name a constraint violation's dotted path ends in.
///
/// A violation states its path in the lowerCamel spelling the wire uses
/// (`verifyOTPMessageRequestParameters.destinationIdentity`), while this service names
/// the member in a refusal the way the model declares it; the two differ only in the
/// first character, which is what is restored here.
fn member_name_of(path: &str) -> String {
    let last = path.rsplit('.').next().unwrap_or(path);
    let mut chars = last.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The largest HTTP body this service's front door reads, in bytes.
///
/// The request-size cap is the ENDPOINT's and not any operation's: no member of this model
/// carries a length bound that states it, every operation is behind the same cap, and a
/// request over it is refused with the body unread — so it is stated once, here, and applied
/// to every request this service claims ([`ContentLengthCapped`], wired in
/// [`EmulatedService::new`]). Recorded behaviour of this service's front door: a body of
/// exactly this many bytes is served normally and one byte more is refused.
pub const MAX_REQUEST_CONTENT_LENGTH_BYTES: usize = 10_485_760;

/// The member this service's JSON error bodies name the request they answer in: the
/// `RequestID` member every exception shape of this model declares beside `Message`
/// (see the module docs for the `smithy_query` call that lists them).
const REQUEST_ID_MEMBER: &str = "RequestID";

/// The member every exception shape of this model carries its text in, and under which
/// an SDK deserializing one of them looks for it: `Message`, declared by all seven of
/// them with no `@jsonName` (the module docs cite the `smithy_query` call), so a restJson1
/// body goes out under that Smithy name.
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// The member the FRAMEWORK's own refusal renderer writes that text in: the member of the
/// synthetic shape it builds a refusal from, for a request refused before any handler ran.
const RENDERED_MESSAGE_MEMBER: &str = "message";

/// The error code a request this endpoint cannot place on one of its operations is refused
/// with: the authorization layer in front of this service derives the action to authorize
/// from the request's method and URI, so a request whose method and URI name no operation
/// of this model names no action either, and what answers it is an authorization failure.
/// That layer's own class — not one this model declares, because the refusal is made
/// before the request reaches the service at all — is what a client reads out of
/// `x-amzn-errortype`.
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";

/// The whole sentence that refusal carries: fixed text, naming neither the method, the URI
/// nor any operation, because the layer got far enough to look for an action and no
/// further.
const UNAUTHORIZABLE_REQUEST: &str = "Unable to determine service/operation name to be authorized";

/// The status it carries: the request was not authorized, so it is not a report that this
/// emulator has yet to implement something.
const UNAUTHORIZABLE_REQUEST_STATUS: u16 = 403;

/// The media type that refusal's body carries: this service speaks `restJson1`, and the
/// refusal is made ahead of any operation, so it is written here rather than through a
/// modelled error shape.
const JSON_MEDIA_TYPE: &str = "application/json";

/// The refusal of a request that reached this service's endpoint but whose method and URI
/// name no operation of its model: HTTP [`UNAUTHORIZABLE_REQUEST_STATUS`] with the
/// authorization layer's own class and fixed sentence.
///
/// The body carries the one lower-case `message` member and nothing else: the SHAPE of
/// this refusal is that layer's rather than one this model declares, so there is no
/// modelled discriminator to name and no report of this service's own to add —
/// `restJson1` resolves the class from the `x-amzn-errortype` header. The sentence is a
/// constant, so nothing of the request is echoed back into it.
fn unauthorizable_request() -> RtResponse {
    let body = ::serde_json::json!({ RENDERED_MESSAGE_MEMBER: UNAUTHORIZABLE_REQUEST }).to_string();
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

/// Every error shape of this model, by the wire code (`__type`) it renders under — the
/// seven the module docs cite, each declaring `Message` beside `RequestID`.
///
/// The rename below is keyed on THIS set rather than on the status, so a failure whose
/// class this model does not declare (the scaffold's own 501, a routing failure) keeps
/// the body its renderer wrote.
const MODELLED_ERROR_SHAPES: [&str; 7] = [
    "BadRequestException",
    "ForbiddenException",
    "InternalServerErrorException",
    "MethodNotAllowedException",
    "NotFoundException",
    "PayloadTooLargeException",
    "TooManyRequestsException",
];

/// How one response of this service reports the request it answers and the text of a
/// failure — the one report both layers below are handed, so a failure an operation
/// produced and a failure no operation produced are answered the same way.
///
/// An error a HANDLER returns is serialized from the model's own shape, so its text is
/// already in [`MODELLED_MESSAGE_MEMBER`]. The body the FRAMEWORK renders for a request it
/// refused before any handler ran carries it in [`RENDERED_MESSAGE_MEMBER`] instead, even
/// when the code names one of this model's own shapes (which `override_refusal` below
/// makes it do), so an SDK deserializing that modelled exception would find no text at
/// all. The renaming itself is `service-common`'s; this file states only the two member
/// names and the shapes the rule covers, and leaves the status, the discriminator, every
/// other member and the whole success path exactly as the renderer wrote them.
fn with_request_id_member(
    resp: ::aws_smithy_runtime_api::http::Response,
) -> ::aws_smithy_runtime_api::http::Response {
    let resp = ::service_common::error_detail_member::with_renamed_detail_member(
        resp,
        &MODELLED_ERROR_SHAPES,
        RENDERED_MESSAGE_MEMBER,
        MODELLED_MESSAGE_MEMBER,
    );
    with_request_id_error_member_named(resp, REQUEST_ID_MEMBER)
}

/// How this service answers ONE served request: the position of an unreadable token added
/// to the refusal that noted it ([`unreadable_enum_token`]), and then the request this
/// response answers named the way every response of this service names it
/// ([`with_request_id_member`]).
///
/// The order is the one the two rules need: the position is added to the text where the
/// FRAMEWORK's renderer wrote it, and the renaming that moves that text into the modelled
/// member comes after. Nothing else about the response changes, and a response that noted
/// no token keeps every byte the renderer wrote apart from that renaming.
fn with_request_id_and_token_position(
    req: &RtRequest,
    resp: RtResponse,
    noted: Option<String>,
) -> RtResponse {
    let positioned = unreadable_enum_token::with_token_position(req, resp, noted.as_deref());
    with_request_id_member(positioned)
}

/// The `com-amazonaws-pinpoint-pinpoint` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with its framework-level error renderers wrapped so a failure
    /// NO operation produced still names the request it answers (see the module docs).
    entry: RequestIdEnvelopeDefinition<crate::ServiceDefinition<Eng>>,
    /// Serves the modelled operation this service's own routing table names for a request,
    /// so every failure an operation answers names the request it answers and a refusal
    /// that noted an unreadable token carries the position it stopped at — behind the
    /// front door's request-size cap ([`MAX_REQUEST_CONTENT_LENGTH_BYTES`]), which is read
    /// before the request is deserialized and refuses an over-sized body with the
    /// application never reached. Held, not built per request: `override_operation` hands
    /// back a reference to it.
    served: ContentLengthCapped<MessageConfigurationOptional<RestatedRefusalOperation>>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: RequestIdEnvelopeDefinition::reporting(
                crate::ServiceDefinition::new(engine),
                with_request_id_member,
            ),
            served: ContentLengthCapped::new(
                MessageConfigurationOptional::new(RestatedRefusalOperation::new(
                    with_request_id_and_token_position,
                )),
                MAX_REQUEST_CONTENT_LENGTH_BYTES,
            ),
        }
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry: what is
        // handed back is the shared `RequestIdEnvelopeDefinition` over that entry, which
        // reads identity, protocol and the routing table straight off it and adds the
        // request-id member to the three framework-level error renderers (see the module
        // docs).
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
        //
        // NOT a re-route: the operation served is the one this service's own routing
        // table names for the request, reached through the shared
        // `RequestIdReportedOperation` — the one place every operation's response passes,
        // so no operation can answer a failure without naming the request it answered. A
        // request the table does not answer declines here exactly as it would there,
        // leaving the router's routing-error path (reported by the entry above) unchanged.
        //
        // The front door's request-size cap wraps that one place, so it is in front of
        // every operation of this service rather than of the two a recording exercised,
        // and its refusal is the LAYER's — not a modelled shape and not an answer any
        // operation produced, so it carries no request-id report of this service's either.
        self.entry
            .routes(req)
            .then_some(&self.served as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) before any handler ran.
        //
        // This service models ONE client-error shape for a request it cannot read —
        // `BadRequestException`, declared on every operation — and models no
        // constraint-framework error at all, so the framework's default code would name
        // a shape no operation of this model declares and an SDK would surface it as an
        // unknown error instead of the modelled one. The code is therefore restated as
        // the modelled shape for every refusal of that class.
        //
        // The message follows the service's own wording for the one class it states
        // fixed text for: a member nothing was supplied for is reported as that member
        // being required, worded exactly as a handler words the same fault for a member
        // it admits itself. A refusal of any other class keeps the framework's own
        // clause, built by the one writer of it, so this refusal and the identical one
        // raised anywhere else read the same.
        match refusal {
            Refusal::Invalid(violations) => {
                // A token no enumerated type of this model accepts is not a value that
                // broke a constraint: the layer that READS the body could not bind it to
                // that type at all, so what this service answers is that reading failure
                // and not the member-by-member clause — and the reading stops at the first
                // such token, so one is what is answered however many the body carries.
                if let Some((unreadable, accepted)) =
                    violations.iter().find_map(|violation| match &violation.kind {
                        ViolationKind::EnumValue(accepted) => Some((violation, accepted)),
                        _ => None,
                    })
                {
                    let token = unreadable.value.clone().unwrap_or_default();
                    let message = unreadable_enum_token::unreadable_token_message(
                        &unreadable_enum_token::enum_type_named_by(&unreadable.path),
                        &token,
                        accepted,
                    );
                    // Where in the submitted text the reading stopped is a fact about the
                    // request, which this seam is not handed: it is added to this sentence
                    // by the wrapper every operation is served through.
                    unreadable_enum_token::note(&token, &message);
                    return Some(Refused {
                        code: BAD_REQUEST_SHAPE.to_string(),
                        message,
                    });
                }
                let required: Vec<String> = violations
                    .iter()
                    .filter(|violation| {
                        violation.kind == ViolationKind::MissingRequiredMember
                    })
                    .map(|violation| {
                        crate::state::required_value_message(&member_name_of(&violation.path))
                    })
                    .collect();
                let message = if required.len() == violations.len() {
                    required.join(" ")
                } else {
                    ::aws_smithy_schema_server::envelope(violations)?
                };
                Some(Refused {
                    code: BAD_REQUEST_SHAPE.to_string(),
                    message,
                })
            }
            // An authentication refusal is not a request this service could not read:
            // the framework's own 403 states it.
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated routing
        // table resolved it, which for this REST service means its method and URI pair
        // matches no route of the model (a path no operation is bound to, or a method no
        // operation binds that path under).
        //
        // The authorization layer in front of this service derives the action to
        // authorize from exactly that pair, so such a request names no action for it to
        // authorize and is refused THERE, before the service is reached: HTTP 403 with
        // that layer's own class and sentence ([`unauthorizable_request`]). The
        // framework's default for a rest protocol — 501 `NotImplemented` — would instead
        // report the emulator as not having built something, which is a server fault an
        // SDK retries and not the client error the request is.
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
