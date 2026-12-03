// SPDX-License-Identifier: CC0-1.0

//! The modelled `@pattern` the centralized constraint walk cannot enforce, reported in
//! the refusal it DOES state.
//!
//! # The rule
//!
//! A value outside several constraints of ONE member is refused with a clause for each,
//! and the count the envelope opens with is the number of clauses — "2 validation errors
//! detected: Value '' at 'name' failed to satisfy constraint: Member must have length
//! greater than or equal to 1; Value '' at 'name' failed to satisfy constraint: Member
//! must satisfy regular expression pattern: …". Which constraints a member has is the
//! MODEL's answer, so a constraint the walk happens not to check is not a constraint the
//! refusal may leave unsaid.
//!
//! One `@pattern` of this model is in exactly that position: `CharacterRestrictedName`
//! (`smithy_query(query="shape",shape="CharacterRestrictedName")`) is declared with a
//! LOOKAHEAD, which is outside the regex dialect the walk compiles
//! (`crate::state::ALIAS_NAME_PATTERN` records the expression and
//! `crate::state::alias_name_matches_pattern` reads it without a regex engine), so the
//! walk reports every other constraint of such a member and says nothing about this one.
//! The clause is therefore stated here, over the value the REQUEST carried, so a member
//! outside both its length bound and its pattern is refused with both clauses rather than
//! with one.
//!
//! The clause is stated AFTER the ones the walk stated, which is the order this service's
//! recordings show for such a member (the length clause first, the `@pattern` clause after
//! it) — where a member whose clauses the walk stated BOTH of states its `@pattern` first
//! ([`super::validation`], which owns both orders and the wording around them).
//!
//! # Where it sits
//!
//! In the per-operation layer that holds the request ([`super::submitted_values`]): the
//! member is identified by the OPERATION that declares it, because the same member NAME
//! targets a shape with no pattern at all in other operations of this model
//! (`CreateStateMachineInput$name` targets `Name`), and the value is the request's own,
//! which [`::smithy_server_runtime::Service::override_refusal`] is never handed.
//!
//! A request the walk refuses for nothing at all is not read here: the operation serves
//! it, and its handler states this same clause through the same envelope
//! (`crate::state::pattern_violation_message`) for a value that broke the pattern alone.

use ::service_common::validation::submitted_request_leaves;
use ::smithy_server_runtime::{Operation, Violation, ViolationKind};

/// One member whose modelled `@pattern` the walk cannot enforce: the operation that
/// declares it, the member path a clause about it is stated at, the expression the clause
/// quotes, and the reader that judges the value against it.
struct UnenforcedPattern {
    operation: &'static str,
    member: &'static str,
    pattern: &'static str,
    /// Whether the value SATISFIES the expression, read without a regex engine.
    satisfied: fn(&str) -> bool,
}

/// Every such member of this model.
///
/// Source: the model itself — the two operations declaring a member whose target shape is
/// `CharacterRestrictedName`
/// (`smithy_query(query="operation",operation="CreateStateMachineAlias")` and
/// `…="UpdateStateMachineAlias"`, each with `name` targeting it). A member whose
/// `@pattern` the walk compiles is absent: the walk reports it, and a second clause here
/// would state it twice.
const UNENFORCED_PATTERNS: &[UnenforcedPattern] = &[
    UnenforcedPattern {
        operation: "CreateStateMachineAlias",
        member: "name",
        pattern: crate::state::ALIAS_NAME_PATTERN,
        satisfied: crate::state::alias_name_matches_pattern,
    },
    UnenforcedPattern {
        operation: "UpdateStateMachineAlias",
        member: "name",
        pattern: crate::state::ALIAS_NAME_PATTERN,
        satisfied: crate::state::alias_name_matches_pattern,
    },
];

/// Whether any member of `operation` carries such a pattern — asked before the request is
/// read, so a refusal of an operation that declares none costs nothing.
pub(super) fn any_of(operation: &str) -> bool {
    UNENFORCED_PATTERNS
        .iter()
        .any(|unenforced| unenforced.operation == operation)
}

/// The clauses `req` earns from the patterns the walk could not enforce: one per such
/// member whose submitted value does not satisfy its expression.
///
/// The values come from the SAME collecting walk the violations do
/// ([`submitted_request_leaves`]), so the value a clause states is the one the request
/// carried; a member the request did not send carries no value to judge, and so earns no
/// clause.
pub(super) fn violations_of<Op: Operation>(
    protocol: &dyn ::smithy_server_runtime::ServerHttpProtocol,
    req: &::aws_smithy_runtime_api::http::Request,
) -> Vec<Violation> {
    if !any_of(Op::NAME) {
        return Vec::new();
    }
    let submitted = submitted_request_leaves::<Op>(protocol, req);
    UNENFORCED_PATTERNS
        .iter()
        .filter(|unenforced| unenforced.operation == Op::NAME)
        .filter_map(|unenforced| {
            let (_, value) = submitted
                .iter()
                .find(|(path, _)| path == unenforced.member)?;
            (!(unenforced.satisfied)(value)).then(|| Violation {
                path: unenforced.member.to_string(),
                kind: ViolationKind::Pattern(unenforced.pattern.to_string()),
                value: Some(value.clone()),
                sensitive: false,
            })
        })
        .collect()
}
