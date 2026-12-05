// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-cloudwatchlogs-logs-20140328` service: how it claims requests and how it words the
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
//! - `override_operation` — EDITED HERE. It still serves the operation the generated
//!   routing table names; what it adds is the OPERATION IDENTITY the refusal seam
//!   below needs — see "The code a refusal carries".
//! - `override_refusal` — EDITED HERE. A request refused for violating a modelled
//!   constraint is answered with the refusal error the OPERATION BEING SERVED
//!   declares, worded against the input position that failed — see "The code a refusal
//!   carries" and "How this service words a refusal".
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
//! # The code a refusal carries
//!
//! CloudWatch Logs does not answer a modelled-constraint violation with a generic
//! `ValidationException`. Its own error for "A parameter is specified incorrectly" is
//! [`INVALID_PARAMETER_EXCEPTION`] (HTTP 400), which all but a couple of this service's
//! operations declare, and which is the code the recordings show it raising for a value
//! outside a declared `@range`, `@pattern` or enum, and for an absent `@required`
//! member. The code is what an SDK's error mapper dispatches on, so answering
//! `ValidationException` where the operation does not even declare that shape leaves a
//! code-generated client with no branch to take.
//!
//! The code is a per-OPERATION fact, because the error SET is: the delivery,
//! scheduled-query and S3-table-source families declare `ValidationException` and no
//! `InvalidParameterException` ([`VALIDATION_EXCEPTION_OPERATIONS`]), and the two
//! `@deprecated` tag operations declare neither ([`NO_REFUSAL_ERROR_OPERATIONS`], whose
//! recorded refusals carry this service's own [`INVALID_PARAMETER_EXCEPTION`] even so, because
//! the code is not theirs to declare). So the refusal code is chosen by [`refusal_code`] from
//! the operation's own modelled error set — every set is listed in the crate root's
//! `OPERATIONS.md`, which is generated from the same Smithy model as the handlers.
//!
//! A request a surface PRE-FLIGHTS is refused by that pre-flight rather than by the modelled
//! walk, so neither the code nor the sentence is the one the operation states for a
//! modelled-constraint violation: a value the operation reads AS AN ARN and cannot
//! ([`INVALID_RESOURCE_ARN_MESSAGE`] on the generic resource-tagging surface,
//! [`preflighted_arn_message`] at a member parsed as an ARN, [`preflighted_identifier_refusal`] for
//! an identifier read as a log group name or ARN) and a read whose required log groups were
//! not named ([`required_identifiers_refusal`]) are request-validation failures of a surface
//! rather than parameters of an operation, and each carries the code and the sentence that
//! surface states. The same pre-flights run in the HANDLERS for a value the modelled walk
//! admits, through the shared predicates in [`crate::state`], so one value is answered alike
//! wherever it is refused.
//!
//! The framework refuses such a request BEFORE any handler runs — the centralized walk
//! deserializes, validates, and only then calls `handle` — so [`Service::override_refusal`]
//! is the only place this choice can be made, and that seam is handed the refusal alone,
//! with no request and no operation. [`OperationScopedRefusal`] is how the operation
//! reaches it: `override_operation` returns it for every request the routing table can
//! serve, and it runs the real operation inside a task-local scope holding that
//! operation's refusal code, which `override_refusal` reads back. The scope wraps the
//! whole of the operation's run, and a task-local travels with the task across every
//! await point, so the code read on the refusal path is always the one belonging to the
//! request being served.
//!
//! # How this service words a refusal
//!
//! The envelope is AWS's own — `N validation error(s) detected:` over one clause per
//! violation, joined by `"; "` — and each clause names the INPUT POSITION that failed and
//! the constraint it failed ([`requirement`]). Three parts of that clause are rules this
//! service owns, and all are read off the recordings rather than copied from one of them:
//!
//! * the subject of a clause about a SCALAR member is `Value at '<member path>'` — the
//!   position and nothing of the value submitted there ([`SUBJECT`]) — whether a value
//!   reached the member or not:
//!   the recorded refusal for an ABSENT `@required` member states
//!   `Value at 'storageTier' failed to satisfy constraint: Member must not be null`,
//!   with no `null` in the subject, exactly as a present-but-invalid value's clause reads.
//!   Two sets of members are the exceptions, each named by the recordings that state it:
//!   a member the newer S3-table-source surface requires and the BOUNDARY walk cannot see,
//!   because the model leaves it optional (the recorded refusal of an associate carrying a
//!   data source with no type states
//!   `Value null at 'sourceType' failed to satisfy constraint: Member must not be null`, so
//!   that absent-member subject is worded by [`absent_member_clause`]), and the members whose
//!   BLANK value is reported as the null the service treats one as
//!   ([`BLANK_AS_NULL_MEMBERS`]); and the members whose clause quotes the value it rejected
//!   ([`VALUE_STATING_MEMBERS`], worded by [`quoted_value_clause_at`]);
//! * a clause about a COLLECTION member states the collection the request submitted —
//!   `Value '[<element>, …]' at '<member path>'` ([`quoted_value_clause_at`]) — because a
//!   collection has no scalar rendering and the elements it held are the only report a
//!   caller gets of what it sent there. A collection whose elements are not in hand when
//!   the clause is worded, and one that carries no element at all, keep the subject above;
//! * a constraint broken by one ELEMENT of a collection, or by one VALUE of a map, is stated
//!   ONCE at the collection member rather than at the element or entry the walk reported it
//!   at, carrying every requirement the element (or value) shape declares rather than the one
//!   that element missed — nested inside `Member must satisfy constraint: [ … ]` for a list
//!   and `Map value must satisfy constraint: [ … ]` for a map ([`element_constraints`]);
//! * the clauses of one refusal are stated in ASCENDING order of the member path each names,
//!   rather than in the order the validating walk reached the violations, which is the input
//!   shape's own member order;
//! * an enum's admissible set is listed as the SET AND ORDER AWS PUBLISHES for that enum
//!   ([`PUBLISHED_ENUM_SETS`]) — the values its own validator states, in the order it
//!   states them, which for most of this service's enums is neither the model's
//!   declaration order nor the ascending order of the values — and, for an enum this
//!   service publishes nothing of its own for, in the order that validator's own HASH TABLE
//!   holds the values in ([`enum_value_set`]): the
//!   recorded refusals list `StorageTier` as `[INTELLIGENT_TIERING, STANDARD]` where the
//!   model declares `[STANDARD, INTELLIGENT_TIERING]`, and
//!   `ListAggregateLogGroupSummariesGroupBy` as
//!   `[DATA_SOURCE_NAME_AND_TYPE, DATA_SOURCE_NAME_TYPE_AND_FORMAT]` where the model
//!   declares the format value first — two enums whose declaration order differs from the
//!   recorded one, and in both the recorded order is the hashed one.
//!
//! The published order is a property of the ENUM rather than of one member referencing it,
//! so it is stated the same way wherever this service lists that enum's admissible
//! values: in a constraint clause, and in the `Valid values are: [...]` catalogue the
//! handler-side refusal in `crate::state` lists for a policy-document attribute
//! ([`enum_value_set`]).
//!
//! That published set is also the set the service ADMITS: the values it lists are the values
//! the request validator accepts, so a member is admitted exactly when its value is one of
//! them and refused with the clause above when it is not. The model a crate is generated
//! from is a SNAPSHOT, so for four enums that set is not the snapshot's membership — the
//! live `IntegrationStatus` and `ScheduleType` accept values the snapshot does not declare,
//! and `EvaluationFrequency` and `QueryStatus` accept fewer than they declare — and a member
//! targeting one of
//! those is judged by its own handler through [`outside_published_enum_set`], the member
//! carrying `skip_validation` in `src/ops/types/` so the boundary walk does not judge it by
//! the snapshot. Both halves read the one table, so the set a refusal states and the set it
//! admits cannot drift apart.
//!
//! A `@pattern` is stated as AWS publishes the expression for that shape — the model's
//! expression, except for the shapes whose published form drops the anchors AWS's own
//! validator does not state ([`PUBLISHED_PATTERNS`]) and the members whose shape that
//! expression does not identify ([`published_member_classes`], which also owns the values
//! such a member ADMITS); the reasoning for both is on [`requirement`], which is
//! also where the handler-side refusal in `crate::state` reads its wording from
//! ([`one_violation_message`]), so both refusal paths read alike.
//!
//! A clause names the input position by the name the SERVED OPERATION states it under, which
//! is the member's own spelling everywhere but the scheduled-query surface: the four
//! operations that address a scheduled query by its `identifier` state that position as
//! `scheduledQueryName` ([`STATED_MEMBER_NAMES`]), the name the surface holds a scheduled
//! query's identifier under.
//!
//! Two violation classes are not worded as a clause at all. A LOG GROUP or LOG STREAM NAME
//! longer than the 512 characters the model allows either of them is refused with the
//! service's own sentence for that pair of names ([`log_name_length_message`]), which the
//! service answers in place of the envelope because it holds both names to that one bound
//! itself rather than reporting the member the name arrived on. That sentence is about a
//! NAME: a member carrying a PREFIX of one ([`LOG_NAME_MEMBERS`] names neither
//! `logGroupNamePrefix` nor `logStreamNamePrefix`) is held to its own modelled bound and
//! reported with the standard clause, as its recorded refusal states it. And an operation that
//! ADDRESSES one resource of the delivery surface by its identifier pre-flights that
//! identifier before the modelled walk is reported: a BLANK one names no resource to address,
//! so it is refused with the fixed sentence that surface states for an identifier it will not
//! look anything up under ([`BLANK_RESOURCE_ID_MESSAGE`], [`ADDRESSED_DELIVERY_RESOURCES`]),
//! while an identifier that is there and outside a modelled constraint keeps its clause.
//!
//! A third class is worded one way by some operations and the other way by the rest, which is
//! why WHICH sentence a refusal states is read off the SERVED OPERATION rather than off the
//! violation: a `queryId` outside the bounds the model declares for one is refused with the
//! sentence the query reads state that bound with ([`query_id_length_message`],
//! [`QUERY_ID_SENTENCE_OPERATIONS`]) and with the modelled clause by the log-group listing of
//! a query, as each one's recorded refusal states it.
//!
//! The subject rule is the half `services/common/src/validation.rs` names as "still to
//! come", and ~26 service crates word it inline today. Migrating them onto one shared
//! helper is a change of its own rather than a side effect of this service's issues, so it
//! is worded here — as that module asks, and as it records that "which values an enum's
//! value set lists and in which order" stays with the service.
//!
//! # Who is calling, and what they may do
//!
//! Every call of this API is signed, and AWS decides a signed call against the calling
//! principal's identity-based IAM policies BEFORE it is dispatched. That decision is taken
//! in front of every operation this service serves, by
//! [`identity_authorization::IamAuthorized`] — the wrapper `override_operation` hands the
//! router in place of each dispatch below — so a caller whose policies do not allow the
//! action it asked for is refused with the AWS-common `AccessDeniedException` and no
//! handler of this service is reached. The rule and the resource a request is judged
//! against live in that module; the decision itself is
//! [`crate::state::identity_authorization`], the one place this service reads a principal's
//! documents.
//!
//! # Naming the request a response answers
//!
//! Every response AWS sends names the request it answered, in the response header this
//! protocol reports that id in (`x-amzn-RequestId`) — on a success exactly as on a failure.
//! It is a property of the RESPONSE, not of any modelled shape: no output and no error shape
//! of this model declares it, so no handler can set it, and the framework's `awsJson1_1`
//! renderers do not write it.
//!
//! The rule is not restated here: `service_common::query_error_envelope` owns it for every
//! emulated service, and this file only chooses the report this protocol takes (the header
//! alone — `awsJson1_1` has no envelope element for the id) and wires it at the two layers
//! every response of this service passes through:
//!
//! * [`stated_request_id::StatedRequestIdOperation`], the outermost layer of each dispatch
//!   `override_operation` hands back, which covers a success, a modelled error, the
//!   authorization refusal and a constraint refusal raised while an operation was being
//!   served;
//! * [`RequestIdEnvelopeDefinition::reporting`] with that same report, the definition wrapper
//!   [`Service::definition`] hands back, which covers a response NO operation produced: a
//!   routing failure, a transport failure detected up front, and a pre-dispatch
//!   authentication refusal.
//!
//! A refusal of this service also STATES that id in text — CloudWatch Logs words one as the
//! sentence for its class followed by the SDK envelope clause, request id and all — and a
//! response names ONE request, so the message states no id of its own: it is worded with
//! [`crate::state::REQUEST_ID_PLACEHOLDER`] and the report above writes the id it reports in
//! its place ([`stated_request_id`]).
//!
//! # The usage this service publishes about itself
//!
//! An account's API usage is published in the reserved `AWS/Usage` namespace, per service and
//! per operation, and CloudWatch Logs publishes its own there like every other service: one
//! call count per call it serves, and one error count beside it for a call it answered as a
//! failure, so a client can see how many CloudWatch Logs calls its account made and how many
//! of them failed. The count is owed by every answer, whichever layer built it, so it is taken
//! by [`api_usage::Metered`] — one wrapper round each dispatch below — rather than by any one
//! handler, and the series it lands in belongs to [`crate::state::api_usage`].

use aws_smithy_schema::Schema;
use service_common::event_stream::EventStreamRoute;
use service_common::query_error_envelope::RequestIdEnvelopeDefinition;
use service_common::validation::{list_of_element, SubmittedEcho};
use service_common::validation_message::{quoting_the_submitted_collection, submitted_collection};
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Refusal, Refused,
    Service, Violation, ViolationKind,
};
use std::sync::Arc;

/// WHERE a constraint broken by an ELEMENT of a collection, or by a VALUE of a map, is
/// stated, and what it states: the collection member, carrying the element (or value) shape's
/// whole declared constraint set.
pub(crate) mod element_constraints;

/// The element constraint set this service PUBLISHES for a collection member whose live
/// validator holds its elements to something the model does not declare: the set a clause
/// states for it, and the set the member's own handler admits at it.
pub(crate) mod element_constraint_clauses;

/// WHICH constraints a map member's KEYS are held to, and which keys they admit — the one
/// constrained leaf the validating walk reads as a path segment rather than as a value, so the
/// operation carrying the map applies them ([`element_constraints::outside_map_key_constraints`]
/// words the refusal).
pub(crate) mod map_key_constraints;

/// The CLASS this service PUBLISHES for a SCALAR member whose live validator holds its value
/// to an expression the model does not declare: the expression a clause states for it, and the
/// values the member's own handler admits at it.
pub(crate) mod published_member_classes;

/// Whether IAM lets the principal that signed a request perform the action it asked for,
/// which is decided in front of every operation this service serves
/// ([`identity_authorization::IamAuthorized`]).
///
/// Public: its catalog of the operations that take the decision themselves, and the resource
/// a request is judged against, are checked by this crate's tests.
pub mod identity_authorization;

/// The ONE request id a response names its request by: the header this protocol reports it
/// in, and the SDK envelope clause a refusal's message states it inside (see "Naming the
/// request a response answers").
pub mod stated_request_id;

/// The HTTP ingestion endpoints: a bearer-token-authenticated POST of log records, which
/// this service's model binds no operation for.
pub mod http_ingestion;

/// The two addresses a read of an integration ANNOUNCES — the OpenSearch Service application
/// that hosts the vended logs dashboards and the collection those dashboards query — which
/// this service's model binds no operation for either, and which this service serves on its
/// own endpoint.
pub mod integration_endpoints;

/// This front door's AUDIT leg: the routing table every request is served from, with each
/// control-plane call recorded in the account's event history where CloudTrail's
/// `LookupEvents` reads it.
pub mod management_events;

/// The layer that counts every call this service answers into the usage telemetry it
/// publishes about its own API ([`crate::state::api_usage`]).
pub mod api_usage;

/// The members an integration response carries on the wire beside the ones its modelled
/// output shape declares, each derived from the modelled members of the same response.
pub mod integration_wire_members;

/// The operations the generated routing table cannot serve: each one's output member
/// targets a `@streaming` union (`StartLiveTail$responseStream`,
/// `GetLogObject$fieldStream`), so the generated shim declines the request and
/// [`EmulatedService::override_operation`] — which the router consults FIRST — hands it to
/// the hand-authored operation instead.
const START_LIVE_TAIL_OPERATION: &str = "StartLiveTail";
/// See [`START_LIVE_TAIL_OPERATION`].
const GET_LOG_OBJECT_OPERATION: &str = "GetLogObject";

/// CloudWatch Logs' error for a parameter it will not accept: "A parameter is specified
/// incorrectly" (HTTP 400). Declared by all but the operations named in
/// [`VALIDATION_EXCEPTION_OPERATIONS`] and [`NO_REFUSAL_ERROR_OPERATIONS`], and the code
/// this service answers for a modelled-constraint violation wherever it is declared.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// The refusal error of the operations that declare no `InvalidParameterException`: the
/// modeled `ValidationException` (`com.amazonaws.cloudwatchlogs#ValidationException`,
/// `@error("client")`, HTTP 400), "One of the parameters for the request is not valid".
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The operations whose modelled error set declares [`VALIDATION_EXCEPTION`] and NOT
/// [`INVALID_PARAMETER_EXCEPTION`] — the delivery, scheduled-query and S3-table-source
/// families, which were added to this service with the newer error vocabulary. Each
/// one's error set is listed in the crate root's `OPERATIONS.md`.
///
/// Sorted, which [`refusal_code`] relies on for `binary_search` and
/// `operation_tables_are_sorted_and_disjoint` pins.
const VALIDATION_EXCEPTION_OPERATIONS: &[&str] = &[
    "AssociateSourceToS3TableIntegration",
    "CreateDelivery",
    "CreateScheduledQuery",
    "DeleteDelivery",
    "DeleteDeliveryDestination",
    "DeleteDeliveryDestinationPolicy",
    "DeleteDeliverySource",
    "DeleteScheduledQuery",
    "DescribeConfigurationTemplates",
    "DescribeDeliveries",
    "DescribeDeliveryDestinations",
    "DescribeDeliverySources",
    "DisassociateSourceFromS3TableIntegration",
    "GetDelivery",
    "GetDeliveryDestination",
    "GetDeliveryDestinationPolicy",
    "GetDeliverySource",
    "GetScheduledQuery",
    "GetScheduledQueryHistory",
    "ListScheduledQueries",
    "ListSourcesForS3TableIntegration",
    "PutDeliveryDestination",
    "PutDeliveryDestinationPolicy",
    "PutDeliverySource",
    "UpdateDeliveryConfiguration",
    "UpdateScheduledQuery",
];

