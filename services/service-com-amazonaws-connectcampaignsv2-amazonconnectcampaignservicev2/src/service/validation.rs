// SPDX-License-Identifier: CC0-1.0

//! How this service STATES a request that failed the rules its model declares.
//!
//! A modelled constraint is weighed at the request boundary, so a value outside one never
//! reaches a handler and the refusal is worded here instead ([`refusal`], reached from
//! [`crate::service::EmulatedService::override_refusal`]). The same wording is what a
//! HANDLER answers with when it weighs a leaf the boundary walk cannot reach ([`stated`],
//! called by the checks on [`crate::state`]), so which layer refused a value is not
//! something a caller can tell.
//!
//! WHAT is enforced is always the model's, and every sentence — the envelope, the member
//! paths, each requirement, the grouping of a collection element's constraint set and the
//! rendering of a `@pattern` — is the fleet's one home for it
//! ([`::service_common::validation_message`] and [`::service_common::validation`]), so a
//! clause this service states cannot drift from another service's for the same constraint.
//! A refusal that carries no clause at all reaches none of this: a member the request does
//! not carry never became the input, so the layer that READS a request answers it
//! ([`super::error_type_locator`]) and [`refusal`] hands that answer back before wording
//! anything. Four things about a clause are this API's own, and they are all this module
//! holds:
//!
//! * a `@pattern` is quoted as the expression BODY, without the anchors the model writes
//!   around it ([`::service_common::validation::unanchored`], re-exported here as
//!   [`unanchored`] for the handler-side clauses and the suites that pin them);
//! * the Amazon Connect instance id is never echoed: the member that carries one is named,
//!   its value is not ([`carries_connect_instance_id`]);
//! * a value the refusal cannot state as the caller SENT it — one the framework's own walk
//!   elided into a prefix plus its byte count, because it is too long to quote — is not
//!   stated at all: the clause names the member and the requirement alone
//!   ([`elides_the_submitted_value`]);
//! * a value outside an ENUMERATED type's set is refused by naming the member and the set
//!   alone, with the set stated in ascending order and the rejected value not echoed
//!   ([`enum_value_set`]);
//! * a violation of a constraint on an ELEMENT of a list of scalars is reported against the
//!   LIST member, quoting the list and nesting the element shape's whole constraint set,
//!   which the shared renderer reads off this service's own input schemas
//!   ([`input_schemas`]) — and those same schemas are what say which members are LISTS, so a
//!   clause about an entry of a MAP member is never grouped there however its key is
//!   spelled;
//!
//! and one operation's refusal body is double-encoded: every validation failure of
//! `PutOutboundRequestBatch` carries the whole envelope nested in a `{ "message": … }` JSON
//! document ([`in_json_document`]), whichever member of its input failed — the envelope is a
//! fact of the OPERATION that was addressed, so the choice is keyed on the operation the
//! request was routed to ([`double_encodes_its_refusal`]) and on nothing a violation carries.

use ::aws_smithy_schema::Schema;
use ::service_common::validation::{list_of_element, rendered_list};
use ::service_common::validation_message::in_sorted_enum_order;
use ::smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};
use ::std::collections::HashSet;

/// A `@pattern` as a refusal of this service quotes it: the expression body, without the
/// anchors the model writes around it.
///
/// The fleet's own rendering, re-exported rather than restated, so the clauses this
/// service's handlers compose and the ones its boundary states quote one expression one way.
pub use ::service_common::validation::unanchored;

/// The member a request carries its Amazon Connect instance id in, as every operation that
/// takes one spells it (`connectInstanceId`, from `smithy_query(query="operation",
/// operation="CreateCampaign")`).
const CONNECT_INSTANCE_ID_MEMBER: &str = "connectInstanceId";

/// The one OTHER place an Amazon Connect instance id arrives: `ListCampaigns`' instance
/// filter, whose `value` targets the same `InstanceId` shape
/// (`smithy_query(query="shape", shape="InstanceIdFilter")`).
const INSTANCE_ID_FILTER_VALUE: &str = "filters.instanceIdFilter.value";

