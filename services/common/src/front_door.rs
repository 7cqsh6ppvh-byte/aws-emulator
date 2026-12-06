// SPDX-License-Identifier: CC0-1.0

//! The FRONT DOOR an AWS REST service puts in front of its application code, as a
//! wrapper any service can serve its operations behind.
//!
//! # What a front door is
//!
//! Several AWS REST services validate a request's JSON BODY against the operation's
//! modelled input at a layer AHEAD of the code that owns the service's modelled
//! errors, and reject it there: HTTP 400 with the error code
//! [`BAD_REQUEST_EXCEPTION`] — a shape those services' models do not declare — and the
//! fixed sentence [`INVALID_REQUEST_BODY`], which names neither the member nor the
//! value. A constraint on a value bound to the request URI (`@httpLabel`,
//! `@httpQuery`) is NOT a body rejection: the service itself refuses those, as the
//! modelled validation error, naming what failed.
//!
//! # Why this cannot live in `Service::override_refusal`
//!
//! The framework refuses every modelled constraint before a handler runs and words
//! that refusal through [`smithy_server_runtime::Service::override_refusal`], which is
//! handed the violations ALONE — no operation, no request — so it cannot tell a body
//! violation from a URI one. Two operations of one service can even bind the same
//! member name both ways (a create carrying an ARN in the body, a read carrying it in
//! the path), so no rule over violation paths alone can place them.
//!
//! [`FrontDoor`] is where that distinction lives: a service serves each modelled
//! operation wrapped in it (through its `override_operation` seam), and the wrapper
//! reads the HTTP BINDING of each violated member off THAT operation's own input
//! schema.
//!
//! # Services still carrying their own copy
//!
//! This rule predates this module and is inlined in the service crates that needed it
//! before there was anywhere shared to put it —
//! `grep -rln 'fn binds_to_body\|fn body_bound\|fn is_bound_to_request' services/*/src/service.rs`
//! lists them (today: `networkmonitor`, `artifact`, `uxc`, `directoryservicedata`).
//! Those copies are to be MIGRATED onto this module; they are left in place only
//! because this change does not own those services' issues, and each is covered by its
//! own suite. Nothing new should inline the rule again — call this module.
//!
//! # Two wordings
//!
//! Most front doors answer the one fixed sentence above. Some report, in brackets, the
//! CLAUSE their body-schema validator states for each constraint class it found — the
//! regex a value does not match, the length bound a string broke. That is the only thing
//! a service chooses here: [`FrontDoor::worded`] takes a [`BodyWording`] built from the
//! sentences in [`crate::validation_message`], so the sentences themselves still cannot
//! drift per crate.
//!
//! # A refusal that is not a code and a message
//!
//! A few of these layers state a refused body in a DOCUMENT of their own — the member that
//! failed, what it carried and what it admits, with no error code and no top-level message
//! at all — which a code and a message cannot describe. [`FrontDoor::answering`] takes a
//! [`BodyAnswer`] for that: it is handed the same violations, plus the request and the
//! operation's input schema, and answers the whole response. Everything else is unchanged —
//! the rule that places a violation, the walk that finds it, and leaving every class the
//! answer declines to the layers behind the door.
//!
//! # The other half: a value bound to the URI
//!
//! A constraint broken by a value the request carries OUTSIDE its body is not a body
//! rejection, so a front door leaves it to the layers behind the door by default — the
//! framework's walk, worded through `Service::override_refusal`. A service that words
//! such a refusal PER OPERATION cannot word it there either, and for the same reason the
//! body half cannot: a service-level seam is handed the violations alone, so two
//! operations refusing the same member name are indistinguishable to it — and AWS does
//! word them differently, one operation to the next. [`FrontDoor::wording_uri`] is where
//! that choice lives: the wording is attached to ONE wrapped operation, so the sentence
//! belongs to the operation that raised the refusal.
//!
//! # The stage ahead of the body: the caller
//!
//! A REST front door decides WHO is calling before it reads what the call says, and the
//! services reached through one answer a caller it could not verify with that layer's own
//! refusal rather than with any of their modelled errors: HTTP [`UNAUTHORIZED_STATUS`],
//! the wire code [`UNAUTHORIZED_CODE`] and the one fixed sentence
//! [`UNAUTHORIZED_MESSAGE`], and nothing else in the body
//! ([`unauthorized_response`]). The emulator verifies every signature centrally and a
//! service never checks one itself, so the only seam handed that verdict is the service's
//! own definition, where `refusal_response` renders it: [`UnauthorizedDefinition`] wraps a
//! generated definition there. It is the sibling of
//! [`crate::authentication_refusal::AuthenticationRefusalDefinition`], which restates the
//! same verdict for the services whose answer is a MODELLED shape at the protocol's own
//! status; this one answers a shape no model declares, on its own status, which a wording
//! seam cannot do.
//!
//! # The stage ahead of both: how LARGE the request is
//!
//! Before a front door reads who is calling or what the call says, it decides whether the
//! request is small enough to read at all: a body longer than the endpoint's content-length
//! cap is refused there, with the application — its routing, its deserialization, its input
//! validation and its handlers — never reached. That refusal is the layer's own and not any
//! modelled shape: HTTP [`CONTENT_LENGTH_EXCEEDED_STATUS`], no `x-amzn-errortype` header and
//! no error type in the body at all (so an SDK that resolves an error code from either finds
//! none and reports the status itself), and a body that is the one sentence
//! [`content_length_exceeded_message`] states under the text media type
//! [`CONTENT_LENGTH_EXCEEDED_MEDIA_TYPE`] ([`content_length_exceeded_response`]).
//!
//! The sentence's one variable part is the cap that was ENFORCED, so a client that reads the
//! bound out of a refusal reads the bound that refused it. The cap itself is each endpoint's
//! own published quota and is therefore passed in rather than stated here;
//! [`ContentLengthCapped`] is the wrapper a service serves its operations behind to apply
//! one.
//!
//! # The stage ahead of all of them: whether the endpoint BINDS the route at all
//!
//! An endpoint answers only the routes it binds, and which those are is read from the request
//! line alone — the method and the path — before who is calling, how large the call is or what
//! it says. A request on a route an endpoint binds nothing for is answered by the endpoint
//! itself: HTTP [`UNROUTED_ROUTE_STATUS`] whose whole body is the bare element naming the
//! fault ([`unrouted_route_response`]), with no envelope, no operation, no member and no
//! value, because the endpoint read none — and no media type announced, because the body is a
//! document of no api. It is deliberately not the 400 an operation answers a request it DID
//! receive and found invalid: a client that tells "no such route" from "bad request for this
//! operation" reads the status.
//!
//! WHICH routes an endpoint binds is each endpoint's own fact and is therefore not stated
//! here — the method a body-only RPC protocol dispatches on, the paths a REST endpoint
//! publishes — so a service reads its request line itself and hands [`UnroutedRoute`] back
//! from its `override_operation` seam for a request it binds nothing for. That answer is the
//! same wherever it is reached from, which is why it lives here.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::constraints::path;
use aws_smithy_schema_server::ProtocolError;
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, Operation, OperationContext,
    OperationRoutingTable, Refused, ServerHttpProtocol, Service, ServiceIdentity, Violation,
    ViolationKind, WireProtocol, UNRECOGNISED_PROTOCOL_BODY,
};