/// The operations that declare NEITHER refusal error: the two `@deprecated` log-group
/// tag operations, whose modelled errors are `ResourceNotFoundException` (and, for
/// `ListTagsLogGroup`, `ServiceUnavailableException`). The code is therefore not theirs to
/// declare — and their recorded refusals carry this service's own
/// [`INVALID_PARAMETER_EXCEPTION`], the code it answers a parameter it will not accept with
/// everywhere else, rather than the `ValidationException` the framework would render. So they
/// are worded like every other operation: that code, and this service's own message.
///
/// Sorted, as [`VALIDATION_EXCEPTION_OPERATIONS`] is.
const NO_REFUSAL_ERROR_OPERATIONS: &[&str] = &["ListTagsLogGroup", "UntagLogGroup"];

/// The operations of the generic resource-tagging surface: each carries the ARN of the
/// resource it is about on [`TAGGING_RESOURCE_ARN_MEMBER`] and READS that member as an ARN
/// before any modelled constraint of it is reported, which is why a value that surface will
/// not take is answered with its own sentence ([`INVALID_RESOURCE_ARN_MESSAGE`]) whichever
/// constraint the value broke.
///
/// Per OPERATION, because the member name alone does not identify the surface: `resourceArn`
/// is also how the resource-policy operations carry the resource a policy is attached to, and
/// their recorded refusals state that surface's own sentence instead.
///
/// Sorted, like [`VALIDATION_EXCEPTION_OPERATIONS`].
const TAGGING_OPERATIONS: &[&str] = &["ListTagsForResource", "TagResource", "UntagResource"];

/// The operations that REQUIRE the log groups they report on to be NAMED, and refuse a request
/// naming none with the sentence that surface states ([`LOG_GROUP_IDENTIFIERS_REQUIRED_MESSAGE`]):
/// the field-index reads, whose `logGroupIdentifiers` is `@required` with a `@length` minimum of
/// one, so a list holding no identifier names nothing for the read to report on. The surface
/// states it as the REQUEST-validation failure it is — the identifiers were not provided — under
/// the code it answers such a failure with ([`VALIDATION_EXCEPTION`]) rather than as a parameter
/// of the operation outside its bound.
///
/// Sorted, like [`VALIDATION_EXCEPTION_OPERATIONS`].
const IDENTIFIERS_REQUIRED_OPERATIONS: &[&str] =
    &["DescribeFieldIndexes", "DescribeIndexPolicies"];

/// The operations that PRE-FLIGHT the log group name or ARN their `logGroupIdentifier`
/// carries, before the modelled walk's clause is reported: the data-protection delete, whose
/// recorded refusals of an over-long identifier state neither the member nor the modelled
/// 2048-character bound but the sentence for the kind of identifier it was read as — an ARN
/// that could not be parsed, or a log group NAME past the 512 characters a name may have
/// ([`preflighted_identifier_refusal`]).
///
/// Per OPERATION, because the wording is: the member is carried by every operation that names
/// a log group by name or ARN, and the recorded refusals of the others state the modelled
/// clause.
///
/// Sorted, like [`VALIDATION_EXCEPTION_OPERATIONS`].
const IDENTIFIER_PREFLIGHT_OPERATIONS: &[&str] = &["DeleteDataProtectionPolicy"];

/// The error code `operation` answers for a value outside a modelled constraint.
///
/// `Option` because the choice can be declined, which keeps the framework's own answer; no
/// operation of this service declines it today.
fn refusal_code(operation: &str) -> Option<&'static str> {
    if NO_REFUSAL_ERROR_OPERATIONS.binary_search(&operation).is_ok() {
        // Not this operation's code to declare, and the code its recorded refusals carry is
        // this service's own for a parameter it will not accept.
        return Some(INVALID_PARAMETER_EXCEPTION);
    }
    if VALIDATION_EXCEPTION_OPERATIONS
        .binary_search(&operation)
        .is_ok()
    {
        return Some(VALIDATION_EXCEPTION);
    }
    Some(INVALID_PARAMETER_EXCEPTION)
}

/// What the operation the request is being served as decides about how a
/// modelled-constraint refusal of it is WORDED, resolved once where the operation is known
/// ([`refusal_wording`]) and read back where the refusal is answered.
///
/// The framework refuses such a request before any handler runs and hands
/// [`Service::override_refusal`] the violations ALONE — no request, no operation — so every
/// per-operation fact that refusal states has to travel there through
/// [`SERVED_REFUSAL_WORDING`]. Each field is one of those facts.
///
/// Not `PartialEq`: one field is a model SCHEMA, which the frozen schema crate does not
/// compare, and a wording is read rather than matched.
#[derive(Clone, Copy, Debug, Default)]
struct RefusalWording {
    /// The error code the operation answers a modelled-constraint violation under
    /// ([`refusal_code`]), or `None` where it declares no refusal error and the framework's
    /// wording stands.
    code: Option<&'static str>,
    /// The input member whose value is the identifier of the one resource this call ADDRESSES,
    /// for the surface that pre-flights it ([`ADDRESSED_DELIVERY_RESOURCES`]).
    addressed_resource_member: Option<&'static str>,
    /// The member this operation states a clause's position under by another name, as
    /// `(the input member, the name stated)` ([`STATED_MEMBER_NAMES`]).
    stated_member_name: Option<(&'static str, &'static str)>,
    /// Whether this operation words a `queryId` outside the bounds the model declares for one
    /// with the sentence it states that bound with, rather than with a clause
    /// ([`QUERY_ID_SENTENCE_OPERATIONS`]).
    words_query_id_bound: bool,
    /// Whether this operation PRE-FLIGHTS the log group name or ARN its `logGroupIdentifier`
    /// carries, which is worded before the modelled walk is reported
    /// ([`IDENTIFIER_PREFLIGHT_OPERATIONS`]).
    preflights_log_group_identifier: bool,
    /// Whether this operation belongs to the generic resource-tagging surface, which reads its
    /// `resourceArn` as an ARN before any modelled constraint of that member is reported
    /// ([`TAGGING_OPERATIONS`]).
    preflights_resource_arn: bool,
    /// Whether this operation requires the log groups it reports on to be named, and states
    /// that requirement itself for a request naming none ([`IDENTIFIERS_REQUIRED_OPERATIONS`]).
    requires_log_group_identifiers: bool,
    /// This operation's own input shape, which the constraint set of a COLLECTION member's
    /// elements is read off ([`element_constraints`]); `None` for an operation whose input
    /// declares no collection of constrained scalars.
    input_schema: Option<&'static Schema>,
}

/// How a modelled-constraint refusal of `operation` is worded.
fn refusal_wording(operation: &str) -> RefusalWording {
    RefusalWording {
        code: refusal_code(operation),
        addressed_resource_member: addressed_resource_member(operation),
        stated_member_name: stated_member_name(operation),
        words_query_id_bound: QUERY_ID_SENTENCE_OPERATIONS.binary_search(&operation).is_ok(),
        preflights_log_group_identifier: IDENTIFIER_PREFLIGHT_OPERATIONS
            .binary_search(&operation)
            .is_ok(),
        preflights_resource_arn: TAGGING_OPERATIONS.binary_search(&operation).is_ok(),
        requires_log_group_identifiers: IDENTIFIERS_REQUIRED_OPERATIONS
            .binary_search(&operation)
            .is_ok(),
        input_schema: element_constraints::collection_input_shape(operation),
    }
}

/// The operations of the DELIVERY surface that address ONE delivery resource by its
/// identifier, each with the input member that identifier arrives on.
///
/// Source: the model, as the crate root's `OPERATIONS.md` lists these operations' inputs — the
/// delivery reads, writes and deletes each carry exactly one member targeting a delivery
/// resource identifier (`DeliveryId` as `id`, `DeliverySourceName` and
/// `DeliveryDestinationName` as `name` or `deliveryDestinationName`). The surface pre-flights
/// that identifier before it looks anything up, which is why a BLANK one is refused with
/// [`BLANK_RESOURCE_ID_MESSAGE`] rather than with a clause.
///
/// The enumerations (`DescribeDeliveries` and its two siblings) address no resource by
/// identifier, and `CreateDelivery`'s members name the source and the destination a NEW
/// delivery connects rather than the resource the call addresses, so neither is here and both
/// keep the clause.
///
/// Sorted by operation, which [`addressed_resource_member`] relies on for `binary_search` and
/// `wording_tables_are_sorted` pins.
const ADDRESSED_DELIVERY_RESOURCES: &[(&str, &str)] = &[
    ("DeleteDelivery", "id"),
    ("DeleteDeliveryDestination", "name"),
    ("DeleteDeliveryDestinationPolicy", "deliveryDestinationName"),
    ("DeleteDeliverySource", "name"),
    ("GetDelivery", "id"),
    ("GetDeliveryDestination", "name"),
    ("GetDeliveryDestinationPolicy", "deliveryDestinationName"),
    ("GetDeliverySource", "name"),
    ("PutDeliveryDestination", "name"),
    ("PutDeliveryDestinationPolicy", "deliveryDestinationName"),
    ("PutDeliverySource", "name"),
    ("UpdateDeliveryConfiguration", "id"),
];

/// The member `operation` addresses its resource by, where it is one of the surfaces that
/// pre-flight that identifier.
fn addressed_resource_member(operation: &str) -> Option<&'static str> {
    ADDRESSED_DELIVERY_RESOURCES
        .binary_search_by_key(&operation, |(served, _member)| *served)
        .ok()
        .and_then(|found| ADDRESSED_DELIVERY_RESOURCES.get(found))
        .map(|(_served, member)| *member)
}

/// The fixed sentence the delivery surface refuses a BLANK resource identifier with: the
/// identifier names no resource for the call to address, so the surface states that it needs a
/// valid one instead of reporting which modelled constraint the empty value failed.
///
/// Fixed text for the class, TRAILING SPACE included: it carries nothing of the request — not
/// the member the identifier arrived on, and not the value — so the same sentence answers
/// every operation of that surface.
const BLANK_RESOURCE_ID_MESSAGE: &str = "Must specify a valid resourceId. ";

/// The `@length` minimum the model declares on every delivery resource identifier
/// (`DeliveryId` 1..64, `DeliverySourceName` and `DeliveryDestinationName` 1..60): one
/// character, so an identifier that fails this minimum holds none at all and is BLANK.
const BLANK_IDENTIFIER_MIN_CHARS: i64 = 1;

/// Whether one violation says the identifier at `member` is BLANK — the condition
/// [`BLANK_RESOURCE_ID_MESSAGE`] words.
///
/// An identifier the request did not carry at all is a different violation class, which the
/// walk reports at the same member as the absent `@required` member it is, and the clause for
/// it stands ([`requirement`]).
fn is_blank_identifier(violation: &Violation, member: &str) -> bool {
    matches!(violation.kind, ViolationKind::MinLength(min) if min == BLANK_IDENTIFIER_MIN_CHARS)
        && violation.path == member
}

/// The members whose POSITION one operation states under another name than the one the input
/// carries it on, as `(operation, the input member, the name stated)`.
///
/// The scheduled-query surface addresses a scheduled query by `identifier` — "the name or ARN
/// of the scheduled query" — and states that position as `scheduledQueryName`, the name it
/// holds a scheduled query's identifier under, so a client can map the refusal back to the
/// scheduled query it named. The entry is per OPERATION because the member name alone does not
/// identify the surface: `identifier` is also how the S3-table-source operations carry their
/// own integration-source identifier, and those state the member as it is spelled.
///
/// Sorted by operation, like [`ADDRESSED_DELIVERY_RESOURCES`].
const STATED_MEMBER_NAMES: &[(&str, &str, &str)] = &[
    ("DeleteScheduledQuery", "identifier", "scheduledQueryName"),
    ("GetScheduledQuery", "identifier", "scheduledQueryName"),
    (
        "GetScheduledQueryHistory",
        "identifier",
        "scheduledQueryName",
    ),
    ("UpdateScheduledQuery", "identifier", "scheduledQueryName"),
];

/// The member `operation` states under another name, and the name it states it under.
fn stated_member_name(operation: &str) -> Option<(&'static str, &'static str)> {
    STATED_MEMBER_NAMES
        .binary_search_by_key(&operation, |(served, _member, _stated)| *served)
        .ok()
        .and_then(|found| STATED_MEMBER_NAMES.get(found))
        .map(|(_served, member, stated)| (*member, *stated))
}

/// `violations` with every clause about `member` stated at `stated` instead
/// ([`STATED_MEMBER_NAMES`]). Only the POSITION is restated; the constraint each violation
/// failed is untouched.
fn restated_at(violations: &[Violation], member: &str, stated: &str) -> Vec<Violation> {
    violations
        .iter()
        .cloned()
        .map(|mut violation| {
            if violation.path == member {
                violation.path = stated.to_string();
            }
            violation
        })
        .collect()
}

tokio::task_local! {
    /// How a modelled-constraint refusal of the operation the current request is being served
    /// as is worded ([`RefusalWording`]), set by [`OperationScopedRefusal::run`] around that
    /// operation's whole run and read back by [`EmulatedService::override_refusal`], which the
    /// framework hands no request.
    ///
    /// A wording whose code is `None` means the operation declares no refusal error; absent
    /// altogether means the refusal happened outside an operation's run (an
    /// authentication refusal, which the framework words), and both leave the framework's
    /// wording in place.
    static SERVED_REFUSAL_WORDING: RefusalWording;
}

/// How the operation this task is serving words a refusal, if one is being served.
fn served_refusal_wording() -> Option<RefusalWording> {
    SERVED_REFUSAL_WORDING.try_with(|wording| *wording).ok()
}

/// The whole message a modelled-constraint refusal of the served operation states: the
/// sentence the operation words that violation class with where it words one
/// ([`BLANK_RESOURCE_ID_MESSAGE`], [`query_id_length_message`],
/// [`preflighted_arn_message`]), and
/// otherwise the envelope of
/// clauses, stated at the positions that operation names ([`restated_at`]).
///
/// `None` declines the refusal and keeps the framework's wording — see [`requirement`].
fn served_refusal_message(wording: &RefusalWording, violations: &[Violation]) -> Option<String> {
    if let Some(member) = wording.addressed_resource_member {
        if violations
            .iter()
            .any(|violation| is_blank_identifier(violation, member))
        {
            return Some(BLANK_RESOURCE_ID_MESSAGE.to_string());
        }
    }
    if let Some(message) = preflighted_arn_message(violations) {
        return Some(message.to_string());
    }
    if wording.words_query_id_bound && violations.iter().any(is_query_id_length_breach) {
        return Some(query_id_length_message());
    }
    let stated = StatedClauses::of(wording.input_schema);
    match wording.stated_member_name {
        Some((member, stated_as)) => {
            constraint_envelope_stating(&restated_at(violations, member, stated_as), &stated)
        }
        None => constraint_envelope_stating(violations, &stated),
    }
}

/// The member the generic resource-tagging surface carries the ARN of the resource it is
/// about on, as a violation's path spells it. Source: the model — `resourceArn` of
/// `ListTagsForResource`, `TagResource` and `UntagResource`, the three operations that reach
/// `AmazonResourceName`.
const TAGGING_RESOURCE_ARN_MEMBER: &str = "resourceArn";

/// The whole message the resource-tagging surface refuses an ARN it will not take with: fixed
/// text naming the member, with nothing of the value in it.
///
/// That surface reads the member as an ARN before it reports a modelled constraint, so a value
/// it cannot read as one — longer than any ARN it takes, or carrying a character no ARN holds
/// — is refused as the ARN it is not, rather than with the clause naming the bound or the
/// character class, and as a request-validation failure of the surface rather than parameters
/// of an operation, which is the code it answers ([`VALIDATION_EXCEPTION`]).
///
/// A member holding NO characters is not one of them: there is no ARN there to read, so the
/// surface reports the empty value as the modelled minimum it failed, under the operation's own
/// code — which is what the recorded refusal of a blank `resourceArn` states.
///
/// `pub(crate)` for that surface's HANDLERS, which answer the same sentence for a value the
/// modelled walk admits and they cannot read as an ARN either
/// ([`crate::ops::list_tags_for_resource`]).
pub(crate) const INVALID_RESOURCE_ARN_MESSAGE: &str = "Invalid resourceArn";

/// The refusal the resource-tagging surface states for an ARN it will not take, or `None`
/// when no violation is about that member or the only one is its empty value.
fn tagging_resource_arn_refusal(violations: &[Violation]) -> Option<Refused> {
    violations
        .iter()
        .any(|violation| {
            violation.path == TAGGING_RESOURCE_ARN_MEMBER && !is_blank_value(violation)
        })
        .then(|| Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: INVALID_RESOURCE_ARN_MESSAGE.to_string(),
        })
}

