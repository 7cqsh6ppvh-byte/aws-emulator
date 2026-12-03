// SPDX-License-Identifier: CC0-1.0

//! How this data plane answers a request the FRAMEWORK refused before any handler ran — a
//! value outside a `@length`, `@range` or `@pattern` the model declares, or a `@required`
//! member that was absent.
//!
//! # The rules
//!
//! * The ROUTE a request was sent to states a refusal of the names it ADDRESSES a resource by
//!   and of the values it WEIGHS for itself, rather than a diagnostic about a constraint walk:
//!   - a `clientId` outside what the model admits is refused `InvalidRequestException`
//!     (HTTP 400) with the one client-id sentence ([`crate::state::CLIENT_ID_NOT_VALID`]),
//!     which states both rules a client id has to satisfy whichever of them the value broke;
//!   - a shadow-DOCUMENT request (`/things/{thingName}/shadow`) resolves the thing before it
//!     looks at the shadow, so a `thingName` outside what the model admits names no thing it
//!     can resolve and an operation of that route the model gives a not-found error
//!     ([`THING_NOT_FOUND_OPERATIONS`]) reports it as the ABSENT resource the request
//!     addressed, `ResourceNotFoundException`, with the one thing-name sentence
//!     ([`crate::state::INVALID_THING_NAME`]). `UpdateThingShadow`, the document-route
//!     operation that declares no not-found error at all, has no absent resource to report
//!     one in, so for it such a name stays the front door's bad request;
//!   - a route that WEIGHS a value for itself rather than addressing a resource by it — the
//!     named-shadow LISTING route (`/api/things/shadow/…/{thingName}`), the PAGE every
//!     listing is asked for, the WAIT a direct message asks the service for and the QUALITY
//!     OF SERVICE a publish asks to be delivered at
//!     ([`STATED_MEMBERS`]) — refuses a value the model does not admit
//!     as the malformed request it is, `InvalidRequestException` (HTTP 400), in the sentence
//!     that OPERATION states for that member ([`crate::state::malformed_thing_name`],
//!     [`crate::state::invalid_page_size`], [`crate::state::invalid_max_results`],
//!     [`crate::state::INVALID_SUBSCRIPTION_MAX_RESULTS`],
//!     [`crate::state::unsupported_qos`]), whichever of the member's
//!     modelled bounds the value broke.
//! * A request whose value this plane could not READ AT ALL — a query parameter whose text is
//!   no value of the member's modelled type, which fails while the request is being read and
//!   so never reaches the constraint walk — is the same malformed request: it is answered under
//!   this service's own client-input error in that operation's sentence for that member
//!   ([`stated_unreadable_request`]), never under the framework's synthetic validation shape,
//!   which this service's model does not declare and no client of it can dispatch on, and
//!   never in the wording of whatever read the value.
//! * Each of those sentences states ONE member's rules, so it is stated only where that member
//!   is the one thing at fault. Every other front-door refusal is this plane's one terse
//!   sentence
//!   ([`crate::state::BAD_REQUEST`]) under the client-input error its model binds to every
//!   operation, carrying nothing of the request — not the member, not the bound it crossed and
//!   not the value the caller sent.
//! * EVERY refusal body this plane writes carries the `traceId` member beside `message`, the
//!   per-request correlation id it mints for every envelope ([`crate::state::new_trace_id`]) —
//!   a body a handler serialized already does ([`crate::ops::types`]), and one the framework
//!   rendered is completed here, so a client that reads `traceId` out of an error finds it
//!   whichever layer answered.
//! * A refusal named in one of this service's OWN error shapes is answered with the status the
//!   model binds to that shape ([`MODELLED_ERRORS`]). The framework's pre-handler renderer
//!   states one status for every constraint refusal, which is right for the shape it would
//!   have named and wrong for a shape whose modelled status is another.
//!
//! # Why two seams
//!
//! The centralized walk is deserialize -> validate -> handle
//! (`vendor/smithy-server-runtime/src/operation.rs`), so a handler runs only AFTER modelled
//! constraints are enforced and cannot word their refusal: the words are asked for at
//! `Service::override_refusal`, which is handed the violations alone — no request, no
//! operation — and can choose only an error code and a sentence.
//!
//! So the words are chosen at that seam ([`stated_refusal`]), reading back the operation the
//! request was routed to from the scope the second seam opens, and the BODY and the STATUS are
//! completed at the one seam that sees a whole rendered response: the operation wrapper
//! `Service::override_operation` hands back ([`REFUSAL_ENVELOPE`]), which serves the operation
//! the routing table names and so leaves the whole walk, every handler's answer and every
//! modelled status to the framework. Neither the plumbing nor the body rewriting is this
//! service's own: they are `service_common::restated_refusal` and
//! `service_common::error_detail_member`.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use ::aws_smithy_schema_server::constraints::Violation;
use ::aws_smithy_types::body::SdkBody;
use ::service_common::restated_refusal::{served_operation, RestatedRefusalOperation};
use ::smithy_server_runtime::{Refusal, Refused};

/// The error code this service refuses a bad request with, which is the error its model binds
/// to every operation for one (`smithy_query(query="digest")`: `common_errors` is
/// InternalFailureException / InvalidRequestException / ThrottlingException). Named as the wire
/// code because a front-door refusal is rendered before any operation's error enum is reached.
pub const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";

