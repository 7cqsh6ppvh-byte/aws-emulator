// SPDX-License-Identifier: CC0-1.0

//! The ORDER the clauses about ONE member are stated in, which is a property of the SHAPE the
//! member targets rather than of the operation that refused the request.
//!
//! A value that breaks both its member's bound (`@length`, `@range`) and its member's
//! `@pattern` earns TWO clauses of one refusal envelope, and the service states them in the
//! order its validator evaluates that shape's requirements in. That order is not uniform
//! across this model: for most shapes the BOUND is evaluated first, and for a few the
//! EXPRESSION is — which is why no single order can be stated for the whole service and why
//! this module is a table of the second group rather than a rule over the expressions' text
//! (nothing in a `@pattern`'s syntax predicts which group a shape is in: shapes with and
//! without a look-around, a group and an alternation sit in both).
//!
//! The members this service's refusals state EXPRESSION-FIRST, each read off a recorded
//! refusal of a value that broke both requirements at once:
//!
//! * `CreateAlias$Name` and every other member targeting `com.amazonaws.lambda#Alias`
//!   (`smithy_query(query="shape", shape="Alias")`: `@length(min 1, max 128)`,
//!   `@pattern "^(?!^[0-9]+$)([a-zA-Z0-9-_]+)$"`);
//! * `DeleteFunctionUrlConfig$Qualifier` and the other members targeting
//!   `com.amazonaws.lambda#FunctionUrlQualifier` (`@length(min 1, max 128)`);
//! * `ListAliases$FunctionVersion` and the other members targeting
//!   `com.amazonaws.lambda#VersionWithLatestPublished` (`@length(min 1, max 1024)`);
//! * `AddLayerVersionPermission$Action`, targeting
//!   `com.amazonaws.lambda#LayerPermissionAllowedAction` (`@length(min 0, max 22)`).
//!
//! Every other member is stated BOUND FIRST — among them the `DurableExecutionName`,
//! `LogGroup`, `StatementId`, `LayerVersionArn`, `SourceOwner`, `RevisionId` and
//! `ResourcePolicy` shapes, whose recorded refusals state the bound clause before the
//! expression clause.
//!
//! That order is stated as a RANK here rather than left to the order the clauses were
//! collected in, because the two seams that collect them do not share one order: the
//! framework's walk checks a member's bound before its expression, while a clause whose
//! expression that walk could not apply is merged in after everything it did see
//! (`service_common::unapplied_patterns`). Ranking the bound on the value ahead of the
//! expression it has to match makes the refusal read the same way whichever seam found which
//! clause.
//!
//! The table is keyed by the EXPRESSION the shape declares, which is what a violation of that
//! requirement carries, so a member of any operation that targets one of these shapes is
//! stated the same way without this module naming operations or member paths.

use ::smithy_server_runtime::{Violation, ViolationKind};

/// The expressions whose shapes this service's validator evaluates BEFORE the bound on the
/// same member, so a value outside both is stated with the expression clause first.
///
/// Each is the shape's own constant, held beside its siblings in [`crate::state`], so the
/// table is keyed off the same text the clause quotes.
fn stated_before_its_bound(pattern: &str) -> bool {
    [
        crate::state::ALIAS_NAME_PATTERN,
        crate::state::FUNCTION_URL_QUALIFIER_PATTERN,
        crate::state::VERSION_WITH_LATEST_PUBLISHED_PATTERN,
        crate::state::LAYER_PERMISSION_ALLOWED_ACTION_PATTERN,
    ]
    .contains(&pattern)
}

/// `violations` with the clauses about ONE member in the order this service's validator
/// evaluates that member's requirements in.
///
/// The MEMBERS keep the order they were collected in — the order the operation's input shape
/// declares them — and the clauses about one member are placed by [`evaluated_at`]: the bound
/// on the value before the expression it has to match, and the expression first for the shapes
/// the table above names. The sort is stable and keyed first by where the member was already
/// placed, so two clauses one rank cannot separate stay where they arrived.
#[must_use]
pub(crate) fn as_the_validator_evaluates_them(violations: &[Violation]) -> Vec<Violation> {
    // Which member each clause is about, by the place that member's FIRST clause took, so
    // clauses about one member stay together even where they did not arrive together.
    let placed = |path: &str| {
        violations
            .iter()
            .position(|violation| violation.path == path)
            .unwrap_or(usize::MAX)
    };
    let mut ordered: Vec<(usize, usize, Violation)> = violations
        .iter()
        .map(|violation| {
            (
                placed(&violation.path),
                evaluated_at(&violation.kind),
                violation.clone(),
            )
        })
        .collect();
    ordered.sort_by_key(|(member, rank, _)| (*member, *rank));
    ordered
        .into_iter()
        .map(|(_, _, violation)| violation)
        .collect()
}

