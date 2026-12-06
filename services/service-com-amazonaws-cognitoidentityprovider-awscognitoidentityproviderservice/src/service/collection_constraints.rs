// SPDX-License-Identifier: CC0-1.0

//! A constraint one of a COLLECTION's own elements or values broke, stated at the
//! COLLECTION member.
//!
//! # The rule
//!
//! A constraint a model declares on the ELEMENT shape of a list, or on the VALUE shape of a
//! map, is broken by one entry, and the framework's validating walk reports it where it
//! found it — at `<collection>.<position>.member` for a list element and at
//! `<collection>.<key>` for a map value — carrying the one constraint that failed and the
//! entry's own value. Amazon Cognito reports such a refusal at the COLLECTION MEMBER
//! instead: the clause names that member, quotes the whole collection the request carried
//! (`[<element>, …]` for a list, `{<key>=<value>, …}` for a map) and states the element or
//! value shape's WHOLE declared constraint set, nested inside `Member must satisfy
//! constraint: [ … ]` for a list's elements and `Map value must satisfy constraint: [ … ]`
//! for a map's values. So one offending collection is ONE validation error, however many of
//! its entries — or of one entry's constraints — were broken.
//!
//! # Where the facts come from
//!
//! Nothing about the refusal is re-derived here:
//!
//! * WHICH violations are grouped is read off the member path the framework's own walk
//!   built ([`list_of_element`], and the map reading inside
//!   [`stated_map_value_clauses`]);
//! * the constraint SET is the one codegen attached to the collection member from the model
//!   ([`element_constraint_set`]) — the refusal carries only the constraints that FAILED, so
//!   a set read off the violations would be missing the ones the value satisfied;
//! * each requirement SENTENCE is the framework's own ([`requirement`]), with the two
//!   renderings this service owns applied to it — the `@pattern` expression as this endpoint
//!   publishes it for that member ([`super::pattern_as_stated`]) and an enumerated type's
//!   value set in the order its own table is walked ([`hashed_enum_order`]) — so a
//!   requirement nested in a collection's clause reads exactly like one a reported member
//!   gets;
//! * the nested wrapper, the clause spelling and the envelope are the shared ones
//!   ([`element_set_requirement`], [`collection_clause`], and the envelope the caller
//!   renders with), so this service cannot word a grouped clause differently from any
//!   other;
//! * the COLLECTION a clause quotes is the value that member held, which no violation
//!   carries and only the request can answer ([`submitted_request_lists`] for a list, the
//!   request's own body for a map), under the bounds those readings state.
//!
//! A member whose value the model marks `@sensitive` is never grouped: such a clause names
//! the member and the requirement alone ([`super::withholds_the_submitted_value`]), and a
//! collection quoted at it would disclose exactly what that mark withholds.

use ::std::collections::HashMap;

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::submitted_collections::{in_hashed_entry_order, stated_map_value_clauses};
use ::service_common::validation::{
    list_of_element, quoted_echo_up_to, submitted_request_lists, MAX_VIOLATIONS,
};
use ::service_common::validation_message::{
    collection_clause, element_constraint_set, element_set_requirement, hashed_enum_order,
    requirement,
};
use ::smithy_server_runtime::{Operation, ServerHttpProtocol};

/// The clause each violation of `violations` earns as a constraint one of a COLLECTION's
/// elements or values broke, keyed by the member path that earned it — and nothing at all
/// for a violation that is not one, which keeps the clause the caller would state anyway.
///
/// Two entries of one collection, and two constraints of one entry, earn the SAME clause —
/// it names the member, the whole collection and the whole set — so the caller stating each
/// distinct clause once states one validation error for one offending collection.
pub(super) fn stated_clauses<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
    violations: &[Violation],
) -> HashMap<String, String> {
    let mut clauses = element_clauses::<O>(protocol, req, violations);
    // A map's values are the other collection grouping, read from the request body by the
    // one module that owns that sentence; the entries are stated in the order the table
    // holding them is walked, which is the order this endpoint states a hashed set in
    // ([`MAP_ENTRY_ORDER`]).
    clauses.extend(stated_map_value_clauses(
        violations,
        req,
        &[O::INPUT_SCHEMA],
        map_value_pattern_as_stated,
        in_hashed_entry_order,
    ));
    clauses
}