/// Whether `violation` is a member holding NO characters at all: the `@length` minimum of one
/// character, which only an empty value fails.
fn is_blank_value(violation: &Violation) -> bool {
    matches!(violation.kind, ViolationKind::MinLength(min) if min == BLANK_VALUE_MIN_CHARS)
}

/// The members an operation reads AS AN ARN, by the name a violation's path spells them.
///
/// `anomalyDetectorArn` — the ARN of the anomaly detector the detector operations address —
/// and `filterLogGroupArn` — the ARN of the log group the detector enumeration filters by.
/// Keyed on the member, so the reading holds wherever that member is carried: the value is
/// parsed as an ARN by the operation itself ([`crate::state::is_arn`]), which is why a value
/// whose LENGTH is no ARN's is refused as the ARN it is not rather than reported against the
/// modelled bound it failed ([`preflighted_arn_message`]).
const PREFLIGHTED_ARN_MEMBERS: &[&str] = &["anomalyDetectorArn", "filterLogGroupArn"];

/// The sentence an operation states for a member it reads as an ARN whose LENGTH is not an
/// ARN's, or `None` for a violation of another class, which keeps its clause.
///
/// A value holding NO characters holds no ARN, and one holding more characters than any ARN
/// the member takes is no ARN either, so what refuses both is the operation's own ARN parse —
/// with the sentence this service states for a member it cannot read as an ARN
/// ([`crate::state::INVALID_ARN_MESSAGE`]) — before either modelled bound has anything to
/// report. It is the reading the delivery surface applies to a blank identifier
/// ([`BLANK_RESOURCE_ID_MESSAGE`]) and the tagging surface to a `resourceArn` it will not take
/// ([`INVALID_RESOURCE_ARN_MESSAGE`]), worded as these members' own surfaces word it.
///
/// The CHARACTER CLASS is a different matter: that is what the service checks of the value's
/// own text, and a value outside it is reported as the class it failed — the clause the
/// modelled walk states.
fn preflighted_arn_message(violations: &[Violation]) -> Option<&'static str> {
    violations
        .iter()
        .any(|violation| {
            PREFLIGHTED_ARN_MEMBERS.contains(&violation.path.as_str())
                && matches!(
                    violation.kind,
                    ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
                )
        })
        .then_some(crate::state::INVALID_ARN_MESSAGE)
}

/// The member a read names the log groups it reports on by, as a violation's path spells it.
/// Source: the model — `logGroupIdentifiers` of the field-index reads.
const LOG_GROUP_IDENTIFIERS_MEMBER: &str = "logGroupIdentifiers";

/// The whole message a read that requires the log groups it reports on to be named refuses a
/// request naming none with ([`IDENTIFIERS_REQUIRED_OPERATIONS`]): fixed text stating what the
/// request has to carry, with nothing of the request in it.
const LOG_GROUP_IDENTIFIERS_REQUIRED_MESSAGE: &str = "LogGroupIdentifier(s) must be provided.";

/// The refusal such a read states for a request whose identifier list holds NONE, or `None`
/// for a violation of another class, which keeps its clause.
fn required_identifiers_refusal(violations: &[Violation]) -> Option<Refused> {
    violations
        .iter()
        .any(|violation| {
            violation.path == LOG_GROUP_IDENTIFIERS_MEMBER && is_blank_value(violation)
        })
        .then(|| Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: LOG_GROUP_IDENTIFIERS_REQUIRED_MESSAGE.to_string(),
        })
}

/// The member an operation names a log group by name or ARN on, as a violation's path spells
/// it.
const LOG_GROUP_IDENTIFIER_MEMBER: &str = "logGroupIdentifier";

/// The `@length` maximum the model declares on `LogGroupIdentifier` (1..2048): the characters
/// a name-or-ARN identifier may be long.
const MAX_LOG_GROUP_IDENTIFIER_CHARS: i64 = 2048;

/// What an identifier read as an ARN opens with, which is how the pre-flight tells one from a
/// log group NAME: a log group name's own character class admits no colon, so a value opening
/// this way was never a name.
///
/// `pub(crate)` for the operation that pre-flights the identifier in its HANDLER as well, for
/// a value the modelled walk admits ([`crate::ops::delete_data_protection_policy`]).
pub(crate) const ARN_PREFIX: &str = "arn:";

/// The whole message a pre-flighting operation refuses an identifier it read as an ARN and
/// could not parse with: fixed text for the class, carrying nothing of the value.
const UNPARSABLE_ARN_MESSAGE: &str = "Could not parse value as a valid ARN.";

/// The refusal an operation that PRE-FLIGHTS its `logGroupIdentifier`
/// ([`IDENTIFIER_PREFLIGHT_OPERATIONS`]) states for one it will not read, or `None` for a
/// violation of another class, which keeps the clause.
///
/// Such an operation reads the member as a log group name or an ARN before the modelled walk
/// is reported, so an identifier LONGER than the member admits is refused as whichever of the
/// two it was read as: an ARN that could not be parsed, or a NAME past the 512 characters a
/// log group name may have, which is the bound the service holds both log names to
/// ([`log_name_length_message`]). Neither sentence names the member or the modelled
/// 2048-character bound, because neither is what was checked.
fn preflighted_identifier_refusal(violations: &[Violation]) -> Option<Refused> {
    violations.iter().find_map(|violation| {
        if violation.path != LOG_GROUP_IDENTIFIER_MEMBER {
            return None;
        }
        let ViolationKind::MaxLength(max) = violation.kind else {
            return None;
        };
        if max != MAX_LOG_GROUP_IDENTIFIER_CHARS {
            return None;
        }
        let read_as_an_arn = violation
            .value
            .as_deref()
            .is_some_and(|value| value.starts_with(ARN_PREFIX));
        Some(if read_as_an_arn {
            Refused {
                code: VALIDATION_EXCEPTION.to_string(),
                message: UNPARSABLE_ARN_MESSAGE.to_string(),
            }
        } else {
            Refused {
                code: INVALID_PARAMETER_EXCEPTION.to_string(),
                message: log_name_length_message(),
            }
        })
    })
}

/// The whole message an operation that addresses a log group by a name-or-ARN identifier
/// refuses a BLANK one with: fixed text naming the log group such a value identifies none of,
/// carrying neither the member it arrived on nor the modelled minimum the empty value failed.
///
/// A blank identifier is no name and no ARN, so the surface that reads it as one of the two
/// states that there is no log group there — the reading the delivery surface applies to a
/// blank identifier ([`BLANK_RESOURCE_ID_MESSAGE`]) and the detector operations to an ARN
/// whose length is no ARN's ([`preflighted_arn_message`]). It is a request-validation failure
/// of that surface, which is the code it carries ([`VALIDATION_EXCEPTION`]) rather than the
/// operation's own parameter error — as the recorded refusal of an index-policy delete whose
/// `logGroupIdentifier` holds no characters states, in place of the modelled minimum that
/// value failed.
const BLANK_LOG_GROUP_IDENTIFIER_MESSAGE: &str = "LogGroup cannot be empty.";

/// The refusal for a BLANK `logGroupIdentifier`, or `None` for a violation of another class,
/// which keeps its clause.
fn blank_log_group_identifier_refusal(violations: &[Violation]) -> Option<Refused> {
    violations
        .iter()
        .any(|violation| {
            violation.path == LOG_GROUP_IDENTIFIER_MEMBER && is_blank_value(violation)
        })
        .then(|| Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: BLANK_LOG_GROUP_IDENTIFIER_MESSAGE.to_string(),
        })
}

/// The code a pre-flighting operation answers the CLAUSE of an identifier violation under,
/// where that is not the code it states for a parameter of its own: the character class of a
/// name-or-ARN identifier is read by the surface, so a value outside it is that surface's
/// request-validation failure ([`VALIDATION_EXCEPTION`]) rather than a parameter the
/// operation rejected.
fn preflighted_identifier_code(
    wording: &RefusalWording,
    violations: &[Violation],
) -> Option<&'static str> {
    (wording.preflights_log_group_identifier
        && violations.iter().any(|violation| {
            violation.path == LOG_GROUP_IDENTIFIER_MEMBER
                && matches!(violation.kind, ViolationKind::Pattern(_))
        }))
    .then_some(VALIDATION_EXCEPTION)
}

/// The whole refusal the served operation answers for `violations`: the code and the message,
/// chosen together because every class a SURFACE words carries both halves of its own
/// ([`tagging_resource_arn_refusal`], [`required_identifiers_refusal`],
/// [`blank_log_group_identifier_refusal`], [`preflighted_identifier_refusal`]).
///
/// `None` declines the refusal and keeps the framework's wording — see [`requirement`].
fn served_refusal(wording: &RefusalWording, violations: &[Violation]) -> Option<Refused> {
    if wording.preflights_resource_arn {
        if let Some(refused) = tagging_resource_arn_refusal(violations) {
            return Some(refused);
        }
    }
    if wording.requires_log_group_identifiers {
        if let Some(refused) = required_identifiers_refusal(violations) {
            return Some(refused);
        }
    }
    if let Some(refused) = blank_log_group_identifier_refusal(violations) {
        return Some(refused);
    }
    if wording.preflights_log_group_identifier {
        if let Some(refused) = preflighted_identifier_refusal(violations) {
            return Some(refused);
        }
    }
    let message = served_refusal_message(wording, violations)?;
    let code = preflighted_identifier_code(wording, violations).or(wording.code)?;
    Some(Refused {
        code: code.to_string(),
        message,
    })
}

/// Serves a request as the operation the generated routing table names, with that
/// operation's refusal wording ([`refusal_wording`]) in scope for the whole run.
///
/// It adds nothing else: the request, the service and the context are handed to the
/// modelled operation unchanged, so deserialization, validation, the handler and the
/// response are the framework's and the operation's own. The routing table holds only
/// generated operations, so the inner lookup can never resolve back to this type.
struct OperationScopedRefusal;

impl ErasedOperation for OperationScopedRefusal {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            // `override_operation` returns this type only for a request the routing table
            // can serve, so the two lookups below resolve; a request that cannot be routed
            // keeps the framework's routing-error answer either way.
            let routed = svc
                .definition()
                .protocol()
                .routing_key(req)
                .ok()
                .and_then(|key| Some((key, svc.definition().routing_table().get(key)?)));
            let Some((operation, op)) = routed else {
                return svc.definition().routing_error_response(req);
            };
            SERVED_REFUSAL_WORDING
                .scope(refusal_wording(operation), op.run(svc, req, ctx))
                .await
        })
    }
}

/// How CloudWatch Logs names the subject of a constraint clause: the POSITION in the input
/// that failed, and never the value sitting there — nor, for a member the request did not
/// carry at all, the framework's `null` (see "How this service words a refusal").
///
/// A caller's own data — a delivery id, a delivery-source name, an integration-source
/// identifier, a page size — is not reflected back into an error body a client may log or
/// match on.
const SUBJECT: &str = "Value at";

/// The requirement one violation states: the modeled constraint the value failed.
///
/// Read off the violation's structural [`ViolationKind`] — the bound, the pattern, the
/// value set the MODEL declares — so a clause states the constraint rather than anything
/// about the request beyond which member it names.
///
/// THE PATTERN RENDERING RULE, stated once for the whole service (the handler-side
/// refusal in `crate::state` words its clause through [`one_violation_message`], so both
/// refusal paths read alike): a `@pattern` is stated as AWS PUBLISHES the expression for
/// that shape — the expression its own request validator holds, which is the model's trait
/// string without the anchors that validator does not state ([`PUBLISHED_PATTERNS`]: the
/// trailing `$` for every shape named there, and the leading `^` for all but one of them).
/// The anchoring is
/// a property of the SHAPE rather than of a member or an operation, and the recorded
/// refusals of this service differ on it — the three recorded `DeliveryId` refusals print
/// the model's `^[0-9A-Za-z]+$` anchored, while the recorded `DeliverySourceName` one prints
/// the model's `^[\w-]*$` as `[\w-]*` and the recorded `logGroupName` ones print the model's
/// `^[\.\-_/#A-Za-z0-9]+$` as `[\.\-_/#A-Za-z0-9]+` — so the shapes whose published form
/// differs from the model's are named in that table and every other shape's expression is
/// rendered as the model spells it.
///
/// Where the model's expression does not identify ONE shape, because two shapes of this
/// model declare it and publish different forms, the expression is looked up by the MEMBER
/// the violation was reported at ([`requirement_at`],
/// [`published_member_classes::published_pattern_at`]) — and for such a member the published
/// expression is also the one the service ADMITS, which the member's own handler applies.
///
/// THE ENUM VALUE SET RULE: an enum's admissible set is listed as the set and order AWS
/// publishes for that enum where it publishes one ([`PUBLISHED_ENUM_SETS`]), and otherwise
/// in the order the validator's own hash table holds the values in rather than in the
/// model's declaration order ([`enum_value_set`], which states the derivation). Both halves
/// are keyed on the enum's own
/// values rather than on the member or the operation carrying it, so they hold for every
/// enum this service declares rather than for the ones the recordings happen to cover
/// ([`enum_value_set`]).
///
/// Returns `None` for a violation class this service has no wording for, which lets
/// [`constraint_envelope`] decline the whole refusal and keep the framework's wording
/// rather than invent a sentence for it ([`ViolationKind`] is `#[non_exhaustive]`, so a
/// class can be added upstream).
fn requirement(kind: &ViolationKind) -> Option<String> {
    Some(match kind {
        ViolationKind::MissingRequiredMember => "Member must not be null".to_string(),
        ViolationKind::MinLength(min) => {
            format!("Member must have length greater than or equal to {min}")
        }
        ViolationKind::MaxLength(max) => {
            format!("Member must have length less than or equal to {max}")
        }
        ViolationKind::MinValue(min) => {
            format!("Member must have value greater than or equal to {min}")
        }
        ViolationKind::MaxValue(max) => {
            format!("Member must have value less than or equal to {max}")
        }
        ViolationKind::Pattern(pattern) => pattern_requirement(published_pattern(pattern)),
        // A "value set" is just that: the requirement is WHICH values are admissible,
        // stated as the one set and order this service states that enum's values in (the
        // enum value set rule above).
        ViolationKind::EnumValue(allowed) => {
            enum_value_set_requirement(allowed.iter().map(String::as_str))
        }
        ViolationKind::UniqueItems => "Member must have unique values".to_string(),
        _ => return None,
    })
}

