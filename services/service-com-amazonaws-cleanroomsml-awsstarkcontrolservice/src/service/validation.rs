// SPDX-License-Identifier: CC0-1.0

//! How this service words a request the framework refused before any handler ran.
//!
//! The centralized walk enforces the modelled input constraints and hands [`Refusal`] to
//! `service.rs` STRUCTURALLY — one [`Violation`] per offending member, carrying the dotted
//! path it sits at, what it failed and what it held — because no model records the sentence
//! a service says. This module is the ONE choice this service makes about that sentence, and
//! it makes it for the whole REPORT rather than for an operation or a member:
//!
//! * a clause of this service's validation report states NO VALUE at all —
//!   `Value at '<member path>' failed to satisfy constraint: <requirement>` — whichever
//!   member broke a constraint and whichever class it broke. Neither half the framework
//!   would write there is stated: not the value a present member submitted, and not the
//!   `null` it writes for a member that was absent. What the report tells a caller is the
//!   POSITION in the request and the requirement that position has to satisfy, which is
//!   what a caller fixes the request from; the value is already in the caller's hand, and
//!   stating it back would put request content — any member's, including one carrying
//!   someone's identifiers — into an error string.
//!
//! The envelope, the clause, the member paths, the `@pattern` rendering and every
//! constraint class's requirement belong to [`service_common::validation_message`] — the
//! shared home for this wording — and to the framework behind it. None of them is spelled
//! here, so this service cannot word a constraint differently from the services that state
//! the same sentence.

use service_common::validation_message::aws_validation_refusal_withholding_violations;
use smithy_server_runtime::{Refusal, Refused, Violation};

/// How this service states `refusal`, or `None` to keep the framework's wording.
///
/// `None` for anything that is not an input-constraint refusal: an authentication refusal is
/// a different failure with its own code and status, and nothing about it is this service's
/// to word. The code travels with the message and stays the modelled `ValidationException`
/// (HTTP 400) a client branches on.
pub(crate) fn refused(refusal: &Refusal) -> Option<Refused> {
    aws_validation_refusal_withholding_violations(refusal, states_no_value)
}

/// Whether the clause for `violation` states no value — true for every violation this
/// service reports, because the value half is not part of any clause it states.
///
/// The shared rendering asks this per VIOLATION rather than per member path, which is what
/// lets a service withhold for one constraint class alone; this service withholds for all of
/// them, so the violation itself decides nothing here.
fn states_no_value(_violation: &Violation) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithy_server_runtime::ViolationKind;

    /// One violation of `kind` at `path`, for a value the request carried.
    fn supplied(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_owned(),
            kind,
            value: Some("submitted".to_owned()),
            sensitive: false,
        }
    }

    /// One violation at `path` for a member that was not in the request at all.
    fn absent(path: &str) -> Violation {
        Violation {
            path: path.to_owned(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        }
    }

    /// The clause `kind` states, with no value token in it. The rows span the constraint
    /// classes this model's members declare — both `@length` bounds, both `@range` bounds, a
    /// `@pattern`, an enumerated value set — and the member paths they sit at: a top-level
    /// member, a member of a nested structure, and a member inside a list element.
    #[test]
    fn every_constraint_class_is_stated_with_no_value() {
        for (kind, requirement) in [
            (
                ViolationKind::MinLength(1),
                "Member must have length greater than or equal to 1",
            ),
            (
                ViolationKind::MaxLength(63),
                "Member must have length less than or equal to 63",
            ),
            (
                ViolationKind::MinValue("1".to_owned()),
                "Member must have value greater than or equal to 1",
            ),
            (
                ViolationKind::MaxValue("10".to_owned()),
                "Member must have value less than or equal to 10",
            ),
            (
                ViolationKind::Pattern("^[a-z]+$".to_owned()),
                "Member must satisfy regular expression pattern: [a-z]+",
            ),
            (
                ViolationKind::EnumValue(vec!["ABSOLUTE".to_owned(), "PERCENTAGE".to_owned()]),
                "Member must satisfy enum value set: [ABSOLUTE, PERCENTAGE]",
            ),
        ] {
            for path in [
                "name",
                "audienceSize.value",
                "trainingData.1.member.inputConfig.dataSource.glueDataSource.tableName",
            ] {
                let case = format!("{kind:?} at {path:?}");
                let stated = refused(&Refusal::Invalid(vec![supplied(path, kind.clone())]))
                    .expect("an input-constraint refusal is this service's to state");
                let expected = format!(
                    "1 validation error detected: Value at '{path}' failed to satisfy \
                     constraint: {requirement}"
                );
                assert_eq!(
                    stated.message, expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    stated.message
                );
                assert_eq!(
                    stated.code, "ValidationException",
                    "case {case:?}: the code stays the modelled one, got {:?}",
                    stated.code
                );
            }
        }
    }

    /// A member ABSENT from the request reads like every other clause: there was no value to
    /// state, and the `null` the framework writes in its place is not stated either.
    #[test]
    fn an_absent_required_member_is_stated_with_no_value() {
        for path in [
            "name",
            "roleArn",
            "trainingData",
            "trainingData.1.member.inputConfig",
        ] {
            let stated = refused(&Refusal::Invalid(vec![absent(path)]))
                .expect("an absent required member is a constraint refusal");
            let expected = format!(
                "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
                 Member must not be null"
            );
            assert_eq!(
                stated.message, expected,
                "case {path:?}: expected {expected:?}, got {:?}",
                stated.message
            );
        }
    }

    /// A request breaking several constraints at once is one report: the envelope counts the
    /// clauses, and each of them states no value — whether the member was absent or carried
    /// something outside its bounds.
    #[test]
    fn every_clause_of_one_report_states_no_value() {
        let stated = refused(&Refusal::Invalid(vec![
            supplied("name", ViolationKind::MaxLength(63)),
            absent("audienceGenerationJobArn"),
        ]))
        .expect("an input-constraint refusal is this service's to state");
        let expected = "2 validation errors detected: Value at 'name' failed to satisfy \
                        constraint: Member must have length less than or equal to 63; Value at \
                        'audienceGenerationJobArn' failed to satisfy constraint: Member must \
                        not be null";
        assert_eq!(
            stated.message, expected,
            "case \"two clauses\": expected {expected:?}, got {:?}",
            stated.message
        );
    }

    /// An authentication refusal keeps the framework's wording: it is a different failure,
    /// with its own code and status.
    #[test]
    fn only_an_input_constraint_refusal_is_reworded() {
        assert_eq!(
            refused(&Refusal::Unauthenticated),
            None,
            "an authentication refusal is not this service's to word"
        );
    }
}