/// The error code this plane reports a resource it cannot address with.
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// Every error shape this service's model declares, with the status the model binds it to.
///
/// Source: `smithy_query(query="digest")` for the shapes each operation declares plus the
/// service-common ones, and `smithy_query(query="operation", operation="…")` for each entry's
/// `httpError`. It is the table [`modelled_status`] reads, and the set of bodies the `traceId`
/// member is completed on — a body naming a shape this service does not model (the framework's
/// own synthetic validation shape, the scaffold's 501) is left exactly as its renderer wrote
/// it.
const MODELLED_ERRORS: &[(&str, u16)] = &[
    ("ConflictException", 409),
    ("ForbiddenException", 403),
    ("GatewayTimeoutException", 504),
    ("InternalFailureException", 500),
    (INVALID_REQUEST_EXCEPTION, 400),
    ("MethodNotAllowedException", 405),
    ("RequestEntityTooLargeException", 413),
    (RESOURCE_NOT_FOUND_EXCEPTION, 404),
    ("ServiceUnavailableException", 503),
    ("ThrottlingException", 429),
    ("UnauthorizedException", 401),
    ("UnsupportedDocumentEncodingException", 415),
];

/// The member the connection operations bind the client id as, as a violation's path spells
/// it: the lowerCamel of the `@httpLabel` `clientId` on `GetConnection`, `ListSubscriptions`,
/// `SendDirectMessage` and `DeleteConnection`.
const CLIENT_ID_MEMBER: &str = "clientId";

/// The member the shadow operations bind the thing name as, as a violation's path spells it.
const THING_NAME_MEMBER: &str = "thingName";

/// The operation that lists a thing's named shadows, which is the one route of this plane
/// that weighs the NAME a request carries without addressing a resource by it.
const NAMED_SHADOW_LISTING: &str = "ListNamedShadowsForThing";

/// The operation that lists the topics holding a retained message.
const RETAINED_MESSAGE_LISTING: &str = "ListRetainedMessages";

/// The operation that lists one client's subscriptions.
const SUBSCRIPTION_LISTING: &str = "ListSubscriptions";

/// The member the named-shadow listing binds its page size as, as a violation's path spells
/// it: the lowerCamel of its `@httpQuery` `pageSize`.
const PAGE_SIZE_MEMBER: &str = "pageSize";

/// The member the other two listings bind their page size as, as a violation's path spells
/// it: the lowerCamel of their `@httpQuery` `maxResults`.
const MAX_RESULTS_MEMBER: &str = "maxResults";

/// The operation that delivers one message to one client, the one operation of this plane
/// whose caller states how long the service waits for something.
const DIRECT_MESSAGE: &str = "SendDirectMessage";

/// The member that wait is bound as: the lowerCamel of `SendDirectMessage`'s `@httpQuery`
/// `timeout`.
const TIMEOUT_MEMBER: &str = "timeout";

/// The operation that publishes a message, which weighs the Quality of Service level it is
/// asked to deliver at.
const PUBLISH: &str = "Publish";

/// The member the publish binds that level as, as a violation's path spells it: the
/// lowerCamel of its `@httpQuery` `qos`.
const QOS_MEMBER: &str = "qos";

/// The member the publish announces its payload's format as, as a violation's path spells
/// it: the lowerCamel of its `@httpHeader` `x-amz-mqtt5-payload-format-indicator`.
const PAYLOAD_FORMAT_INDICATOR_MEMBER: &str = "payloadFormatIndicator";

/// The operations whose `thingName` is resolved to a thing and whose model gives them a
/// not-found error to report one they cannot resolve with.
///
/// Source: `smithy_query(query="digest")` — three operations are bound to
/// `/things/{thingName}/shadow`, the route that addresses a thing's shadow DOCUMENT and so
/// resolves the thing first, and of those these two declare `ResourceNotFoundException` while
/// `UpdateThingShadow` does not. `ListNamedShadowsForThing` is bound to
/// `/api/things/shadow/ListNamedShadowsForThing/{thingName}`, which addresses no resource at
/// all ([`STATED_MEMBERS`]).
const THING_NOT_FOUND_OPERATIONS: &[&str] = &["DeleteThingShadow", "GetThingShadow"];

/// The members an OPERATION of this plane WEIGHS for itself, each with the sentences that
/// operation states a value of it that the plane will not read in.
///
/// None of these routes addresses a resource by the value, so nothing they are given is
/// reported as an absent one: a value the model does not admit is the malformed request it
/// is. WHICH sentence is the OPERATION's — AWS words the same paging member differently per
/// operation, and the publish states the delivery level it was asked for and cannot give —
/// so the table is keyed by operation and member together, and the named-shadow
/// listing's `nextToken`, which carries no bound the model states, is weighed by its handler
/// instead ([`crate::state::INVALID_NEXT_TOKEN`]).
///
/// Source: `smithy_query(query="operation", operation="ListNamedShadowsForThing,
/// ListRetainedMessages,ListSubscriptions,SendDirectMessage,Publish")` for each member's
/// binding, target type and declared bounds — every member with an `unreadable` sentence
/// below targets a modelled `integer`, which is what [`reads_as_a_modelled_integer`] tests.
const STATED_MEMBERS: &[StatedMember] = &[
    StatedMember {
        operation: NAMED_SHADOW_LISTING,
        member: THING_NAME_MEMBER,
        out_of_bounds: crate::state::malformed_thing_name,
        unreadable: None,
    },
    StatedMember {
        operation: NAMED_SHADOW_LISTING,
        member: PAGE_SIZE_MEMBER,
        out_of_bounds: crate::state::invalid_page_size,
        unreadable: Some(unreadable_page_size),
    },
    StatedMember {
        operation: RETAINED_MESSAGE_LISTING,
        member: MAX_RESULTS_MEMBER,
        out_of_bounds: max_results_out_of_range,
        unreadable: Some(crate::state::invalid_max_results),
    },
    StatedMember {
        operation: SUBSCRIPTION_LISTING,
        member: MAX_RESULTS_MEMBER,
        out_of_bounds: subscription_max_results,
        unreadable: Some(subscription_max_results),
    },
    StatedMember {
        operation: DIRECT_MESSAGE,
        member: TIMEOUT_MEMBER,
        out_of_bounds: invalid_timeout,
        unreadable: Some(invalid_timeout),
    },
    StatedMember {
        operation: PUBLISH,
        member: QOS_MEMBER,
        out_of_bounds: crate::state::unsupported_qos,
        // A `qos` whose text is no integer at all names no level the broker could be asked
        // for, so it stays the front door's terse sentence: the level it states is one it
        // READ.
        unreadable: None,
    },
    StatedMember {
        operation: PUBLISH,
        member: PAYLOAD_FORMAT_INDICATOR_MEMBER,
        out_of_bounds: invalid_payload_format_indicator,
        // The member's modelled type is a string, which reads every text: a value the enum
        // does not admit is found by the constraint walk, never by the reader.
        unreadable: None,
    },
];

