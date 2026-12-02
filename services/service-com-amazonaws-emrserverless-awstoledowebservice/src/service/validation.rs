// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS the framework's boundary refusal of the values a request carried —
//! the member-constraint half of `Service::override_refusal`, kept here rather than inline so
//! the rule is stated once for every operation.
//!
//! The words are NOT written here: `service_common::validation_message` is the cross-service
//! home for the envelope, the clauses, the member paths and the requirement sentences. This
//! module makes only the choices that belong to a service.
//!
//! THE RULE this service states, for every constrained member of every operation at whatever
//! depth and through whatever binding carried the value:
//!
//! * a clause names the member path and the constraint the MODEL declares, and nothing of
//!   what the request carried — not a scalar's own text, not the validating walk's summary of
//!   a collection it has no scalar rendering for, and not the `null` it writes for a member
//!   the request did not carry at all. The constraint already says what the member admits, so
//!   the one value that missed it adds nothing, and a message worded that way is bounded by
//!   the model instead of by the request;
//! * a `@pattern` requirement is quoted as the expression this service advertises — the
//!   model's text WITHOUT the `^`/`$` a whole-value pattern wraps it in
//!   (`service_common::validation::unanchored`). The CHECK still runs the model's pattern as
//!   written; only the rendering drops the pair;
//! * an enumerated type's value set is listed in the order of the hash table the layer in
//!   front of this service holds its admissible values in
//!   (`service_common::validation_message::in_hashed_enum_order`), which is a property of the
//!   TYPE and so holds wherever one is carried — inside a collection's set as much as at a
//!   scalar member;
//! * a constraint broken by one of a COLLECTION's ELEMENTS is stated once at the COLLECTION
//!   member, with no position and no `member` step, carrying the whole set of constraints the
//!   ELEMENT shape declares rather than the one the offending element happened to break
//!   ([`element_set`]).
//!
//! The code stays the modelled `ValidationException` (HTTP 400) — what the framework already
//! answered — so nothing a client branches on changes, only the words.

use std::collections::HashMap;

use aws_smithy_schema::Schema;
use service_common::validation::{list_of_element, unanchored};
use service_common::validation_message::{
    aws_validation_refusal_over_elements_stating_withholding, element_constraint_set,
    element_set_requirement, hashed_enum_order, in_hashed_enum_order, requirement,
};
use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// Every INPUT shape of this service, as the generated schema statics.
///
/// All of them, not the ones one refusal happened to be about: an element constraint set is a
/// property of an input shape, so leaving an operation out would silently word its collection
/// clauses with only the constraint that failed. Regenerate with
/// `grep -h 'INPUT_SCHEMA: &' src/ops/*.rs`, which names exactly these statics.
fn input_schemas() -> Vec<&'static Schema> {
    use crate::ops::types as t;
    vec![
        t::CANCEL_JOB_RUN_INPUT_SCHEMA,
        t::CREATE_APPLICATION_INPUT_SCHEMA,
        t::DELETE_APPLICATION_INPUT_SCHEMA,
        t::GET_APPLICATION_INPUT_SCHEMA,
        t::GET_DASHBOARD_FOR_JOB_RUN_INPUT_SCHEMA,
        t::GET_JOB_RUN_INPUT_SCHEMA,
        t::GET_RESOURCE_DASHBOARD_INPUT_SCHEMA,
        t::GET_SESSION_ENDPOINT_INPUT_SCHEMA,
        t::GET_SESSION_INPUT_SCHEMA,
        t::LIST_APPLICATIONS_INPUT_SCHEMA,
        t::LIST_JOB_RUNS_INPUT_SCHEMA,
        t::LIST_JOB_RUN_ATTEMPTS_INPUT_SCHEMA,
        t::LIST_SESSIONS_INPUT_SCHEMA,
        t::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        t::START_APPLICATION_INPUT_SCHEMA,
        t::START_JOB_RUN_INPUT_SCHEMA,
        t::START_SESSION_INPUT_SCHEMA,
        t::STOP_APPLICATION_INPUT_SCHEMA,
        t::TAG_RESOURCE_INPUT_SCHEMA,
        t::TERMINATE_SESSION_INPUT_SCHEMA,
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
        t::UPDATE_APPLICATION_INPUT_SCHEMA,
    ]
}

/// The requirement sentence this service states for one declared constraint.
///
/// The SENTENCE is the framework's own, reached through the shared derivation of it, so a
/// requirement nested inside a collection's set reads exactly like one a reported member gets.
/// What this chooses is the two renderings above: the `@pattern` expression without its
/// whole-value anchors, and an enumerated type's values in the order this service lists them.
fn stated_requirement(kind: ViolationKind) -> String {
    match kind {
        ViolationKind::Pattern(pattern) => {
            requirement(ViolationKind::Pattern(unanchored(&pattern)))
        }
        ViolationKind::EnumValue(values) => requirement(ViolationKind::EnumValue(
            hashed_enum_order(&values)
                .into_iter()
                .map(str::to_string)
                .collect(),
        )),
        other => requirement(other),
    }
}

