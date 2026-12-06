// SPDX-License-Identifier: CC0-1.0

//! How Directory Service Data WORDS a request the constraint layer refused — the parts of
//! that wording the layer itself cannot state.
//!
//! A constraint refusal is the framework's envelope over one clause per violation, each
//! naming the value that was rejected, the member path it sat at and the requirement it
//! failed. The envelope, the paths and the requirement sentences are the framework's and are
//! never restated here; three halves of that rendering are not the framework's to know, and
//! this module is where each is answered, every one delegated to the shared renderer that
//! owns it:
//!
//! * **The value half of a clause is the value the REQUEST carried, unless the model
//!   WITHHOLDS it.** The framework's walk has no rendering for a COLLECTION — `@length` on
//!   a list is checked on the member before the walk descends into its elements, so what it
//!   stores is a SUMMARY of the size (`<n> items`), text no caller ever sent — and it
//!   ELIDES a long value at a ceiling of its own, behind a marker naming the byte count.
//!   Both are replaced by the value as the request's own rendering of it reads: a list as
//!   `[<element>, …]`
//!   (`service_common::validation_message::quoting_the_submitted_collection`), a scalar as
//!   the bytes submitted (`…::quoting_the_whole_submitted_value`). A member the model marks
//!   `@sensitive` is the one exception and is restored NOWHERE: the walk withheld its value
//!   as the violation was recorded, and the clause this service states is the one the walk
//!   wrote — the member and the requirement, and no value at all.
//! * **A constraint broken by a list's ELEMENTS is stated at the LIST.** The framework
//!   reports one clause per offending element, at `<list>.<position>.member`, naming only the
//!   constraint that element broke; this service states ONE clause at `<list>`, quoting the
//!   whole list and listing every requirement the ELEMENT shape declares — the set a caller
//!   needs to build a value the member admits, which the violations alone cannot carry
//!   because they hold only the constraints that failed
//!   (`…::aws_validation_refusal_over_elements_quoting`, which reads the set off the
//!   operation input schemas the generator attached it to).
//! * **An enumerated type's value set is stated in the order this service LISTS it in**,
//!   which is a property of the enum rather than of the request and is not the order the
//!   model declares its members in ([`STATED_ENUM_VALUE_SETS`], handed to the tree's shared
//!   statement of that rule, `service_common::validation_message::in_stated_enum_order`).
//! * **The clauses of ONE refusal are stated in this service's own fixed order**, by the
//!   member path each is stated at ([`in_stated_clause_order`]) — neither the order the
//!   request wrote its members in nor the order the model declares them.
//!
//! A `@pattern` requirement is quoted as the EXPRESSION a value must satisfy rather than as
//! the model's anchored literal, through the tree's one statement of that rendering
//! (`service_common::validation::unanchored`): the `^`/`$` pair is how Smithy writes a
//! whole-value match, which "must satisfy regular expression pattern" already says. The CHECK
//! always runs the model's pattern as written.
//!
//! Nothing is re-checked and no constraint is re-implemented: the violations come from the
//! framework's own machinery (the protocol's deserializer for an absent `@required` member,
//! `constraints::validate` over the built input) through the tree's shared collecting walk,
//! which also owns every bound on what one clause may quote.

use std::collections::HashMap;

use aws_smithy_runtime_api::http::Request as RtRequest;
use aws_smithy_schema::Schema;
use service_common::validation::{refusing_violations_with_mapped_echoes, unanchored};
use service_common::validation_message::{
    aws_validation_refusal_over_elements_quoting, in_stated_enum_order,
    quoting_the_submitted_collection, quoting_the_whole_submitted_value, StatedEnumValueSets,
};
use smithy_server_runtime::{Operation, Refusal, ServerHttpProtocol, Violation};

use crate::ops::types::{GROUP_SCOPE_VALUES, GROUP_TYPE_VALUES, UPDATE_TYPE_VALUES};

