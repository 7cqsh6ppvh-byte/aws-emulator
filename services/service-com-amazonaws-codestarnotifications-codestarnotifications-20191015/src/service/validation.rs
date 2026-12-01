// SPDX-License-Identifier: CC0-1.0

//! How this service words a request the framework refused before any handler ran.
//!
//! The framework walks the modelled input constraints and hands [`Refusal`] to
//! `service.rs` STRUCTURALLY — one [`Violation`] per offending value, carrying the path
//! it sits at, what it failed and what it held — and leaves the words to the service,
//! because no model records them. This module is that wording for every constrained
//! member of every operation of this service: ONE formatter, so no operation can state a
//! refusal its own way.
//!
//! The dialect it implements:
//!
//! * the envelope is AWS's — `N validation error(s) detected: ` over one clause per
//!   violation — and a clause names the offending MEMBER PATH and the CONSTRAINT it
//!   broke, both the framework's own;
//! * a member the model marks `@sensitive` is reported WITHOUT the value that broke the
//!   constraint: the clause reads `Value at '<path>' …`. The member and the constraint
//!   are what a caller acts on, and echoing the value would put a value the model says
//!   not to disclose into every client log that records an error body. WHICH members
//!   those are is read off the violation the walk hands over ([`Violation::sensitive`]),
//!   which is set from the `@sensitive` trait on the member or its target shape — never
//!   guessed from how the member path is spelled, since a member NAME is not unique to
//!   one shape: three filter structures of this model name a plain enum member `Name`;
//! * any other member's value is quoted back as the framework quotes it
//!   (`Value '<value>' at '<path>' …`), which is the only place the server reports the
//!   offending input to the caller;
//! * an ABSENT `@required` member is reported as the `null` it was — a fact of the
//!   request's shape rather than a value the caller sent — `@sensitive` or not, since
//!   there is nothing to disclose;
//! * a `@pattern` requirement advertises the expression this service PUBLISHES for the
//!   member ([`advertised_pattern`]), which is the model's own pattern except where the
//!   two differ: a caller that lifts the expression out of the message gets the one this
//!   service publishes.
//!
//! Nothing here is keyed to an operation or to a submitted value: the rule is applied to
//! whatever [`Violation`] the walk produces, so it holds for every constrained member of
//! every operation — a `Name`'s `@pattern` and `@length`, a `TargetAddress`'s `@length`
//! wherever it is nested, a `Resource`'s or a `ClientRequestToken`'s `@pattern` alike.
//!
//! A violation class this module has no wording for declines the WHOLE refusal (`None`),
//! which keeps the framework's own sentence rather than inventing one: [`ViolationKind`]
//! is `#[non_exhaustive]`, so a class can be added upstream.

use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// The error code this service answers an input-constraint violation with: the modelled
/// `ValidationException` (`@httpError 400`), which this service declares for every
/// operation. Restated here because `override_refusal` replaces the code and the message
/// TOGETHER — a client branches on the code — and it is the code the framework's own
/// default would have answered with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The expressions this service PUBLISHES where they differ from the public model's
/// spelling of the same `@pattern`, keyed by that spelling.
///
/// A clause advertises the expression the service publishes for the member, which is the
/// model's pattern verbatim for every member but one. That is OBSERVED, not chosen: in
/// the recorded error paths of this service (`codestar-notifications-create-rule-error-paths`),
/// the refusal of a `NotificationRuleName` outside its pattern quotes the expression
/// without the leading whole-value anchor, while the refusal of a
/// `NotificationRuleResource` in the very next step of the same fixture quotes its own
/// anchored expression in full — so the anchoring is a property of the published
/// expression and not a rendering applied to all of them. Keyed on the EXPRESSION rather
/// than on a member name, so it holds for every member that targets the shape carrying it
/// (`CreateNotificationRule$Name` and `UpdateNotificationRule$Name` alike) wherever it is
/// nested.
const PUBLISHED_PATTERNS: &[(&str, &str)] = &[(r"^[A-Za-z0-9\-_ ]+$", r"[A-Za-z0-9\-_ ]+$")];

/// The expression a `@pattern` clause advertises: the one this service publishes for the
/// member, which is the model's own unless [`PUBLISHED_PATTERNS`] states otherwise.
///
/// The CHECK is the framework's, run against the model's pattern as written — only the
/// rendering is chosen here.
fn advertised_pattern(pattern: &str) -> &str {
    PUBLISHED_PATTERNS
        .iter()
        .find_map(|(modelled, published)| (*modelled == pattern).then_some(*published))
        .unwrap_or(pattern)
}

