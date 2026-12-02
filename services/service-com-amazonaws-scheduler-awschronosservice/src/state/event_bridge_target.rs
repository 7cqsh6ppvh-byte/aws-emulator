// SPDX-License-Identifier: CC0-1.0

//! The templated EVENTBRIDGE target: which `Target$Arn` names one, and the constraint
//! the parameters such a target carries have to satisfy when a schedule is WRITTEN.
//!
//! `Target$EventBridgeParameters` is "the templated target type for the EventBridge
//! `PutEvents` API operation", and that parameter block is where the published event's
//! `Source` and `DetailType` come from — both REQUIRED members of it
//! (`EventBridgeParameters$Source`, `$DetailType`). A target may state them in
//! `Target$EventBridgePutEventsV2Parameters` instead, which declares the same two members
//! for the `PutEvents` of the event bus v2 API, so what identifies the published event is
//! read from whichever block states it ([`event_identity`]) and every rule below holds for
//! both.
//!
//! `Source` carries a `@pattern` the request boundary leaves UNAPPLIED: it is written
//! with look-around, which the regex engine that boundary compiles an expression with
//! cannot express, and an expression that does not compile is treated there as matching
//! every value. A constraint the model declares is the service's requirement however it
//! is applied, so the MODEL's own text is applied over the same request
//! ([`unapplied_source_violations`]), by a look-around-capable engine
//! ([`source_matches`]).
//!
//! What it is handed back as, and why that matters: a VIOLATION, stated together with the
//! ones that boundary did find ([`crate::service`]) and worded by the one place that words
//! every constraint clause of this service ([`crate::service::validation`]). A member is
//! held to EVERY constraint it declares on one pass of the request, so a value breaking
//! both its `@length` bound and its expression is refused with both clauses and the
//! counted envelope follows — where a check made in a LATER layer is never reached by such
//! a value at all, since the bound alone has already refused the request, and the clause
//! about the expression is lost.
//!
//! What names an event bus is stated ONCE here ([`names_event_bus`]) and read by the
//! write path and by the dispatch half alike ([`super::invocation`]), so the kind a
//! schedule is accepted as is the kind its occurrence is performed as.

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::constraints::{path, Violation, ViolationKind};
use ::smithy_server_runtime::{Operation, ServerHttpProtocol};

use crate::ops::types::Target;

/// The ARN namespace of Amazon EventBridge, which is the `arnNamespace` of the service
/// whose `PutEvents` carries this kind of invocation.
pub(crate) const EVENTS_ARN_NAMESPACE: &str = "events";

/// The resource TYPE an Amazon EventBridge ARN carries when it names an EVENT BUS.
///
/// That service's ARNs name several kinds of resource (a rule, an archive, an API
/// destination), and `PutEvents` publishes onto a BUS alone, so the type is what decides
/// whether such an ARN names a templated EventBridge target.
const EVENT_BUS_RESOURCE_TYPE: &str = "event-bus";

/// The modelled `@pattern` of `EventBridgeParameters$Source`
/// (`smithy_query(query="shape", shape="com.amazonaws.scheduler#EventBridgeParameters")`).
///
/// The request boundary leaves it UNAPPLIED: the expression is written with look-around —
/// the leading `(?=[/\.\-_A-Za-z0-9]+)` and the negative `(?!aws\.)` — which the regex
/// engine the boundary compiles a pattern with cannot express, and an expression that does
/// not compile is treated there as matching every value. So the constraint is the model's
/// and the check is [`source_matches`], which matches this text as written rather than
/// restating any part of it.
const SOURCE_PATTERN: &str = r"^(?=[/\.\-_A-Za-z0-9]+)((?!aws\.).*)|(\$(\.[\w_-]+(\[(\d+|\*)\])*)*)$";