/// The requirement a value outside a `@pattern` failed, around the expression `expression`:
/// the ONE place that sentence is spelled, so a clause the boundary walk's refusal carries and
/// one a HANDLER words for a member that walk no longer judges
/// ([`published_member_classes`]) state it alike.
pub(crate) fn pattern_requirement(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement one violation reported AT `member` states: [`requirement`]'s sentence, with
/// a `@pattern` stated as the shape THAT MEMBER targets publishes it.
///
/// The model's expression alone does not always identify the shape a violation is about — two
/// shapes of this model can declare the one expression and publish different ones — so a
/// member whose shape is not identified by it is looked up by the member
/// ([`published_member_classes::published_pattern_at`]) before the shape-keyed table is read.
fn requirement_at(member: &str, kind: &ViolationKind) -> Option<String> {
    match kind {
        ViolationKind::Pattern(pattern) => Some(pattern_requirement(
            published_member_classes::published_pattern_at(member, pattern)
                .unwrap_or_else(|| published_pattern(pattern)),
        )),
        _ => requirement(kind),
    }
}

/// The shapes whose PUBLISHED `@pattern` expression is not the trait string the model
/// carries: one entry per shape, as `(the model's expression, the expression AWS states)`.
///
/// AWS states the expression its own request validator holds, which for these shapes is the
/// model's expression without the anchors that validator does not state — the trailing `$`
/// for every entry, and the leading `^` for all but `QueryParameterName`, whose recorded
/// refusal keeps it. The recorded
/// `DeliverySourceName` refusal states `[\w-]*` for the model's `^[\w-]*$`. The entry is
/// keyed on the model's expression rather than on a member or an operation, so it holds for
/// every member of every operation that targets the shape (`DeliverySourceName` is reached by
/// `name` of the four delivery-source operations and by `deliverySourceName` of
/// `CreateDelivery`), and a shape not named here is stated as the model spells it — which is
/// what the recorded `DeliveryId` refusals show for `^[0-9A-Za-z]+$`. A shape whose
/// expression ANOTHER shape of this model declares too cannot be keyed this way and is keyed
/// on the member instead ([`published_member_classes`]).
///
/// Each entry's published form is the declared one without those anchors, which
/// `a_published_pattern_drops_the_anchors_aws_does_not_state` pins.
const PUBLISHED_PATTERNS: &[(&str, &str)] = &[
    // `DeliverySourceName` (`@length` 1..60, `@pattern ^[\w-]*$`).
    (r"^[\w-]*$", r"[\w-]*"),
    // `LogGroupName` (`@length` 1..512, `@pattern ^[\.\-_/#A-Za-z0-9]+$`), reached by the
    // `logGroupName` member of every operation that names a log group by name. AWS publishes
    // this shape's expression UNANCHORED, which the model's own documentation of a log group
    // name states ("Pattern: [\.\-_/#A-Za-z0-9]+", in the `logGroupIdentifier` docs of
    // `PutLogGroupDeletionProtection` and `PutBearerTokenAuthentication`).
    (r"^[\.\-_/#A-Za-z0-9]+$", r"[\.\-_/#A-Za-z0-9]+"),
    // `LogStreamName` (`@length` 1..512, `@pattern ^[^:*]*$`), reached by the
    // `logStreamName` member of every operation that names a log stream, by the
    // `logStreamNamePrefix` of the reads and the export, and by the `logStreamNames` list of
    // the filtering reads. Published UNANCHORED like the log group name it sits beside.
    (r"^[^:*]*$", r"[^:*]*"),
    // `LogGroupIdentifier` (`@length` 1..2048, `@pattern ^[\w#+=/:,.@-]*$`), reached by the
    // `logGroupIdentifier` member of every operation that names a log group by name or ARN,
    // and by the ARN shapes the model gives the same expression (`LogGroupArn`,
    // `AnomalyDetectorArn`). Published UNANCHORED, as the recorded `logGroupIdentifier`
    // refusal states it — the same way the log group name beside it is published.
    (r"^[\w#+=/:,.@-]*$", r"[\w#+=/:,.@-]*"),
    // `LogType` (`@length` 1..255, `@pattern ^[\w]*$`), reached by the `logType` member of
    // the delivery-source put and by the `logTypes` list of the configuration-template
    // listing. Published UNANCHORED, as the recorded refusal of a configuration-template
    // listing states it inside the constraint set of that list's elements.
    (r"^[\w]*$", r"[\w]*"),
    // `MetricName` and `MetricNamespace` (`@length` 0..255, `@pattern ^[^:*$]*$` on each),
    // reached by the `metricName` and `metricNamespace` members of the metric-filter reads.
    // Published UNANCHORED, as the recorded `metricName` refusal states it.
    (r"^[^:*$]*$", r"[^:*$]*"),
    // `Service` (`@length` 1..255, `@pattern ^[\w_-]*$`), reached by the `service` member of
    // `DescribeConfigurationTemplates`. Published UNANCHORED, as that member's recorded
    // refusal states it.
    (r"^[\w_-]*$", r"[\w_-]*"),
    // `ResourceType` (`@length` 1..255, `@pattern ^[\w-_]*$`), reached by the `resourceTypes`
    // list of the same configuration-template read, whose recorded refusal states this
    // expression UNANCHORED as the `service` beside it does.
    (r"^[\w-_]*$", r"[\w-_]*"),
    // `ClientToken` (`@length` 36..128, `@pattern ^\S{36,128}$`), reached by the
    // `clientToken` of the query-definition put. Published UNANCHORED, as its recorded
    // refusal states it.
    (r"^\S{36,128}$", r"\S{36,128}"),
    // `ImportId` (`@length` 1..256, `@pattern ^[\-a-zA-Z0-9]+$`), reached by the `importId`
    // member of the import-task cancel and of the import-task and batch reads. Published
    // UNANCHORED, as the recorded `importId` refusal of a cancel states it.
    (r"^[\-a-zA-Z0-9]+$", r"[\-a-zA-Z0-9]+"),
    // `ResourceIdentifier` (`@length` 1..2048, `@pattern ^[\w#+=/:,.@\-\*]*$` as this crate
    // declares it — the live class admits `#`, which the snapshot's does not, see
    // `smithy-model/LOCAL-ADDITIONS.md`), reached by the `resourceIdentifier` member of the
    // KMS-key associate and disassociate. Published UNANCHORED, as the recorded
    // `resourceIdentifier` refusal states it.
    (r"^[\w#+=/:,.@\-\*]*$", r"[\w#+=/:,.@\-\*]*"),
    // `QueryParameterName` (`@length` 1..128, `@pattern ^[a-zA-Z_][a-zA-Z0-9_]*$`), reached by
    // the `name` of each parameter of the query-definition put. The one shape of this service
    // whose published form keeps the trait's LEADING anchor and drops only the trailing one,
    // as the recorded `parameters.1.member.name` refusal states it — which is why the rule is
    // "the anchors AWS does not state" rather than "both anchors".
    (r"^[a-zA-Z_][a-zA-Z0-9_]*$", r"^[a-zA-Z_][a-zA-Z0-9_]*"),
];

/// The expression this service states for the `@pattern` the model spells `pattern`: the
/// published form where AWS publishes another one ([`PUBLISHED_PATTERNS`]), and otherwise the
/// model's own expression.
fn published_pattern(pattern: &str) -> &str {
    PUBLISHED_PATTERNS
        .iter()
        .find(|(declared, _published)| *declared == pattern)
        .map_or(pattern, |(_declared, published)| *published)
}

/// The admissible set this service STATES for an enum — and ADMITS for it — for every enum
/// AWS publishes a set of its own for: one that is not the ascending order of the model's
/// values, which is [`enum_value_set`]'s default.
///
/// One entry per enum, as `(the values the model declares for it, the set AWS publishes, in
/// AWS's own order)`. The KEY is the model's value set, taken from the generated
/// `crate::ops::types::<ENUM>_VALUES` constant rather than written out, so an entry holds
/// for every member of every operation that targets the enum and nothing here can drift
/// from the model. For most entries the published list is that set reordered.
///
/// For FOUR enums it is not the same membership, because the model this crate is generated
/// from is a snapshot and the live service's validator has moved past it: `IntegrationStatus`
/// and `ScheduleType` accept values the snapshot does not declare (and the first accepts
/// neither of two the snapshot does), while `EvaluationFrequency` and `QueryStatus` accept
/// fewer than they declare. The published list is what the service ADMITS as well as what it
/// states, so a member targeting one of those four is judged against this table by its own
/// handler ([`outside_published_enum_set`]) rather than against the snapshot at the boundary —
/// `a_published_set_is_the_set_the_service_accepts` pins every half.
///
/// The published order is not derivable from the model: it is the order each enum's own
/// validator states its values in, which for most of these is neither the declaration
/// order nor the sorted one, so it is a per-enum fact this table carries.
const PUBLISHED_ENUM_SETS: &[(&[&str], &[&str])] = &[
    // The grouping a subscription filter delivers log data under
    // (`smithy_query(query="shape", shape="Distribution")`), published with the random
    // grouping first: the model's declaration and the documentation of the enum itself —
    // "which can be either random or grouped by log stream" — state the values in that
    // order.
    (crate::ops::types::DISTRIBUTION_VALUES, &["Random", "ByLogStream"]),
    // How a log-stream listing is ordered (`smithy_query(query="shape", shape="OrderBy")`),
    // published with the stream-name value first: the model's declaration and the
    // documentation of `DescribeLogStreams$orderBy` — "If the value is LogStreamName, the
    // results are ordered by log stream name. If the value is LastEventTime, …" — state the
    // values in that order.
    (crate::ops::types::ORDER_BY_VALUES, &["LogStreamName", "LastEventTime"]),
    // The status of an export task (`smithy_query(query="shape",
    // shape="ExportTaskStatusCode")`), reached by `DescribeExportTasks$statusCode`.
    (
        crate::ops::types::EXPORT_TASK_STATUS_CODE_VALUES,
        &[
            "PENDING_CANCEL",
            "COMPLETED",
            "CANCELLED",
            "PENDING",
            "FAILED",
            "RUNNING",
        ],
    ),
    // The class a log group belongs to (`smithy_query(query="shape",
    // shape="LogGroupClass")`), reached by `logGroupClass` of the create and of the
    // log-group listings.
    (
        crate::ops::types::LOG_GROUP_CLASS_VALUES,
        &["ESSENTIALS", "INFREQUENT_ACCESS", "DELIVERY", "STANDARD"],
    ),
    // Whether a scheduled query runs (`smithy_query(query="shape",
    // shape="ScheduledQueryState")`), reached by `state` of the scheduled-query create and
    // update.
    (
        crate::ops::types::SCHEDULED_QUERY_STATE_VALUES,
        &["ENABLED", "DISABLED"],
    ),
    // The format delivered logs are written in (`smithy_query(query="shape",
    // shape="OutputFormat")`), reached by `outputFormat` of the delivery-destination put and
    // of the delivery configuration update.
    (
        crate::ops::types::OUTPUT_FORMAT_VALUES,
        &["w3c", "raw", "json", "plain", "parquet"],
    ),
    // Whether an anomaly is suppressed (`smithy_query(query="shape",
    // shape="SuppressionState")`), reached by `ListAnomalies$suppressionState`.
    (
        crate::ops::types::SUPPRESSION_STATE_VALUES,
        &["UNSUPPRESSED", "SUPPRESSED"],
    ),
    // The OCSF schema version a parsing processor targets (`smithy_query(query="shape",
    // shape="OCSFVersion")`), reached by the `parseToOCSF` processor of the transformer put
    // and test.
    (crate::ops::types::O_C_S_F_VERSION_VALUES, &["V1.5", "V1.1"]),
    // How a field index came about (`smithy_query(query="shape", shape="IndexCategory")`),
    // reached by `DescribeFieldIndexes$indexCategories`.
    (
        crate::ops::types::INDEX_CATEGORY_VALUES,
        &["DEFAULT", "INACTIVE", "AUTO", "CUSTOM"],
    ),
    // How one run of a scheduled query ended (`smithy_query(query="shape",
    // shape="ExecutionStatus")`), reached by `GetScheduledQueryHistory$executionStatuses`.
    (
        crate::ops::types::EXECUTION_STATUS_VALUES,
        &["Timeout", "InvalidQuery", "Complete", "Failed", "Running"],
    ),
    // How an import or one of its batches ended (`smithy_query(query="shape",
    // shape="ImportStatus")`), reached by `DescribeImportTaskBatches$batchImportStatus`.
    (
        crate::ops::types::IMPORT_STATUS_VALUES,
        &["IN_PROGRESS", "COMPLETED", "CANCELLED", "FAILED"],
    ),
    // How often an anomaly detector runs (`smithy_query(query="shape",
    // shape="EvaluationFrequency")`), reached by `evaluationFrequency` of the
    // anomaly-detector create and update. The published set is NARROWER than the model's
    // declaration: AWS states five frequencies and accepts no other, while the snapshot
    // still declares the one-minute value, so a create or update naming it is refused
    // (`crate::ops::create_log_anomaly_detector`, `crate::ops::update_log_anomaly_detector`).
    (
        crate::ops::types::EVALUATION_FREQUENCY_VALUES,
        &["FIVE_MIN", "FIFTEEN_MIN", "TEN_MIN", "THIRTY_MIN", "ONE_HOUR"],
    ),
    // The status of an integration with another service (`smithy_query(query="shape",
    // shape="IntegrationStatus")`), reached by `ListIntegrations$integrationStatus`. The
    // published set holds the two statuses a failed or rolled-back setup leaves an
    // integration in, which the snapshot does not declare, and holds neither the snapshot's
    // `FAILED`: so the listing admits a filter on `CREATE_FAILED` or `ROLLBACK` and refuses
    // one on `FAILED` (`crate::ops::list_integrations`).
    (
        crate::ops::types::INTEGRATION_STATUS_VALUES,
        &["CREATE_FAILED", "ROLLBACK", "ACTIVE", "PROVISIONING"],
    ),
    // How a scheduled query is scheduled (`smithy_query(query="shape",
    // shape="ScheduleType")`), reached by `ListScheduledQueries$scheduleType`. The published
    // set holds a third schedule type the snapshot does not declare, so the listing admits a
    // filter on `SCHEDULED` as well (`crate::ops::list_scheduled_queries`).
    (
        crate::ops::types::SCHEDULE_TYPE_VALUES,
        &["SCHEDULED", "AWS_MANAGED", "CUSTOMER_MANAGED"],
    ),
    // The status of one query (`smithy_query(query="shape", shape="QueryStatus")`), reached by
    // `DescribeQueries$status`. The published set is NARROWER than the model's declaration:
    // the snapshot declares an `Unknown` status, which is a status a query can be REPORTED in
    // rather than one the read admits as a filter, so a describe filtering on it is refused
    // (`crate::ops::describe_queries`).
    (
        crate::ops::types::QUERY_STATUS_VALUES,
        &[
            "Timeout",
            "Scheduled",
            "Cancelled",
            "Complete",
            "Failed",
            "Running",
        ],
    ),
];

/// The set this service states for the admissible values `allowed`, or `None` when AWS
/// publishes nothing of its own for that enum and the hashed order of the values stands.
///
/// The match is on membership and size, never on position, so a model that reordered its
/// own declaration of the same enum would still be stated in the published order. An entry
/// is found by EITHER side of it — the model's set or the published one — so an enum whose
/// published set drops a declared value is still stated the same way once the values that
/// reach the renderer are the published ones.
fn published_enum_order<'a>(
    allowed: impl IntoIterator<Item = &'a str>,
) -> Option<&'static [&'static str]> {
    let allowed: Vec<&str> = allowed.into_iter().collect();
    let same_set = |values: &[&str]| {
        values.len() == allowed.len() && values.iter().all(|value| allowed.contains(value))
    };
    PUBLISHED_ENUM_SETS
        .iter()
        .find(|(declared, published)| same_set(declared) || same_set(published))
        .map(|(_declared, published)| *published)
}

/// An enum's admissible values as this service states them: the set and order AWS publishes
/// for that enum ([`published_enum_order`]), and otherwise the order the front door in front
/// of this service lists an enumerated type's values in.
///
/// That order is the iteration order of the HASH TABLE the validator holds the admissible
/// values in, derived from the values themselves by the shared
/// `service_common::validation_message::enum_value_bucket` — the bucket each value hashes
/// into, and within one bucket the reverse of the order the values reached the clause in, the
/// chain being read from the head each value was pushed onto. It is a property of the enum
/// rather than of a member or an operation, and it is the order every set
/// [`PUBLISHED_ENUM_SETS`] carries is in as well
/// (`a_published_enum_set_is_listed_in_the_hashed_order`), so a type the table names nothing
/// of is stated the same way the recorded ones are rather than in an ascending order no
/// validator states.
///
/// Shared with the handler-side refusals in `crate::state`, which list a policy-document
/// attribute's admissible values in a sentence of their own, so one enum reads the same
/// way whichever refusal states it.
pub(crate) fn enum_value_set<'a>(declared: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let values: Vec<&str> = declared.into_iter().collect();
    if let Some(published) = published_enum_order(values.iter().copied()) {
        return published.to_vec();
    }
    // The declared order REVERSED first, so the stable sort below leaves two values that share
    // a bucket in that reverse order.
    let mut stated: Vec<&str> = values.into_iter().rev().collect();
    stated.sort_by_key(|value| ::service_common::validation_message::enum_value_bucket(value));
    stated
}

/// The requirement a value outside an enumerated member's admissible set failed: WHICH
/// values are admissible, stated as the one set and order this service lists that enum's
/// values in ([`enum_value_set`]).
///
/// The one place this service words that requirement, so the clause the BOUNDARY walk's
/// refusal carries ([`requirement`]) and the one a HANDLER words for a member that walk no
/// longer judges ([`outside_published_enum_set`]) state the same sentence.
pub(crate) fn enum_value_set_requirement<'a>(
    declared: impl IntoIterator<Item = &'a str>,
) -> String {
    format!(
        "Member must satisfy enum value set: [{}]",
        enum_value_set(declared).join(", ")
    )
}

/// The whole refusal message for the `value` a request carried at `member`, when the set
/// this service publishes for the enum that member targets does not hold it — and `None`
/// for a value it holds, which is a value the service ADMITS.
///
/// `declared` is that enum's generated value set (`crate::ops::types::<ENUM>_VALUES`), which
/// is the key [`PUBLISHED_ENUM_SETS`] is read by, so the values admitted here are exactly the
/// values the refusal lists. A handler calls this for a member whose published set is not the
/// snapshot's membership (the member carries `skip_validation`, so the boundary walk judges it
/// by nothing): the message is built from the same requirement, clause and envelope a refusal
/// the walk raised carries, so one rejected enumerated value reads alike whichever of the two
/// refused the request.
pub(crate) fn outside_published_enum_set(
    member: &str,
    value: &str,
    declared: &'static [&'static str],
) -> Option<String> {
    if enum_value_set(declared.iter().copied()).contains(&value) {
        return None;
    }
    Some(one_violation_message(
        member,
        &enum_value_set_requirement(declared.iter().copied()),
    ))
}

/// The COLLECTIONS one request submitted, keyed by the member path a clause about one is
/// stated at and rendered as the value AWS quotes there — a list as `[<element>, …]`.
///
/// Built by `service_common::validation::submitted_lists` from the already-deserialized
/// input, which is why only a refusal worded with that input in hand carries one (see
/// [`constraint_envelope_stating`]).
pub(crate) type SubmittedCollections = std::collections::HashMap<String, String>;

