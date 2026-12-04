// SPDX-License-Identifier: CC0-1.0

//! How QuickSight words a request the framework refused before any handler ran.
//!
//! The framework walks the modelled constraints over a request it has read and hands
//! [`Refusal`] to `service.rs` STRUCTURALLY — one [`Violation`] per offending value,
//! carrying the path it sits at, what it failed and what it held — leaving the wording to
//! the service, because no model records it. This module is that wording, in ONE place for
//! every constrained member of every operation of this service, so no operation can state
//! a constraint refusal its own way.
//!
//! The envelope is AWS's own and stays the framework's: `N validation error(s) detected: `
//! over one clause per violation, each naming the member path, the value it held and the
//! requirement it failed, under the `ValidationException` the JSON protocols answer such a
//! request with. Three RENDERINGS inside it are this service's, and they are the whole of
//! what this module decides:
//!
//! 1. **A `@pattern` requirement quotes the expression WITHOUT the `^` / `$` anchors** the
//!    model spells it with (`service_common::validation::unanchored`): what the service advertises is the character
//!    grammar a value has to satisfy, and the anchors are how Smithy turns that grammar
//!    into a whole-value match — so a caller that lifts the expression out of the message
//!    and re-applies it locally gets the expression the service advertises rather than the
//!    model's way of making the match total. The CHECK still runs the model's pattern as
//!    written; only the quoting changes.
//! 2. **A clause about a COLLECTION never quotes the validating walk's own size summary.**
//!    That walk has no rendering for a list or a map, so it stores `<n> items` /
//!    `<n> entries` in place of the value, which is wire text AWS never emits: AWS states
//!    the collection the way a collection renders. Where the refusal determines that value
//!    completely — a collection the request sent EMPTY, which renders `[]` for a list and
//!    `{}` for a map — the clause quotes it ([`quoting_an_empty_submitted_collection`]);
//!    where it does not, the clause names the member and the requirement and states no
//!    value, rather than quoting a summary no caller sent.
//! 3. **A clause states the value the request carried for a `@length` requirement ALONE.**
//!    What a `@length` is about is the SIZE of the value, which a caller cannot read off
//!    the bound the clause names, so the clause reports the value that was measured. Every
//!    other requirement IS the rule — the grammar a value has to satisfy, the set of
//!    values a member admits, the bound a number has to fall inside — and its clause is
//!    `Value at '<member path>' failed to satisfy constraint: <requirement>`, naming the
//!    member and the rule and nothing of the value that missed it ([`withholds_value`]).
//!    That is a property of the CONSTRAINT CLASS and not of any member, so it holds for
//!    every `@pattern`, every enumerated type and every `@range` of every operation — the
//!    grammar of an identifier label, the values an answer-inclusion member admits, the
//!    topics a question may consider, a page size alike. A member the request did not
//!    carry at all keeps the framework's `Value null` half: that is the one thing a clause
//!    can report about a value nobody sent.
//!
//! Every other requirement, the member path, the clause count and the envelope are the
//! FRAMEWORK's, read back off the clause it builds for the same violation
//! (`service_common::validation_message`), so a constraint class this service has nothing
//! of its own to say about cannot drift from the rest of the emulator, and a class added
//! upstream is reported rather than silently reworded. A value the walk WITHHELD — a
//! `@sensitive` member's, dropped as the violation was recorded — stays withheld: its
//! clause names the member and the requirement, whatever the rules above say.
//!
//! Nothing here is keyed to an operation, to a member or to a value: the rules are applied
//! to whatever violations the walk produces, so they hold for every operation of this
//! service at whatever depth a refusal found one.
//!
//! One class of refusal is NOT worded here, because it is not this envelope at all: a
//! value outside the grammar of the ingestion identifier a request addresses its ingestion
//! with, which the service answers with its own modelled error
//! ([`super::ingestion_identifier`]).

use service_common::validation_message::{
    aws_validation_refusal_withholding_violations, quoting_an_empty_submitted_collection,
};
use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// Whether the clause stating `violation` carries no value half.
///
/// QuickSight states the value the request carried for ONE class of requirement: a
/// `@length`, where what the requirement is about is the SIZE of the value — a caller
/// cannot tell a clause naming a bound from the value that missed it without seeing what
/// was measured, and the value is what the clause reports about it. Every other requirement
/// is the rule itself — the grammar a value has to satisfy, the set of values a member
/// admits, the bound a number has to fall inside — and the clause names the member and that
/// rule and nothing of the value that missed it.
///
/// Decided from the VIOLATION rather than from its member path, because that is what the
/// class is a property of: the same member states its value for a `@length` and withholds
/// it for a `@pattern`. A member the request did not carry at all is NOT one of these: the
/// `null` half its clause carries is the one thing a clause can report about a value nobody
/// sent, so it keeps the framework's own.
fn withholds_value(violation: &Violation) -> bool {
    !matches!(
        violation.kind,
        ViolationKind::MinLength(_)
            | ViolationKind::MaxLength(_)
            | ViolationKind::MissingRequiredMember
    )
}

