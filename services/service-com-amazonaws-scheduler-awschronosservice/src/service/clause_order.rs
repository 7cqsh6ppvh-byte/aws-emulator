// SPDX-License-Identifier: CC0-1.0

//! The ORDER the clauses about ONE member are stated in, which this service states PER
//! POSITION rather than per constraint class.
//!
//! One value can break two requirements of the member that carries it at once — a `@length`
//! bound and the `@pattern` beside it — and the refusal then carries a clause about each,
//! joined in one counted envelope ([`super::validation`] owns the words, this module owns
//! only their order). Which of the two comes FIRST is not derivable from the constraint
//! classes: this service's recorded refusals state a member's BOUND clause before its
//! EXPRESSION clause almost everywhere, and the opposite for
//! [`EXPRESSION_BEFORE_BOUND`](self::EXPRESSION_BEFORE_BOUND) — one operation's own member,
//! whose two clauses are recorded the other way round even though the SAME shape, bound to
//! the same member name of another operation, is recorded bound-first. The order is therefore
//! a fact about the position (the operation and the member path a clause names), held here as
//! data, with the collecting order — the bound requirement, which the validating walk
//! evaluates before an expression — as what every position not listed keeps.
//!
//! What is NOT per position: the clauses themselves, their member paths and their
//! requirements, which stay exactly as they were collected; the expression-first order a
//! listed position is stated in, which is the tree's own
//! (`service_common::validation_message::in_pattern_first_order`, applied to that member's
//! clauses alone); and the order of the MEMBERS of one message, which is the order the
//! operation's input shape declares them (`service_common::unapplied_patterns`). Only WHICH
//! positions are stated expression-first is decided here, so a listed position cannot be
//! worded differently from an unlisted one.

use ::aws_smithy_schema_server::constraints::Violation;

/// The positions whose refusals are recorded stating a member's `@pattern` clause BEFORE its
/// bound clause, as (the operation's wire name, the member path a clause names the value at).
///
/// Everything else keeps the order the request-validation pass collected, which is the bound
/// first. The list is per position because the recordings are: `CreateSchedule`'s own
/// `target.eventBridgeParameters.source`, `CreateScheduleGroup`'s and `DeleteSchedule`'s
/// `clientToken` and `DeleteSchedule`'s `groupName` are each recorded bound-first, while
/// `CreateSchedule`'s `clientToken` — the same `ClientToken` shape, with the same two
/// constraints — is recorded expression-first. Neither the constraint classes nor the shape
/// nor the operation alone separates those, so the position is the key. An entry is added
/// only for a position whose OWN refusals are recorded expression-first — nothing is
/// inferred from a neighbouring member or operation — and a key that explains both orders
/// from the model would replace the table rather than extend it.
const EXPRESSION_BEFORE_BOUND: &[(&str, &str)] = &[("CreateSchedule", "clientToken")];

/// Whether the clauses about the member `path` of `operation` are stated with that member's
/// expression clause first.
fn states_the_expression_first(operation: &str, path: &str) -> bool {
    EXPRESSION_BEFORE_BOUND
        .iter()
        .any(|(stated, member)| *stated == operation && *member == path)
}

/// `violations` in the order one refusal of `operation` states them: the clauses about a
/// recorded position stated expression-first, grouped where that member's first clause was
/// collected, and every other clause exactly where it already was.
///
/// The expression-first order itself is not written here — it is the tree's own
/// (`service_common::validation_message::in_pattern_first_order`), applied to the clauses of
/// ONE recorded member at a time, which is what makes this a GATE on that order rather than a
/// second copy of it. A message with no clause about a recorded position is handed back
/// untouched, which is nearly every refusal.
#[must_use]
pub(super) fn in_recorded_clause_order(
    operation: &str,
    violations: Vec<Violation>,
) -> Vec<Violation> {
    if !violations
        .iter()
        .any(|violation| states_the_expression_first(operation, &violation.path))
    {
        return violations;
    }
    let mut stated: Vec<Violation> = Vec::with_capacity(violations.len());
    let mut grouped: Vec<&str> = Vec::new();
    for violation in &violations {
        if !states_the_expression_first(operation, &violation.path) {
            stated.push(violation.clone());
            continue;
        }
        // The whole member at its FIRST clause, in the shared order; its later clauses were
        // stated with it.
        if grouped.contains(&violation.path.as_str()) {
            continue;
        }
        grouped.push(violation.path.as_str());
        let about_this_member: Vec<Violation> = violations
            .iter()
            .filter(|clause| clause.path == violation.path)
            .cloned()
            .collect();
        stated.extend(
            ::service_common::validation_message::in_pattern_first_order(&about_this_member)
                .into_iter()
                .cloned(),
        );
    }
    stated
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_schema_server::constraints::ViolationKind;

    /// A violation of the bound of `path`.
    fn bound(path: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        }
    }

    /// A violation of the expression of `path`.
    fn expression(path: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::Pattern("^[a-zA-Z0-9-_]+$".to_string()),
            value: Some(String::new()),
            sensitive: false,
        }
    }

    /// The paths and constraint classes of `violations`, as the pairs an order is compared by.
    fn stated(violations: &[Violation]) -> Vec<(String, bool)> {
        violations
            .iter()
            .map(|violation| {
                (
                    violation.path.clone(),
                    matches!(violation.kind, ViolationKind::Pattern(_)),
                )
            })
            .collect()
    }

    /// One row of the table below: the case, the operation, the clauses as collected, and
    /// the paths and constraint classes in the order stated.
    type Row = (
        &'static str,
        &'static str,
        Vec<Violation>,
        Vec<(&'static str, bool)>,
    );

    /// The rule over the positions this service records both ways: a recorded position's
    /// expression clause is stated first, every other position keeps the collected order, and
    /// the operation alone decides nothing — the same member path is inverted on one
    /// operation and not on another, and one operation inverts one of its members and not
    /// another.
    #[test]
    fn only_a_recorded_position_states_its_expression_clause_first() {
        const SOURCE: &str = "target.eventBridgeParameters.source";
        // (case, the operation, the clauses as collected, the paths and classes as stated)
        let rows: [Row; 5] = [
            (
                "the recorded position: the expression clause leads",
                "CreateSchedule",
                vec![bound("clientToken"), expression("clientToken")],
                vec![("clientToken", true), ("clientToken", false)],
            ),
            (
                "the same member of another operation: the collected order stands",
                "CreateScheduleGroup",
                vec![bound("clientToken"), expression("clientToken")],
                vec![("clientToken", false), ("clientToken", true)],
            ),
            (
                "another member of the recorded operation: the collected order stands",
                "CreateSchedule",
                vec![bound(SOURCE), expression(SOURCE)],
                vec![(SOURCE, false), (SOURCE, true)],
            ),
            (
                "both members at once: each in its own order, the members where they were",
                "CreateSchedule",
                vec![
                    bound(SOURCE),
                    expression(SOURCE),
                    bound("clientToken"),
                    expression("clientToken"),
                ],
                vec![
                    (SOURCE, false),
                    (SOURCE, true),
                    ("clientToken", true),
                    ("clientToken", false),
                ],
            ),
            (
                "one clause about the recorded position: nothing to order",
                "CreateSchedule",
                vec![bound("name"), bound("clientToken")],
                vec![("name", false), ("clientToken", false)],
            ),
        ];

        for (case, operation, collected, expected) in rows {
            let actual = stated(&in_recorded_clause_order(operation, collected));
            let expected: Vec<(String, bool)> = expected
                .into_iter()
                .map(|(path, pattern)| (path.to_string(), pattern))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