/// The `@pattern` expression a requirement nested at a MAP member quotes: the text the
/// model writes, anchors and all.
///
/// The one map member of this model whose VALUE shape declares an expression is a terms
/// document's `Links` (`LinksType`'s value is `LinkUrlType`,
/// `smithy_query(query="shape",shape="LinksType")`), and a terms document's members are the
/// ones this endpoint quotes as the model writes them rather than with the whole-value
/// anchors dropped ([`super::PATTERN_QUOTED_AS_WRITTEN`]) — so the rendering follows the
/// shape here exactly as it does for a member the walk reported.
///
/// The CHECK is the model's pattern as written either way: this decides only what the
/// message advertises.
fn map_value_pattern_as_stated(expression: &str) -> String {
    expression.to_string()
}

/// The clause each violation at a LIST ELEMENT earns, keyed by the violation's own member
/// path.
///
/// The request is read for its lists only when a violation actually names one of their
/// elements, so a refusal about nothing else pays for no extra read; the clause is built
/// ONCE per collection and reused for every further violation under it, so the renderings
/// one refusal performs are bounded by the collections it names rather than by the entry
/// count a request chooses.
fn element_clauses<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
    violations: &[Violation],
) -> HashMap<String, String> {
    if !violations.iter().any(groups_at_its_collection) {
        return HashMap::new();
    }
    let submitted = submitted_request_lists::<O>(protocol, req);
    // What each collection earns, built the first time a violation names it — the NEGATIVE
    // answer included, so a member no clause can be stated at is decided once too.
    let mut stated: HashMap<&str, Option<String>> = HashMap::new();
    let mut clauses: HashMap<String, String> = HashMap::new();
    for violation in violations.iter().take(MAX_VIOLATIONS) {
        if !groups_at_its_collection(violation) {
            continue;
        }
        let Some(collection) = list_of_element(&violation.path) else {
            continue;
        };
        let clause = stated
            .entry(collection)
            .or_insert_with(|| element_clause::<O>(collection, &submitted));
        if let Some(clause) = clause {
            clauses.insert(violation.path.clone(), clause.clone());
        }
    }
    clauses
}

/// Whether `violation` is one stated at the collection its element belongs to: a violation
/// found at a list ELEMENT whose value this endpoint does not withhold.
fn groups_at_its_collection(violation: &Violation) -> bool {
    !violation.sensitive && list_of_element(&violation.path).is_some()
}

/// The clause stated at the list member `collection`, or `None` when this model declares no
/// element constraint set for that member — which is every member that is not a list of
/// constrained scalars, and which keeps the framework's own per-element clause.
///
/// `submitted` are the lists the request carried, keyed by the member path the walk reports
/// each at; a list that is not among them (one the reading's bounds declined to render, or
/// one whose elements have no text rendering) leaves the clause stating no value at all,
/// which is the same half a collection's own `@length` clause drops.
fn element_clause<O: Operation>(
    collection: &str,
    submitted: &HashMap<String, String>,
) -> Option<String> {
    let declared = element_constraint_set(&[O::INPUT_SCHEMA], collection)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| stated_requirement(collection, kind))
        .collect();
    let quoted = submitted
        .get(collection)
        .map(|rendered| quoted_echo_up_to(rendered, super::MAX_QUOTED_VALUE).into_owned());
    Some(collection_clause(
        collection,
        quoted.as_deref(),
        &element_set_requirement(&requirements),
    ))
}

/// One constraint of a collection's element shape as a clause of this endpoint states it:
/// the framework's own words for the class ([`requirement`]), over the two renderings this
/// endpoint owns — the expression it publishes for the member at `collection`
/// ([`super::pattern_as_stated`]) and an enumerated type's set in the order its own table is
/// walked ([`hashed_enum_order`]).
fn stated_requirement(collection: &str, kind: ViolationKind) -> String {
    match kind {
        ViolationKind::Pattern(expression) => requirement(ViolationKind::Pattern(
            super::pattern_as_stated(collection, &expression),
        )),
        ViolationKind::EnumValue(declared) => requirement(ViolationKind::EnumValue(
            hashed_enum_order(&declared)
                .into_iter()
                .map(str::to_string)
                .collect(),
        )),
        other => requirement(other),
    }
}