/// One violation as a clause of the envelope.
///
/// The requirement sentence, the member path and whether the value is quoted are the
/// framework's own ([`Violation::message`]), so this service cannot drift from them: a
/// violation the walk marked `@sensitive` carries no value and names only its path, every
/// other one quotes what was submitted, and an absent member is the `null` it was. What
/// this chooses is the expression a `@pattern` advertises.
fn clause(violation: &Violation) -> String {
    let restated = Violation {
        path: violation.path.clone(),
        kind: match &violation.kind {
            ViolationKind::Pattern(pattern) => {
                ViolationKind::Pattern(advertised_pattern(pattern).to_string())
            }
            other => other.clone(),
        },
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    };
    restated.message()
}

/// The `ValidationException` message for a refused request: AWS's envelope over one
/// clause per violation, in the order the walk found them.
///
/// The envelope is restated here rather than taken from
/// [`aws_smithy_schema_server::envelope`], which renders it from the violations
/// themselves: a clause of this dialect advertises an expression the model spells
/// differently, so the clauses are built first and joined after.
fn envelope(violations: &[Violation]) -> Option<String> {
    let clauses: Vec<String> = violations.iter().map(clause).collect();
    match clauses.len() {
        0 => None,
        1 => Some(format!("1 validation error detected: {}", clauses[0])),
        n => Some(format!(
            "{n} validation errors detected: {}",
            clauses.join("; ")
        )),
    }
}