/// Render one constraint violation the way this service states it: the input position and
/// the constraint it failed, over the subject the member's own kind earns — the collection
/// it held where `stated` restores it ([`collection_clause_at`]), and otherwise nothing of
/// the value that was rejected ([`clause_at`]).
///
/// A constraint one of a collection's ELEMENTS, or one of a map's VALUES, broke is not a
/// clause about the position the walk reported at all: it is stated at the COLLECTION MEMBER,
/// with the whole set that member's contents have to satisfy ([`element_constraints`], which
/// owns that rule), so those two arms are asked first.
///
/// WHETHER a violation's stored value is the walk's SUMMARY of a collection, and so whether
/// the clause about it states the collection the request carried instead, is the shared
/// restoring rule's decision (`service_common::validation_message::
/// quoting_the_submitted_collection`, the home for it): this service states the clause, not
/// what counts as a restorable collection, so it cannot read that summary differently from
/// any other service. A value the walk WITHHELD — a `@sensitive` collection member's — is
/// restored by nothing and keeps the value-less subject.
fn constraint_clause(violation: &Violation, stated: &StatedClauses<'_>) -> Option<String> {
    // A constraint one ELEMENT of a collection broke is stated ONCE at the collection member,
    // with every requirement the element shape declares nested in it
    // ([`element_constraints`]), rather than at the position the walk found the element at.
    if let Some(collection) = list_of_element(&violation.path) {
        if let Some(requirement) =
            element_constraints::element_set_requirement_at(stated.input_schema, collection)
        {
            return Some(match stated.collection(collection) {
                Some(submitted) => collection_clause_at(collection, submitted, &requirement),
                None => clause_at(collection, &requirement),
            });
        }
    }
    // A constraint one of a MAP's VALUES broke is the same rule over the other collection
    // kind: the walk reports it at the ENTRY, under the key the caller chose, and this
    // service states it at the MAP MEMBER with the value shape's whole set
    // ([`element_constraints::map_of_entry`]).
    if let Some(map) = element_constraints::map_of_entry(stated.input_schema, &violation.path) {
        if let Some(requirement) =
            element_constraints::map_value_set_requirement_at(stated.input_schema, map)
        {
            return Some(clause_at(map, &requirement));
        }
    }
    // A member whose BLANK value this service reports as the null it treats one as
    // ([`BLANK_AS_NULL_MEMBERS`]): the requirement is the absent member's, not the bound the
    // empty value failed.
    if is_blank_stated_as_null(violation) {
        let absent = requirement(&ViolationKind::MissingRequiredMember)?;
        return Some(absent_member_clause(&violation.path, &absent));
    }
    let requirement = requirement_at(&violation.path, &violation.kind)?;
    // The submitted collections are keyed by COLLECTION member paths only — they are built
    // out of the positions a collection's elements were read at — so a scalar member, and a
    // clause stated at one ELEMENT of a collection (`<list>.<position>.member`), are offered
    // no collection at all and keep this service's value-less subject.
    let restored = match stated.collection(&violation.path) {
        Some(collection) => quoting_the_submitted_collection(
            violation.clone(),
            SubmittedEcho::Rendered(collection.clone()),
        ),
        None => violation.clone(),
    };
    Some(match &restored.value {
        Some(collection) if restored.value != violation.value => {
            collection_clause_at(&violation.path, collection, &requirement)
        }
        // The members this service states the REJECTED VALUE at ([`VALUE_STATING_MEMBERS`]),
        // for a value the walk stored in FULL: what it ELIDED past its own echo cap is no
        // value a caller sent (`service_common::validation::named_byte_count` reads that
        // marker), so such a clause keeps the value-less subject rather than stating the
        // elision.
        Some(value)
            if VALUE_STATING_MEMBERS.contains(&violation.path.as_str())
                && ::service_common::validation::named_byte_count(value).is_none() =>
        {
            quoted_clause_at(&violation.path, value, &requirement)
        }
        // The operations that state the value the request submitted at a SCALAR member
        // ([`StatedClauses::quotes_submitted_values`]): the value the walk recorded, which is
        // already held to the framework's own echo ceiling. A collection the walk rendered as
        // its SIZE (`<n> items`) is no value a caller sent, so it is never quoted that way.
        Some(submitted)
            if stated.quotes_submitted_values && submitted_collection(violation).is_none() =>
        {
            quoted_clause_at(&violation.path, submitted, &requirement)
        }
        _ => clause_at(&violation.path, &requirement),
    })
}

/// The members whose clause states the VALUE the request submitted —
/// `Value '<value>' at '<member path>'` — where every other member of the operations that
/// state no value of their own ([`StatedClauses::quoting_submitted_values`]) states the
/// position alone ([`SUBJECT`]).
///
/// `filterLogGroupArn` (`ListLogAnomalyDetectors`' log-group filter, `LogGroupArn`): the
/// recorded refusals of a value outside that member's `@pattern` quote the ARN the request
/// sent, while the recorded refusals of this service's other members — a delivery id, a log
/// group identifier, a log group name, a page size — state no value, which is why this is a
/// per-member fact rather than the subject rule. Keyed on the member, so it holds wherever
/// that member is carried, and stated only for a value the walk stored in full: an ELIDED
/// echo is not the value the caller sent.
const VALUE_STATING_MEMBERS: &[&str] = &["filterLogGroupArn"];

/// The members whose BLANK value this service reports as the NULL it treats one as, rather
/// than as the `@length` minimum the empty value failed.
///
/// `destinationArn` (`PutSubscriptionFilter`'s destination, `DestinationArn` `@length` 1..):
/// a blank value names no destination for the filter to deliver to, and the recorded refusal
/// of a subscription-filter put carrying one states the absent-member sentence
/// (`Value null at 'destinationArn' … Member must not be null`) rather than the bound. It is
/// the same reading the delivery surface applies to a BLANK identifier
/// ([`BLANK_RESOURCE_ID_MESSAGE`]) — a blank value is no value — worded as this member's own
/// surface words it.
const BLANK_AS_NULL_MEMBERS: &[&str] = &["destinationArn"];

/// The `@length` minimum a member holding NO characters at all fails, which is the violation
/// a blank value raises at a member whose minimum is one character.
const BLANK_VALUE_MIN_CHARS: i64 = 1;

/// Whether `violation` is a BLANK value at one of [`BLANK_AS_NULL_MEMBERS`] — the condition
/// those members state the absent-member clause for. A value that is there and outside
/// another constraint keeps its own clause.
fn is_blank_stated_as_null(violation: &Violation) -> bool {
    BLANK_AS_NULL_MEMBERS.contains(&violation.path.as_str())
        && matches!(violation.kind, ViolationKind::MinLength(min) if min == BLANK_VALUE_MIN_CHARS)
        && violation
            .value
            .as_deref()
            .is_some_and(|value| value.is_empty())
}

/// How one refusal's clauses are stated: what of the REQUEST they may quote, and the input
/// shape an element constraint set is read off.
///
/// Every field is a fact about the operation being served, or about what that operation holds
/// when it words the refusal, which is why a clause takes this rather than reading anything
/// global: the refusal seam is handed the violations alone.
#[derive(Clone, Copy, Default)]
pub(crate) struct StatedClauses<'s> {
    /// The served operation's own input shape, which the constraint set of a collection
    /// member's elements is read off ([`element_constraints`]).
    input_schema: Option<&'static Schema>,
    /// The COLLECTIONS the request submitted, where the operation wording the refusal still
    /// holds its input ([`SubmittedCollections`]).
    submitted: Option<&'s SubmittedCollections>,
    /// Whether a clause about a SCALAR member states the value submitted there. The default
    /// is this service's own subject, which states the position alone ([`SUBJECT`]); the
    /// operations whose recorded refusals quote the value opt in
    /// ([`StatedClauses::quoting_submitted_values`]).
    quotes_submitted_values: bool,
}

impl<'s> StatedClauses<'s> {
    /// The clauses of an operation whose input shape is `input_schema`, quoting nothing of
    /// the request.
    pub(crate) fn of(input_schema: Option<&'static Schema>) -> Self {
        Self {
            input_schema,
            submitted: None,
            quotes_submitted_values: false,
        }
    }

    /// The same clauses, with the collections the request submitted in hand.
    pub(crate) fn quoting(self, submitted: &'s SubmittedCollections) -> Self {
        Self {
            submitted: Some(submitted),
            ..self
        }
    }

    /// The same clauses, stating the value the request submitted at a scalar member.
    pub(crate) fn quoting_submitted_values(self) -> Self {
        Self {
            quotes_submitted_values: true,
            ..self
        }
    }

    /// The collection the request submitted at `path`, where one is in hand.
    fn collection(&self, path: &str) -> Option<&String> {
        self.submitted.and_then(|submitted| submitted.get(path))
    }
}

/// The clause a member at `path` is refused with: the position and the requirement, with
/// no value — the one subject form this service states, for a value it rejected and for a
/// member the request never carried alike.
///
/// `pub(crate)` for the refusals a HANDLER words itself: one of them states SEVERAL clauses
/// in one envelope ([`crate::state::config_constraint_envelope`]), so it needs the clause
/// without the envelope that [`one_violation_message`] wraps a single one in.
pub(crate) fn clause_at(path: &str, requirement: &str) -> String {
    format!("{SUBJECT} '{path}' failed to satisfy constraint: {requirement}")
}

/// How this service names the subject of a clause that QUOTES what the request submitted:
/// the value, at the member it was submitted at.
///
/// Two kinds of clause state one. A clause about a COLLECTION member states the collection
/// ITSELF — a list as `[<element>, …]`, the elements in the order the request sent them,
/// rendered by the shared walk that collects them ([`SubmittedCollections`]) — because a
/// collection has no scalar rendering and the framework's validating walk has none of it
/// beyond the element count it checked the `@length` against (`<n> items`,
/// `vendor/smithy-schema-server/src/constraints.rs`), which is no value any caller sent, so
/// the elements it held are the only report a caller gets of what it sent there. And a clause
/// about one of the few SCALAR members this service states the rejected value at
/// ([`VALUE_STATING_MEMBERS`]), or about any scalar member of an operation that states them
/// ([`StatedClauses::quoting_submitted_values`]), states that value. Nothing else of the
/// request is interpolated.
///
/// This is the one subject this service quotes a value in: every other clause states the
/// position alone ([`SUBJECT`]) — a scalar member off those two rules, and a collection the
/// shared rule restores nothing for: one whose elements that walk could not collect in full,
/// one the walk withheld as `@sensitive`, and an empty one, which has no element to state.
fn collection_clause_at(path: &str, collection: &str, requirement: &str) -> String {
    quoted_clause_at(path, collection, requirement)
}