/// The publish's sentence for a `payloadFormatIndicator` the enum does not admit, which has
/// no variable part at all ([`crate::state::INVALID_PAYLOAD_FORMAT_INDICATOR`]).
fn invalid_payload_format_indicator(_value: &str) -> String {
    crate::state::INVALID_PAYLOAD_FORMAT_INDICATOR.to_string()
}

/// One member one operation states a refusal of for itself.
struct StatedMember {
    /// The operation the request was routed to, as the routing table names it.
    operation: &'static str,
    /// The member a violation's path spells, which is also the name the request binds the
    /// value under where the member is bound to the query.
    member: &'static str,
    /// The sentence for a value the plane READ and then found outside the model's bounds,
    /// handed the value the request carried — which a sentence of fixed text ignores.
    out_of_bounds: fn(&str) -> String,
    /// The sentence for a query value that is no value of the member's modelled type, handed
    /// the text the request carried. `None` for a member whose modelled type reads every
    /// text — a string, which cannot fail to be read.
    unreadable: Option<fn(&str) -> String>,
}

/// The retained-message listing's sentence for a `maxResults` outside the modelled range: its
/// own template, with the fixed phrase that listing states a broken bound in
/// ([`crate::state::MAX_RESULTS_OUT_OF_RANGE`]) rather than the value, which it does not name
/// back.
fn max_results_out_of_range(_value: &str) -> String {
    crate::state::invalid_max_results(crate::state::MAX_RESULTS_OUT_OF_RANGE)
}

/// The subscription listing's sentence for a `maxResults` it will not page by, which has no
/// variable part at all ([`crate::state::INVALID_SUBSCRIPTION_MAX_RESULTS`]).
fn subscription_max_results(_value: &str) -> String {
    crate::state::INVALID_SUBSCRIPTION_MAX_RESULTS.to_string()
}

/// The named-shadow listing's sentence for a `pageSize` it could not read as a page size at
/// all ([`crate::state::UNREADABLE_PAGE_SIZE`]), which names the member alone — the value it
/// names back is one it READ ([`crate::state::invalid_page_size`]).
fn unreadable_page_size(_value: &str) -> String {
    crate::state::UNREADABLE_PAGE_SIZE.to_string()
}

/// The direct message's sentence for a `timeout` it will not wait: the two limits the member
/// documents and nothing of the request ([`crate::state::invalid_timeout`]). The model
/// declares no bound on that member, so the handler weighs a value it READ
/// (`crate::state::timeout_refusal`); this states the same sentence for text that is no
/// integer at all, which never reaches it.
fn invalid_timeout(_value: &str) -> String {
    crate::state::invalid_timeout(
        crate::state::MIN_CONFIRMATION_TIMEOUT_SECONDS,
        crate::state::MAX_CONFIRMATION_TIMEOUT_SECONDS,
    )
}

/// Whether `value` is a value of a modelled `integer` member — the type every member of
/// [`STATED_MEMBERS`] carrying an `unreadable` sentence targets, read exactly as wide as the
/// Smithy `integer` the request is deserialized into.
fn reads_as_a_modelled_integer(value: &str) -> bool {
    value.parse::<i32>().is_ok()
}

/// The lowest status a response carries an error envelope under; below it a response is a
/// success and carries no `message` for a `traceId` to sit beside.
const FIRST_ERROR_STATUS: u16 = 400;

/// The member every error envelope of this plane carries beside `message`.
const TRACE_ID_MEMBER: &str = "traceId";

/// The wrapper this service hands back from `Service::override_operation`: it serves the
/// operation the routing table names and then completes the envelope that walk rendered
/// ([`stated_envelope`]).
///
/// A `static` so the reference that seam returns outlives the call, and one value for the whole
/// process because the wrapper holds nothing per service but that one function.
pub static REFUSAL_ENVELOPE: RestatedRefusalOperation =
    RestatedRefusalOperation::new(stated_envelope);