use crate::validation::SubmittedEcho;

/// The HTTP status a REST front door refuses a caller it could not verify with: the
/// CALLER was refused, rather than the request's body (400), its permissions on a resource
/// (403) or the resource it named (404).
pub const UNAUTHORIZED_STATUS: u16 = 401;

/// The wire error code that refusal names, in `x-amzn-errortype` — the header `restJson1`
/// resolves an error shape from. No model declares it: the layer that states the refusal
/// is not the service, so a client finds no modelled shape behind the code, which is what
/// tells it which layer answered.
pub const UNAUTHORIZED_CODE: &str = "UnauthorizedException";

/// The one sentence that refusal states, for every caller it refuses.
///
/// Wholly fixed text: it names no member, no value, no resource and no principal, so
/// nothing about this account — or about which half of the credential was wrong — reaches
/// a caller the layer refused.
pub const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";

/// The member that sentence travels under: LOWERCASE `message`, which is how the layer
/// ahead of the service writes it — the modelled errors of the services behind one often
/// carry theirs under `Message`, so which member holds the sentence is part of what tells
/// a client that this refusal is not one of theirs.
const UNAUTHORIZED_MESSAGE_MEMBER: &str = "message";

/// The media type a `restJson1` service renders a body in.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The front door's refusal of a caller it could not verify: the status, the wire error
/// code in the header a client resolves an error from, and a body carrying the one fixed
/// sentence under its own lowercase member — and nothing else.
///
/// Built here rather than through the framework's refusal renderer because that renderer
/// takes the status from the protocol (400 for a constraint refusal) and the envelope from
/// the service's model, and this refusal is neither the protocol's status nor a modelled
/// shape.
#[must_use]
pub fn unauthorized_response() -> RtResponse {
    let body = ::serde_json::json!({ UNAUTHORIZED_MESSAGE_MEMBER: UNAUTHORIZED_MESSAGE });
    let status =
        StatusCode::try_from(UNAUTHORIZED_STATUS).expect("the refusal's status is a constant");
    let mut response = RtResponse::new(status, SdkBody::from(body.to_string()));
    let headers = response.headers_mut();
    headers.insert("content-type", JSON_CONTENT_TYPE);
    headers.insert("x-amzn-errortype", UNAUTHORIZED_CODE);
    response
}

/// The HTTP status a REST front door refuses a request whose body is longer than the
/// endpoint's content-length cap with: the REQUEST was too large to read, rather than
/// malformed (400) or over a quota the application itself accounts for (429).
pub const CONTENT_LENGTH_EXCEEDED_STATUS: u16 = 413;

/// The media type that refusal declares: the body is the SENTENCE itself rather than an
/// envelope, so a client reads it as the text the response says it is — and the absence of
/// the service's own JSON error envelope is part of what tells a client that the layer ahead
/// of the service, and not the service, refused the call.
///
/// Stated for THIS refusal. A service that answers other refusals of its own endpoint under
/// the same media type keeps its own constant for them, because that constant covers a set
/// this one says nothing about.
pub const CONTENT_LENGTH_EXCEEDED_MEDIA_TYPE: &str = "text; charset=utf-8";

/// The one sentence a REST front door refuses an over-long request body with, naming the cap
/// `limit` it enforced.
///
/// Fixed text but for that number: nothing of the request — no operation, no member, no
/// value, no length it actually sent — reaches a caller the layer refused.
#[must_use]
pub fn content_length_exceeded_message(limit: usize) -> String {
    format!("HTTP content length exceeded {limit} bytes.")
}

/// The front door's refusal of a request body longer than `limit`: the status, the one
/// sentence naming the enforced cap, under the text media type — and nothing else, no error
/// type in the body and none in a header.
///
/// Built here rather than through the framework's refusal renderer for the reason
/// [`unauthorized_response`] is: that renderer answers the protocol's own status in the
/// service's modelled envelope, and this refusal is neither.
#[must_use]
pub fn content_length_exceeded_response(limit: usize) -> RtResponse {
    let status = StatusCode::try_from(CONTENT_LENGTH_EXCEEDED_STATUS)
        .expect("the refusal's status is a constant");
    let sentence = content_length_exceeded_message(limit);
    let mut response = RtResponse::new(status, SdkBody::from(sentence));
    response
        .headers_mut()
        .insert("content-type", CONTENT_LENGTH_EXCEEDED_MEDIA_TYPE);
    response
}