/// The clause a member at `path` is refused with when the value submitted there is STATED:
/// AWS's own subject, `Value '<value>' at '<member path>'`.
///
/// The one place that subject is spelled, so the collection a clause quotes
/// ([`collection_clause_at`]) and the value the operations and members that state one quote
/// ([`StatedClauses::quoting_submitted_values`], [`VALUE_STATING_MEMBERS`]) read alike.
fn quoted_clause_at(path: &str, value: &str, requirement: &str) -> String {
    format!("{COLLECTION_SUBJECT} '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The subject of a clause that quotes the value a member held ([`quoted_clause_at`]).
const COLLECTION_SUBJECT: &str = "Value";

/// How this service names the subject of a clause about a member that carried NO value: the
/// `Value null at '<member path>'` form, which it states for the members whose absence — or
/// whose blank value — is reported as the null it is (see "How this service words a
/// refusal" for the recordings).
const ABSENT_MEMBER_SUBJECT: &str = "Value null at";

/// The clause a member that carried no value is refused with: the position, the `null`
/// subject, and the requirement.
///
/// Stated for the newer S3-table-source surface's data-source type, which the BOUNDARY walk
/// cannot see because the model leaves that member optional, and for a member whose BLANK
/// value this service reports as the null it treats one as ([`BLANK_AS_NULL_MEMBERS`]).
///
/// `pub(crate)` for the same reason [`clause_at`] is: on that surface the handler words the
/// refusal, because the member is modelled optional and the validating walk has nothing to
/// report at it ([`crate::state::missing_data_source_type_message`]).
pub(crate) fn absent_member_clause(path: &str, requirement: &str) -> String {
    format!("{ABSENT_MEMBER_SUBJECT} '{path}' failed to satisfy constraint: {requirement}")
}

/// The envelope one clause is wrapped in.
fn one_error_envelope(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The whole message for ONE refused member, for a violation a HANDLER found itself at a
/// member the framework's validating walk no longer sees (a member carrying
/// `skip_validation`, which `crate::state` judges).
///
/// Built from the same subject, the same envelope and the same pattern rendering as a
/// refusal the framework raised, so one violation reads as one message whichever of the
/// two refused the request, and the submitted value is withheld either way.
pub(crate) fn one_violation_message(member: &str, requirement: &str) -> String {
    one_error_envelope(&clause_at(member, requirement))
}

/// The `@length` maximum the model declares on BOTH `LogGroupName` and `LogStreamName`
/// (1..512 on each): the characters either name may be long.
const MAX_LOG_NAME_CHARS: i64 = 512;

/// The members whose value IS a log group name or a log stream name, by the name a
/// violation's member path carries. Source: the model — `logGroupName` targets
/// `LogGroupName`, and `logStreamName` and the `logStreamNames` list of the filtering reads
/// target `LogStreamName` — as the crate root's `OPERATIONS.md` lists them per operation. A
/// list member's path steps into its element, so the match is on any segment of the path
/// rather than on the whole of it.
///
/// A member carrying a PREFIX of a name is NOT one of them: the service holds the two NAMES
/// to one bound and states a sentence about that pair, while a prefix is a filter held to its
/// own member's modelled bound, which its recorded refusals report with the standard clause
/// — `logGroupNamePrefix` of the log-group reads, `logStreamNamePrefix` of the stream reads
/// and the export, and the `logStreamNamePrefixes` of the live tail.
const LOG_NAME_MEMBERS: &[&str] = &["logGroupName", "logStreamName", "logStreamNames"];

/// The whole message CloudWatch Logs refuses a log group or log stream name longer than the
/// [`MAX_LOG_NAME_CHARS`] both are held to with.
///
/// The service checks the two names against that ONE shared bound itself, before the
/// modelled walk has a member to report, so the refusal states the PAIR and the bound rather
/// than a clause naming the member the name arrived on — which is why this message carries no
/// `N validation error(s) detected` envelope. Only the bound is interpolated, from the
/// model's own maximum; nothing of the submitted name is.
/// `pub(crate)` for the operation that holds a log group NAME to that bound in its HANDLER,
/// for a name the modelled walk admits because the member it arrived on is bounded wider
/// ([`crate::ops::delete_data_protection_policy`]).
pub(crate) fn log_name_length_message() -> String {
    format!(
        "Invalid LogGroup or LogStream, both must have length less than or equal to \
         {MAX_LOG_NAME_CHARS}."
    )
}

/// Whether one violation is a log group or log stream name past the bound both share.
fn is_log_name_length_breach(violation: &Violation) -> bool {
    matches!(violation.kind, ViolationKind::MaxLength(max) if max == MAX_LOG_NAME_CHARS)
        && violation
            .path
            .split('.')
            .any(|segment| LOG_NAME_MEMBERS.contains(&segment))
}

/// The `@length` bounds the model declares on `QueryId` (1..256): the characters a query id
/// may be long, at either end.
const QUERY_ID_MIN_CHARS: i64 = 1;
const QUERY_ID_MAX_CHARS: i64 = 256;

/// The members whose value IS a query id, by the name a violation's member path carries.
/// Source: the model — every input member targeting `QueryId` is spelled `queryId`
/// (`GetQueryResults`, `StopQuery`, `ListLogGroupsForQuery`, `CreateLookupTable`,
/// `UpdateLookupTable`), as the crate root's `OPERATIONS.md` lists them per operation. The
/// match is on any segment of the path, like every other member rule here.
const QUERY_ID_MEMBERS: &[&str] = &["queryId"];

/// The whole message the operations that word a `queryId` outside the length bounds
/// [`QUERY_ID_MIN_CHARS`]..[`QUERY_ID_MAX_CHARS`] with a sentence of their own refuse it with
/// ([`QUERY_ID_SENTENCE_OPERATIONS`]).
///
/// Those operations hold a query id to that ONE bound themselves, so the refusal states the KIND
/// of identifier and the bound rather than a clause naming the member the id arrived on — which
/// is why this message carries no `N validation error(s) detected` envelope, the way the log
/// name bound beside it carries none ([`log_name_length_message`]). One sentence covers both
/// ends of the bound, because a value shorter than the minimum is a BLANK id. Only the bound
/// is interpolated, from the model's own maximum; nothing of the submitted id is.
fn query_id_length_message() -> String {
    format!("Query id is blank or exceeded max length {QUERY_ID_MAX_CHARS}")
}

/// The operations that word a `queryId` outside the model's bounds with the sentence above,
/// rather than with the clause the modelled walk reports.
///
/// WHICH of the two an operation states is a property of the OPERATION and not of the member:
/// the recorded refusals of the query reads that address a RUNNING query by its id state the
/// sentence, while the recorded refusal of the log-group listing OF a query states the modelled
/// clause at `queryId` — so `ListLogGroupsForQuery` is not here, and a `queryId` it refuses is
/// reported the way every other member constraint of this service is. The two lookup-table
/// writes, whose `queryId` names the query a table is built from, state the sentence the query
/// reads beside them state.
///
/// Sorted, like [`ADDRESSED_DELIVERY_RESOURCES`].
const QUERY_ID_SENTENCE_OPERATIONS: &[&str] = &[
    "CreateLookupTable",
    "GetQueryResults",
    "StopQuery",
    "UpdateLookupTable",
];

/// Whether one violation is a query id outside the bounds the model declares for one.
fn is_query_id_length_breach(violation: &Violation) -> bool {
    let bound = match violation.kind {
        ViolationKind::MinLength(min) => min == QUERY_ID_MIN_CHARS,
        ViolationKind::MaxLength(max) => max == QUERY_ID_MAX_CHARS,
        _ => false,
    };
    bound
        && violation
            .path
            .split('.')
            .any(|segment| QUERY_ID_MEMBERS.contains(&segment))
}

/// The refusal message for a framework-level refusal: the AWS envelope
/// (`N validation error(s) detected: `) over one clause per violation, in the order the
/// validating walk found them.
///
/// `None` declines the whole refusal — see [`requirement`].
///
/// Shared with the hand-authored event-stream operation in
/// `crate::ops::start_live_tail`, which the framework's centralized walk does not
/// deserialize or validate for (an event-stream operation serves the whole
/// request-to-response step itself), so it words the violations it finds through this
/// one function and reads alike.
pub(crate) fn constraint_envelope(violations: &[Violation]) -> Option<String> {
    constraint_envelope_stating(violations, &StatedClauses::default())
}

/// The refusal message for `violations`, with every clause stated as `stated` says this
/// operation states one ([`StatedClauses`]).
///
/// `None` declines the whole refusal — see [`requirement`].
pub(crate) fn constraint_envelope_stating(
    violations: &[Violation],
    stated: &StatedClauses<'_>,
) -> Option<String> {
    // The one violation class this service words as a sentence of its own rather than as a
    // clause wherever it is raised: a log group or log stream name past the bound the service
    // holds both to ([`log_name_length_message`]), which it answers whatever else the request
    // also broke. The other such class belongs to the OPERATIONS that word it
    // ([`query_id_length_message`]), so it is applied where the served operation is known
    // ([`served_refusal_message`]).
    if violations.iter().any(is_log_name_length_breach) {
        return Some(log_name_length_message());
    }
    // The clauses in the order AWS states them: ascending by the member path each names
    // (`service_common::validation_message::in_member_path_order`, the home for that order),
    // rather than in the order the walk REACHED the violations, which is the input shape's
    // own member order — a fact about the model and not about the request. The recorded
    // refusal of a configuration-template listing that breaks two members' constraints states
    // `limit` before `logTypes`, where the shape declares `logTypes` first; it is the order
    // the handler-side refusal in `crate::state` states its own clauses in as well
    // ([`crate::state::config_constraint_envelope`]), so both refusal paths read alike.
    let ordered = ::service_common::validation_message::in_member_path_order(violations);
    let mut clauses: Vec<String> = Vec::new();
    for violation in ordered {
        let clause = constraint_clause(violation, stated)?;
        // One clause per member and requirement: a member named by two of a collection's
        // elements, by one element breaking two of the element shape's constraints, or by two
        // entries of one map, is one validation error about that member.
        if !clauses.contains(&clause) {
            clauses.push(clause);
        }
    }
    match clauses.len() {
        0 => None,
        1 => Some(one_error_envelope(&clauses[0])),
        n => Some(format!(
            "{n} validation errors detected: {}",
            clauses.join("; ")
        )),
    }
}

/// The `com-amazonaws-cloudwatchlogs-logs-20140328` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, routing through this service's AUDITED table (see
    /// [`management_events`]) and with its three framework-level error renderers wrapped so a
    /// response no operation produced still names the request it answers (see "Naming the
    /// request a response answers"). Identity and the protocol are the generated entry's
    /// untouched, and every operation in the audited table is the generated one behind the
    /// IAM decision and the audit recorder.
    entry: RequestIdEnvelopeDefinition<
        ::service_common::audited_operation::AuditedDefinition<crate::ServiceDefinition<Eng>>,
    >,
    /// The dispatch `override_operation` hands back, which carries the served
    /// operation's refusal code into [`Service::override_refusal`] — under the layer that
    /// names the request its response answers, over the layer that counts the call into this
    /// service's own usage telemetry ([`api_usage::Metered`]), over the layer that adds the
    /// members an integration response carries on the wire beyond its modelled output shape
    /// ([`integration_wire_members::WithWireMembers`]), and over the audited table whose
    /// every row is served behind the IAM decision. Held on the service because that
    /// seam returns a borrow of `self`.
    refusal_scope: stated_request_id::StatedRequestIdOperation<
        api_usage::Metered<
            Eng,
            integration_wire_members::WithWireMembers<OperationScopedRefusal>,
        >,
    >,
    /// One of this service's two event-stream operations, `StartLiveTail`. It is NOT in the
    /// entry's routing table in a servable form: the generated `ErasedOperation` shim of
    /// an operation whose output is a `@streaming` union declines the request (it cannot
    /// drive `serialize_as_event_stream<P>` through an object-safe `run`), so it is held
    /// here behind an [`EventStreamRoute`] and routed by
    /// [`EmulatedService::override_operation`] — behind the same two layers as the dispatch
    /// above.
    start_live_tail: Dispatch<Eng>,
    /// This service's other event-stream operation, `GetLogObject`, held and routed for
    /// the same reason as `start_live_tail` above: its output member `fieldStream` is a
    /// `@streaming` union, so the generated shim in the entry's routing table declines the
    /// request.
    get_log_object: Dispatch<Eng>,
    /// The HTTP INGESTION endpoints, which no routing table of the model names: a POST of
    /// log records authenticated by a bearer credential rather than by a SigV4 signature.
    ///
    /// Unmetered, unlike every dispatch above: such a request names no modelled operation, so
    /// there is no API this account's usage of it would be counted against
    /// ([`crate::state::api_usage`]).
    http_ingestion: http_ingestion::HttpIngestion<Eng>,
    /// The ANNOUNCED INTEGRATION ENDPOINTS, which no routing table of the model names either:
    /// a request to the address a read of an integration reports for one of its OpenSearch
    /// Service resources.
    ///
    /// AUTHENTICATED by the front door, not served open: this plane declares no auth scheme of
    /// its own, so the router's pre-dispatch authentication applies to a request claimed for it
    /// — a credential a registered authenticator recognises, verified against the emulator's
    /// minted keys, is required before this dispatch is reached, and a request carrying none is
    /// refused there (`authenticate`/`authenticator_for` in
    /// `vendor/smithy-server-runtime/src/multi_service_router.rs`). That is the opposite of the
    /// ingestion plane above, which opts out of signing (`Some(&[])`) because its requests carry
    /// a bearer credential instead, and verifies that credential itself.
    ///
    /// Unmetered, for the same reason as the ingestion above: such a request names no modelled
    /// operation, so there is no API this account's usage of it would be counted against.
    integration_endpoints: integration_endpoints::IntegrationEndpoints<Eng>,
}

/// One dispatch this service hands the router for an operation the audited table cannot
/// serve: whatever serves the request, behind the IAM decision taken in front of every
/// operation ([`identity_authorization::IamAuthorized`]), counted into the usage telemetry
/// this service publishes about its own API ([`api_usage::Metered`]) and under the layer that
/// names the request its response answers ([`stated_request_id::StatedRequestIdOperation`]) —
/// so none of the three can be forgotten for one route and taken for another.
type Dispatch<Eng> = stated_request_id::StatedRequestIdOperation<
    api_usage::Metered<Eng, identity_authorization::IamAuthorized<Eng>>,
>;

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        // Each dispatch is built from the SAME shared engine, so the policies the decision
        // reads and the state the operation serves from are the one store. The two
        // event-stream routes below are the operations the audited table cannot serve, so
        // each one carries the IAM decision itself; neither is a management event
        // ([`management_events::NOT_A_MANAGEMENT_EVENT`]), which is what `None` states.
        let authorized = |name: &'static str, served: Box<dyn ErasedOperation>| {
            stated_request_id::StatedRequestIdOperation::new(api_usage::Metered::new(
                Arc::clone(&engine),
                identity_authorization::IamAuthorized::new(
                    name,
                    Arc::clone(&engine),
                    None,
                    served,
                ),
            ))
        };
        // The table every request this service routes is served from: the generated
        // operations, each behind the IAM decision and inside the audit recorder, so no
        // request can be served by a path that records nothing (see [`management_events`]).
        let audited = management_events::audited_table(&engine);
        Self {
            entry: RequestIdEnvelopeDefinition::reporting(
                ::service_common::audited_operation::AuditedDefinition::new(
                    crate::ServiceDefinition::new(Arc::clone(&engine)),
                    audited,
                ),
                stated_request_id::report,
            ),
            refusal_scope: stated_request_id::StatedRequestIdOperation::new(
                api_usage::Metered::new(
                    Arc::clone(&engine),
                    integration_wire_members::WithWireMembers::new(OperationScopedRefusal),
                ),
            ),
            start_live_tail: authorized(
                START_LIVE_TAIL_OPERATION,
                Box::new(EventStreamRoute(
                    crate::ops::start_live_tail::StartLiveTail::new(Arc::clone(&engine)),
                )),
            ),
            get_log_object: authorized(
                GET_LOG_OBJECT_OPERATION,
                Box::new(EventStreamRoute(
                    crate::ops::get_log_object::GetLogObject::new(Arc::clone(&engine)),
                )),
            ),
            http_ingestion: http_ingestion::HttpIngestion::new(Arc::clone(&engine)),
            integration_endpoints: integration_endpoints::IntegrationEndpoints::new(Arc::clone(
                &engine,
            )),
        }
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry: what is
        // handed back is the shared `RequestIdEnvelopeDefinition`, which reads identity,
        // protocol and the routing table straight off that entry and names the request each
        // of the three error renderers answers (see "Naming the request a response answers").
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        if let Some(key) = smithy_server_runtime::resolve_route_key(parts) {
            if key == self.entry.identity().signing_name() {
                return true;
            }
        }
        // And the HTTP INGESTION endpoints, which this service's model binds no operation
        // for: such a request carries a bearer credential rather than a SigV4 one and
        // addresses a path of its own, so the front door can resolve no target service for
        // it (`crate::service::http_ingestion`).
        http_ingestion::claims_parts(parts)
            // And the addresses a read of an integration ANNOUNCES for its OpenSearch Service
            // resources: this service published them, so a request to one is this service's to
            // answer rather than the front door's to report no service for
            // (`crate::service::integration_endpoints`).
            || integration_endpoints::claims_parts(parts)
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Serve the operation the generated routing table names, through the scope that
        // carries its refusal code into `override_refusal` (see "The code a refusal
        // carries") — behind the IAM decision taken in front of every operation, and under
        // the layer that names the request each response answers. The routing decision
        // itself is NOT overridden: the key is resolved by the model's own protocol, and a
        // request the table cannot serve is declined here so the framework's routing-error
        // path stays exactly as it was.
        // The HTTP INGESTION endpoints first: such a request names no modelled operation
        // at all, and the endpoint owns the whole request-to-response step.
        if http_ingestion::claims_request(req) {
            return Some(&self.http_ingestion as &dyn ErasedOperation);
        }
        // And the announced integration endpoints, for the same reason: the address was
        // published by this service and the plane owns the whole request-to-response step.
        // It is NOT served unsigned: unlike the ingestion plane above, this plane declares no
        // auth scheme of its own, which is what the router reads as "the request must
        // authenticate" — with no scheme known for the route it requires a credential a
        // registered authenticator recognises and verifies against the emulator's own minted
        // keys, and refuses a request carrying none before this dispatch is reached
        // (`authenticate`/`authenticator_for` in
        // `vendor/smithy-server-runtime/src/multi_service_router.rs`). So the caller of an
        // announced address is authenticated by the one front door every other request of this
        // service passes through.
        if integration_endpoints::claims_request(req) {
            return Some(&self.integration_endpoints as &dyn ErasedOperation);
        }
        let operation = self.definition().protocol().routing_key(req).ok()?;
        // The event-stream operations first: the generated shim of an operation whose output
        // is a `@streaming` union declines the request, so neither is in the audited table at
        // all and each is served by its hand-authored operation, which owns the whole
        // request-to-response step and therefore words its own refusals
        // (`crate::ops::start_live_tail`, `crate::ops::get_log_object`) rather than
        // reaching `override_refusal`.
        if operation == START_LIVE_TAIL_OPERATION {
            return Some(&self.start_live_tail as &dyn ErasedOperation);
        }
        if operation == GET_LOG_OBJECT_OPERATION {
            return Some(&self.get_log_object as &dyn ErasedOperation);
        }
        self.definition().routing_table().get(operation)?;
        Some(&self.refusal_scope)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this service
        // reword it.
        //
        // THE CODE is the refusal error the SERVED OPERATION declares —
        // `InvalidParameterException` on all but the delivery, scheduled-query and
        // S3-table-source families — which is what an SDK's error mapper binds for this
        // failure; see "The code a refusal carries".
        //
        // THE MESSAGE states a member-constraint failure against the INPUT POSITION that
        // failed and the constraint it failed. For a SCALAR member it states nothing of the
        // value that was submitted there, so a delivery id, a source name or a page size a
        // caller sent is not reflected back into a 400 body; a clause about a COLLECTION
        // member states the collection, which this seam cannot — the framework hands it the
        // violations alone, with no request to read one out of (see
        // `constraint_envelope_stating`). A `@pattern` is stated as AWS publishes the
        // expression for that shape and an enum's value set is listed in ascending order —
        // both rules stated once on `requirement` above, and shared with the handler-side
        // refusal through `one_violation_message`. Two of its facts belong to the SERVED
        // OPERATION rather than to the violation: which identifier member it addresses its
        // resource by, whose blank value the delivery surface pre-flights, and which position
        // it states a clause at — both read off the wording in scope (`RefusalWording`).
        //
        // An authentication refusal keeps the framework's wording: it is not an
        // input-constraint failure, and it is raised before any operation is served.
        match refusal {
            Refusal::Invalid(violations) => {
                let wording = served_refusal_wording()?;
                served_refusal(&wording, violations)
            }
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

#[cfg(test)]
mod tests {
    use super::{
        clause_at, constraint_clause, constraint_envelope, constraint_envelope_stating,
        enum_value_set, enum_value_set_requirement, outside_published_enum_set,
        published_enum_order, published_pattern, refusal_code, refusal_wording, served_refusal,
        served_refusal_message, served_refusal_wording, StatedClauses, SubmittedCollections,
        ADDRESSED_DELIVERY_RESOURCES, BLANK_AS_NULL_MEMBERS, BLANK_RESOURCE_ID_MESSAGE,
        IDENTIFIERS_REQUIRED_OPERATIONS, IDENTIFIER_PREFLIGHT_OPERATIONS,
        INVALID_PARAMETER_EXCEPTION, INVALID_RESOURCE_ARN_MESSAGE,
        LOG_GROUP_IDENTIFIERS_REQUIRED_MESSAGE, NO_REFUSAL_ERROR_OPERATIONS,
        PREFLIGHTED_ARN_MEMBERS, PUBLISHED_ENUM_SETS, PUBLISHED_PATTERNS,
        QUERY_ID_SENTENCE_OPERATIONS, SERVED_REFUSAL_WORDING, STATED_MEMBER_NAMES,
        TAGGING_OPERATIONS, UNPARSABLE_ARN_MESSAGE, VALIDATION_EXCEPTION,
        VALIDATION_EXCEPTION_OPERATIONS, VALUE_STATING_MEMBERS,
    };
    use smithy_server_runtime::{Violation, ViolationKind};

    /// Every published pattern is the DECLARED expression with the anchors AWS's own validator
    /// does not state dropped — its trailing `$` always, and its leading `^` for every shape
    /// but the one whose recorded refusal keeps it — so a table entry cannot rewrite the
    /// expression itself; and the lookup is keyed on the declared string, so a shape the table
    /// does not name keeps the model's spelling.
    #[test]
    fn a_published_pattern_drops_the_anchors_aws_does_not_state() {
        for (declared, published) in PUBLISHED_PATTERNS {
            let both_anchors = *declared == format!("^{published}$");
            let trailing_only = *declared == format!("{published}$");
            assert!(
                both_anchors || trailing_only,
                "case {declared:?}: the published form is the declared expression without the \
                 anchors AWS does not state, got {published:?}"
            );
            let stated = published_pattern(declared);
            assert_eq!(
                stated, *published,
                "case {declared:?}: expected {published:?}, got {stated:?}"
            );
        }

        // A shape the table does not name: the model's expression stands, anchors included.
        // Source: the model's `DeliveryId` shape (`@pattern ^[0-9A-Za-z]+$`), whose recorded
        // refusals state it anchored.
        let declared = "^[0-9A-Za-z]+$";
        let stated = published_pattern(declared);
        assert_eq!(
            stated, declared,
            "case {declared:?}: an unnamed shape keeps the model's expression, got {stated:?}"
        );
    }

    /// Every set [`PUBLISHED_ENUM_SETS`] carries is the DECLARED values in the order the
    /// validator's own hash table lists an enumerated type's values in — the order
    /// [`enum_value_set`] states a type the table names nothing of in — so the two halves of
    /// the enum value set rule are one rule rather than a table beside a default.
    ///
    /// The four entries whose published MEMBERSHIP is not the snapshot's are not among them:
    /// a value the snapshot does not declare has no declared position to break a tie with, so
    /// their order is the one the recordings state and this cannot derive it.
    #[test]
    fn a_published_enum_set_is_listed_in_the_hashed_order() {
        let mut derived = 0usize;
        for (declared, published) in PUBLISHED_ENUM_SETS {
            let same_membership = declared.len() == published.len()
                && declared.iter().all(|value| published.contains(value));
            if !same_membership {
                continue;
            }
            let hashed = ::service_common::validation_message::hashed_enum_order(declared);
            assert_eq!(
                hashed, *published,
                "case {declared:?}: the published order is the hashed one, got {published:?}"
            );
            derived = derived.saturating_add(1);
        }
        assert!(
            derived >= 10,
            "most of the published sets are the snapshot's membership reordered, got {derived}"
        );
    }

    /// Both tables are searched with `binary_search`, so both must be sorted; and an
    /// operation cannot be in both, or its refusal code would depend on which table was
    /// consulted first.
    #[test]
    fn operation_tables_are_sorted_and_disjoint() {
        for table in [
            VALIDATION_EXCEPTION_OPERATIONS,
            NO_REFUSAL_ERROR_OPERATIONS,
            TAGGING_OPERATIONS,
            IDENTIFIERS_REQUIRED_OPERATIONS,
        ] {
            assert!(
                table.windows(2).all(|pair| pair[0] < pair[1]),
                "case {table:?}: the table must be sorted and hold no duplicate"
            );
        }
        for operation in NO_REFUSAL_ERROR_OPERATIONS {
            assert!(
                !VALIDATION_EXCEPTION_OPERATIONS.contains(operation),
                "case {operation}: an operation belongs to at most one table"
            );
        }
    }

    /// The code is the operation's own: `InvalidParameterException` by default, the
    /// newer families' `ValidationException` where that is all they declare, and — for the two
    /// that declare neither, where the code is not theirs to declare — the service's own
    /// parameter error, which is what their recorded refusals carry.
    #[test]
    fn the_refusal_code_is_the_served_operations_own() {
        let cases = [
            ("GetLogEvents", Some(INVALID_PARAMETER_EXCEPTION)),
            ("DescribeLogStreams", Some(INVALID_PARAMETER_EXCEPTION)),
            ("PutStorageTierPolicy", Some(INVALID_PARAMETER_EXCEPTION)),
            ("CreateLookupTable", Some(INVALID_PARAMETER_EXCEPTION)),
            ("PutIntegration", Some(INVALID_PARAMETER_EXCEPTION)),
            (
                "ListAggregateLogGroupSummaries",
                Some(INVALID_PARAMETER_EXCEPTION),
            ),
            ("GetDelivery", Some(VALIDATION_EXCEPTION)),
            ("UpdateScheduledQuery", Some(VALIDATION_EXCEPTION)),
            (
                "AssociateSourceToS3TableIntegration",
                Some(VALIDATION_EXCEPTION),
            ),
            ("ListTagsLogGroup", Some(INVALID_PARAMETER_EXCEPTION)),
            ("UntagLogGroup", Some(INVALID_PARAMETER_EXCEPTION)),
        ];
        for (operation, expected) in cases {
            let actual = refusal_code(operation);
            assert_eq!(
                actual, expected,
                "case {operation}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// Outside an operation's run there is no served operation, so nothing is reworded;
    /// inside one, the scoped wording is what the refusal seam reads.
    #[tokio::test]
    async fn the_served_code_is_read_back_only_inside_the_scope() {
        assert!(
            served_refusal_wording().is_none(),
            "case outside a scope: no operation is being served"
        );
        let inside = SERVED_REFUSAL_WORDING
            .scope(refusal_wording("GetLogEvents"), async {
                // An await point inside the scope: a task-local survives it.
                tokio::task::yield_now().await;
                served_refusal_wording().and_then(|wording| wording.code)
            })
            .await;
        assert_eq!(
            inside,
            Some(INVALID_PARAMETER_EXCEPTION),
            "case inside GetLogEvents' scope: the served operation's code is read back"
        );
        let deprecated = SERVED_REFUSAL_WORDING
            .scope(refusal_wording("UntagLogGroup"), async {
                served_refusal_wording().and_then(|wording| wording.code)
            })
            .await;
        assert_eq!(
            deprecated,
            Some(INVALID_PARAMETER_EXCEPTION),
            "case inside UntagLogGroup's scope: the code its recorded refusals carry is read back"
        );
    }

    /// Both per-operation wording tables are searched with `binary_search`, so both must be
    /// sorted by the operation they key on.
    #[test]
    fn wording_tables_are_sorted() {
        assert!(
            ADDRESSED_DELIVERY_RESOURCES
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0),
            "case the addressed-resource table: it must be sorted and hold no duplicate, got \
             {ADDRESSED_DELIVERY_RESOURCES:?}"
        );
        assert!(
            STATED_MEMBER_NAMES
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0),
            "case the stated-member table: it must be sorted and hold no duplicate, got \
             {STATED_MEMBER_NAMES:?}"
        );
        assert!(
            QUERY_ID_SENTENCE_OPERATIONS
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
            "case the query-id sentence table: it must be sorted and hold no duplicate, got \
             {QUERY_ID_SENTENCE_OPERATIONS:?}"
        );
    }

    /// WHICH sentence a `queryId` outside the model's bounds is refused with is the SERVED
    /// OPERATION's own: the sentence on the operations that state it, and the modelled clause
    /// on every other operation carrying that member.
    #[test]
    fn the_query_id_bound_is_worded_by_the_served_operation() {
        for (case, kind) in [
            ("the blank id", ViolationKind::MinLength(1)),
            ("an id past the maximum", ViolationKind::MaxLength(256)),
        ] {
            let violation = Violation {
                path: "queryId".to_string(),
                kind,
                value: Some("257 characters".to_string()),
                sensitive: false,
            };
            for operation in QUERY_ID_SENTENCE_OPERATIONS {
                let stated = served_refusal_message(
                    &refusal_wording(operation),
                    std::slice::from_ref(&violation),
                );
                assert_eq!(
                    stated,
                    Some("Query id is blank or exceeded max length 256".to_string()),
                    "case {operation} with {case}: expected the sentence, got {stated:?}"
                );
            }
            let stated = served_refusal_message(
                &refusal_wording("ListLogGroupsForQuery"),
                std::slice::from_ref(&violation),
            );
            assert!(
                stated
                    .as_deref()
                    .is_some_and(|said| said.starts_with(
                        "1 validation error detected: Value at 'queryId' failed to satisfy \
                         constraint: Member must have length"
                    )),
                "case the log-group listing with {case}: expected the clause, got {stated:?}"
            );
        }
    }

    /// The two per-operation wording rules: a BLANK identifier the served operation addresses
    /// its resource by is refused with the surface's own sentence, whatever else the request
    /// also broke, while an identifier that is there and outside a modelled constraint keeps
    /// its clause; and a clause is stated at the position the served operation names.
    #[test]
    fn the_served_operation_words_its_own_identifier_refusals() {
        let blank = |member: &str| Violation {
            path: member.to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };
        let outside_pattern = Violation {
            path: "id".to_string(),
            kind: ViolationKind::Pattern("^[0-9A-Za-z]+$".to_string()),
            value: Some(String::new()),
            sensitive: false,
        };
        let absent = Violation {
            path: "id".to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        };

        // Every operation of the surface, at the member it addresses its resource by: the
        // fixed sentence, with nothing of the request in it.
        for &(operation, member) in ADDRESSED_DELIVERY_RESOURCES {
            let wording = refusal_wording(operation);
            let stated = served_refusal_message(&wording, &[blank(member)]);
            assert_eq!(
                stated.as_deref(),
                Some(BLANK_RESOURCE_ID_MESSAGE),
                "case {operation} with a blank {member}: expected \
                 {BLANK_RESOURCE_ID_MESSAGE:?}, got {stated:?}"
            );
        }

        // A blank delivery id breaks its `@pattern` as well, and the sentence answers the
        // whole refusal rather than one clause of it.
        let both = [blank("id"), outside_pattern.clone()];
        let stated = served_refusal_message(&refusal_wording("DeleteDelivery"), &both);
        assert_eq!(
            stated.as_deref(),
            Some(BLANK_RESOURCE_ID_MESSAGE),
            "case a blank id outside its pattern: expected the one sentence, got {stated:?}"
        );

        // The same member, NOT blank: the clause stands.
        let stated = served_refusal_message(
            &refusal_wording("DeleteDelivery"),
            std::slice::from_ref(&outside_pattern),
        );
        assert_eq!(
            stated.as_deref(),
            Some(
                "1 validation error detected: Value at 'id' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: ^[0-9A-Za-z]+$"
            ),
            "case an id outside its pattern: expected the clause, got {stated:?}"
        );

        // An identifier the request did not carry at all keeps the absent-member clause.
        let stated = served_refusal_message(
            &refusal_wording("GetDelivery"),
            std::slice::from_ref(&absent),
        );
        assert_eq!(
            stated.as_deref(),
            Some(
                "1 validation error detected: Value at 'id' failed to satisfy constraint: \
                 Member must not be null"
            ),
            "case an absent id: expected the absent-member clause, got {stated:?}"
        );

        // An operation that addresses no resource by identifier states the clause for the
        // same violation at the same member.
        let stated = served_refusal_message(&refusal_wording("CreateDelivery"), &[blank("id")]);
        assert_eq!(
            stated.as_deref(),
            Some(
                "1 validation error detected: Value at 'id' failed to satisfy constraint: \
                 Member must have length greater than or equal to 1"
            ),
            "case an operation off the addressing surface: expected the clause, got {stated:?}"
        );

        // The stated position: the scheduled-query surface names its `identifier` member
        // `scheduledQueryName`, and the S3-table-source surface states its own `identifier`
        // as it is spelled.
        let over_bound = Violation {
            path: "identifier".to_string(),
            kind: ViolationKind::MaxLength(300),
            value: Some("301 characters".to_string()),
            sensitive: false,
        };
        for &(operation, member, expected_member) in STATED_MEMBER_NAMES {
            let stated = served_refusal_message(
                &refusal_wording(operation),
                std::slice::from_ref(&over_bound),
            );
            let expected = format!(
                "1 validation error detected: Value at '{expected_member}' failed to satisfy \
                 constraint: Member must have length less than or equal to 300"
            );
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {operation} at {member}: expected {expected:?}, got {stated:?}"
            );
        }
        let stated = served_refusal_message(
            &refusal_wording("DisassociateSourceFromS3TableIntegration"),
            std::slice::from_ref(&over_bound),
        );
        assert_eq!(
            stated.as_deref(),
            Some(
                "1 validation error detected: Value at 'identifier' failed to satisfy \
                 constraint: Member must have length less than or equal to 300"
            ),
            "case an S3-table-source identifier: expected the member as spelled, got {stated:?}"
        );
    }

    /// Every published set is a set of distinct values this service accepts for its enum —
    /// the model's set restated for most of them, and for the three the snapshot has drifted
    /// from, values it does not declare or fewer than it declares — and it is the set the
    /// values are stated as whatever order they reach the renderer in, while an enum with
    /// nothing published for it is stated in the ascending order of its values. Every value
    /// a set lists is admitted by [`outside_published_enum_set`] and every other value
    /// refused by it, in the one sentence a clause states.
    #[test]
    fn a_published_set_is_the_set_the_service_accepts() {
        let as_set = |values: &[&'static str]| {
            let mut sorted = values.to_vec();
            sorted.sort_unstable();
            sorted
        };
        for (declared, published) in PUBLISHED_ENUM_SETS {
            assert!(
                !published.is_empty() && as_set(published).windows(2).all(|pair| pair[0] < pair[1]),
                "case {published:?}: a published set names distinct values"
            );
            // Whichever order the values arrive in — the published one, its reverse, or the
            // model's whole declaration — the set is stated the published way.
            let reversed: Vec<&str> = published.iter().rev().copied().collect();
            for arrival in [published.to_vec(), reversed, declared.to_vec()] {
                let stated = enum_value_set(arrival.iter().copied());
                assert_eq!(
                    stated,
                    published.to_vec(),
                    "case {arrival:?}: expected the published set {published:?}, got {stated:?}"
                );
            }
            // The set a clause states is the set the service admits: every value it lists is
            // admitted, and a declared value it does not list is refused like any other.
            let requirement = enum_value_set_requirement(declared.iter().copied());
            for value in published.iter() {
                let refused = outside_published_enum_set("member", value, declared);
                assert_eq!(
                    refused, None,
                    "case {value:?}: a published value is admitted, got {refused:?}"
                );
            }
            for value in declared
                .iter()
                .filter(|value| !published.contains(value))
                .chain(std::iter::once(&"NOT_A_VALUE_OF_THIS_ENUM"))
            {
                let refused = outside_published_enum_set("member", value, declared);
                let expected = format!("1 validation error detected: {}", clause_at("member", &requirement));
                assert_eq!(
                    refused.as_deref(),
                    Some(expected.as_str()),
                    "case {value:?}: expected {expected:?}, got {refused:?}"
                );
            }
        }
        // No two entries answer for the same arriving set, so the lookup cannot depend on
        // which entry is consulted first.
        for (index, (declared, published)) in PUBLISHED_ENUM_SETS.iter().enumerate() {
            for arrival in [declared, published] {
                let matching = PUBLISHED_ENUM_SETS
                    .iter()
                    .position(|(other_declared, other_published)| {
                        as_set(other_declared) == as_set(arrival)
                            || as_set(other_published) == as_set(arrival)
                    });
                assert_eq!(
                    matching,
                    Some(index),
                    "case {arrival:?}: exactly one entry answers for a set, got {matching:?}"
                );
            }
        }
        // The value sets the model declares and this service publishes nothing for, as the
        // generated constants hold them (each sorted by the generator):
        // `crate::ops::types::<ENUM>_VALUES`.
        let unpublished: &[&[&str]] = &[
            crate::ops::types::STORAGE_TIER_VALUES,
            crate::ops::types::LIST_AGGREGATE_LOG_GROUP_SUMMARIES_GROUP_BY_VALUES,
            crate::ops::types::POLICY_TYPE_VALUES,
        ];
        for values in unpublished {
            assert_eq!(
                published_enum_order(values.iter().copied()),
                None,
                "case {values:?}: this service publishes no set of its own for the enum"
            );
            let stated = enum_value_set(values.iter().copied());
            let hashed = ::service_common::validation_message::hashed_enum_order(values);
            assert_eq!(
                stated, hashed,
                "case {values:?}: expected the hashed order, got {stated:?}"
            );
        }
    }

    /// Every constraint class states `Value at '<member>'` and no value — an enum stated in
    /// the one order this service lists its values in, a `@pattern` with the anchors the
    /// model writes, a bound, and an absent member with no `null` in the subject — and
    /// several violations take the plural envelope, counted and joined the way AWS counts
    /// and joins them. A clause about a COLLECTION whose elements are in hand states them.
    #[test]
    fn a_clause_states_the_member_and_the_requirement_without_a_value() {
        let outside_enum = Violation {
            path: "storageTier".to_string(),
            // The model's declaration order, which is not the order a refusal lists.
            kind: ViolationKind::EnumValue(vec![
                "STANDARD".to_string(),
                "INTELLIGENT_TIERING".to_string(),
            ]),
            value: Some("GLACIER".to_string()),
            sensitive: false,
        };
        let outside_published_enum = Violation {
            path: "distribution".to_string(),
            // An enum this service publishes an order for, handed to the renderer in the
            // model's declaration order.
            kind: ViolationKind::EnumValue(vec![
                "Random".to_string(),
                "ByLogStream".to_string(),
            ]),
            value: Some("ByShard".to_string()),
            sensitive: false,
        };
        let outside_pattern = Violation {
            path: "lookupTableName".to_string(),
            kind: ViolationKind::Pattern("^[a-zA-Z0-9_]+$".to_string()),
            value: Some("bad-name-with-hyphen".to_string()),
            sensitive: false,
        };
        let above_bound = Violation {
            path: "limit".to_string(),
            kind: ViolationKind::MaxValue("50".to_string()),
            value: Some("51".to_string()),
            sensitive: false,
        };
        let absent = Violation {
            path: "storageTier".to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        };
        let cases = [
            (
                "a value outside an enum",
                &outside_enum,
                "Value at 'storageTier' failed to satisfy constraint: Member must satisfy \
                 enum value set: [INTELLIGENT_TIERING, STANDARD]",
            ),
            (
                "a value outside an enum with a published order",
                &outside_published_enum,
                "Value at 'distribution' failed to satisfy constraint: Member must satisfy \
                 enum value set: [Random, ByLogStream]",
            ),
            (
                "a value outside a pattern",
                &outside_pattern,
                "Value at 'lookupTableName' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: ^[a-zA-Z0-9_]+$",
            ),
            (
                "a value above a bound",
                &above_bound,
                "Value at 'limit' failed to satisfy constraint: Member must have value \
                 less than or equal to 50",
            ),
            (
                "an absent member",
                &absent,
                "Value at 'storageTier' failed to satisfy constraint: Member must not be \
                 null",
            ),
        ];
        for (case, violation, expected) in cases {
            let actual = constraint_clause(violation, &StatedClauses::default());
            assert_eq!(
                actual.as_deref(),
                Some(expected),
                "case {case}: expected {expected:?}, got {actual:?}"
            );
        }

        // The collection subject: the same violation, worded with and without the elements
        // the request submitted at that member.
        let over_bound = Violation {
            path: "logGroupIdentifiers".to_string(),
            kind: ViolationKind::MaxLength(10),
            // What the framework's walk renders for a collection: its size, not a value.
            value: Some("11 items".to_string()),
            sensitive: false,
        };
        let mut submitted = SubmittedCollections::new();
        submitted.insert(
            "logGroupIdentifiers".to_string(),
            "[/one, /two]".to_string(),
        );
        assert_eq!(
            constraint_clause(&over_bound, &StatedClauses::default().quoting(&submitted)).as_deref(),
            Some(
                "Value '[/one, /two]' at 'logGroupIdentifiers' failed to satisfy constraint: \
                 Member must have length less than or equal to 10"
            ),
            "a clause about a collection states the collection"
        );
        assert_eq!(
            constraint_clause(&over_bound, &StatedClauses::default()).as_deref(),
            Some(
                "Value at 'logGroupIdentifiers' failed to satisfy constraint: Member must \
                 have length less than or equal to 10"
            ),
            "with no elements in hand the position stands alone"
        );
        // A clause at one ELEMENT of a collection whose element set is not in hand — no input
        // shape declares that member here — keeps the position the walk found it at.
        let element = Violation {
            path: "logGroupIdentifiers.1.member".to_string(),
            kind: ViolationKind::Pattern("^[\\w#+=/:,.@-]*$".to_string()),
            value: Some("nope:*".to_string()),
            sensitive: false,
        };
        let other_element = Violation {
            path: "logGroupIdentifiers.2.member".to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };
        assert_eq!(
            constraint_clause(&element, &StatedClauses::default().quoting(&submitted)).as_deref(),
            Some(
                "Value at 'logGroupIdentifiers.1.member' failed to satisfy constraint: Member \
                 must satisfy regular expression pattern: [\\w#+=/:,.@-]*"
            ),
            "an element's clause with no element set in hand states its own position"
        );
        // With the served operation's input shape in hand, the clause is stated at the
        // COLLECTION member with the whole set its elements have to satisfy — and the second
        // offending element of the same collection states that same clause, which the
        // envelope states, and counts, once.
        let element_clause = "Value at 'logGroupIdentifiers' failed to satisfy constraint: \
             Member must satisfy constraint: [Member must have length less than or equal to \
             2048, Member must have length greater than or equal to 1, Member must satisfy \
             regular expression pattern: [\\w#+=/:,.@-]*]";
        let reading = StatedClauses::of(super::element_constraints::collection_input_shape(
            "DescribeLogGroups",
        ));
        assert_eq!(
            constraint_clause(&element, &reading).as_deref(),
            Some(element_clause),
            "an element's clause is stated at the collection, with the element set"
        );
        let expected = format!("1 validation error detected: {element_clause}");
        let stated = constraint_envelope_stating(&[element, other_element], &reading);
        assert_eq!(
            stated.as_deref(),
            Some(expected.as_str()),
            "two offending elements of one collection are one validation error, got {stated:?}"
        );
        assert_eq!(constraint_envelope(&[]), None, "nothing to state");
        assert_eq!(
            constraint_envelope(std::slice::from_ref(&above_bound)).as_deref(),
            Some(
                "1 validation error detected: Value at 'limit' failed to satisfy \
                 constraint: Member must have value less than or equal to 50"
            ),
            "one violation takes the singular envelope"
        );
        assert_eq!(
            constraint_envelope(&[above_bound, absent]).as_deref(),
            Some(
                "2 validation errors detected: Value at 'limit' failed to satisfy \
                 constraint: Member must have value less than or equal to 50; Value at \
                 'storageTier' failed to satisfy constraint: Member must not be null"
            ),
            "several violations are counted and joined"
        );
    }

    /// The two member-keyed subject rules: the members whose clause QUOTES the value it
    /// rejected, and the members whose BLANK value is reported as the null the service treats
    /// one as — each holding for that member and for no other, whichever constraint the value
    /// broke.
    #[test]
    fn a_member_keyed_subject_holds_for_that_member_alone() {
        let outside_pattern = |member: &str, value: &str| Violation {
            path: member.to_string(),
            kind: ViolationKind::Pattern("^[\\w#+=/:,.@-]*$".to_string()),
            value: Some(value.to_string()),
            sensitive: false,
        };
        let blank = |member: &str| Violation {
            path: member.to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };
        let arn = "arn:aws:logs:eu-west-2:000000000000:log-group:probe:*";

        for member in VALUE_STATING_MEMBERS {
            let stated =
                constraint_clause(&outside_pattern(member, arn), &StatedClauses::default());
            let expected = format!(
                "Value '{arn}' at '{member}' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: [\\w#+=/:,.@-]*"
            );
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {member}: expected {expected:?}, got {stated:?}"
            );
        }
        // Another member carrying the same shape states the position alone.
        let stated = constraint_clause(
            &outside_pattern("logGroupIdentifier", arn),
            &StatedClauses::default(),
        );
        assert_eq!(
            stated.as_deref(),
            Some(
                "Value at 'logGroupIdentifier' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: [\\w#+=/:,.@-]*"
            ),
            "case a member off the value-stating list: expected no value, got {stated:?}"
        );

        for member in BLANK_AS_NULL_MEMBERS {
            let stated = constraint_clause(&blank(member), &StatedClauses::default());
            let expected = format!(
                "Value null at '{member}' failed to satisfy constraint: Member must not be \
                 null"
            );
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {member}: expected {expected:?}, got {stated:?}"
            );
            // A value that IS there and breaks another constraint keeps its own clause.
            let stated = constraint_clause(
                &outside_pattern(member, "not:an:arn"),
                &StatedClauses::default(),
            );
            assert!(
                stated
                    .as_deref()
                    .is_some_and(|said| said.starts_with(&format!("Value at '{member}'"))),
                "case {member} with a value: expected the clause, got {stated:?}"
            );
        }
        // A blank value at every other member states the bound it failed.
        let stated = constraint_clause(&blank("deliverySourceName"), &StatedClauses::default());
        assert_eq!(
            stated.as_deref(),
            Some(
                "Value at 'deliverySourceName' failed to satisfy constraint: Member must have \
                 length greater than or equal to 1"
            ),
            "case a member off the blank-as-null list: expected the bound, got {stated:?}"
        );
    }

    /// A constraint broken by an ELEMENT of a collection is stated once at the collection
    /// member with the element shape's whole set, and two offending elements of one
    /// collection are ONE validation error about that member.
    #[test]
    fn an_elements_constraint_is_stated_once_at_the_collection() {
        let element = |position: usize, kind: ViolationKind| Violation {
            path: format!("accountIdentifiers.{position}.member"),
            kind,
            value: Some("1234567890123".to_string()),
            sensitive: false,
        };
        let expected = "1 validation error detected: Value at 'accountIdentifiers' failed to \
                        satisfy constraint: Member must satisfy constraint: [Member must have \
                        length less than or equal to 12, Member must have length greater than \
                        or equal to 12, Member must satisfy regular expression pattern: \
                        ^\\d{12}$]";
        // (case, the violations the walk found) — one element over the bound, that element
        // outside two of its constraints, and two elements each outside one.
        let rows = vec![
            (
                "one element past the length bound",
                vec![element(1, ViolationKind::MaxLength(12))],
            ),
            (
                "one element breaking two constraints",
                vec![
                    element(1, ViolationKind::MaxLength(12)),
                    element(1, ViolationKind::Pattern(r"^\d{12}$".to_string())),
                ],
            ),
            (
                "two elements each breaking one",
                vec![
                    element(1, ViolationKind::MaxLength(12)),
                    element(2, ViolationKind::Pattern(r"^\d{12}$".to_string())),
                ],
            ),
        ];
        for (case, violations) in rows {
            let stated = served_refusal_message(&refusal_wording("DescribeLogGroups"), &violations);
            assert_eq!(
                stated.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// Every constraint a member broke is reported, each in its own clause, with a `@pattern`
    /// stated as the shape publishes the expression: a token outside the 36..128 characters
    /// its `\S{36,128}` states breaks both its bound and the expression.
    #[test]
    fn every_constraint_a_member_broke_is_reported() {
        const TOKEN_PATTERN: &str = r"^\S{36,128}$";
        for (case, bound, requirement) in [
            (
                "shorter than the minimum",
                ViolationKind::MinLength(36),
                "Member must have length greater than or equal to 36",
            ),
            (
                "longer than the maximum",
                ViolationKind::MaxLength(128),
                "Member must have length less than or equal to 128",
            ),
        ] {
            let violations = [
                Violation {
                    path: "clientToken".to_string(),
                    kind: bound,
                    value: Some("short".to_string()),
                    sensitive: false,
                },
                Violation {
                    path: "clientToken".to_string(),
                    kind: ViolationKind::Pattern(TOKEN_PATTERN.to_string()),
                    value: Some("short".to_string()),
                    sensitive: false,
                },
            ];
            let stated = served_refusal_message(&refusal_wording("PutQueryDefinition"), &violations);
            let expected = format!(
                "2 validation errors detected: Value at 'clientToken' failed to satisfy \
                 constraint: {requirement}; Value at 'clientToken' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: \\S{{36,128}}"
            );
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// The two classes a SURFACE words rather than the operation: an ARN the resource-tagging
    /// surface will not take, and the identifier a pre-flighting operation read as a name or
    /// an ARN — each with the code and the sentence that surface states.
    #[test]
    fn a_surface_words_its_own_identifier_refusals() {
        let pattern_violation = |member: &str, pattern: &str| Violation {
            path: member.to_string(),
            kind: ViolationKind::Pattern(pattern.to_string()),
            value: Some("arn:aws:logs:::*".to_string()),
            sensitive: false,
        };
        // Every operation of the tagging surface: the fixed sentence under the code that
        // surface answers.
        for operation in ["ListTagsForResource", "TagResource", "UntagResource"] {
            let stated = served_refusal(
                &refusal_wording(operation),
                &[pattern_violation("resourceArn", r"^[\w+=/:,.@-]*$")],
            );
            let expected = Some((VALIDATION_EXCEPTION, INVALID_RESOURCE_ARN_MESSAGE));
            let actual = stated
                .as_ref()
                .map(|refused| (refused.code.as_str(), refused.message.as_str()));
            assert_eq!(
                actual, expected,
                "case {operation}: expected {expected:?}, got {actual:?}"
            );
        }
        // The pre-flighting operation: an over-long NAME, an over-long ARN, and a value
        // outside the identifier's character class.
        let over_bound = |value: &str| Violation {
            path: "logGroupIdentifier".to_string(),
            kind: ViolationKind::MaxLength(2048),
            value: Some(value.to_string()),
            sensitive: false,
        };
        for operation in IDENTIFIER_PREFLIGHT_OPERATIONS {
            let wording = refusal_wording(operation);
            let name = served_refusal(&wording, &[over_bound("/aws/long-name")]);
            assert_eq!(
                name.as_ref()
                    .map(|refused| (refused.code.as_str(), refused.message.as_str())),
                Some((
                    INVALID_PARAMETER_EXCEPTION,
                    "Invalid LogGroup or LogStream, both must have length less than or equal \
                     to 512."
                )),
                "case {operation} with an over-long name: got {name:?}"
            );
            let arn = served_refusal(&wording, &[over_bound("arn:aws:logs:::log-group:long")]);
            assert_eq!(
                arn.as_ref()
                    .map(|refused| (refused.code.as_str(), refused.message.as_str())),
                Some((VALIDATION_EXCEPTION, UNPARSABLE_ARN_MESSAGE)),
                "case {operation} with an over-long ARN: got {arn:?}"
            );
            let outside_class = served_refusal(
                &wording,
                &[pattern_violation("logGroupIdentifier", r"^[\w#+=/:,.@-]*$")],
            );
            assert_eq!(
                outside_class
                    .as_ref()
                    .map(|refused| (refused.code.as_str(), refused.message.as_str())),
                Some((
                    VALIDATION_EXCEPTION,
                    "1 validation error detected: Value at 'logGroupIdentifier' failed to \
                     satisfy constraint: Member must satisfy regular expression pattern: \
                     [\\w#+=/:,.@-]*"
                )),
                "case {operation} with an identifier outside the class: got {outside_class:?}"
            );
        }
        // An operation that does NOT pre-flight that member keeps the clause and its own code.
        let stated = served_refusal(
            &refusal_wording("PutTransformer"),
            &[over_bound("/aws/long-name")],
        );
        assert_eq!(
            stated
                .as_ref()
                .map(|refused| (refused.code.as_str(), refused.message.as_str())),
            Some((
                INVALID_PARAMETER_EXCEPTION,
                "1 validation error detected: Value at 'logGroupIdentifier' failed to satisfy \
                 constraint: Member must have length less than or equal to 2048"
            )),
            "case an operation off the pre-flighting surface: got {stated:?}"
        );
    }

    /// A value a surface reads AS AN ARN, or the identifiers a read requires, are refused by
    /// that surface's own pre-flight — whichever modelled constraint the value happens to
    /// break — while an operation off the surface keeps the clause and its own code.
    #[test]
    fn a_preflighted_value_is_refused_as_the_value_it_is_not() {
        let violation = |member: &str, kind: ViolationKind, value: &str| Violation {
            path: member.to_string(),
            kind,
            value: Some(value.to_string()),
            sensitive: false,
        };
        let refused = |operation: &str, violations: &[Violation]| {
            served_refusal(&refusal_wording(operation), violations)
                .map(|refused| (refused.code.to_string(), refused.message.to_string()))
        };

        // The tagging surface reads `resourceArn` as an ARN first, so every constraint class
        // of that member is answered with its one sentence — except an EMPTY value, which
        // holds no ARN to read and keeps the modelled clause under the operation's own code.
        for operation in TAGGING_OPERATIONS {
            for (case, kind) in [
                ("an ARN past the maximum", ViolationKind::MaxLength(1011)),
                (
                    "an ARN outside the class",
                    ViolationKind::Pattern(r"^[\w+=/:,.@-]*$".to_string()),
                ),
            ] {
                let stated = refused(operation, &[violation("resourceArn", kind, "x")]);
                let expected = Some((
                    VALIDATION_EXCEPTION.to_string(),
                    INVALID_RESOURCE_ARN_MESSAGE.to_string(),
                ));
                assert_eq!(
                    stated, expected,
                    "case {operation} with {case}: expected {expected:?}, got {stated:?}"
                );
            }
            let blank = refused(
                operation,
                &[violation("resourceArn", ViolationKind::MinLength(1), "")],
            );
            assert_eq!(
                blank,
                Some((
                    INVALID_PARAMETER_EXCEPTION.to_string(),
                    "1 validation error detected: Value at 'resourceArn' failed to satisfy \
                     constraint: Member must have length greater than or equal to 1"
                        .to_string()
                )),
                "case {operation} with a blank ARN: the empty value keeps its clause, got \
                 {blank:?}"
            );
        }
        // An operation that carries the same member OFF that surface keeps the clause: the
        // resource-policy delete names the resource a policy is attached to by it.
        let stated = refused(
            "DeleteResourcePolicy",
            &[violation(
                "resourceArn",
                ViolationKind::Pattern(r"^[\w+=/:,.@-]*$".to_string()),
                "arn:aws:logs:::*",
            )],
        );
        assert!(
            stated
                .as_ref()
                .is_some_and(|(code, message)| code == INVALID_PARAMETER_EXCEPTION
                    && message.contains("failed to satisfy")),
            "case a resource-policy delete with a resourceArn outside the class: got {stated:?}"
        );

        // A BLANK `logGroupIdentifier` is no name and no ARN, wherever it is carried, while
        // the same member outside another constraint keeps its clause.
        for operation in ["DeleteIndexPolicy", "GetTransformer", "PutDataProtectionPolicy"] {
            let stated = refused(
                operation,
                &[violation(
                    "logGroupIdentifier",
                    ViolationKind::MinLength(1),
                    "",
                )],
            );
            assert_eq!(
                stated,
                Some((
                    VALIDATION_EXCEPTION.to_string(),
                    "LogGroup cannot be empty.".to_string()
                )),
                "case {operation} with a blank logGroupIdentifier: got {stated:?}"
            );
        }

        // A member read as an ARN whose LENGTH is no ARN's is refused as the ARN it is not,
        // wherever that member is carried; the same member outside its character class keeps
        // the clause, which is what the service checks of the value's own text.
        for member in PREFLIGHTED_ARN_MEMBERS {
            for (case, kind) in [
                ("a blank ARN", ViolationKind::MinLength(1)),
                ("an ARN past the maximum", ViolationKind::MaxLength(2048)),
            ] {
                let stated = refused("DeleteLogAnomalyDetector", &[violation(member, kind, "")]);
                assert_eq!(
                    stated,
                    Some((
                        INVALID_PARAMETER_EXCEPTION.to_string(),
                        crate::state::INVALID_ARN_MESSAGE.to_string()
                    )),
                    "case {member} with {case}: got {stated:?}"
                );
            }
            let outside_class = refused(
                "ListLogAnomalyDetectors",
                &[violation(
                    member,
                    ViolationKind::Pattern(r"^[\w#+=/:,.@-]*$".to_string()),
                    "arn:aws:logs:::*",
                )],
            );
            assert!(
                outside_class
                    .as_ref()
                    .is_some_and(|(_code, message)| message.contains("failed to satisfy")),
                "case {member} outside its class: the clause stands, got {outside_class:?}"
            );
        }

        // A read that requires the log groups it reports on to be named states that
        // requirement for a list holding none, and keeps the clause for one that is too long.
        for operation in IDENTIFIERS_REQUIRED_OPERATIONS {
            let stated = refused(
                operation,
                &[violation(
                    "logGroupIdentifiers",
                    ViolationKind::MinLength(1),
                    "0 items",
                )],
            );
            assert_eq!(
                stated,
                Some((
                    VALIDATION_EXCEPTION.to_string(),
                    LOG_GROUP_IDENTIFIERS_REQUIRED_MESSAGE.to_string()
                )),
                "case {operation} naming no log group: got {stated:?}"
            );
            let too_many = refused(
                operation,
                &[violation(
                    "logGroupIdentifiers",
                    ViolationKind::MaxLength(1),
                    "2 items",
                )],
            );
            assert!(
                too_many
                    .as_ref()
                    .is_some_and(|(_code, message)| message.contains("failed to satisfy")),
                "case {operation} naming too many log groups: the clause stands, got {too_many:?}"
            );
        }
        // An operation off that surface keeps the clause for an empty identifier list.
        let stated = refused(
            "DescribeLogGroups",
            &[violation(
                "logGroupIdentifiers",
                ViolationKind::MinLength(1),
                "0 items",
            )],
        );
        assert!(
            stated
                .as_ref()
                .is_some_and(|(_code, message)| message.contains("failed to satisfy")),
            "case an operation off the requiring surface: the clause stands, got {stated:?}"
        );
    }
}