/// The step budget one match may spend.
///
/// The engine below BACKTRACKS, so a match has no linear-time guarantee in general and
/// the work one request may cost is bounded here rather than left to the shape of the
/// expression. Both inputs are already tame — the expression is a model constant, never
/// request text, and the value reaches this check through the collecting walk's own
/// ceiling — so this is the backstop: a match that exhausts it is answered, never spun
/// on.
const BACKTRACK_LIMIT: usize = 1_000_000;

/// [`SOURCE_PATTERN`] compiled ONCE, by an engine whose syntax HAS look-around
/// (`fancy_regex`, as the sibling service crates that apply an unappliable `@pattern`
/// do), or `None` for an expression even that engine cannot compile.
static SOURCE_EXPRESSION: ::std::sync::LazyLock<Option<::fancy_regex::Regex>> =
    ::std::sync::LazyLock::new(|| {
        ::fancy_regex::RegexBuilder::new(SOURCE_PATTERN)
            .backtrack_limit(BACKTRACK_LIMIT)
            .build()
            .ok()
    });

/// Whether `source` satisfies [`SOURCE_PATTERN`], read as the FIND a Smithy `@pattern`
/// is — the same reading the framework's own check applies — over the MODEL's own text.
///
/// An expression even this engine cannot compile, and a match that exhausts its budget,
/// are both treated as satisfied: a value is never refused because of an expression
/// nothing could evaluate, which is exactly what the boundary does with a pattern it
/// cannot compile.
fn source_matches(source: &str) -> bool {
    SOURCE_EXPRESSION
        .as_ref()
        .is_none_or(|compiled| compiled.is_match(source).unwrap_or(true))
}

/// The member path a clause names the source of `Target$EventBridgeParameters` at: the
/// walk spells a path as the dotted lowerCamel member names from the root of the request,
/// so this is the one that member would have been reported at had the expression
/// compiled.
const SOURCE_PATH: &str = "target.eventBridgeParameters.source";

/// The same path for the source of `Target$EventBridgePutEventsV2Parameters`, the other
/// parameter block of this kind a target states.
const PUT_EVENTS_V2_SOURCE_PATH: &str = "target.eventBridgePutEventsV2Parameters.source";

/// Every member path this constraint is applied at: one per parameter block that declares
/// the member, since the requirement is the MEMBER's and holds in whichever block a target
/// states it.
const SOURCE_PATHS: [&str; 2] = [SOURCE_PATH, PUT_EVENTS_V2_SOURCE_PATH];

/// What a templated EventBridge target states about the event it publishes: the `Source`
/// and `DetailType` its parameters carry, read from whichever parameter block of this
/// kind the target states.
///
/// Both blocks a schedule may state them in — `Target$EventBridgeParameters` and
/// `Target$EventBridgePutEventsV2Parameters` — declare the same two REQUIRED members for
/// the same `PutEvents` call, so what identifies the published event is read here once
/// and the dispatch half ([`super::invocation`]) carries it without caring which block
/// stated it.
pub(crate) struct EventIdentity<'a> {
    /// `EventBridgeParameters$Source` / `EventBridgePutEventsV2Parameters$Source`.
    pub(crate) source: &'a str,
    /// `EventBridgeParameters$DetailType` / `EventBridgePutEventsV2Parameters$DetailType`.
    pub(crate) detail_type: &'a str,
}

/// The event identity `target` states, or `None` for a target stating no parameter block
/// that carries one.
pub(crate) fn event_identity(target: &Target) -> Option<EventIdentity<'_>> {
    if let Some(parameters) = target.event_bridge_parameters.as_ref() {
        return Some(EventIdentity {
            source: &parameters.source,
            detail_type: &parameters.detail_type,
        });
    }
    target
        .event_bridge_put_events_v2_parameters
        .as_ref()
        .map(|parameters| EventIdentity {
            source: &parameters.source,
            detail_type: &parameters.detail_type,
        })
}