/// How many bytes of body `req` carries, as the front door counts them: the buffered body
/// when the transport has it, and otherwise the length the request DECLARED in its
/// `content-length` header.
///
/// `None` is "not known here" — a streamed body the transport did not buffer and that
/// declared no length — and such a request is admitted by [`over_content_length_cap`]: the
/// cap refuses a request that IS over it, not one that might be.
#[must_use]
pub fn content_length(req: &RtRequest) -> Option<usize> {
    match req.body().bytes() {
        Some(buffered) => Some(buffered.len()),
        None => req
            .headers()
            .get("content-length")
            .and_then(|declared| declared.parse::<usize>().ok()),
    }
}

/// Whether `req` carries more body than `limit` bytes — the comparison the front door makes
/// before anything reads the body.
///
/// The cap is a ceiling on what is ADMITTED, so a body exactly at it is within the cap and
/// served normally.
#[must_use]
pub fn over_content_length_cap(req: &RtRequest, limit: usize) -> bool {
    content_length(req).is_some_and(|sent| sent > limit)
}

/// One operation served behind the front door's content-length cap: a request carrying more
/// than `limit` bytes of body is answered [`content_length_exceeded_response`] and the
/// wrapped operation never runs.
///
/// Wrapping is what makes the cap a FRONT-DOOR rule rather than a per-operation one: the
/// same wrapper goes around every operation of a service — or around the one wrapper a
/// service already serves them all through — so the cap cannot be enforced on some
/// operations and not others, and it is read before the request is deserialized, before its
/// input is validated and before any handler is reached.
///
/// Nothing else about the request changes: a body within the cap is handed to the wrapped
/// operation untouched, and the modelled auth schemes stay the wrapped operation's own.
pub struct ContentLengthCapped<O> {
    operation: O,
    /// The endpoint's own published cap, in bytes: each service's fact, so it is held here
    /// rather than stated by this module.
    limit: usize,
}

impl<O> ContentLengthCapped<O> {
    /// Serve `operation` behind a `limit`-byte content-length cap.
    pub fn new(operation: O, limit: usize) -> Self {
        Self { operation, limit }
    }

    /// The cap this wrapper enforces, in bytes.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }
}

impl<O: ErasedOperation> ErasedOperation for ContentLengthCapped<O> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            if over_content_length_cap(req, self.limit) {
                return content_length_exceeded_response(self.limit);
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: capping what a request may carry must
    /// not change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The HTTP status an endpoint answers a request on a route it binds NOTHING for with: the
/// request reached an endpoint that serves nothing there, which is a missing route rather
/// than a request an operation read and refused (400), a caller it could not verify (401)
/// or a resource the caller may not reach (403).
pub const UNROUTED_ROUTE_STATUS: u16 = 404;

/// What an endpoint answers a request on a route it binds nothing for: the bare element
/// naming the fault, under [`UNROUTED_ROUTE_STATUS`].
///
/// Nothing in it comes from the request: no route matched, so there is no operation, member,
/// value or sentence to report — and no media type is announced, because the body is a
/// document of no api. The bytes are the framework's own for exactly this fault
/// ([`UNRECOGNISED_PROTOCOL_BODY`], which it answers a request naming none of a service's
/// protocols with), so the one wording lives in one place.
#[must_use]
pub fn unrouted_route_response() -> RtResponse {
    RtResponse::new(
        StatusCode::try_from(UNROUTED_ROUTE_STATUS).expect("the refusal's status is a constant"),
        SdkBody::from(UNRECOGNISED_PROTOCOL_BODY),
    )
}

/// The endpoint's own answer for a request it binds no route for, as the one
/// [`ErasedOperation`] a service hands back from
/// [`smithy_server_runtime::Service::override_operation`] for such a request.
///
/// WHICH requests those are is each endpoint's own fact — the method a body-only RPC
/// protocol dispatches on, the paths a REST endpoint publishes — so a service decides that
/// from the request line itself and serves this for the ones it binds nothing for. What this
/// answers is the part that is the same for every endpoint ([`unrouted_route_response`]).
///
/// Stateless: its answer is computed from nothing at all, and nothing it is handed is read
/// or written — no stored state of any service is touched for a request no route was found
/// for.
#[derive(Debug, Clone, Copy)]
pub struct UnroutedRoute;

impl ErasedOperation for UnroutedRoute {
    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        _req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move { unrouted_route_response() })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so a request
        // that names one is signed exactly as that operation's model declares it: answering
        // an unbound route cannot weaken any scheme.
        None
    }
}

/// A service's model-derived half with the AUTHENTICATION layer's refusal stated as the
/// front door ahead of that service states it (see the module docs): HTTP
/// [`UNAUTHORIZED_STATUS`], [`UNAUTHORIZED_CODE`], [`UNAUTHORIZED_MESSAGE`].
///
/// Identity, the routing table, the protocol and every other rendering come from the
/// wrapped definition untouched — nothing model-derived is restated here. Generic over
/// that definition rather than over an engine, so this crate names no service's generated
/// type.
///
/// A refusal the service worded itself through
/// [`smithy_server_runtime::Service::override_refusal`] is passed through, and so is every
/// other refusal class: this wrapper answers the one verdict a wording seam cannot, the
/// one the layer itself reached about the CALLER.
pub struct UnauthorizedDefinition<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> UnauthorizedDefinition<D> {
    /// Wrap a service's generated definition.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for UnauthorizedDefinition<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(&self, error: ProtocolError, req: &RtRequest) -> RtResponse {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        match (&chosen, &error) {
            // The authentication layer refused the caller: the endpoint states that
            // refusal itself, whichever way the credential failed — the sentence names no
            // half of it, so there is nothing per-failure to word.
            (None, ProtocolError::Unauthenticated { .. }) => unauthorized_response(),
            _ => self.inner.refusal_response(error, chosen, req),
        }
    }

    fn wire_protocol(&self, req: &RtRequest) -> WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