/// Whether the member at `path` carries an Amazon Connect instance id, whose value this
/// service does not echo back.
fn carries_connect_instance_id(path: &str) -> bool {
    path == INSTANCE_ID_FILTER_VALUE || path.rsplit('.').next() == Some(CONNECT_INSTANCE_ID_MEMBER)
}

/// The operation whose refusal body AWS double-encodes, as this service's routing table
/// names it (`smithy_query(query="operation", operation="PutOutboundRequestBatch")`).
///
/// The envelope belongs to the OPERATION and not to a member of its input: a refusal of its
/// `id` path label and a refusal of a member inside its batch are the same operation
/// answering the same `ValidationException`, so a client that decodes `Error.Message` to
/// reach the clause decodes both. Which operation a request was routed to is read off the
/// scope the layer this service serves every routed request through opens
/// ([`crate::service::served_operation`]), because the refusal seam itself is handed the
/// violations alone.
const DOUBLE_ENCODED_REFUSAL_OPERATION: &str = "PutOutboundRequestBatch";

/// Every INPUT shape of this service, as the generated schema statics.
///
/// All of them, not the ones one report happened to cite: an element constraint set is a
/// property of an input shape, so leaving an operation out would silently word its
/// collection clauses with only the constraints that failed. Regenerate with
/// `grep -h 'INPUT_SCHEMA: &' src/ops/*.rs`, which names exactly these statics.
fn input_schemas() -> Vec<&'static Schema> {
    use crate::ops::types as t;
    vec![
        t::CREATE_CAMPAIGN_INPUT_SCHEMA,
        t::DELETE_CAMPAIGN_CHANNEL_SUBTYPE_CONFIG_INPUT_SCHEMA,
        t::DELETE_CAMPAIGN_COMMUNICATION_LIMITS_INPUT_SCHEMA,
        t::DELETE_CAMPAIGN_COMMUNICATION_TIME_INPUT_SCHEMA,
        t::DELETE_CAMPAIGN_ENTRY_LIMITS_INPUT_SCHEMA,
        t::DELETE_CAMPAIGN_INPUT_SCHEMA,
        t::DELETE_CONNECT_INSTANCE_CONFIG_INPUT_SCHEMA,
        t::DELETE_CONNECT_INSTANCE_INTEGRATION_INPUT_SCHEMA,
        t::DELETE_INSTANCE_ONBOARDING_JOB_INPUT_SCHEMA,
        t::DESCRIBE_CAMPAIGN_INPUT_SCHEMA,
        t::GET_CAMPAIGN_STATE_BATCH_INPUT_SCHEMA,
        t::GET_CAMPAIGN_STATE_INPUT_SCHEMA,
        t::GET_CONNECT_INSTANCE_CONFIG_INPUT_SCHEMA,
        t::GET_INSTANCE_COMMUNICATION_LIMITS_INPUT_SCHEMA,
        t::GET_INSTANCE_ONBOARDING_JOB_STATUS_INPUT_SCHEMA,
        t::LIST_CAMPAIGNS_INPUT_SCHEMA,
        t::LIST_CONNECT_INSTANCE_INTEGRATIONS_INPUT_SCHEMA,
        t::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        t::PAUSE_CAMPAIGN_INPUT_SCHEMA,
        t::PUT_CONNECT_INSTANCE_INTEGRATION_INPUT_SCHEMA,
        t::PUT_INSTANCE_COMMUNICATION_LIMITS_INPUT_SCHEMA,
        t::PUT_OUTBOUND_REQUEST_BATCH_INPUT_SCHEMA,
        t::PUT_PROFILE_OUTBOUND_REQUEST_BATCH_INPUT_SCHEMA,
        t::RESUME_CAMPAIGN_INPUT_SCHEMA,
        t::START_CAMPAIGN_INPUT_SCHEMA,
        t::START_INSTANCE_ONBOARDING_JOB_INPUT_SCHEMA,
        t::STOP_CAMPAIGN_INPUT_SCHEMA,
        t::TAG_RESOURCE_INPUT_SCHEMA,
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_CHANNEL_SUBTYPE_CONFIG_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_COMMUNICATION_LIMITS_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_COMMUNICATION_TIME_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_ENTRY_LIMITS_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_FLOW_ASSOCIATION_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_NAME_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_SCHEDULE_INPUT_SCHEMA,
        t::UPDATE_CAMPAIGN_SOURCE_INPUT_SCHEMA,
    ]
}

