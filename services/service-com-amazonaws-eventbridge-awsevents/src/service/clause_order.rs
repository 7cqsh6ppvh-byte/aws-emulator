// SPDX-License-Identifier: CC0-1.0

//! The order this service states the clauses of ONE `ValidationException` in.
//!
//! The members stay in the order the framework's validating walk reported them — the order
//! the input shape declares them — and within ONE member the clauses are stated in the order
//! this front door CHECKS the value: the ceiling on its size first, then the expression it
//! must match, then everything else, the floor on its size included. A value longer than the
//! member admits is therefore refused for its size first and its grammar second, and a value
//! shorter than the member admits for its grammar first and its size second.
//!
//! Only the ORDER is decided here. Each clause, its member path and its requirement sentence
//! stay the framework's, so a refusal this order is applied to cannot word a constraint
//! differently from one it is not.
//!
//! Why it is this service's own and not the tree's: the order a front door states two clauses
//! of one member in differs between services, so the shared orders
//! (`service_common::validation_message`) are a menu rather than a rule, and this is the row
//! of that menu this model's recorded refusals follow.

use smithy_server_runtime::{Violation, ViolationKind};
use std::collections::HashMap;

/// Where one violation's clause sits among the clauses about the SAME member: the lower the
/// rank, the earlier the clause is stated.
///
/// A `@length` ceiling is the first thing a value is measured against, the `@pattern` the
/// value's grammar is checked next, and every other requirement — the `@length` floor, a
/// `@range` bound, an enum value set, an absent required member, a uniqueness requirement —
/// is stated after both. Ranking rather than sorting by variant keeps the comparison total
/// and leaves [`ViolationKind`] (which is `#[non_exhaustive]`) free to grow: a class this
/// service has no order for lands in the last bucket and keeps the walk's own position.
fn clause_rank(kind: &ViolationKind) -> u8 {
    match kind {
        ViolationKind::MaxLength(_) => 0,
        ViolationKind::Pattern(_) => 1,
        _ => 2,
    }
}

/// The violations of one refusal in the order this service states them.
///
/// Each violation's key is computed ONCE, in a single pass that remembers where each member
/// was first reported, rather than inside the comparator: a comparator that rescanned the
/// slice would read each path once per pair it is asked about. The sort is STABLE, so two
/// violations this key cannot separate keep the order the walk collected them in, and the
/// walk hands over at most its own ceiling of violations
/// (`service_common::validation::MAX_VIOLATIONS`), so the work is bounded by the framework
/// rather than by one request.
#[must_use]
pub fn as_this_service_states_them(violations: &[Violation]) -> Vec<&Violation> {
    let mut first_reported_at: HashMap<&str, usize> = HashMap::with_capacity(violations.len());
    let mut keyed: Vec<((usize, u8), &Violation)> = violations
        .iter()
        .enumerate()
        .map(|(position, violation)| {
            let member = *first_reported_at
                .entry(violation.path.as_str())
                .or_insert(position);
            ((member, clause_rank(&violation.kind)), violation)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, violation)| violation).collect()
}