/// The error code a front door names for a request body that breaks a modelled
/// constraint. NOT a shape in the serving service's model: the rejection happens ahead
/// of the application code that owns the modelled errors, so it is worded through the
/// framework's refusal channel ([`Refused`]) rather than through an error enum.
pub const BAD_REQUEST_EXCEPTION: &str = "BadRequestException";

/// What a front door says about a body it refused.
///
/// It validates the body against the shape and reports the class of failure, not the
/// member: a caller fixes the request from the constraint the model publishes. (The
/// member-by-member clause the framework writes is what the service's own modelled
/// validation error carries, for the refusals the application layer owns.)
pub const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// How a front door words a body it refused, for a service whose recordings show the
/// body-schema validator's CLAUSES rather than the fixed sentence alone.
///
/// It is handed every violation the request's BODY broke, each with the value the caller
/// submitted ([`SubmittedEcho`]) — the framework's own echo of a long value is elided, so
/// a clause that quotes one needs this — and answers the code and the message together,
/// or `None` to leave the request to the layers behind the door.
pub type BodyWording = fn(&[(Violation, SubmittedEcho)]) -> Option<Refused>;

/// The [`BodyWording`] of a front door that answers for TWO constraint classes and leaves
/// every other to the service behind it: a value outside a `@length` bound, and a value
/// outside an enumerated type's value set, refused with [`BAD_REQUEST_EXCEPTION`] and
/// [`INVALID_REQUEST_BODY`].
///
/// For a service whose recordings show the fixed sentence for those two classes while
/// showing the service's OWN modelled validation error — the member, the requirement and the
/// value — for another class (a `@pattern` quoted back with the value it refused). A refusal
/// carrying any other class is declined whole, so a body that breaks one class from each
/// side is stated by the service rather than half in each voice.
///
/// Shared so that an endpoint served by SEVERAL registered models words it identically by
/// construction: each view supplies its own table of operations and passes this.
#[must_use]
pub fn length_or_enum_body(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    let answered = !refused.is_empty()
        && refused.iter().all(|(violation, _)| {
            matches!(
                violation.kind,
                ViolationKind::MinLength(_)
                    | ViolationKind::MaxLength(_)
                    | ViolationKind::EnumValue(_)
            )
        });
    answered.then(|| Refused {
        code: BAD_REQUEST_EXCEPTION.to_string(),
        message: INVALID_REQUEST_BODY.to_string(),
    })
}