/// The list a clause stated at the collection member `collection` quotes: the elements the
/// refusal NAMES, in request order, rendered the way AWS echoes a list-valued member
/// ([`rendered_list`]).
///
/// The elements come from the violations because this seam is handed those alone: the walk
/// reports one violation per offending element and carries nothing of the elements it
/// accepted, and `Service::override_refusal` is not given the request to read them from. One
/// element that broke two of its shape's constraints is named once, and the positions the
/// walk spells are what puts them in order.
fn quoted_collection(collection: &str, violations: &[Violation]) -> Option<String> {
    let mut elements: Vec<(usize, &str)> = violations
        .iter()
        .filter(|violation| list_of_element(&violation.path) == Some(collection))
        .filter_map(|violation| {
            let position = violation
                .path
                .trim_end_matches(".member")
                .rsplit('.')
                .next()?
                .parse::<usize>()
                .ok()?;
            Some((position, violation.value.as_deref().unwrap_or("null")))
        })
        .collect();
    if elements.is_empty() {
        return None;
    }
    elements.sort_by_key(|(position, _)| *position);
    elements.dedup_by_key(|(position, _)| *position);
    let rendered: Vec<&str> = elements.into_iter().map(|(_, value)| value).collect();
    Some(rendered_list(&rendered))
}

/// Whether a refusal of `operation` is the one whose body this service double-encodes.
///
/// `None` — a refusal raised where no operation was being served, which the router answers
/// before this service is asked anything — keeps the bare envelope: no operation's wording
/// applies to it.
fn double_encodes_its_refusal(operation: Option<&str>) -> bool {
    operation == Some(DOUBLE_ENCODED_REFUSAL_OPERATION)
}

/// `message` as the body this service double-encodes a refusal in: the envelope nested in a
/// one-member JSON document, with the padding AWS writes around it.
///
/// `PutOutboundRequestBatch` is the one operation whose validation failures carry this
/// envelope — all of them, whichever member of its input failed — so a client reading any
/// refusal of that operation decodes `Error.Message` to reach the clause.
///
/// The nesting is the INTERPOLATION the recorded refusal of this operation shows, not a
/// second serialization of the message: the recorded document carries the `@pattern`'s own
/// backslash (`[a-zA-Z0-9_\-.]*`) as it stands inside the quoted member, which escaping the
/// nested text would turn into a sequence AWS does not state. The response this travels in
/// is encoded by the protocol's own serializer, which escapes the whole message, so the
/// document reaches a client exactly as AWS sends one.
pub fn in_json_document(message: &str) -> String {
    format!("{{ \"message\": \"{message}\" }}")
}

/// How this service states a value outside an ENUMERATED type's set: `violation` with that
/// type's values in ascending order.
///
/// Two things are this API's own about such a clause, and both hold for every enumerated
/// member of every operation rather than for a table of them:
///
/// * the set is stated in ASCENDING order over the values themselves
///   ([`in_sorted_enum_order`], the fleet's one home for that order), not in the order this
///   service's model happens to declare them in, so one type reads the same whatever order a
///   model revision lists it in;
/// * the rejected value is NOT echoed — the clause names the member and the set the value
///   had to come from and nothing else — which is what [`withholds_value_at`] collects the
///   member paths of.
fn enum_value_set(violation: &Violation) -> Violation {
    in_sorted_enum_order(violation)
}

/// Whether the clause `violation` states carries a value this service cannot state as the
/// caller SENT it: the framework's own elision of a value too long to quote — a byte-bounded
/// prefix followed by the marker naming the whole value's length, read by the one shared
/// rule for telling that marker from a value that merely ends in those characters
/// ([`::service_common::validation::named_byte_count`]).
///
/// Such a clause states NO value: the elision is wire text AWS never emits, and the recorded
/// refusal of a value past a `@length` maximum names the member and the requirement alone.
/// It is the value's SIZE that decides it and not which member carried it, so it holds for
/// every constrained member of every operation.
fn elides_the_submitted_value(violation: &Violation) -> bool {
    violation.value.as_deref().is_some_and(|stored| {
        ::service_common::validation::named_byte_count(stored).is_some()
    })
}