/// State `refusal` the way QuickSight states it, or `None` to keep the framework's own
/// wording — the whole body of [`smithy_server_runtime::Service::override_refusal`] for
/// this service.
///
/// `None` for anything that is not a constraint refusal (an unauthenticated caller keeps
/// the framework's 403 and its wording) and for a refusal with nothing to state.
pub(super) fn refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    // Rule 2 is applied to the VIOLATIONS before the envelope is rendered, so the clause a
    // restored collection produces is the framework's own clause over that value: the
    // shared wording then sees a value rather than a summary and quotes it, exactly as it
    // quotes a string a caller sent.
    let stated: Vec<Violation> = violations
        .iter()
        .cloned()
        .map(quoting_an_empty_submitted_collection)
        .collect();
    aws_validation_refusal_withholding_violations(&Refusal::Invalid(stated), withholds_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A violation as the framework's walk records one: the member path it was found at,
    /// what it failed, and the value it held.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// The message this service states for one violation.
    fn stated(violation: Violation) -> String {
        refusal(&Refusal::Invalid(vec![violation]))
            .expect("a constraint refusal is stated")
            .message
    }

    /// Rule 1, over the three shapes a modelled expression takes: the pair the model wraps
    /// a whole-value grammar in is dropped, and an expression that carries no such pair is
    /// quoted as the model writes it. Rule 3 holds over all of them: a `@pattern` clause
    /// states the expression and no value.
    ///
    /// Source of the expressions: smithy_query(query="operation",
    /// operation="StartAutomationJob,CancelIngestion,StartDashboardSnapshotJob",
    /// model_path="services/service-com-amazonaws-quicksight-quicksight-20180401/smithy-model/com-amazonaws-quicksight-quicksight-20180401.json")
    /// — `SensitiveIOPayload`, `IngestionId` and `ShortRestrictiveResourceId`.
    #[test]
    fn a_pattern_requirement_quotes_the_expression_without_the_models_anchors() {
        let rows = [
            (
                "the automation payload's grammar",
                "inputPayload",
                r"^[\s\S]*[{\[].*[}\]]\s*$",
                r"[\s\S]*[{\[].*[}\]]\s*",
            ),
            (
                "an ingestion identifier's grammar",
                "ingestionId",
                "^[a-zA-Z0-9-_]+$",
                "[a-zA-Z0-9-_]+",
            ),
            (
                "a short resource id's grammar",
                "snapshotJobId",
                r"^[\w\-]+$",
                r"[\w\-]+",
            ),
            (
                "an expression anchored at neither end is quoted as written",
                "requestId",
                r"\S",
                r"\S",
            ),
        ];
        for (case, member, modelled, advertised) in rows {
            let actual = stated(violation(
                member,
                ViolationKind::Pattern(modelled.to_string()),
                Some("no"),
            ));
            let expected = format!(
                "1 validation error detected: Value at '{member}' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: {advertised}"
            );
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// Rule 2: the walk's own size summary never reaches a clause. An EMPTY collection is
    /// quoted as the collection it is, and a collection the summary does not determine
    /// leaves the clause with no value half.
    #[test]
    fn a_collection_length_clause_quotes_the_collection_and_never_the_walks_summary() {
        let rows = [
            (
                "an empty list under its minimum",
                violation(
                    "snapshotConfiguration.fileGroups",
                    ViolationKind::MinLength(1),
                    Some("0 items"),
                ),
                "1 validation error detected: Value '[]' at 'snapshotConfiguration.fileGroups' \
                 failed to satisfy constraint: Member must have length greater than or equal to 1",
            ),
            (
                "an empty map under its minimum",
                violation("tags", ViolationKind::MinLength(1), Some("0 entries")),
                "1 validation error detected: Value '{}' at 'tags' failed to satisfy constraint: \
                 Member must have length greater than or equal to 1",
            ),
            (
                "a list over its maximum, which the summary does not determine",
                violation(
                    "snapshotConfiguration.fileGroups",
                    ViolationKind::MaxLength(7),
                    Some("8 items"),
                ),
                "1 validation error detected: Value at 'snapshotConfiguration.fileGroups' failed \
                 to satisfy constraint: Member must have length less than or equal to 7",
            ),
            (
                "a map over its maximum, which the summary does not determine",
                violation("tags", ViolationKind::MaxLength(200), Some("201 entries")),
                "1 validation error detected: Value at 'tags' failed to satisfy constraint: \
                 Member must have length less than or equal to 200",
            ),
            (
                "a STRING over its maximum keeps the value the caller sent",
                violation("namespace", ViolationKind::MaxLength(64), Some("too-long")),
                "1 validation error detected: Value 'too-long' at 'namespace' failed to satisfy \
                 constraint: Member must have length less than or equal to 64",
            ),
        ];
        for (case, violation, expected) in rows {
            let actual = stated(violation);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// Rule 3: every requirement that is not a `@length` names the member and the rule and
    /// states no value — at either bound of a `@range`, over an enumerated type's value set
    /// and over a uniqueness rule alike — while a `@length` states the value that was
    /// measured.
    #[test]
    fn only_a_length_requirement_states_the_value_that_was_measured() {
        let rows = [
            (
                "above a range's maximum",
                violation("maxTopicsToConsider", ViolationKind::MaxValue("4".into()), Some("5")),
                "1 validation error detected: Value at 'maxTopicsToConsider' failed to satisfy \
                 constraint: Member must have value less than or equal to 4",
            ),
            (
                "below a range's minimum",
                violation("maxTopicsToConsider", ViolationKind::MinValue("1".into()), Some("0")),
                "1 validation error detected: Value at 'maxTopicsToConsider' failed to satisfy \
                 constraint: Member must have value greater than or equal to 1",
            ),
            (
                "another member's own bound",
                violation("maxResults", ViolationKind::MaxValue("100".into()), Some("1000")),
                "1 validation error detected: Value at 'maxResults' failed to satisfy constraint: \
                 Member must have value less than or equal to 100",
            ),
            (
                "outside an enumerated type's value set",
                violation(
                    "includeGeneratedAnswer",
                    ViolationKind::EnumValue(vec!["INCLUDE".into(), "EXCLUDE".into()]),
                    Some("MAYBE"),
                ),
                "1 validation error detected: Value at 'includeGeneratedAnswer' failed to satisfy \
                 constraint: Member must satisfy enum value set: [INCLUDE, EXCLUDE]",
            ),
            (
                "a list holding one element twice",
                violation("sheetSelections", ViolationKind::UniqueItems, Some("sheet-1")),
                "1 validation error detected: Value at 'sheetSelections' failed to satisfy \
                 constraint: Member must have unique values",
            ),
            (
                "a string past its length maximum states what was measured",
                violation("namespace", ViolationKind::MaxLength(64), Some("too-long")),
                "1 validation error detected: Value 'too-long' at 'namespace' failed to satisfy \
                 constraint: Member must have length less than or equal to 64",
            ),
        ];
        for (case, violation, expected) in rows {
            let actual = stated(violation);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// What this module does NOT touch: an absent member keeps the `Value null` half that
    /// reports a value nobody sent, a withheld value stays withheld, and the count the
    /// envelope opens with is the framework's.
    #[test]
    fn the_rest_of_the_envelope_is_the_frameworks() {
        let absent = stated(violation(
            "snapshotConfiguration",
            ViolationKind::MissingRequiredMember,
            None,
        ));
        let expected = "1 validation error detected: Value null at 'snapshotConfiguration' failed \
                        to satisfy constraint: Member must not be null";
        assert_eq!(
            absent, expected,
            "case \"an absent required member\": expected {expected:?}, got {absent:?}"
        );

        let withheld = stated(Violation {
            sensitive: true,
            ..violation(
                "inputPayload",
                ViolationKind::MinLength(1),
                None,
            )
        });
        let expected = "1 validation error detected: Value at 'inputPayload' failed to satisfy \
                        constraint: Member must have length greater than or equal to 1";
        assert_eq!(
            withheld, expected,
            "case \"a withheld value\": expected {expected:?}, got {withheld:?}"
        );

        let two = refusal(&Refusal::Invalid(vec![
            violation("maxResults", ViolationKind::MaxValue("100".into()), Some("1000")),
            violation("namespace", ViolationKind::MaxLength(64), Some("too-long")),
        ]))
        .expect("a constraint refusal is stated");
        assert!(
            two.message.starts_with("2 validation errors detected: "),
            "case \"two violations\": expected the framework's count, got {:?}",
            two.message
        );
        assert_eq!(
            two.code, "ValidationException",
            "case \"two violations\": expected the code the JSON protocols answer a constraint \
             refusal with, got {:?}",
            two.code
        );
    }

    /// A refusal that is not a constraint refusal keeps the framework's own answer.
    #[test]
    fn an_unauthenticated_caller_is_left_to_the_framework() {
        assert!(
            refusal(&Refusal::Unauthenticated).is_none(),
            "case \"an unauthenticated caller\": expected the framework's own refusal, got a \
             reworded one"
        );
    }
}