/// How a front door ANSWERS a body it refused, for a service whose layer states that
/// refusal in a BODY OF ITS OWN rather than in the protocol's error envelope: a document
/// with no error code and no top-level message, which a code and a message cannot describe
/// (so [`BodyWording`] cannot state it).
///
/// It is handed every violation the request's BODY broke, each with the value the caller
/// submitted ([`SubmittedEcho`]) — the framework's own echo of a long value is elided, so an
/// answer that quotes one needs this — the REQUEST, so an answer that echoes what was sent
/// reads it there, and the operation's own `INPUT_SCHEMA`, so an answer that names a member
/// reads its binding off the model rather than from a list of member names. It answers the
/// whole response, or `None` to leave the request to the layers behind the door, which
/// refuse it in the service's own modelled wording.
///
/// The status, the media type and the body are the answer's own: a layer that renders no
/// modelled error has no protocol envelope to borrow.
pub type BodyAnswer =
    fn(&[(Violation, SubmittedEcho)], &RtRequest, &'static Schema) -> Option<RtResponse>;

/// How ONE operation words a refusal of a value its request carries outside the body (an
/// `@httpLabel` path segment, an `@httpQuery` parameter).
///
/// Handed every violation of such a value, each with the value the caller submitted
/// ([`SubmittedEcho`]) — a sentence that states the rejected value needs it, because the
/// framework's own echo elides a long one — and answers the code and the message
/// together, or `None` to leave the request to the layers behind the door, which refuse
/// it in the service's own modelled wording.
///
/// The same signature as [`BodyWording`] and a distinct name, because the two are chosen
/// for different halves of one request: a service attaches a [`BodyWording`] to its whole
/// front door and a [`UriWording`] to the single operation whose sentence it is.
pub type UriWording = fn(&[(Violation, SubmittedEcho)]) -> Option<Refused>;

/// The violations of one request a wording is handed: each one with the value the caller
/// submitted, as both [`BodyWording`] and [`UriWording`] take them.
pub type RefusedWithEchoes = Vec<(Violation, SubmittedEcho)>;

/// The class a service's request-body validator applies to a member whose model publishes a
/// wider one, and the nested shapes that class reaches inside the body
/// ([`crate::unapplied_patterns`]).
///
/// For a service whose recordings show a body value refused for a class the model does NOT
/// declare: the published expression generalises the one the validator applies, so the
/// modelled constraint walk admits a value AWS refuses. The door measures such a value
/// AFTER the modelled violations, so a request breaking a constraint the model DOES declare
/// is still refused by that clause, and it words both through the one [`BodyWording`] the
/// service attached — so a clause about one member reads the same whichever stage found it.
#[derive(Debug, Clone, Copy)]
pub struct AppliedBodyClass {
    /// The class to measure a member against, keyed by the expression the model declares
    /// for it ([`crate::unapplied_patterns::AppliedClass`]).
    pub class: crate::unapplied_patterns::AppliedClass,
    /// The structures the body carries below its top-level members, which no member schema
    /// can name ([`crate::unapplied_patterns::NestedBodyShapes`]); `&[]` for a service whose
    /// body carries none.
    pub nested: crate::unapplied_patterns::NestedBodyShapes,
}

/// One modelled operation, served behind its service's front door.
///
/// Wrap every modelled operation of a service that has one, so the rule is applied by
/// ONE code path rather than per operation: an operation that binds nothing to the body
/// simply never has a body violation to find, which the wrapper reads off its input
/// schema.
///
/// Nothing else is re-implemented. A body this wrapper does not refuse is handed to the
/// generated [`ErasedOperation::run`], which owns deserialize -> validate -> handle ->
/// serialize, telemetry and every modelled error — including the modelled validation
/// error for a URI-bound value outside its constraint, and for the rules a handler
/// enforces that the model states only in prose.
///
/// The violations come from the framework's own machinery (the protocol's deserializer
/// and `constraints::validate` over the built input), so this cannot find a different
/// set from the walk that follows it. The cost of that is DELIBERATE: a request this
/// wrapper does not refuse is read and walked twice, once here and once in the
/// operation's own sequence, because the framework hands no already-built input to an
/// operation. Two parses of the same bytes, bounded by the body limits the framework
/// already enforces, buy the per-operation placement no other seam can make.
pub struct FrontDoor<O> {
    operation: O,
    /// How this service's front door words a refused body, or `None` for the fixed
    /// sentence [`INVALID_REQUEST_BODY`].
    wording: Option<BodyWording>,
    /// The class this service's validator APPLIES to a body member whose model publishes a
    /// wider one ([`AppliedBodyClass`]), measured after the modelled violations; `None` for
    /// a service whose validator applies every expression as the model publishes it.
    applied: Option<AppliedBodyClass>,
    /// How this service's front door ANSWERS a refused body whole ([`BodyAnswer`]), for a
    /// layer whose refusal is a body of its own rather than a code and a message. Asked
    /// ahead of [`Self::wording`], which cannot state such a body.
    answer: Option<BodyAnswer>,
    /// How THIS operation words a refused value bound to the request URI, or `None` to
    /// leave such a refusal to the layers behind the door.
    uri_wording: Option<UriWording>,
}

impl<O> FrontDoor<O> {
    /// Wrap one operation, already constructed from the shared engine. Its front door
    /// answers the fixed sentence.
    pub fn new(operation: O) -> Self {
        Self {
            operation,
            wording: None,
            applied: None,
            answer: None,
            uri_wording: None,
        }
    }

    /// Wrap one operation whose front door states `wording`'s clauses instead of the
    /// fixed sentence.
    pub fn worded(operation: O, wording: BodyWording) -> Self {
        Self {
            operation,
            wording: Some(wording),
            applied: None,
            answer: None,
            uri_wording: None,
        }
    }

    /// Measure a body member whose model publishes a wider expression against the class
    /// this service's validator APPLIES to it ([`AppliedBodyClass`]), after the modelled
    /// violations and before the operation runs.
    #[must_use]
    pub fn applying(mut self, applied: AppliedBodyClass) -> Self {
        self.applied = Some(applied);
        self
    }

    /// Wrap one operation whose front door answers a refused body with `answer`'s own
    /// response ([`BodyAnswer`]), for a layer that states such a refusal in a body of its
    /// own rather than in the protocol's error envelope.
    pub fn answering(operation: O, answer: BodyAnswer) -> Self {
        Self {
            operation,
            wording: None,
            applied: None,
            answer: Some(answer),
            uri_wording: None,
        }
    }

    /// Word a refusal of a value THIS operation carries outside its body with `wording`
    /// ([`UriWording`]), rather than leaving it to the layers behind the door.
    ///
    /// A body this door refuses still wins: the body is what the door is in front of, and
    /// a request that breaks a rule in both halves is refused as the body rejection it
    /// already was.
    #[must_use]
    pub fn wording_uri(mut self, wording: UriWording) -> Self {
        self.uri_wording = Some(wording);
        self
    }
}

impl<O> ErasedOperation for FrontDoor<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The door's own answer is computed in one call that reads, uses and drops
            // the protocol: `&dyn ErasedServiceDefinition` is not `Sync`, so holding it
            // across the await below would make this future non-`Send`.
            let refused = self.refusal(svc, req);
            if let Some(response) = refused {
                return response;
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not
    /// change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

impl<O: Operation> FrontDoor<O> {
    /// This door's answer to `req`, or `None` when it breaks nothing the door refuses —
    /// in which case the operation behind it is served.
    ///
    /// The body comes first, because that is what a front door stands in front of; a
    /// value bound to the URI is answered only by the wording the wrapped operation
    /// carries for it, and otherwise left to the layers behind the door.
    ///
    /// The protocol is read, used and dropped inside this one function, so nothing
    /// borrowed from the service definition is held across the caller's await.
    fn refusal(&self, svc: &dyn Service, req: &RtRequest) -> Option<RtResponse> {
        // The codec the request is SERVED in, resolved the way the framework's own
        // dispatch resolves it: the author's `override_protocol` when the service replaces
        // the model-derived one, else the one the definition selects FOR THIS REQUEST. A
        // door that read the request with a different codec from the operation behind it
        // would find a different violation set — or none at all, for a service whose own
        // codec is what reads its bodies. The selection is per request because a service
        // may declare several protocols and serves each request in the one it names, so the
        // service's first-declared codec is only its own for a service that declares one.
        let protocol = svc
            .override_protocol()
            .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
        // A door that quotes no value at all reads the cheaper walk: the fixed sentence
        // names neither the member nor the value, so no echo has to be restored.
        if self.wording.is_none()
            && self.answer.is_none()
            && self.uri_wording.is_none()
            && self.applied.is_none()
        {
            let refused = body_violations::<O>(protocol, req);
            return (!refused.is_empty()).then(|| rejection(svc, req, refused));
        }
        let (body, uri) = violations_by_binding::<O>(protocol, req);
        if !body.is_empty() {
            return self.refusing_body(svc, req, body);
        }
        // Nothing the model declares was broken, so the class this service's validator
        // APPLIES to a member whose model publishes a wider one is still to be measured:
        // the published expression merely generalises it, so such a value satisfies the
        // walk above and is refused all the same (`crate::unapplied_patterns`).
        if let Some(applied) = self.applied {
            let outside = crate::unapplied_patterns::violations_outside_the_applied_class::<O>(
                protocol,
                req,
                applied.class,
                applied.nested,
            );
            if !outside.is_empty() {
                return self.refusing_body(svc, req, outside);
            }
        }
        let chosen = self.uri_wording?(&uri)?;
        let violations = uri.into_iter().map(|(violation, _)| violation).collect();
        Some(worded_rejection(svc, req, violations, chosen))
    }

    /// This door's answer to a BODY it refused, whichever stage found the violations: the
    /// wording this service attached, else the fixed sentence. `None` leaves the request to
    /// the layers behind the door, which refuse it in the service's own modelled wording.
    ///
    /// The one place a refused body is answered, so a clause about one member cannot differ
    /// with which stage measured it.
    fn refusing_body(
        &self,
        svc: &dyn Service,
        req: &RtRequest,
        body: RefusedWithEchoes,
    ) -> Option<RtResponse> {
        // A door that answers the body whole is asked first: its refusal is a document
        // no code and message can state. `None` leaves the request to the layers behind
        // the door, as every wording here does.
        if let Some(answer) = self.answer {
            return answer(&body, req, O::INPUT_SCHEMA);
        }
        let violations: Vec<Violation> = match self.wording {
            // A service that words its own body rejection is asked first, and leaves
            // the request to the layers behind the door when it has no wording for it.
            Some(wording) => {
                let chosen = wording(&body)?;
                let violations = body.into_iter().map(|(violation, _)| violation).collect();
                return Some(worded_rejection(svc, req, violations, chosen));
            }
            None => body.into_iter().map(|(violation, _)| violation).collect(),
        };
        Some(rejection(svc, req, violations))
    }
}

/// Every modelled constraint `req`'s BODY breaks, for the operation `O`.
///
/// Absence counts: a required BODY member the request omits is found while READING the
/// request rather than while walking the value it built, but it is the same refusal to
/// a caller — the framework's own `refusal_of` folds it into exactly the violation this
/// returns — so a front door rejects it as a body too. Any OTHER codec failure (a body
/// that is not parseable at all, a member of the wrong type) is not a constraint
/// violation, so it is left to the framework's own walk, which refuses it in the
/// service's modelled validation error. That is the conservative reading of the
/// evidence rather than a settled rule: the recordings behind this module cover a body
/// member outside its declared constraints, not a body a codec cannot read at all, so
/// a recording of THAT is what should decide whether a front door words it the same
/// way.
///
/// Empty when the body satisfies the model and when the operation binds nothing to the
/// body.
pub fn body_violations<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Vec<Violation> {
    // The collecting walk is the shared one (`crate::validation`), so a front door cannot
    // find a different violation set from the framework's own; the echo is left as the
    // framework rendered it, because a front door's answer quotes no value. The narrowing
    // below is this module's own rule.
    crate::validation::violations_in::<O>(protocol, req, crate::validation::Echoes::Rendered)
        .violations
        .into_iter()
        .filter(|violation| binds_to_body(O::INPUT_SCHEMA, &violation.path))
        .collect()
}

/// Every modelled constraint `req` breaks, each violation paired with how a clause can
/// state the value it is about ([`SubmittedEcho`]), split into the ones its BODY broke
/// and the ones a value it carries OUTSIDE the body broke.
///
/// The split is [`binds_to_body`]'s, read off `O`'s own input schema, and the violations
/// are the shared collecting walk's, so a front door cannot find a different set from the
/// framework's own. The echo is restored to the bytes the caller sent, which a clause that
/// QUOTES the value needs: the framework's own echo elides a long one, so a clause built
/// from it would state text the caller never sent.
pub fn violations_by_binding<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> (RefusedWithEchoes, RefusedWithEchoes) {
    crate::validation::refusing_violations_with_echoes::<O>(protocol, req)
        .into_iter()
        .partition(|(violation, _)| binds_to_body(O::INPUT_SCHEMA, &violation.path))
}

/// Whether `violation_path` names a member `input_schema` carries in the request BODY.
///
/// Read off the member's own HTTP binding traits, so the model decides: a member with
/// no `@httpLabel` / `@httpQuery` / `@httpQueryParams` / `@httpHeader` /
/// `@httpPrefixHeaders` binding travels in the body. (`@httpPayload` is not one of
/// those: a payload member IS the body.) A nested path (`probe.destination`,
/// `probes.1.member.packetSize`, `tags.someKey.member`) is placed by its FIRST segment,
/// the top-level member the whole subtree hangs off.
pub fn binds_to_body(input_schema: &Schema, violation_path: &str) -> bool {
    // `split` always yields at least one item, so this is the whole path when it has
    // no `.` in it.
    let member_name = violation_path.split('.').next().unwrap_or_default();
    input_schema.members().iter().any(|member| {
        member
            .member_name()
            .is_some_and(|name| path::member(name) == member_name)
            && member.http_label().is_none()
            && member.http_query().is_none()
            && member.http_query_params().is_none()
            && member.http_header().is_none()
            && member.http_prefix_headers().is_none()
    })
}

/// A front door's answer to a body it refused: the service's protocol envelope and the
/// status the framework's refusal channel chooses for a constraint failure (400), with
/// [`BAD_REQUEST_EXCEPTION`] and [`INVALID_REQUEST_BODY`] replacing the code and the
/// message together — a client branches on the code, so one without the other is worse
/// than neither.
pub fn rejection(svc: &dyn Service, req: &RtRequest, refused: Vec<Violation>) -> RtResponse {
    worded_rejection(
        svc,
        req,
        refused,
        Refused {
            code: BAD_REQUEST_EXCEPTION.to_string(),
            message: INVALID_REQUEST_BODY.to_string(),
        },
    )
}

/// As [`rejection`], with the code and message a service's own [`BodyWording`] chose.
///
/// The envelope and the status stay the framework's — a constraint failure is a 400 in
/// every protocol, rendered in the envelope of the protocol `req` is served in — so a
/// service's wording decides the words and nothing else.
pub fn worded_rejection(
    svc: &dyn Service,
    req: &RtRequest,
    refused: Vec<Violation>,
    chosen: Refused,
) -> RtResponse {
    svc.definition()
        .refusal_response(ProtocolError::Invalid(refused), Some(chosen), req)
}

/// The routing table a service serves its operations behind its front door through:
/// every operation wrapped in [`FrontDoor`], keyed by the routing key the protocol
/// resolves.
///
/// A service builds one in its `EmulatedService::new` and returns it from
/// `override_operation`, which is the whole wiring: [`serve`](Self::serve) takes one
/// already-constructed operation, wraps it and keys it by the operation's own
/// [`Operation::NAME`] — the model-derived shape name the generated table is keyed by, so
/// a wrapped operation cannot be filed under a key the protocol never resolves. Every
/// service that had this wiring wrote the same wrapping loop by hand; this is that loop,
/// once.
pub struct FrontDoorTable {
    table: smithy_server_runtime::OperationRoutingTable,
    wording: Option<BodyWording>,
    /// How every door of this table answers a refused body whole ([`BodyAnswer`]), or
    /// `None` for one that answers a code and a message.
    answer: Option<BodyAnswer>,
    /// How every door of this table words a refused value the request carries OUTSIDE its
    /// body, or `None` to leave such a refusal to the layers behind the door.
    uri_wording: Option<UriWording>,
    /// The class every door of this table measures a body member whose model publishes a
    /// wider one against ([`AppliedBodyClass`]), or `None` for a service whose validator
    /// applies every expression as the model publishes it.
    applied: Option<AppliedBodyClass>,
}

impl FrontDoorTable {
    /// An empty table whose doors answer the fixed sentence [`INVALID_REQUEST_BODY`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            table: smithy_server_runtime::OperationRoutingTable::new(),
            wording: None,
            answer: None,
            uri_wording: None,
            applied: None,
        }
    }

    /// An empty table whose doors state `wording`'s clauses instead.
    #[must_use]
    pub fn worded(wording: BodyWording) -> Self {
        Self {
            table: smithy_server_runtime::OperationRoutingTable::new(),
            wording: Some(wording),
            answer: None,
            uri_wording: None,
            applied: None,
        }
    }

    /// Measure a body member whose model publishes a wider expression against the class
    /// this service's validator APPLIES to it ([`AppliedBodyClass`]), at every door of this
    /// table.
    ///
    /// The stage is attached to the whole table rather than per operation because the class
    /// is the SERVICE's: which members carry it is read off each operation's own input
    /// schema, so one statement covers every operation.
    #[must_use]
    pub fn applying(mut self, applied: AppliedBodyClass) -> Self {
        self.applied = Some(applied);
        self
    }

    /// An empty table whose doors answer a refused body with `answer`'s own response
    /// ([`BodyAnswer`]), for a service whose front end states that refusal in a body of its
    /// own rather than in the protocol's error envelope.
    #[must_use]
    pub fn answering(answer: BodyAnswer) -> Self {
        Self {
            table: smithy_server_runtime::OperationRoutingTable::new(),
            wording: None,
            answer: Some(answer),
            uri_wording: None,
            applied: None,
        }
    }

    /// An empty table whose doors state `body`'s clauses for a refused body and `uri`'s for a
    /// refused value the request carries outside it.
    ///
    /// [`FrontDoor::wording_uri`] is the same choice made for ONE operation, which is what a
    /// service whose URI sentence belongs to a single operation attaches it to. This is for a
    /// service whose front door words such a refusal the SAME way whichever operation was
    /// addressed — the sentence is the service's, not one operation's — so the wrapping stays
    /// the one loop below rather than being spelled per operation to carry it.
    #[must_use]
    pub fn worded_with_uri(body: BodyWording, uri: UriWording) -> Self {
        Self {
            table: smithy_server_runtime::OperationRoutingTable::new(),
            wording: Some(body),
            answer: None,
            uri_wording: Some(uri),
            applied: None,
        }
    }

    /// Serve `operation` behind this table's front door, under its modelled name.
    pub fn serve<O: Operation + ErasedOperation + 'static>(&mut self, operation: O) -> &mut Self {
        let door = match (self.wording, self.answer) {
            (_, Some(answer)) => FrontDoor::answering(operation, answer),
            (Some(wording), None) => FrontDoor::worded(operation, wording),
            (None, None) => FrontDoor::new(operation),
        };
        let door = match self.uri_wording {
            Some(wording) => door.wording_uri(wording),
            None => door,
        };
        let door = match self.applied {
            Some(applied) => door.applying(applied),
            None => door,
        };
        self.table.add_operation(O::NAME, Box::new(door));
        self
    }

    /// The table, for the service to hold and answer `override_operation` from.
    #[must_use]
    pub fn finish(self) -> smithy_server_runtime::OperationRoutingTable {
        self.table
    }
}