/// How this service states a refusal the framework raised before any handler ran — the whole
/// `Service::override_refusal` body.
///
/// A refusal about one member the ROUTE the request was sent to states for itself is stated in
/// that member's own sentence ([`stated_member_refusal`]); every other one is the terse
/// front-door sentence. A caller request authentication refused is not a refusal about the
/// request's values at all and keeps the framework's own 403 code and wording: this service
/// models `ForbiddenException` with that status for exactly that case.
#[must_use]
pub fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    Some(
        stated_member_refusal(violations, served_operation().as_deref()).unwrap_or(Refused {
            code: INVALID_REQUEST_EXCEPTION.to_string(),
            message: crate::state::BAD_REQUEST.to_string(),
        }),
    )
}

/// The refusal the ROUTE the request was sent to states, and `None` where it has none of its
/// own, which is the terse front-door sentence.
///
/// Every one of these sentences states ONE member's rules, so each is stated only where that
/// member is the one thing at fault: a refusal even partly about another member is the front
/// door's. A route that ADDRESSES a resource by a name reports a name it cannot resolve as the
/// absent resource ([`THING_NOT_FOUND_OPERATIONS`]); a route that WEIGHS the value instead
/// refuses it as the malformed request it is, in the sentence that operation states for the
/// member ([`STATED_MEMBERS`]).
fn stated_member_refusal(violations: &[Violation], operation: Option<&str>) -> Option<Refused> {
    let member = sole_member(violations)?;
    if member == CLIENT_ID_MEMBER {
        return Some(Refused {
            code: INVALID_REQUEST_EXCEPTION.to_string(),
            message: crate::state::CLIENT_ID_NOT_VALID.to_string(),
        });
    }
    if member == THING_NAME_MEMBER && operation.is_some_and(reports_an_absent_thing) {
        return Some(Refused {
            code: RESOURCE_NOT_FOUND_EXCEPTION.to_string(),
            message: crate::state::INVALID_THING_NAME.to_string(),
        });
    }
    let stated = stated_member(operation?, member)?;
    Some(Refused {
        code: INVALID_REQUEST_EXCEPTION.to_string(),
        message: (stated.out_of_bounds)(refused_value(violations, member)?),
    })
}

/// The entry `operation` states refusals of `member` in, and `None` for a member that
/// operation does not word itself ([`STATED_MEMBERS`]).
fn stated_member(operation: &str, member: &str) -> Option<&'static StatedMember> {
    STATED_MEMBERS
        .iter()
        .find(|stated| stated.operation == operation && stated.member == member)
}


/// Whether `operation` reports a thing name it cannot resolve as an absent resource
/// ([`THING_NOT_FOUND_OPERATIONS`]).
fn reports_an_absent_thing(operation: &str) -> bool {
    THING_NOT_FOUND_OPERATIONS.contains(&operation)
}

/// The value the request carried for `member`, as the violation about it reports one — and
/// `None` when no violation sits at that member, or the one that does holds no value, which is
/// a member that was ABSENT or `@sensitive` and so has none to state.
///
/// The framework has already bounded what it echoes
/// (`vendor/smithy-schema-server/src/constraints.rs`), so a sentence built from it is bounded
/// too however long the value the caller sent.
fn refused_value<'a>(violations: &'a [Violation], member: &str) -> Option<&'a str> {
    violations
        .iter()
        .find(|violation| member_at_fault(violation) == member)
        .and_then(|violation| violation.value.as_deref())
}

/// The ONE member every violation of a refusal sits at, and `None` when they sit at more than
/// one or at none.
fn sole_member(violations: &[Violation]) -> Option<&str> {
    let mut members = violations.iter().map(member_at_fault);
    let first = members.next()?;
    members.all(|member| member == first).then_some(first)
}

/// The member a violation sits at: the last segment of its path, which for a member of the
/// operation's own input is the whole path.
fn member_at_fault(violation: &Violation) -> &str {
    violation.path.split('.').next_back().unwrap_or_default()
}

/// The [`::service_common::restated_refusal::Restatement`] [`REFUSAL_ENVELOPE`] answers
/// through: the envelope this plane writes every failure in, over whatever the walk rendered.
///
/// The words noted at the refusal seam are not read: the sentence is already in the body the
/// framework rendered from the code and message [`stated_refusal`] chose. The REQUEST is,
/// though, for the one class of failure that seam never sees — a request whose value could not
/// be READ at all, which fails before the constraint walk ([`stated_unreadable_request`]) —
/// and the two completions after it are decided by the error SHAPE the body names.
fn stated_envelope(req: &RtRequest, resp: RtResponse, _noted: Option<String>) -> RtResponse {
    with_modelled_status(with_trace_id(stated_unreadable_request(req, resp)))
}

/// The status the framework's pre-handler renderer answers a request it could not READ with:
/// the client-input refusal it is, which is also the status this service's model binds to the
/// shape it is restated under.
const UNREADABLE_REQUEST_STATUS: u16 = 400;

/// The member a rendered error envelope of this plane carries its sentence in.
const MESSAGE_MEMBER: &str = "message";