/// Whether `parsed` names an EVENT BUS, which is the resource a templated EventBridge
/// target addresses.
pub(crate) fn names_event_bus(parsed: &::service_common::arn::Arn<'_>) -> bool {
    parsed.vendor == EVENTS_ARN_NAMESPACE && parsed.resource_type() == EVENT_BUS_RESOURCE_TYPE
}

/// Whether an operation's input declares the member the parameter blocks carrying a
/// `Source` hang off, read off that operation's own input schema.
///
/// The gate on reading a request at all: an operation whose input cannot carry such a
/// member has no value this constraint is about, so nothing of its request is read for one.
fn declares_a_source(schema: &'static Schema) -> bool {
    schema.members().iter().any(|member| {
        member.member_name().is_some_and(|name| {
            let declared = path::member(name);
            SOURCE_PATHS
                .iter()
                .any(|at| at.split('.').next() == Some(declared.as_str()))
        })
    })
}

/// Every `Source` among `leaves` that is outside the expression its member declares, as the
/// VIOLATION a clause is stated from: the path the validating walk reports the value at, the
/// model's expression as written, and the value as submitted — quoted under the one ceiling
/// a clause of this tree quotes a value up to, so a clause about a value that walk did not
/// report is bounded exactly as one it did.
///
/// `leaves` are the request's own string leaves, each already paired with the path a clause
/// names it by (`service_common::validation::submitted_request_leaves`), so no member and no
/// depth is special here: a path this constraint is applied at ([`SOURCE_PATHS`]) is
/// checked, and every other leaf of the request is the boundary's business.
fn refused_sources(leaves: &[(String, String)]) -> Vec<Violation> {
    leaves
        .iter()
        .filter(|(at, source)| SOURCE_PATHS.contains(&at.as_str()) && !source_matches(source))
        .map(|(at, source)| Violation {
            path: at.clone(),
            kind: ViolationKind::Pattern(SOURCE_PATTERN.to_string()),
            value: Some(::service_common::validation::quoted_echo(source).into_owned()),
            // This model marks no member `@sensitive`, so a clause states the value the
            // caller submitted.
            sensitive: false,
        })
        .collect()
}

