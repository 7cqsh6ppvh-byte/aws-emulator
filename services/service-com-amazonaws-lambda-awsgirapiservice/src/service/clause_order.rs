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
//! Every other member keeps the bound-first order the collecting walk already places its
//! clauses in — among them the `DurableExecutionName`, `LogGroup`, `StatementId`,
//! `LayerVersionArn`, `SourceOwner`, `RevisionId` and `ResourcePolicy` shapes, whose recorded
//! refusals state the bound clause first — so nothing here reorders a clause that was already
//! where the service states it.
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
/// declares them — and so do the clauses about a member whose shape is not in the table above:
/// the sort is stable and keyed first by where the member was already placed, so the only
/// movement is an expression clause rising above the bound clauses of its own member.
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
    let expression_first = |violation: &Violation| match &violation.kind {
        ViolationKind::Pattern(pattern) => usize::from(!stated_before_its_bound(pattern)),
        _ => 1,
    };
    let mut ordered: Vec<(usize, usize, Violation)> = violations
        .iter()
        .map(|violation| {
            (
                placed(&violation.path),
                expression_first(violation),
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