/// `resp` as this plane states a request whose value it could not READ at all: under this
/// service's own client-input error, in the sentence the served operation states for the
/// member at fault ([`STATED_MEMBERS`]), or its one terse sentence where no member it words
/// itself is the one the request could not be read for.
///
/// Such a failure is found while the request is being READ, so it never reaches the constraint
/// walk and `Service::override_refusal` is never asked about it: the framework renders it under
/// its own synthetic validation shape, carrying whatever the reader said about the text. That
/// shape is one this service's model does not declare — so a client of it cannot dispatch on
/// the failure at all — and the reader's wording is the emulator's internals rather than the
/// service's contract.
///
/// Only that class is touched: a response already naming a shape this service models (every
/// refusal the seam above worded, and every answer a handler composed) is returned as it was,
/// as is any failure the renderer answered under another status.
fn stated_unreadable_request(req: &RtRequest, resp: RtResponse) -> RtResponse {
    if resp.status().as_u16() != UNREADABLE_REQUEST_STATUS {
        return resp;
    }
    let named = resp
        .headers()
        .get(::service_common::error_type_locator::ERROR_TYPE_HEADER)
        .map(|header| ::service_common::error_type_locator::header_shape_named(header).to_string());
    let Some(named) = named else {
        return resp;
    };
    if modelled_status(&named).is_some() {
        // A refusal already stated in one of this service's own shapes.
        return resp;
    }
    let stated = unreadable_value_sentence(req, served_operation().as_deref())
        .unwrap_or_else(|| crate::state::BAD_REQUEST.to_string());
    let restated = ::service_common::error_type_locator::with_restated_error_shape(
        resp,
        &named,
        INVALID_REQUEST_EXCEPTION,
    );
    ::service_common::error_detail_member::with_restated_detail_member(
        restated,
        &modelled_error_shapes(),
        MESSAGE_MEMBER,
        MESSAGE_MEMBER,
        &stated,
    )
}

/// The sentence `operation` states for the member of `req` whose value is no value of that
/// member's modelled type, and `None` when no member that operation words itself carries one
/// — a request unreadable for something else entirely, which keeps this plane's terse
/// sentence.
///
/// The member is read off the REQUEST LINE, the way the protocol's own query deserializer
/// binds one (`::service_common::bound_query_parameter`), because a request that could not be
/// read has no deserialized input to ask: a member bound to a value its modelled type cannot
/// read is the member the read failed on.
fn unreadable_value_sentence(req: &RtRequest, operation: Option<&str>) -> Option<String> {
    let operation = operation?;
    let query = ::service_common::request_query(req.uri())?;
    STATED_MEMBERS
        .iter()
        .filter(|stated| stated.operation == operation)
        .find_map(|stated| {
            let sentence = stated.unreadable?;
            let bound = ::service_common::bound_query_parameter(query, stated.member)?;
            (!reads_as_a_modelled_integer(&bound)).then(|| sentence(&bound))
        })
}

/// `resp` with the `traceId` member present on its error body.
///
/// Per MEMBER and non-destructive, through the one response-level rewrite `service_common`
/// states for every service whose wire carries a member the layer that rendered the body had no
/// value for: a body a handler serialized keeps the id that handler minted, so an envelope is
/// never given two ids and completing twice completes once. A success, a streamed body and a
/// body naming a shape this service does not model are returned byte for byte.
#[must_use]
fn with_trace_id(resp: RtResponse) -> RtResponse {
    if resp.status().as_u16() < FIRST_ERROR_STATUS {
        return resp;
    }
    let trace_id = crate::state::new_trace_id();
    ::service_common::error_detail_member::with_error_body_members(
        resp,
        &modelled_error_shapes(),
        &[(TRACE_ID_MEMBER, &trace_id)],
    )
}

/// `resp` under the status the model binds to the error shape it names, where that shape is one
/// this service models and the rendered status is not it.
///
/// Every header and every body byte the renderer wrote is kept: only the status line changes,
/// and a response naming no shape of this model — a success, the scaffold's 501 — is returned
/// as it was.
#[must_use]
fn with_modelled_status(resp: RtResponse) -> RtResponse {
    let named = resp
        .headers()
        .get(::service_common::error_type_locator::ERROR_TYPE_HEADER)
        .map(::service_common::error_type_locator::header_shape_named);
    let Some(status) = named.and_then(modelled_status) else {
        return resp;
    };
    if resp.status().as_u16() == status {
        return resp;
    }
    // An error body is built in memory by its renderer, so the bytes are readable here; a
    // streamed body is not an error body and keeps the status it was framed with.
    let Some(body) = resp.body().bytes().map(<[u8]>::to_vec) else {
        return resp;
    };
    let mut restated = RtResponse::new(
        StatusCode::try_from(status).expect("a status from this module's own table"),
        SdkBody::from(body),
    );
    for (name, value) in resp.headers().iter() {
        let _ = restated
            .headers_mut()
            .try_append(name.to_string(), value.to_string());
    }
    restated
}

/// The status the model binds to the error shape `named`, or `None` for a shape this service
/// does not model.
fn modelled_status(named: &str) -> Option<u16> {
    MODELLED_ERRORS
        .iter()
        .find(|(shape, _status)| *shape == named)
        .map(|(_shape, status)| *status)
}