/// The order this service states each enumerated type's value set in when it refuses a value
/// outside that enum: one row per enum, the values as the MODEL declares them paired with the
/// values as this SERVICE lists them.
///
/// A row's order is FIXED text per enum: no member of the request and nothing in the store
/// varies it, and it is not the order the model declares the enum's members in
/// (`smithy_query(query="shape", shape="GroupType"/"GroupScope"/"UpdateType")` declares
/// `Distribution, Security`, `DomainLocal, Global, Universal, BuiltinLocal` and `ADD, REPLACE,
/// REMOVE`). The model half of each row is the generated value list of that enum, so a row
/// cannot drift from the shape it is about; the `validation_message_rendering` suite pins that
/// each stated half holds exactly the values its model half does, reordered and nothing else,
/// so a refusal can never advertise a value the enum does not admit.
///
/// One row per enum this service has shown an order for; a value set absent from the table is
/// stated as it was presented, because nothing says this service lists it otherwise.
/// `MemberType` is such an enum: no request member of any operation targets it, so no refusal
/// states its set.
pub const STATED_ENUM_VALUE_SETS: &StatedEnumValueSets<'static> = &[
    (GROUP_TYPE_VALUES, &["Security", "Distribution"]),
    (
        GROUP_SCOPE_VALUES,
        &["Global", "DomainLocal", "BuiltinLocal", "Universal"],
    ),
    (UPDATE_TYPE_VALUES, &["ADD", "REMOVE", "REPLACE"]),
];

/// Every violation that refuses `req` before `O`'s handler runs — a `@required` member
/// absent, or a value outside a declared constraint — with each clause's value half stating
/// what the caller submitted (except for a member the model WITHHOLDS the value of), and
/// with every list of scalars the request carried, keyed by the member path a clause names
/// that list at.
///
/// Both halves come out of ONE read of the request, the tree's shared collecting walk
/// (`service_common::validation::refusing_violations_with_mapped_echoes`): the violations are
/// the framework's own, and the lists are the value a clause stated AT a list member quotes,
/// which no violation carries. Empty when the request satisfies the model, and empty for a
/// failure that is NOT a refusal — a body the codec cannot read is a serialization failure,
/// which this service's request layer answers before this walk is reached.
#[must_use]
pub fn refusing_request<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> (Vec<Violation>, HashMap<String, String>) {
    let (refused, lists) = refusing_violations_with_mapped_echoes::<O>(protocol, req);
    let violations = refused
        .into_iter()
        .map(|(violation, echo)| {
            // A member the model marks `@sensitive` keeps the clause the walk wrote, which
            // names the member and the requirement and states NO value: the value is the
            // one thing such a clause must not disclose, so neither restoring rule below
            // is asked about it and the request's bytes never leave the walk.
            if violation.sensitive {
                return violation;
            }
            // A collection's clause states the collection, a scalar's the bytes submitted;
            // each rule touches only its own clause, so the two compose rather than overlap.
            let quoted = quoting_the_submitted_collection(violation, echo.clone());
            quoting_the_whole_submitted_value(quoted, &echo)
        })
        .collect();
    (violations, lists)
}

/// The order this service states the clauses of ONE refusal in: by the member path each
/// clause is stated at, in lexicographic order.
///
/// A request that breaks the constraints of two members is refused with both clauses in one
/// message, and which clause comes first is a property of the SERVICE: it is neither the
/// order the request wrote its members in nor the order the model declares them, so one
/// request always reads back one message however a client happened to serialize it.
///
/// Only the ORDER changes: each clause, its member path, its echoed value and its
/// requirement keep coming from the framework. The sort is STABLE, so two clauses about ONE
/// member keep the order the framework's walk collected them in — which of a member's
/// requirements is reported first is the walk's to say and not this module's — and the walk
/// hands over at most its own ceiling of violations, so the work is bounded by the tree's
/// shared walk rather than by one request.
fn in_stated_clause_order(violations: &[Violation]) -> Vec<Violation> {
    let mut ordered = violations.to_vec();
    ordered.sort_by(|left, right| left.path.cmp(&right.path));
    ordered
}

/// The prose this service states for `violations`: how many of the request's values failed,
/// then one clause per failure, in the renderings this module's docs list. `None` when there
/// is nothing to refuse.
///
/// `input_schemas` are the operation input shapes the ELEMENT constraint sets are read off —
/// the schemas of the operation that was called, or every one this service serves where the
/// refusal does not say which. `quoted_collection` answers, for the member path a clause is
/// stated at, the collection that member held; `None` from it states the clause with no value,
/// which is the fail-safe direction.
#[must_use]
pub fn refusal_message(
    violations: &[Violation],
    input_schemas: &[&'static Schema],
    quoted_collection: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let stated: Vec<Violation> = in_stated_clause_order(violations)
        .iter()
        .map(|violation| in_stated_enum_order(violation, STATED_ENUM_VALUE_SETS))
        .collect();
    aws_validation_refusal_over_elements_quoting(
        &Refusal::Invalid(stated),
        input_schemas,
        unanchored,
        quoted_collection,
    )
    .map(|refused| refused.message)
}