/// The violations of `req` the request boundary's own constraint walk will NOT find under
/// the operation `O`: a `Source` outside the expression that member declares, which that
/// walk declares and cannot apply ([`SOURCE_PATTERN`]).
///
/// Handed back structurally, for the refusal path to state together with the clauses that
/// walk did find: a request breaking an expression the boundary skips and a bound it applies
/// is ONE counted refusal carrying both clauses. Empty for an operation whose input cannot
/// carry such a member, for a body the codec cannot open — a refusal the walk itself already
/// states — and for every request whose sources satisfy the expression.
pub(crate) fn unapplied_source_violations<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Vec<Violation> {
    if !declares_a_source(O::INPUT_SCHEMA) {
        return Vec::new();
    }
    refused_sources(&::service_common::validation::submitted_request_leaves::<O>(
        protocol, req,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        EventBridgeParameters, EventBridgePutEventsV2Parameters,
        EventBridgePutRawEventsParameters,
    };

    /// A target naming `arn`, with the parameters and input a row states.
    fn target(arn: &str, parameters: bool, input: Option<&str>) -> Target {
        Target {
            arn: arn.to_string(),
            role_arn: "arn:aws:iam::000000000000:role/scheduled".to_string(),
            input: input.map(ToString::to_string),
            event_bridge_parameters: parameters.then(|| EventBridgeParameters {
                detail_type: "Nightly Roll-Up".to_string(),
                source: "orders.nightly".to_string(),
            }),
            ..Target::default()
        }
    }

    /// The same target with `source` as the value of the one member under test.
    fn sourced(arn: &str, source: &str) -> Target {
        let stated = target(arn, true, None);
        Target {
            event_bridge_parameters: Some(EventBridgeParameters {
                detail_type: "Nightly Roll-Up".to_string(),
                source: source.to_string(),
            }),
            ..stated
        }
    }

    /// The same target stating its source in the v2 `PutEvents` block instead, which
    /// declares the same two members for the same call.
    fn v2_sourced(arn: &str, source: &str) -> Target {
        Target {
            event_bridge_parameters: None,
            event_bridge_put_events_v2_parameters: Some(EventBridgePutEventsV2Parameters {
                detail_type: "Nightly Roll-Up".to_string(),
                source: source.to_string(),
            }),
            ..target(arn, false, None)
        }
    }

    /// An event bus is named by an `events` ARN whose resource type is `event-bus`, and
    /// by nothing else: the rows differ along the vendor and along the resource type,
    /// including the other kinds of resource that service's own ARNs name.
    #[test]
    fn an_event_bus_is_named_by_the_resource_type_of_an_eventbridge_arn() {
        // (case, the ARN, whether it names an event bus)
        let rows: [(&str, &str, bool); 7] = [
            (
                "a bus of the account's own",
                "arn:aws:events:eu-west-2:000000000000:event-bus/orders",
                true,
            ),
            (
                "the default bus",
                "arn:aws:events:us-east-1:000000000000:event-bus/default",
                true,
            ),
            (
                "a partner bus, whose name carries separators",
                "arn:aws:events:us-east-1:000000000000:event-bus/aws.partner/example.com/1/stream",
                true,
            ),
            (
                "a rule of the same service",
                "arn:aws:events:eu-west-2:000000000000:rule/orders/nightly",
                false,
            ),
            (
                "an API destination of the same service",
                "arn:aws:events:eu-west-2:000000000000:api-destination/orders/1",
                false,
            ),
            (
                "a queue",
                "arn:aws:sqs:eu-west-2:000000000000:orders",
                false,
            ),
            (
                "a universal target, which names a call rather than a resource",
                "arn:aws:scheduler:::aws-sdk:sqs:sendMessage",
                false,
            ),
        ];

        for (case, arn, expected) in rows {
            let parsed =
                ::service_common::arn::parse(arn).unwrap_or_else(|| panic!("case {case:?}: {arn}"));
            assert_eq!(
                names_event_bus(&parsed),
                expected,
                "case {case:?}: expected names_event_bus={expected} for {arn}"
            );
        }
    }

    /// One leaf of a request: the path the validating walk reports it at, and the value.
    fn leaf(at: &str, value: &str) -> (String, String) {
        (at.to_string(), value.to_string())
    }

    /// What this layer refuses, over a SET of requests rather than one: the rows differ
    /// along WHICH parameter block states the source, along the value it states, along
    /// whether such parameters are stated at all, and along the other members a request
    /// carries beside them.
    #[test]
    fn a_source_outside_the_expression_is_refused_wherever_the_request_states_it() {
        /// One row: the case, the request's leaves, and the paths refused.
        type LeavesRow = (&'static str, Vec<(String, String)>, Vec<&'static str>);
        // (case, the request's leaves, the paths refused)
        let rows: [LeavesRow; 8] = [
            (
                "a source satisfying the expression",
                vec![leaf(SOURCE_PATH, "orders.nightly")],
                vec![],
            ),
            (
                "a source claiming the reserved namespace",
                vec![leaf(SOURCE_PATH, "aws.scheduler")],
                vec![SOURCE_PATH],
            ),
            (
                "a source opening outside the character class",
                vec![leaf(SOURCE_PATH, " orders")],
                vec![SOURCE_PATH],
            ),
            (
                // The same member in the OTHER block that declares it: the rule is the
                // member's, so it holds in whichever block a request states it.
                "a v2 source claiming the reserved namespace",
                vec![leaf(PUT_EVENTS_V2_SOURCE_PATH, "aws.scheduler")],
                vec![PUT_EVENTS_V2_SOURCE_PATH],
            ),
            (
                "a v2 source satisfying the expression",
                vec![leaf(PUT_EVENTS_V2_SOURCE_PATH, "returns.intake")],
                vec![],
            ),
            (
                "both blocks stating a source outside the expression",
                vec![
                    leaf(SOURCE_PATH, "aws.scheduler"),
                    leaf(PUT_EVENTS_V2_SOURCE_PATH, "aws.events"),
                ],
                vec![SOURCE_PATH, PUT_EVENTS_V2_SOURCE_PATH],
            ),
            (
                // Another kind's parameters, and the members every target carries, are no
                // business of this rule: the boundary has already answered for them.
                "a request stating none of this kind's parameters",
                vec![
                    leaf("target.arn", "arn:aws:sqs:eu-west-2:000000000000:orders.fifo"),
                    leaf("target.sqsParameters.messageGroupId", "aws.orders"),
                    leaf("name", "aws.nightly"),
                ],
                vec![],
            ),
            (
                // The sibling member of the same block, which declares no expression at
                // all: a value the source's expression would refuse is accepted there.
                "a detail type the source's expression would not admit",
                vec![leaf("target.eventBridgeParameters.detailType", "aws.detail")],
                vec![],
            ),
        ];

        for (case, leaves, refused) in rows {
            let stated: Vec<String> = refused_sources(&leaves)
                .into_iter()
                .map(|violation| violation.path)
                .collect();
            let expected: Vec<String> = refused.iter().map(|at| (*at).to_string()).collect();
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the sources refused at {expected:?}, got {stated:?}"
            );
        }
    }

    /// The `@pattern` `Source` declares, over a SET of values rather than one: the rows
    /// walk both branches of the expression — the opening character class and the reserved
    /// namespace its look-ahead excludes, and the reference path the other branch admits —
    /// including the near misses of that namespace, which it does NOT exclude.
    #[test]
    fn a_source_must_satisfy_the_expression_its_member_declares() {
        // (case, the value, whether the expression admits it)
        let rows: [(&str, &str, bool); 13] = [
            ("a custom namespace", "orders.nightly", true),
            ("a single word", "orders", true),
            ("a path-like namespace", "/orders/nightly", true),
            ("a value opening with a separator", "-orders", true),
            ("a digit", "1", true),
            ("the reserved namespace", "aws.scheduler", false),
            ("the reserved namespace alone", "aws.", false),
            // The look-ahead is anchored at the start: the same letters without the dot,
            // and the namespace INSIDE the value, are not the reserved prefix.
            ("the reserved letters without the dot", "aws", true),
            ("a word opening with the reserved letters", "awsome.orders", true),
            ("the reserved namespace inside the value", "my.aws.orders", true),
            ("a value opening with a character outside the class", " orders", false),
            // The other branch: a reference path, which the input transformer's own
            // vocabulary states and which may stand where a source does.
            ("a reference path", "$.detail.source[0]", true),
            // `[\w_-]` is Unicode-aware in the syntax the model's expression is written
            // against, so a step carrying a letter beyond ASCII is one the expression
            // admits — the engine applies that text as written rather than a narrower
            // reading of it.
            ("a reference path whose step is not ASCII", "$.caf\u{e9}", true),
        ];

        for (case, value, admitted) in rows {
            assert_eq!(
                source_matches(value),
                admitted,
                "case {case:?}: expected the expression to admit={admitted} for {value:?}"
            );
        }
    }

    /// A refused source is stated as the VIOLATION every constraint clause of this service
    /// is worded from: the model's expression as written, the path of the MEMBER that
    /// carried the value, and the value as submitted.
    ///
    /// The rows differ along which parameter block states the source, so each is reported
    /// at its own member path rather than at one of them for both.
    #[test]
    fn a_refused_source_is_stated_as_a_constraint_violation() {
        const RESERVED: &str = "aws.scheduler";
        // (case, the path the request stated the source at)
        let rows: [(&str, &str); 2] = [
            ("a source of the block modelled first", SOURCE_PATH),
            ("a source of the v2 PutEvents block", PUT_EVENTS_V2_SOURCE_PATH),
        ];

        for (case, at) in rows {
            let stated = refused_sources(&[leaf(at, RESERVED)]);
            assert_eq!(
                stated,
                vec![Violation {
                    path: at.to_string(),
                    kind: ViolationKind::Pattern(SOURCE_PATTERN.to_string()),
                    value: Some(RESERVED.to_string()),
                    sensitive: false,
                }],
                "case {case:?}: expected the clause stated at {at:?}, got {stated:?}"
            );
        }
    }

    /// The gate on reading a request at all: an operation whose input declares the member
    /// those parameter blocks hang off is read for a source, and one whose input cannot
    /// carry such a member is not read at all.
    ///
    /// The rows are read off the MODEL's own input schemas rather than from a list of
    /// member names: `Target` is a member of the two writes alone
    /// (`smithy_query(query="operation", operation="CreateSchedule,UpdateSchedule")`).
    #[test]
    fn only_an_operation_whose_input_can_carry_a_source_is_read_for_one() {
        // (case, the operation's input schema, whether it can carry a source)
        let rows: [(&str, &'static Schema, bool); 6] = [
            (
                "CreateSchedule",
                crate::ops::types::CREATE_SCHEDULE_INPUT_SCHEMA,
                true,
            ),
            (
                "UpdateSchedule",
                crate::ops::types::UPDATE_SCHEDULE_INPUT_SCHEMA,
                true,
            ),
            (
                "CreateScheduleGroup",
                crate::ops::types::CREATE_SCHEDULE_GROUP_INPUT_SCHEMA,
                false,
            ),
            (
                "GetSchedule",
                crate::ops::types::GET_SCHEDULE_INPUT_SCHEMA,
                false,
            ),
            (
                "DeleteSchedule",
                crate::ops::types::DELETE_SCHEDULE_INPUT_SCHEMA,
                false,
            ),
            (
                "TagResource",
                crate::ops::types::TAG_RESOURCE_INPUT_SCHEMA,
                false,
            ),
        ];

        for (case, schema, carries) in rows {
            assert_eq!(
                declares_a_source(schema),
                carries,
                "case {case:?}: expected an input that can carry a source={carries}"
            );
        }
    }

    /// What identifies the published event is read from whichever block states it, and a
    /// target stating no such block states no identity at all.
    #[test]
    fn the_event_identity_is_read_from_whichever_block_states_it() {
        /// One row: the case, the target, and the source and detail type it states.
        type IdentityRow = (&'static str, Target, Option<(&'static str, &'static str)>);
        const BUS: &str = "arn:aws:events:eu-west-2:000000000000:event-bus/orders";
        let rows: [IdentityRow; 4] = [
            (
                "the block modelled first",
                sourced(BUS, "orders.nightly"),
                Some(("orders.nightly", "Nightly Roll-Up")),
            ),
            (
                "the v2 PutEvents block",
                v2_sourced(BUS, "returns.intake"),
                Some(("returns.intake", "Nightly Roll-Up")),
            ),
            (
                "the raw-events block, which carries neither",
                Target {
                    event_bridge_put_raw_events_parameters: Some(
                        EventBridgePutRawEventsParameters {
                            metadata: Some(
                                [("tenant".to_string(), "acme".to_string())]
                                    .into_iter()
                                    .collect(),
                            ),
                        },
                    ),
                    ..target(BUS, false, None)
                },
                None,
            ),
            (
                "no parameters of this kind at all",
                target(BUS, false, None),
                None,
            ),
        ];

        for (case, target, expected) in rows {
            let stated = event_identity(&target)
                .map(|identity| (identity.source.to_string(), identity.detail_type.to_string()));
            let stated = stated
                .as_ref()
                .map(|(source, detail_type)| (source.as_str(), detail_type.as_str()));
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the identity {expected:?}, got {stated:?}"
            );
        }
    }
}