/// The error shapes this service's model declares, by the wire code they render under — the
/// bodies the envelope completion above owns.
fn modelled_error_shapes() -> Vec<&'static str> {
    MODELLED_ERRORS.iter().map(|(shape, _)| *shape).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_schema_server::constraints::ViolationKind;
    use ::serde_json::Value;

    /// The value [`violation`] reports as the one the caller sent.
    const SENT_VALUE: &str = "whatever the caller sent";

    /// A violation of `kind` at `path`, as the framework's constraint walk reports one.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some(SENT_VALUE.to_string()),
            sensitive: false,
        }
    }

    /// One refusal the framework raised, and the words this plane states it in.
    struct StatedCase {
        name: &'static str,
        violations: Vec<Violation>,
        /// The operation the request was routed to, as the wrapper's scope reports it.
        operation: Option<&'static str>,
        code: &'static str,
        message: String,
        /// Whether the sentence STATES the value the request carried: true only where the
        /// route weighed the name rather than addressed it, and naming the value is what
        /// tells the caller which name to change.
        states_the_value: bool,
    }

    /// RULE: a refusal is stated by the route the request was sent to: the name it addresses a
    /// resource by in that name's own sentence, the first value it weighs for itself in that
    /// member's own sentence naming the value, and everything else in the terse front-door
    /// sentence. The rows span the member, the constraint class (length, pattern, range,
    /// absence), the operation, and how many members one request broke.
    #[test]
    fn each_route_states_the_refusal_it_owns() {
        let rows: Vec<StatedCase> = vec![
            StatedCase {
                name: "a client id outside its pattern",
                violations: vec![violation(
                    CLIENT_ID_MEMBER,
                    ViolationKind::Pattern("^[^$]".to_string()),
                )],
                operation: Some("GetConnection"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::CLIENT_ID_NOT_VALID.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a client id past its length",
                violations: vec![violation(CLIENT_ID_MEMBER, ViolationKind::MaxLength(128))],
                operation: Some("SendDirectMessage"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::CLIENT_ID_NOT_VALID.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a thing name outside its pattern on a read",
                violations: vec![violation(
                    THING_NAME_MEMBER,
                    ViolationKind::Pattern("^[a-zA-Z0-9:_-]+$".to_string()),
                )],
                operation: Some("GetThingShadow"),
                code: RESOURCE_NOT_FOUND_EXCEPTION,
                message: crate::state::INVALID_THING_NAME.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a thing name outside its pattern on the listing route",
                violations: vec![violation(
                    THING_NAME_MEMBER,
                    ViolationKind::Pattern("^[a-zA-Z0-9:_-]+$".to_string()),
                )],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::malformed_thing_name(SENT_VALUE),
                states_the_value: true,
            },
            StatedCase {
                name: "a thing name past its length on the listing route",
                violations: vec![violation(THING_NAME_MEMBER, ViolationKind::MaxLength(128))],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::malformed_thing_name(SENT_VALUE),
                states_the_value: true,
            },
            StatedCase {
                name: "a thing name on a delete",
                violations: vec![violation(
                    THING_NAME_MEMBER,
                    ViolationKind::Pattern("^[a-zA-Z0-9:_-]+$".to_string()),
                )],
                operation: Some("DeleteThingShadow"),
                code: RESOURCE_NOT_FOUND_EXCEPTION,
                message: crate::state::INVALID_THING_NAME.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a thing name on the operation with no not-found error",
                violations: vec![violation(THING_NAME_MEMBER, ViolationKind::MaxLength(128))],
                operation: Some("UpdateThingShadow"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a shadow name outside its pattern",
                violations: vec![violation(
                    "shadowName",
                    ViolationKind::Pattern("^[$a-zA-Z0-9:_-]+$".to_string()),
                )],
                operation: Some("GetThingShadow"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a page size above its range on the listing route",
                violations: vec![violation(
                    PAGE_SIZE_MEMBER,
                    ViolationKind::MaxValue("100".to_string()),
                )],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::invalid_page_size(SENT_VALUE),
                states_the_value: true,
            },
            StatedCase {
                name: "a page size below its range on the listing route",
                violations: vec![violation(
                    PAGE_SIZE_MEMBER,
                    ViolationKind::MinValue("1".to_string()),
                )],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::invalid_page_size(SENT_VALUE),
                states_the_value: true,
            },
            StatedCase {
                // Another operation's paging member, with that operation's own wording: the
                // retained-message listing names the parameter and the phrase it states a
                // broken bound in, and not the value.
                name: "a max results outside its range on a retained-message listing",
                violations: vec![violation(
                    "maxResults",
                    ViolationKind::MaxValue("200".to_string()),
                )],
                operation: Some("ListRetainedMessages"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::invalid_max_results(crate::state::MAX_RESULTS_OUT_OF_RANGE),
                states_the_value: false,
            },
            StatedCase {
                // The SAME member on another operation, whose wording is its own and has no
                // variable part at all.
                name: "a max results below its range on a subscription listing",
                violations: vec![violation(
                    "maxResults",
                    ViolationKind::MinValue("1".to_string()),
                )],
                operation: Some("ListSubscriptions"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::INVALID_SUBSCRIPTION_MAX_RESULTS.to_string(),
                states_the_value: false,
            },
            StatedCase {
                // The level a publish asks to be delivered at, which that operation states
                // for itself: the broker delivers at two of them and names the one it was
                // asked for and cannot give.
                name: "a qos outside its range on a publish",
                violations: vec![violation(QOS_MEMBER, ViolationKind::MaxValue("1".to_string()))],
                operation: Some(PUBLISH),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::unsupported_qos(SENT_VALUE),
                states_the_value: true,
            },
            StatedCase {
                name: "a required member that was absent",
                violations: vec![violation("topic", ViolationKind::MissingRequiredMember)],
                operation: Some("SendDirectMessage"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                name: "a client id refused beside another member",
                violations: vec![
                    violation(CLIENT_ID_MEMBER, ViolationKind::MaxLength(128)),
                    violation("maxResults", ViolationKind::MaxValue("200".to_string())),
                ],
                operation: Some("ListSubscriptions"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                // Two members at fault at once: no ONE member's rules were broken, so the
                // terse front-door sentence is what states it, on this route as on any other.
                name: "a page size and a thing name both outside their bounds",
                violations: vec![
                    violation(THING_NAME_MEMBER, ViolationKind::MaxLength(128)),
                    violation(
                        PAGE_SIZE_MEMBER,
                        ViolationKind::MinValue("1".to_string()),
                    ),
                ],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                // Nothing to state the name with: the walk reports no value for a member it
                // found ABSENT, so the route that names the value falls back to the terse
                // sentence rather than quoting an empty one.
                name: "a thing name the walk reports no value for",
                violations: vec![Violation {
                    path: THING_NAME_MEMBER.to_string(),
                    kind: ViolationKind::MissingRequiredMember,
                    value: None,
                    sensitive: false,
                }],
                operation: Some("ListNamedShadowsForThing"),
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
            StatedCase {
                // The scope reports no operation only outside a served request, where the
                // route that weighed the name is unknown too.
                name: "a thing name with no operation in scope",
                violations: vec![violation(THING_NAME_MEMBER, ViolationKind::MaxLength(128))],
                operation: None,
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
                states_the_value: false,
            },
        ];

        for case in rows {
            let stated =
                stated_member_refusal(&case.violations, case.operation).unwrap_or(Refused {
                    code: INVALID_REQUEST_EXCEPTION.to_string(),
                    message: crate::state::BAD_REQUEST.to_string(),
                });
            assert_eq!(
                stated.code, case.code,
                "case {:?}: expected the code {:?}, got {:?}",
                case.name, case.code, stated.code
            );
            assert_eq!(
                stated.message, case.message,
                "case {:?}: expected the sentence {:?}, got {:?}",
                case.name, case.message, stated.message
            );
            // Only the refusal of a name the route WEIGHED states the value; every other
            // sentence of this front door carries nothing of the request.
            assert_eq!(
                stated.message.contains(SENT_VALUE),
                case.states_the_value,
                "case {:?}: expected the value to be stated: {}, got {:?}",
                case.name,
                case.states_the_value,
                stated.message
            );
        }
    }

    /// An authentication refusal is not about the request's values and keeps the framework's
    /// own words.
    #[test]
    fn an_authentication_refusal_is_left_to_the_framework() {
        assert!(
            stated_refusal(&Refusal::Unauthenticated).is_none(),
            "expected the framework's own 403 wording"
        );
    }

    /// A rendered refusal, as the framework's restJson1 renderer writes one.
    fn rendered(status: u16, shape: &str, body: &str) -> RtResponse {
        let mut resp = RtResponse::new(
            StatusCode::try_from(status).expect("a status the test states"),
            SdkBody::from(body.to_string()),
        );
        resp.headers_mut().insert("content-type", "application/json");
        resp.headers_mut()
            .insert("x-amzn-errortype", shape.to_string());
        resp
    }

    /// RULE: every error body this plane writes carries `traceId`, and a body that already
    /// carries one keeps it. The rows span the layer that rendered the body and the shape it
    /// names.
    #[test]
    fn every_error_envelope_carries_a_trace_id() {
        for (case, status, shape, body, already) in [
            (
                "a front-door refusal",
                400,
                INVALID_REQUEST_EXCEPTION,
                r#"{"__type":"InvalidRequestException","message":"Bad Request"}"#,
                None,
            ),
            (
                "a thing name reported absent",
                404,
                RESOURCE_NOT_FOUND_EXCEPTION,
                r#"{"__type":"ResourceNotFoundException","message":"Invalid thing name specified in request"}"#,
                None,
            ),
            (
                "a body a handler already completed",
                409,
                "ConflictException",
                r#"{"__type":"ConflictException","message":"Version conflict","traceId":"kept"}"#,
                Some("kept"),
            ),
        ] {
            let answered = stated_envelope(
                &RtRequest::new(SdkBody::empty()),
                rendered(status, shape, body),
                None,
            );
            let document: Value = ::serde_json::from_slice(
                answered.body().bytes().expect("an in-memory error body"),
            )
            .expect("a JSON error body");
            let trace_id = document
                .get(TRACE_ID_MEMBER)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert!(
                !trace_id.is_empty(),
                "case {case:?}: expected a traceId on the envelope, got {document:?}"
            );
            if let Some(kept) = already {
                assert_eq!(
                    trace_id, kept,
                    "case {case:?}: expected the id the handler minted, got {trace_id:?}"
                );
            }
        }
    }

    /// RULE: a refusal named in one of this service's own error shapes is answered under the
    /// status the model binds to that shape, whatever status the renderer wrote.
    #[test]
    fn a_refusal_carries_the_status_its_shape_is_modelled_with() {
        for (case, rendered_status, shape, expected) in [
            ("a not-found rendered at the refusal status", 400, RESOURCE_NOT_FOUND_EXCEPTION, 404),
            ("a bad request rendered at its own status", 400, INVALID_REQUEST_EXCEPTION, 400),
            ("an entity too large", 400, "RequestEntityTooLargeException", 413),
            ("a server fault", 400, "InternalFailureException", 500),
        ] {
            let answered = stated_envelope(
                &RtRequest::new(SdkBody::empty()),
                rendered(
                    rendered_status,
                    shape,
                    &format!(r#"{{"__type":"{shape}","message":"refused"}}"#),
                ),
                None,
            );
            assert_eq!(
                answered.status().as_u16(),
                expected,
                "case {case:?}: expected HTTP {expected}, got {}",
                answered.status().as_u16()
            );
            assert_eq!(
                answered
                    .headers()
                    .get("x-amzn-errortype")
                    .unwrap_or_default(),
                shape,
                "case {case:?}: expected the shape the renderer named to be kept"
            );
        }
    }

    /// One failure the framework rendered for a request it could not READ, and what this
    /// plane answers it with.
    struct UnreadableCase {
        name: &'static str,
        /// The status the renderer answered under.
        status: u16,
        /// The error shape the renderer named.
        shape: &'static str,
        /// The body it wrote, carrying the reader's own words.
        body: &'static str,
        /// The shape this plane answers under, and the sentence it states.
        code: &'static str,
        message: String,
    }

    /// RULE: a failure the framework rendered under a shape this service's model does not
    /// declare is restated under this service's own client-input error, in a sentence of this
    /// plane's own — the reader's words never reach the wire — while a failure already named
    /// in one of the model's shapes is answered exactly as it was rendered. Outside a served
    /// request no operation states a member's sentence, so the restatement is this plane's
    /// terse one; WHICH sentence a served operation states is
    /// [`the_sentence_names_the_member_the_served_operation_weighed`]. The rows span the
    /// shape the renderer named, the status it answered under, and whether the model declares
    /// that shape.
    #[test]
    fn a_failure_named_in_no_shape_of_this_model_is_restated_in_one_of_its_own() {
        let rows: Vec<UnreadableCase> = vec![
            UnreadableCase {
                name: "the synthetic validation shape, carrying the reader's words",
                status: UNREADABLE_REQUEST_STATUS,
                shape: "ValidationException",
                body: r#"{"__type":"ValidationException","message":"invalid i32 `abc`: invalid digit found in string"}"#,
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
            },
            UnreadableCase {
                name: "a body the renderer could not frame at all",
                status: UNREADABLE_REQUEST_STATUS,
                shape: "SerializationException",
                body: r#"{"__type":"SerializationException","message":"serde error: whatever"}"#,
                code: INVALID_REQUEST_EXCEPTION,
                message: crate::state::BAD_REQUEST.to_string(),
            },
            UnreadableCase {
                name: "a refusal already stated in one of this model's shapes",
                status: UNREADABLE_REQUEST_STATUS,
                shape: INVALID_REQUEST_EXCEPTION,
                body: r#"{"__type":"InvalidRequestException","message":"Invalid pageSize: 0"}"#,
                code: INVALID_REQUEST_EXCEPTION,
                message: "Invalid pageSize: 0".to_string(),
            },
            UnreadableCase {
                name: "the scaffold's unimplemented operation, which is no 400",
                status: 501,
                shape: "NotImplemented",
                body: r#"{"__type":"NotImplemented","message":"not implemented in this emulator"}"#,
                code: "NotImplemented",
                message: "not implemented in this emulator".to_string(),
            },
        ];

        for case in rows {
            let mut req = RtRequest::new(SdkBody::empty());
            req.set_uri("/retainedMessage?maxResults=abc")
                .expect("a target the test states");
            let answered =
                stated_unreadable_request(&req, rendered(case.status, case.shape, case.body));
            assert_eq!(
                answered
                    .headers()
                    .get(::service_common::error_type_locator::ERROR_TYPE_HEADER)
                    .unwrap_or_default(),
                case.code,
                "case {:?}: expected the shape {:?}",
                case.name,
                case.code
            );
            let document: Value = ::serde_json::from_slice(
                answered.body().bytes().expect("an in-memory error body"),
            )
            .expect("a JSON error body");
            assert_eq!(
                document
                    .get(::service_common::error_type_locator::SHAPE_DISCRIMINATOR)
                    .and_then(Value::as_str),
                Some(case.code),
                "case {:?}: expected the body to name the same shape, got {document:?}",
                case.name
            );
            let stated = document
                .get(MESSAGE_MEMBER)
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                stated, case.message,
                "case {:?}: expected the sentence {:?}, got {stated:?}",
                case.name, case.message
            );
        }
    }

    /// RULE: the sentence a request this plane could not read is stated in is the one the
    /// SERVED operation states for the member at fault, read off the request line.
    #[test]
    fn the_sentence_names_the_member_the_served_operation_weighed() {
        for (case, operation, uri, expected) in [
            (
                "the named-shadow listing's page size",
                Some(NAMED_SHADOW_LISTING),
                "/api/things/shadow/ListNamedShadowsForThing/thing?pageSize=abc",
                Some(crate::state::UNREADABLE_PAGE_SIZE.to_string()),
            ),
            (
                "the retained-message listing's max results",
                Some(RETAINED_MESSAGE_LISTING),
                "/retainedMessage?maxResults=abc&nextToken=2",
                Some(crate::state::invalid_max_results("abc")),
            ),
            (
                "the subscription listing's max results",
                Some(SUBSCRIPTION_LISTING),
                "/connections/a-client/subscriptions?maxResults=-x",
                Some(crate::state::INVALID_SUBSCRIPTION_MAX_RESULTS.to_string()),
            ),
            (
                "a max results on the operation that does not bind one",
                Some(NAMED_SHADOW_LISTING),
                "/api/things/shadow/ListNamedShadowsForThing/thing?maxResults=abc",
                None,
            ),
            (
                "a value the member's modelled type reads",
                Some(RETAINED_MESSAGE_LISTING),
                "/retainedMessage?maxResults=200",
                None,
            ),
            (
                "no operation in scope",
                None,
                "/retainedMessage?maxResults=abc",
                None,
            ),
        ] {
            let mut req = RtRequest::new(SdkBody::empty());
            req.set_uri(uri).expect("a target the test states");
            let stated = unreadable_value_sentence(&req, operation);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}