impl Default for FrontDoorTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    //! Where a member travels, read off one input schema that binds members every
    //! way a REST protocol can, and which refusals the shared narrowed wording answers for.

    use super::*;
    use aws_smithy_schema::{ShapeId, ShapeType};

    static LABEL: Schema = Schema::new_member(
        ShapeId::from_static("test#Input$resourceArn", "test#Input", "resourceArn"),
        ShapeType::String,
        "resourceArn",
        0,
    )
    .with_http_label();
    static QUERY: Schema = Schema::new_member(
        ShapeId::from_static("test#Input$tagKeys", "test#Input", "tagKeys"),
        ShapeType::List,
        "tagKeys",
        1,
    )
    .with_http_query("tagKeys");
    static HEADER: Schema = Schema::new_member(
        ShapeId::from_static("test#Input$clientToken", "test#Input", "clientToken"),
        ShapeType::String,
        "clientToken",
        2,
    )
    .with_http_header("x-client-token");
    static BODY_SCALAR: Schema = Schema::new_member(
        ShapeId::from_static("test#Input$spendingLimit", "test#Input", "spendingLimit"),
        ShapeType::String,
        "spendingLimit",
        3,
    );
    static BODY_STRUCT: Schema = Schema::new_member(
        ShapeId::from_static("test#Input$timePeriod", "test#Input", "timePeriod"),
        ShapeType::Structure,
        "timePeriod",
        4,
    );
    static MEMBERS: &[&Schema] = &[&LABEL, &QUERY, &HEADER, &BODY_SCALAR, &BODY_STRUCT];
    static INPUT: Schema = Schema::new_struct(
        ShapeId::from_static("test#Input", "test", "Input"),
        ShapeType::Structure,
        MEMBERS,
    );

    /// A violation path is placed by the HTTP binding of the top-level member it hangs
    /// off — for every location a REST protocol binds, at every depth.
    #[test]
    fn a_violation_is_placed_by_its_top_level_members_binding() {
        // (case, violation path, carried in the body)
        let rows: [(&str, &str, bool); 8] = [
            ("a URI label", "resourceArn", false),
            ("a query parameter", "tagKeys", false),
            ("an element of a query list", "tagKeys.1.member", false),
            ("a header", "clientToken", false),
            ("a body member", "spendingLimit", true),
            ("a nested body member", "timePeriod.startAt", true),
            ("a body member's map entry", "timePeriod.someKey.member", true),
            ("a member this shape does not declare", "nobody", false),
        ];

        for (case, violation_path, expected) in rows {
            let actual = binds_to_body(&INPUT, violation_path);
            assert_eq!(
                actual, expected,
                "case {case:?} ({violation_path}): expected binds_to_body == {expected}, \
                 got {actual}"
            );
        }
    }

    /// One violation of `kind`, as the walk hands it over with the value the caller sent.
    fn violation(kind: ViolationKind) -> (Violation, SubmittedEcho) {
        (
            Violation {
                path: "name".to_string(),
                kind,
                value: Some("submitted".to_string()),
                sensitive: false,
            },
            SubmittedEcho::Rendered("submitted".to_string()),
        )
    }

    /// One row of the wording table: the case, the violations one request broke, and whether
    /// this wording answers the refusal.
    type WordingRow = (&'static str, Vec<(Violation, SubmittedEcho)>, bool);

    /// [`length_or_enum_body`] answers for a `@length` bound and an enumerated value set,
    /// declines every other class, and declines a set that MIXES a class it answers for with
    /// one it does not — so such a request is left whole to the service behind the door.
    #[test]
    fn the_narrowed_wording_answers_for_length_and_enum_alone() {
        // (case, the violations one request broke, whether this wording answers it)
        let rows: Vec<WordingRow> = vec![
            ("no violation at all", vec![], false),
            (
                "a value under a @length minimum",
                vec![violation(ViolationKind::MinLength(1))],
                true,
            ),
            (
                "a value past a @length maximum",
                vec![violation(ViolationKind::MaxLength(255))],
                true,
            ),
            (
                "a value outside an enumerated type's value set",
                vec![violation(ViolationKind::EnumValue(vec!["AGENT".to_string()]))],
                true,
            ),
            (
                "both classes at once",
                vec![
                    violation(ViolationKind::MaxLength(255)),
                    violation(ViolationKind::EnumValue(vec!["AGENT".to_string()])),
                ],
                true,
            ),
            (
                "a value outside a @pattern",
                vec![violation(ViolationKind::Pattern("^[a-z]+$".to_string()))],
                false,
            ),
            (
                "an absent @required member",
                vec![violation(ViolationKind::MissingRequiredMember)],
                false,
            ),
            (
                "a value past a @range maximum",
                vec![violation(ViolationKind::MaxValue("100".to_string()))],
                false,
            ),
            (
                "a repeated element of a @uniqueItems list",
                vec![violation(ViolationKind::UniqueItems)],
                false,
            ),
            (
                "a @length bound AND a @pattern, one class from each side",
                vec![
                    violation(ViolationKind::MinLength(1)),
                    violation(ViolationKind::Pattern("^[a-z]+$".to_string())),
                ],
                false,
            ),
        ];

        for (case, refused, answered) in rows {
            let actual = length_or_enum_body(&refused);
            assert_eq!(
                actual.is_some(),
                answered,
                "case {case:?}: expected this wording to answer the refusal: {answered}, got \
                 {actual:?}"
            );
            if let Some(chosen) = actual {
                assert_eq!(
                    (chosen.code.as_str(), chosen.message.as_str()),
                    (BAD_REQUEST_EXCEPTION, INVALID_REQUEST_BODY),
                    "case {case:?}: expected the front door's own code and sentence"
                );
            }
        }
    }
}