/// The member paths whose clause states no value at all: every member a refusal weighed
/// against an ENUMERATED type's set (see [`enum_value_set`]) and every member whose value the
/// framework elided ([`elides_the_submitted_value`]), beside the ones that carry an
/// Amazon Connect instance id ([`carries_connect_instance_id`]).
///
/// A set of PATHS because that is what the shared renderer asks about, built from the
/// violations by the CONSTRAINT each one broke and by the value each one holds: a member is
/// weighed against one type, so the readings cannot disagree about a path.
fn withholds_value_at(violations: &[Violation]) -> HashSet<&str> {
    violations
        .iter()
        .filter(|violation| {
            matches!(violation.kind, ViolationKind::EnumValue(_))
                || elides_the_submitted_value(violation)
        })
        .map(|violation| violation.path.as_str())
        .collect()
}

/// How this service states `refusal`, or `None` to keep the framework's own wording.
///
/// Only a refusal of the request's VALUES is reworded; an authentication refusal says
/// nothing about a member and is left to the framework, which the shared renderer decides.
pub fn refusal(refusal: &Refusal) -> Option<Refused> {
    // The operation the request being served was routed to, which is what decides the
    // envelope ([`double_encodes_its_refusal`]) and is the one thing about a refusal this
    // seam is not handed; the wording itself is the violations' alone, so it is stated by
    // [`refusal_of`] for an operation named rather than read.
    refusal_of(
        refusal,
        ::service_common::restated_refusal::served_operation().as_deref(),
    )
}

/// [`refusal`] for a request routed to `operation`, or `None` to keep the framework's own
/// wording.
fn refusal_of(refusal: &Refusal, operation: Option<&str>) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    // WHICH LAYER refused the request is decided first: a member the request does not carry
    // never became the operation's input, so the layer that READS a request answers it with
    // its own error type and no payload (see [`super::error_type_locator`], whose rule this
    // delegates to), and nothing below is reached.
    if let Some(refused) = ::service_common::serialization_refusal::refused(violations) {
        return Some(refused);
    }
    // Each clause's enumerated set is re-ordered BEFORE the envelope is rendered, and the
    // members stated without a value are collected off the same violations, so one walk
    // decides both halves of what an enum clause reads like.
    let restated: Vec<Violation> = violations.iter().map(enum_value_set).collect();
    let withheld = withholds_value_at(&restated);
    let stated =
        ::service_common::validation_message::aws_validation_refusal_over_elements_quoting_withholding(
            &Refusal::Invalid(restated.clone()),
            &input_schemas(),
            unanchored,
            |collection| quoted_collection(collection, violations),
            |path| withheld.contains(path) || carries_connect_instance_id(path),
        )?;
    if double_encodes_its_refusal(operation) {
        return Some(Refused {
            message: in_json_document(&stated.message),
            ..stated
        });
    }
    Some(stated)
}

/// `violations` as the message a `ValidationException` carries, or `None` when there is
/// nothing to state — the same wording [`refusal`] gives the boundary, for a HANDLER that
/// weighs a leaf the boundary walk cannot reach (a map's key, a value behind a union
/// member).
pub fn stated(violations: &[Violation]) -> Option<String> {
    refusal(&Refusal::Invalid(violations.to_vec())).map(|refused| refused.message)
}

#[cfg(test)]
mod tests {
    use ::smithy_server_runtime::ViolationKind;

    use super::*;