/// Where one clause about a member sits among that member's others: the expression of a shape
/// the table above names before everything, then the bound on the VALUE (`@length`, `@range`),
/// then the expression every other shape declares.
///
/// A requirement that is neither a bound nor an expression — a member that is absent, a value
/// outside an enumerated set, a collection repeating an element — keeps the place it was
/// collected at relative to another such clause, because only the bound and the expression are
/// a recorded order.
fn evaluated_at(kind: &ViolationKind) -> usize {
    match kind {
        ViolationKind::Pattern(pattern) if stated_before_its_bound(pattern) => 0,
        ViolationKind::MinLength(_)
        | ViolationKind::MaxLength(_)
        | ViolationKind::MinValue(_)
        | ViolationKind::MaxValue(_) => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    //! The ordering rule, driven on violations built by hand. The wire behaviour it adds up
    //! to — which operations state which clause first, over which bindings — is
    //! `tests/all/bound_clause_precedes_the_grammar_clause.rs`,
    //! `tests/all/clause_order_travels_with_the_shape.rs` and
    //! `tests/all/refusal_clause_order_and_grammar.rs`.

    use super::*;

    /// One violation about `path`, as either collecting seam reports it.
    fn about(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some(String::new()),
            sensitive: false,
        }
    }

    /// The requirements each clause states, in the order they are stated.
    fn stated(violations: &[Violation]) -> Vec<(String, ViolationKind)> {
        as_the_validator_evaluates_them(violations)
            .into_iter()
            .map(|violation| (violation.path, violation.kind))
            .collect()
    }

    /// RULE: a member's bound clause is stated before its expression clause for a shape
    /// outside the table, and after it for a shape in the table, WHICHEVER order the two
    /// arrived in — so the order is the shape's rather than the collecting seam's.
    #[test]
    fn a_members_bound_and_expression_are_stated_in_its_shapes_order() {
        // A shape of the bound-first group (`StatementId`) and one of the other
        // (`com.amazonaws.lambda#Alias`), each with its bound and its expression clause.
        let bound = || about("statementId", ViolationKind::MinLength(1));
        let expression = || {
            about(
                "statementId",
                ViolationKind::Pattern("^([a-zA-Z0-9-_]+)$".to_string()),
            )
        };
        let alias_bound = || about("name", ViolationKind::MinLength(1));
        let alias_expression = || {
            about(
                "name",
                ViolationKind::Pattern(crate::state::ALIAS_NAME_PATTERN.to_string()),
            )
        };
        // (case, the clauses as collected, the clauses as stated)
        let rows: [(&str, Vec<Violation>, Vec<Violation>); 4] = [
            (
                "a bound-first shape, the bound collected first",
                vec![bound(), expression()],
                vec![bound(), expression()],
            ),
            (
                "a bound-first shape, the expression collected first",
                vec![expression(), bound()],
                vec![bound(), expression()],
            ),
            (
                "an expression-first shape, the bound collected first",
                vec![alias_bound(), alias_expression()],
                vec![alias_expression(), alias_bound()],
            ),
            (
                "an expression-first shape, the expression collected first",
                vec![alias_expression(), alias_bound()],
                vec![alias_expression(), alias_bound()],
            ),
        ];
        for (case, collected, expected) in rows {
            let actual = stated(&collected);
            let wanted: Vec<(String, ViolationKind)> = expected
                .iter()
                .map(|violation| (violation.path.clone(), violation.kind.clone()))
                .collect();
            assert_eq!(
                actual, wanted,
                "case {case:?}: expected {wanted:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the MEMBERS keep the order they were collected in — the order the input shape
    /// declares them — so ranking one member's clauses never moves a clause past another
    /// member's.
    #[test]
    fn the_members_keep_the_order_they_were_collected_in() {
        let collected = vec![
            about(
                "statementId",
                ViolationKind::Pattern("^([a-zA-Z0-9-_]+)$".to_string()),
            ),
            about("statementId", ViolationKind::MinLength(1)),
            about("sourceAccount", ViolationKind::MaxLength(12)),
            about(
                "sourceAccount",
                ViolationKind::Pattern(r"^\d{12}$".to_string()),
            ),
        ];
        let members: Vec<String> = as_the_validator_evaluates_them(&collected)
            .into_iter()
            .map(|violation| violation.path)
            .collect();
        let expected = vec![
            "statementId".to_string(),
            "statementId".to_string(),
            "sourceAccount".to_string(),
            "sourceAccount".to_string(),
        ];
        assert_eq!(
            members, expected,
            "case {:?}: expected {expected:?}, got {members:?}",
            "two members each with two clauses"
        );
    }

    /// RULE: a requirement that is neither a bound nor an expression keeps the place it was
    /// collected at beside another such clause, and nothing is lost or duplicated by the
    /// ranking.
    #[test]
    fn a_clause_that_is_neither_a_bound_nor_an_expression_stays_where_it_arrived() {
        let collected = vec![
            about("statusList", ViolationKind::UniqueItems),
            about(
                "status",
                ViolationKind::EnumValue(vec!["RUNNING".to_string()]),
            ),
            about("functionName", ViolationKind::MissingRequiredMember),
        ];
        let expected: Vec<(String, ViolationKind)> = collected
            .iter()
            .map(|violation| (violation.path.clone(), violation.kind.clone()))
            .collect();
        let actual = stated(&collected);
        assert_eq!(
            actual, expected,
            "case {:?}: expected the clauses unmoved as {expected:?}, got {actual:?}",
            "three requirements that are neither a bound nor an expression"
        );
    }
}