/// The nested requirement a clause stated at the collection member `collection` carries: the
/// whole set of constraints the ELEMENT shape declares, or `None` when the model declares no
/// single such set for that member.
///
/// The set is read off the MODEL (the input schemas above), because a refusal carries only the
/// constraints that FAILED — a set read off the violation would be missing the ones the value
/// satisfied. Several operations of this service declare a member of the SAME name whose
/// element shapes differ (`states` is a set of job-run states, of session states and of
/// application states), and a refusal does not say which operation it came from, so the sets
/// are narrowed to those that declare the constraint the request actually broke: the value was
/// weighed against that constraint, so a set holding it is a set the request was weighed
/// against. `None` where that still leaves two different sets, which keeps the framework's own
/// per-element clause rather than stating a set not known to be true of the request.
fn element_set(collection: &str, broken: &ViolationKind) -> Option<String> {
    let schemas = input_schemas();
    let mut declaring = schemas
        .iter()
        .filter_map(|schema| element_constraint_set(std::slice::from_ref(schema), collection))
        .filter(|declared| declared.contains(broken));
    let set = declaring.next()?;
    if declaring.any(|other| other != set) {
        return None;
    }
    let requirements: Vec<String> = set.into_iter().map(stated_requirement).collect();
    Some(element_set_requirement(&requirements))
}

/// The nested requirement each collection whose ELEMENTS a violation reports gets, keyed by the
/// collection member the clause is stated at.
///
/// Built from the violations as the walk reported them — before an enumerated set is re-ordered
/// — because the constraint a violation carries is what names the element shape the set is read
/// off ([`element_set`]).
fn element_sets(violations: &[Violation]) -> HashMap<String, String> {
    violations
        .iter()
        .filter_map(|violation| {
            let collection = list_of_element(&violation.path)?;
            Some((
                collection.to_string(),
                element_set(collection, &violation.kind)?,
            ))
        })
        .collect()
}

/// How this service states a refusal of the values a request carried, or `None` when there is
/// nothing to state.
///
/// Every part of the message is `service_common::validation_message`'s and the framework's;
/// the three choices this service makes are the ones the module header states — the value half
/// (none, for every clause), the `@pattern` rendering and the nested set a collection's clause
/// carries.
pub fn member_constraint_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let sets = element_sets(violations);
    // Each clause's enumerated set is re-ordered BEFORE the envelope is rendered, so the
    // clause itself stays the shared one.
    let stated: Vec<Violation> = violations.iter().map(in_hashed_enum_order).collect();
    aws_validation_refusal_over_elements_stating_withholding(
        &Refusal::Invalid(stated),
        unanchored,
        |_| true,
        |collection| sets.get(collection).cloned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation of `kind` at `path`, holding `value` — a framework refusal as the
    /// validating walk reports it.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// The message this service states for `violations`.
    fn stated(violations: Vec<Violation>) -> String {
        member_constraint_refusal(&Refusal::Invalid(violations))
            .expect("a constraint refusal is restated")
            .message
    }

    #[test]
    fn a_pattern_clause_states_the_unanchored_expression_and_no_value() {
        assert_eq!(
            stated(vec![violation(
                "jobRunId",
                ViolationKind::Pattern("^[0-9a-z]+$".to_string()),
                Some("00GGGGGGGGGGG000"),
            )]),
            "1 validation error detected: Value at 'jobRunId' failed to satisfy constraint: \
             Member must satisfy regular expression pattern: [0-9a-z]+",
            "expected the member and the unanchored expression alone",
        );
    }

    #[test]
    fn a_collection_length_clause_states_the_bound_and_no_size() {
        assert_eq!(
            stated(vec![violation(
                "states",
                ViolationKind::MaxLength(8),
                Some("9 items"),
            )]),
            "1 validation error detected: Value at 'states' failed to satisfy constraint: \
             Member must have length less than or equal to 8",
            "expected the bound alone, with no rendering of the filter",
        );
    }

    #[test]
    fn an_absent_member_states_no_value_either() {
        assert_eq!(
            stated(vec![violation(
                "releaseLabel",
                ViolationKind::MissingRequiredMember,
                None,
            )]),
            "1 validation error detected: Value at 'releaseLabel' failed to satisfy \
             constraint: Member must not be null",
            "expected no value half at all",
        );
    }

    #[test]
    fn an_element_of_a_collection_is_stated_at_the_collection_member() {
        // The walk reports a bad `states` entry at `states.<position>.member`; the clause
        // names `states` and carries `JobRunState`'s whole value set, in the order this
        // service lists one.
        let declared: Vec<String> = [
            "SUBMITTED",
            "PENDING",
            "SCHEDULED",
            "RUNNING",
            "SUCCESS",
            "FAILED",
            "CANCELLING",
            "CANCELLED",
            "QUEUED",
        ]
        .iter()
        .map(|value| (*value).to_string())
        .collect();
        let message = stated(vec![violation(
            "states.1.member",
            ViolationKind::EnumValue(declared),
            Some("NOPE"),
        )]);
        assert!(
            message.starts_with(
                "1 validation error detected: Value at 'states' failed to satisfy constraint: \
                 Member must satisfy constraint: [Member must satisfy enum value set: ["
            ),
            "expected the set stated at the collection member, got {message:?}",
        );
        assert!(
            !message.contains("NOPE") && !message.contains("states.1.member"),
            "expected neither the offending element nor its position, got {message:?}",
        );
    }

    #[test]
    fn two_offending_elements_of_one_collection_are_one_clause() {
        let declared: Vec<String> = [
            "SUBMITTED",
            "PENDING",
            "SCHEDULED",
            "RUNNING",
            "SUCCESS",
            "FAILED",
            "CANCELLING",
            "CANCELLED",
            "QUEUED",
        ]
        .iter()
        .map(|value| (*value).to_string())
        .collect();
        let message = stated(vec![
            violation(
                "states.1.member",
                ViolationKind::EnumValue(declared.clone()),
                Some("nope"),
            ),
            violation(
                "states.3.member",
                ViolationKind::EnumValue(declared),
                Some("neither"),
            ),
        ]);
        assert!(
            message.starts_with("1 validation error detected: "),
            "expected one clause for one member, got {message:?}",
        );
    }
}