    /// A violation of `kind` at `path`, holding `value`.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// RULE: a member carrying an Amazon Connect instance id is named without its value;
    /// every other member's value is echoed. The rows span the two members of this service's
    /// inputs that carry one and the members that do not.
    #[test]
    fn the_connect_instance_id_is_never_echoed() {
        let rows: [(&str, bool); 5] = [
            ("connectInstanceId", true),
            ("filters.instanceIdFilter.value", true),
            ("name", false),
            ("id", false),
            ("outboundRequests.1.member.clientToken", false),
        ];
        for (path, elided) in rows {
            let stated = stated(&[violation(
                path,
                ViolationKind::Pattern("^[a-z]+$".to_string()),
                Some("not a valid value!"),
            )])
            .expect("a refusal is stated");
            assert_eq!(
                !stated.contains("not a valid value!"),
                elided,
                "case {path:?}: expected the value {}, got {stated:?}",
                if elided { "elided" } else { "echoed" }
            );
            assert!(
                stated.contains(&format!("at '{path}'")),
                "case {path:?}: expected the clause to name the member, got {stated:?}"
            );
        }
    }

    /// RULE: a constraint violation on an element of a list of scalars is stated against the
    /// LIST member, quoting the list and nesting the element shape's whole constraint set as
    /// the model declares it. The rows span the number of elements that failed and the order
    /// the walk reported them in.
    #[test]
    fn a_scalar_lists_elements_are_stated_against_the_list() {
        let one_bad_id = stated(&[violation(
            "campaignIds.1.member",
            ViolationKind::Pattern(crate::state::CAMPAIGN_ID_PATTERN.to_string()),
            Some("not a valid id!"),
        )])
        .expect("a refusal is stated");
        assert_eq!(
            one_bad_id,
            "1 validation error detected: Value '[not a valid id!]' at 'campaignIds' failed to \
             satisfy constraint: Member must satisfy constraint: [Member must have length less \
             than or equal to 256, Member must have length greater than or equal to 1, Member \
             must satisfy regular expression pattern: [-:/a-zA-Z0-9]+]",
            "case \"one bad campaign id\": got {one_bad_id:?}"
        );

        // Two elements failing is still ONE clause about the list, naming both in request
        // order whichever order the walk reported them in.
        let two_bad_ids = stated(&[
            violation("campaignIds.2.member", ViolationKind::MinLength(1), Some("")),
            violation(
                "campaignIds.1.member",
                ViolationKind::Pattern(crate::state::CAMPAIGN_ID_PATTERN.to_string()),
                Some("bad id!"),
            ),
        ])
        .expect("a refusal is stated");
        assert!(
            two_bad_ids.starts_with("1 validation error detected: Value '[bad id!, ]' at 'campaignIds'"),
            "case \"two bad campaign ids\": got {two_bad_ids:?}"
        );

        // A list no input shape of this service declares keeps the framework's per-element
        // clause: the set a grouped clause nests is read off the model, so there is none to
        // state.
        let unknown_list = stated(&[violation(
            "someOtherList.1.member",
            ViolationKind::MinLength(1),
            Some(""),
        )])
        .expect("a refusal is stated");
        assert!(
            unknown_list.contains("at 'someOtherList.1.member'"),
            "case \"a list no input shape declares\": got {unknown_list:?}"
        );
    }

    /// The message this service states for `violations` on a request routed to `operation`
    /// — [`stated`] for an operation NAMED rather than read off the scope a served request
    /// opens, which is what lets these rows span the operations.
    fn stated_for(operation: Option<&str>, violations: &[Violation]) -> String {
        refusal_of(&Refusal::Invalid(violations.to_vec()), operation)
            .expect("a refusal is stated")
            .message
    }

    /// `ClientToken`'s modelled `@pattern`, as the model anchors it.
    const CLIENT_TOKEN_PATTERN: &str = r"^[a-zA-Z0-9_\-.]*$";

    /// One row of [`the_double_encoded_envelope_follows_the_served_operation`]: the
    /// operation the request was routed to, the one member its refusal names with the value
    /// it carried and the anchored `@pattern` it failed, and whether that operation's
    /// refusal body is the JSON document.
    struct Row {
        case: &'static str,
        operation: Option<&'static str>,
        path: &'static str,
        value: &'static str,
        pattern: &'static str,
        double_encoded: bool,
    }