/// How this service states `refusal`, or `None` to keep the framework's wording.
///
/// Only an input-constraint refusal is reworded. An authentication refusal is a different
/// failure with a different code and status, and nothing about it is this service's to
/// word.
pub(crate) fn refused(refusal: &Refusal) -> Option<Refused> {
    match refusal {
        Refusal::Invalid(violations) => Some(Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: envelope(violations)?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation of `kind` at `path`, holding `value`, on a member the walk did NOT
    /// mark `@sensitive`.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// One violation of `kind` at `path` as the walk hands it over for a member the model
    /// marks `@sensitive`: the value is dropped and the mark is set, because the walk
    /// redacts a sensitive member's violation as it records it.
    fn withheld_violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: None,
            sensitive: true,
        }
    }

    /// RULE: a violation the WALK itself withheld — which it hands over with no value and
    /// says so — is stated as a withheld clause and not as an absent member, whatever
    /// this service's own reading of the member path says.
    ///
    /// The walk is what produces this shape (`vendor/smithy-schema-server`'s constraint
    /// walk drops a `@sensitive` member's value as it records the violation), and `Value
    /// null at '<member>'` — the clause an ABSENT member earns — is what the same
    /// violation reads as when the withheld mark is not read.
    #[test]
    fn a_violation_the_walk_withheld_is_not_stated_as_an_absent_member() {
        // (case, the member path, the class, the requirement the clause states)
        let rows = [
            (
                "a sensitive member outside its pattern",
                "name",
                ViolationKind::Pattern(r"^[A-Za-z0-9\-_ ]+$".to_string()),
                r"Member must satisfy regular expression pattern: [A-Za-z0-9\-_ ]+$",
            ),
            (
                "a sensitive member past its length maximum",
                "targetAddress",
                ViolationKind::MaxLength(320),
                "Member must have length less than or equal to 320",
            ),
        ];
        for (case, path, kind, requirement) in rows {
            let stated = clause(&withheld_violation(path, kind));
            let expected =
                format!("Value at '{path}' failed to satisfy constraint: {requirement}");
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }

        // The same member ABSENT: no value was sent, so the clause states the null it was.
        let absent = violation("name", ViolationKind::MissingRequiredMember, None);
        let stated = clause(&absent);
        assert_eq!(
            stated,
            "Value null at 'name' failed to satisfy constraint: Member must not be null",
            "case \"an absent member\": expected the null clause, got {stated:?}"
        );
    }

    /// RULE: the WALK's mark decides whether a value is withheld, not how the member path
    /// is spelled — two members of different shapes can be spelled alike, so one and the
    /// same path states a withheld clause when the walk marked it and a quoted one when it
    /// did not.
    ///
    /// The rows are paths this model really produces, for `@sensitive` and plain members
    /// alike: `Name` is the member name of the `@sensitive` `NotificationRuleName` and of
    /// three plain filter-name enums, and a filter's `Value` is plain wherever it appears
    /// (`smithy_query(query="shape",shape="NotificationRuleName,TargetAddress,ListTargetsFilter")`).
    #[test]
    fn the_walks_mark_decides_which_value_is_withheld_not_the_spelling_of_the_path() {
        for path in [
            "name",
            "targetAddress",
            "target.targetAddress",
            "filters.1.member.name",
            "filters.2.member.value",
        ] {
            let kind = ViolationKind::MaxLength(64);
            let withheld = clause(&withheld_violation(path, kind.clone()));
            let expected = format!(
                "Value at '{path}' failed to satisfy constraint: Member must have length less \
                 than or equal to 64"
            );
            assert_eq!(
                withheld, expected,
                "case {path:?} marked by the walk: expected {expected:?}, got {withheld:?}"
            );

            let quoted = clause(&violation(path, kind, Some("submitted")));
            let expected = format!(
                "Value 'submitted' at '{path}' failed to satisfy constraint: Member must have \
                 length less than or equal to 64"
            );
            assert_eq!(
                quoted, expected,
                "case {path:?} unmarked: expected {expected:?}, got {quoted:?}"
            );
        }
    }

    /// RULE: a `@sensitive` member's clause names the member and the constraint and
    /// withholds the value; every other member's clause quotes it; an absent member is
    /// `null` either way.
    ///
    /// The rows differ along what the rule generalises over: whether the walk marked the
    /// violation, the constraint class, how deeply the member is nested (top level, inside
    /// a structure, and inside a list element), and whether a plain member happens to be
    /// spelled like a `@sensitive` one — `ListEventTypesFilter$Name`,
    /// `ListNotificationRulesFilter$Name` and `ListTargetsFilter$Name` are plain enums
    /// this model also calls `Name`
    /// (`smithy_query(query="shape",shape="ListEventTypesFilterName,ListTargetsFilterName")`).
    #[test]
    fn a_sensitive_members_value_is_withheld_and_nothing_else_is() {
        // (case, the violation as the walk hands it over, the clause expected)
        let rows: [(&str, Violation, &str); 9] = [
            (
                "a sensitive member outside its pattern",
                withheld_violation(
                    "name",
                    ViolationKind::Pattern(r"^[A-Za-z0-9\-_ ]+$".to_string()),
                ),
                r"Value at 'name' failed to satisfy constraint: Member must satisfy regular expression pattern: [A-Za-z0-9\-_ ]+$",
            ),
            (
                "a sensitive member over its length maximum",
                withheld_violation("targetAddress", ViolationKind::MaxLength(320)),
                "Value at 'targetAddress' failed to satisfy constraint: Member must have length \
                 less than or equal to 320",
            ),
            (
                "a sensitive member nested in a structure",
                withheld_violation("target.targetAddress", ViolationKind::MinLength(1)),
                "Value at 'target.targetAddress' failed to satisfy constraint: Member must have \
                 length greater than or equal to 1",
            ),
            (
                "a sensitive member that was absent",
                violation("name", ViolationKind::MissingRequiredMember, None),
                "Value null at 'name' failed to satisfy constraint: Member must not be null",
            ),
            (
                "a member the model does not mark sensitive",
                violation(
                    "resource",
                    ViolationKind::Pattern(r"^arn:aws[^:\s]*:[^:\s]+$".to_string()),
                    Some("not-an-arn"),
                ),
                r"Value 'not-an-arn' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: ^arn:aws[^:\s]*:[^:\s]+$",
            ),
            (
                "a member whose name merely ends in a sensitive one's",
                violation("ruleName", ViolationKind::MaxLength(64), Some("x")),
                "Value 'x' at 'ruleName' failed to satisfy constraint: Member must have length \
                 less than or equal to 64",
            ),
            (
                "a plain filter-name enum, which this model also calls Name",
                violation(
                    "filters.1.member.name",
                    ViolationKind::EnumValue(vec![
                        "RESOURCE_TYPE".to_string(),
                        "SERVICE_NAME".to_string(),
                    ]),
                    Some("SERVICE"),
                ),
                "Value 'SERVICE' at 'filters.1.member.name' failed to satisfy constraint: Member \
                 must satisfy enum value set: [RESOURCE_TYPE, SERVICE_NAME]",
            ),
            (
                "a plain filter-name enum of another listing",
                violation(
                    "filters.3.member.name",
                    ViolationKind::EnumValue(vec![
                        "TARGET_TYPE".to_string(),
                        "TARGET_ADDRESS".to_string(),
                        "TARGET_STATUS".to_string(),
                    ]),
                    Some("TARGET_NAME"),
                ),
                "Value 'TARGET_NAME' at 'filters.3.member.name' failed to satisfy constraint: \
                 Member must satisfy enum value set: [TARGET_TYPE, TARGET_ADDRESS, \
                 TARGET_STATUS]",
            ),
            (
                "a plain filter value past its length maximum",
                violation(
                    "filters.2.member.value",
                    ViolationKind::MaxLength(2048),
                    Some("an-over-long-filter-value"),
                ),
                "Value 'an-over-long-filter-value' at 'filters.2.member.value' failed to satisfy \
                 constraint: Member must have length less than or equal to 2048",
            ),
        ];

        for (case, violation, expected) in rows {
            let stated = clause(&violation);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: the envelope counts the clauses, and the code travels with the message.
    #[test]
    fn the_envelope_states_one_clause_per_violation() {
        let one = Refusal::Invalid(vec![withheld_violation(
            "name",
            ViolationKind::MaxLength(64),
        )]);
        let stated = refused(&one).expect("a constraint refusal is stated");
        assert_eq!(
            stated.code, VALIDATION_EXCEPTION,
            "expected the modelled refusal code, got {:?}",
            stated.code
        );
        assert_eq!(
            stated.message,
            "1 validation error detected: Value at 'name' failed to satisfy constraint: Member \
             must have length less than or equal to 64",
            "expected one clause, got {:?}",
            stated.message
        );

        let two = Refusal::Invalid(vec![
            withheld_violation("name", ViolationKind::MaxLength(64)),
            violation(
                "resource",
                ViolationKind::Pattern("^arn:.+$".to_string()),
                Some("nope"),
            ),
        ]);
        let stated = refused(&two).expect("a constraint refusal is stated");
        assert_eq!(
            stated.message,
            "2 validation errors detected: Value at 'name' failed to satisfy constraint: Member \
             must have length less than or equal to 64; Value 'nope' at 'resource' failed to \
             satisfy constraint: Member must satisfy regular expression pattern: ^arn:.+$",
            "expected two clauses in the order the walk found them, got {:?}",
            stated.message
        );
    }

    /// RULE: a clause advertises the expression this service publishes for the member —
    /// the model's own pattern, unless [`PUBLISHED_PATTERNS`] states a different one for
    /// that expression.
    ///
    /// The rows are the model's own expressions
    /// (`smithy_query(query="operation",operation="CreateNotificationRule")`), one
    /// published differently and the rest verbatim, plus an expression no member carries
    /// to show that nothing is rewritten by position.
    #[test]
    fn a_pattern_clause_advertises_the_expression_this_service_publishes() {
        // (case, the model's pattern, the expression a clause must state)
        let rows: [(&str, &str, &str); 5] = [
            (
                "the name expression, which this service publishes unanchored at the start",
                r"^[A-Za-z0-9\-_ ]+$",
                r"[A-Za-z0-9\-_ ]+$",
            ),
            (
                "the resource expression, published as the model spells it",
                r"^arn:aws[^:\s]*:[^:\s]*:[^:\s]*:[0-9]{12}:[^\s]+$",
                r"^arn:aws[^:\s]*:[^:\s]*:[^:\s]*:[0-9]{12}:[^\s]+$",
            ),
            (
                "the client-token expression",
                r"^[\w:/-]+$",
                r"^[\w:/-]+$",
            ),
            (
                "the rule-ARN expression",
                r"^arn:aws[^:\s]*:codestar-notifications:[^:\s]+:\d{12}:notificationrule\/(.*\S)?$",
                r"^arn:aws[^:\s]*:codestar-notifications:[^:\s]+:\d{12}:notificationrule\/(.*\S)?$",
            ),
            (
                "an expression no member of this model carries",
                r"^[a-z]{3}$",
                r"^[a-z]{3}$",
            ),
        ];
        for (case, modelled, expected) in rows {
            let stated = advertised_pattern(modelled);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: only a constraint refusal is reworded, and a refusal with nothing to state
    /// keeps the framework's wording.
    #[test]
    fn nothing_but_a_constraint_refusal_is_reworded() {
        assert!(
            refused(&Refusal::Unauthenticated).is_none(),
            "expected an unauthenticated caller to keep the framework's wording"
        );
        assert!(
            refused(&Refusal::Invalid(Vec::new())).is_none(),
            "expected no violations to state nothing"
        );
    }
}