    /// RULE: EVERY validation failure of the one operation whose refusal body AWS
    /// double-encodes arrives nested in a `{ "message": … }` JSON document — whichever
    /// member of that operation's input the clause names — and no other operation's does.
    ///
    /// The rows differ along what the rule generalises over: the operation that was served,
    /// and which member of its input the refusal names (a `@httpLabel` resolved from the
    /// URI, and a member inside the batch the body carries). The last row is a refusal
    /// raised where no operation was being served at all.
    #[test]
    fn the_double_encoded_envelope_follows_the_served_operation() {
        // (the operation served, the member the clause names, its value, the anchored
        // pattern it failed, whether the refusal is double-encoded)
        let rows: [Row; 6] = [
            Row {
                case: "the batch's id path label",
                operation: Some("PutOutboundRequestBatch"),
                path: "id",
                value: "not!an!id",
                pattern: crate::state::CAMPAIGN_ID_PATTERN,
                double_encoded: true,
            },
            Row {
                case: "the batch's client token",
                operation: Some("PutOutboundRequestBatch"),
                path: "outboundRequests.1.member.clientToken",
                value: "bad token!",
                pattern: CLIENT_TOKEN_PATTERN,
                double_encoded: true,
            },
            Row {
                case: "the profile batch's id path label",
                operation: Some("PutProfileOutboundRequestBatch"),
                path: "id",
                value: "not!an!id",
                pattern: crate::state::CAMPAIGN_ID_PATTERN,
                double_encoded: false,
            },
            Row {
                case: "the profile batch's client token",
                operation: Some("PutProfileOutboundRequestBatch"),
                path: "profileOutboundRequests.1.member.clientToken",
                value: "bad token!",
                pattern: CLIENT_TOKEN_PATTERN,
                double_encoded: false,
            },
            Row {
                case: "a campaign read's id path label",
                operation: Some("DescribeCampaign"),
                path: "id",
                value: "not!an!id",
                pattern: crate::state::CAMPAIGN_ID_PATTERN,
                double_encoded: false,
            },
            Row {
                case: "no operation served",
                operation: None,
                path: "outboundRequests.1.member.clientToken",
                value: "bad token!",
                pattern: CLIENT_TOKEN_PATTERN,
                double_encoded: false,
            },
        ];

        for row in rows {
            let Row {
                case,
                operation,
                path,
                value,
                pattern,
                double_encoded,
            } = row;
            let stated = stated_for(
                operation,
                &[violation(
                    path,
                    ViolationKind::Pattern(pattern.to_string()),
                    Some(value),
                )],
            );
            // The clause itself, spelled out here rather than read back out of the
            // implementation, so a row pins the wording and not merely the nesting.
            let clause = format!(
                "1 validation error detected: Value '{value}' at '{path}' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: {}",
                pattern.trim_start_matches('^').trim_end_matches('$')
            );
            let expected = if double_encoded {
                format!("{{ \"message\": \"{clause}\" }}")
            } else {
                clause
            };
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: nothing to state is no refusal, and an authentication refusal keeps the
    /// framework's wording.
    #[test]
    fn only_a_value_refusal_is_reworded() {
        assert_eq!(
            stated(&[]),
            None,
            "case \"no violations\": expected no message"
        );
        assert_eq!(
            refusal(&Refusal::Unauthenticated),
            None,
            "case \"an unauthenticated caller\": expected the framework's wording"
        );
        let chosen = refusal(&Refusal::Invalid(vec![violation(
            "name",
            ViolationKind::MissingRequiredMember,
            None,
        )]));
        assert_eq!(
            chosen.map(|refused| (refused.code, refused.message)),
            Some((
                ::service_common::serialization_refusal::SERIALIZATION_EXCEPTION.to_string(),
                String::new(),
            )),
            "case \"an absent required member\": the request never became the input, so the \
             layer that READS one answers it with its own error type and no message"
        );
        // A value the request DID carry is the weighing layer's, and keeps the clause.
        let weighed = refusal(&Refusal::Invalid(vec![violation(
            "name",
            ViolationKind::MinLength(1),
            Some(""),
        )]));
        assert_eq!(
            weighed.map(|refused| (refused.code, refused.message)),
            Some((
                "ValidationException".to_string(),
                "1 validation error detected: Value '' at 'name' failed to satisfy constraint: \
                 Member must have length greater than or equal to 1"
                    .to_string(),
            )),
            "case \"a value outside its bound\": expected the framework's clause under this \
             service's code"
        );
    }
}
