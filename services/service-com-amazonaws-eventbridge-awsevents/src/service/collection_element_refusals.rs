// SPDX-License-Identifier: CC0-1.0

//! Where this service reports a constraint one ELEMENT of a collection broke, and what the
//! clause about it requires.
//!
//! RULE: a constraint violated by an element of a LIST is reported ONCE, at the member the
//! list sat at — not at the offending element — quoting the whole collection that member
//! held and requiring the element shape's WHOLE declared constraint set, nested inside
//! `Member must satisfy constraint: [ … ]`. So a request whose list carries one id too long
//! is told the member, the list it sent and every bound and expression an element has to
//! satisfy, rather than the one constraint that happened to fail.
//!
//! The same rule over the other collection: a constraint violated by a MAP's VALUE is
//! reported at the member the map sat at, quoting the map that member held and requiring the
//! value shape's whole declared set, nested inside
//! `Map value must satisfy constraint: [ … ]` — so one offending map is one validation error
//! about one member, however many of its entries, or of one value's constraints, broke.
//! Which maps those are, and what their keys require, is reference data both halves of a
//! map's refusal read ([`crate::state::target_maps`]).
//!
//! It is a property of the MODEL and not of any operation: the element set is read off the
//! member's own schema ([`::service_common::validation_message::element_constraint_set`],
//! this tree's one reading of those sets, which codegen attaches a collection member's
//! element constraints to) over every operation input of this service
//! ([`INPUT_SCHEMAS`]) and the shapes those inputs nest ([`NESTED_COLLECTION_SHAPES`]), so
//! every constrained list of every operation is reported this way at any depth, and nothing
//! here is keyed to one request's shape. A list whose elements declare no constraint of
//! their own — every list of STRUCTURES in this model, whose members keep their own paths
//! and their own clauses — is not grouped at all.
//!
//! Nothing about the WORDING lives here: the nesting sentence is the shared home's
//! ([`::service_common::validation_message::element_set_requirement`]), each requirement
//! inside it is the framework's own ([`::service_common::validation_message::requirement`])
//! over the two renderings this service chooses wherever it states a requirement — an
//! expression as this service publishes it ([`crate::state::pattern_requirement`]) and an
//! enumerated set in the order this service lists that type's values
//! ([`crate::state::enum_value_set::requirement_over`], the same derivation
//! [`super::enum_value_sets`] applies to the violations the framework found) — and the
//! clause around it is the one [`crate::state::constraint_clause`] states for every refused
//! member of this service.
//!
//! The collection a clause quotes is the value that member HELD, which no violation carries:
//! it comes from the request, through the echo walk [`super::QuotingSubmittedValues`] drives
//! (`service_common::validation`, which owns every bound on what one clause may quote and
//! renders a `@sensitive` value as the marker that stands for a withheld one). Where that
//! walk offers no rendering for the member — a seam that holds no request, a collection past
//! the bounds it states — the clause stays the framework's own one about the element: a
//! grouped clause that quoted nothing would be text this service never emits.

use ::service_common::validation::list_of_element;
use ::service_common::validation_message::{
    element_constraint_set, element_set_requirement, map_value_set_requirement, requirement,
};
use ::smithy_server_runtime::{Violation, ViolationKind};

use ::aws_smithy_schema::Schema;

/// Every operation INPUT shape of this service, as the schemas codegen derives from the
/// Smithy model.
///
/// ALL of them rather than the ones a recorded refusal happens to name: the rule holds for
/// every constrained collection of every operation.
/// `grep -h 'super::types::.*_INPUT_SCHEMA' src/ops/*.rs` names exactly these, one per
/// operation file; one missing from this list is not a wrong clause, only a clause stating
/// the constraint that failed rather than the element shape's whole set.
const INPUT_SCHEMAS: &[&Schema] = {
    use crate::ops::types;

    &[
        types::ACTIVATE_EVENT_SOURCE_INPUT_SCHEMA,
        types::CANCEL_REPLAY_INPUT_SCHEMA,
        types::CREATE_API_DESTINATION_INPUT_SCHEMA,
        types::CREATE_ARCHIVE_INPUT_SCHEMA,
        types::CREATE_CONNECTION_INPUT_SCHEMA,
        types::CREATE_ENDPOINT_INPUT_SCHEMA,
        types::CREATE_EVENT_BUS_INPUT_SCHEMA,
        types::CREATE_PARTNER_EVENT_SOURCE_INPUT_SCHEMA,
        types::DEACTIVATE_EVENT_SOURCE_INPUT_SCHEMA,
        types::DEAUTHORIZE_CONNECTION_INPUT_SCHEMA,
        types::DELETE_API_DESTINATION_INPUT_SCHEMA,
        types::DELETE_ARCHIVE_INPUT_SCHEMA,
        types::DELETE_CONNECTION_INPUT_SCHEMA,
        types::DELETE_ENDPOINT_INPUT_SCHEMA,
        types::DELETE_EVENT_BUS_INPUT_SCHEMA,
        types::DELETE_PARTNER_EVENT_SOURCE_INPUT_SCHEMA,
        types::DELETE_RULE_INPUT_SCHEMA,
        types::DESCRIBE_API_DESTINATION_INPUT_SCHEMA,
        types::DESCRIBE_ARCHIVE_INPUT_SCHEMA,
        types::DESCRIBE_CONNECTION_INPUT_SCHEMA,
        types::DESCRIBE_ENDPOINT_INPUT_SCHEMA,
        types::DESCRIBE_EVENT_BUS_INPUT_SCHEMA,
        types::DESCRIBE_EVENT_SOURCE_INPUT_SCHEMA,
        types::DESCRIBE_PARTNER_EVENT_SOURCE_INPUT_SCHEMA,
        types::DESCRIBE_REPLAY_INPUT_SCHEMA,
        types::DESCRIBE_RULE_INPUT_SCHEMA,
        types::DISABLE_RULE_INPUT_SCHEMA,
        types::ENABLE_RULE_INPUT_SCHEMA,
        types::LIST_API_DESTINATIONS_INPUT_SCHEMA,
        types::LIST_ARCHIVES_INPUT_SCHEMA,
        types::LIST_CONNECTIONS_INPUT_SCHEMA,
        types::LIST_ENDPOINTS_INPUT_SCHEMA,
        types::LIST_EVENT_BUSES_INPUT_SCHEMA,
        types::LIST_EVENT_SOURCES_INPUT_SCHEMA,
        types::LIST_PARTNER_EVENT_SOURCE_ACCOUNTS_INPUT_SCHEMA,
        types::LIST_PARTNER_EVENT_SOURCES_INPUT_SCHEMA,
        types::LIST_REPLAYS_INPUT_SCHEMA,
        types::LIST_RULE_NAMES_BY_TARGET_INPUT_SCHEMA,
        types::LIST_RULES_INPUT_SCHEMA,
        types::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        types::LIST_TARGETS_BY_RULE_INPUT_SCHEMA,
        types::PUT_EVENTS_INPUT_SCHEMA,
        types::PUT_PARTNER_EVENTS_INPUT_SCHEMA,
        types::PUT_PERMISSION_INPUT_SCHEMA,
        types::PUT_RULE_INPUT_SCHEMA,
        types::PUT_TARGETS_INPUT_SCHEMA,
        types::REMOVE_PERMISSION_INPUT_SCHEMA,
        types::REMOVE_TARGETS_INPUT_SCHEMA,
        types::START_REPLAY_INPUT_SCHEMA,
        types::TAG_RESOURCE_INPUT_SCHEMA,
        types::TEST_EVENT_PATTERN_INPUT_SCHEMA,
        types::UNTAG_RESOURCE_INPUT_SCHEMA,
        types::UPDATE_API_DESTINATION_INPUT_SCHEMA,
        types::UPDATE_ARCHIVE_INPUT_SCHEMA,
        types::UPDATE_CONNECTION_INPUT_SCHEMA,
        types::UPDATE_ENDPOINT_INPUT_SCHEMA,
        types::UPDATE_EVENT_BUS_INPUT_SCHEMA,
    ]
};

/// The shapes this service's operation inputs NEST that declare a collection member of
/// constrained SCALARS — the members a clause of this class can be stated at below the top
/// level.
///
/// Why they are needed beside [`INPUT_SCHEMAS`]: the element set is looked up by the member a
/// clause is stated at, and codegen attaches a collection member's element constraints to
/// that member's OWN schema — which, for a member of a nested structure, lives on THAT
/// shape's schema rather than on the operation input's. So a nested member is looked up by
/// its own name here.
///
/// `grep -n 'Vec<String>' src/ops/types/*.rs` over the shapes an operation INPUT reaches
/// names exactly these. A shape whose collection members hold STRUCTURES is absent for the
/// reason the module header states: a structure element declares no constraints of its own.
/// A member two of them declare with the same element set reads the same either way, and one
/// they declare differently resolves to nothing, which leaves the framework's own clause.
const NESTED_COLLECTION_SHAPES: &[&Schema] = {
    use crate::ops::types;

    &[
        // A replay's destination filters.
        types::REPLAY_DESTINATION_SCHEMA,
        // The instance ids, or tag values, a Run Command target names.
        types::RUN_COMMAND_TARGET_SCHEMA,
        // An API-destination target's path parameter values.
        types::HTTP_PARAMETERS_SCHEMA,
        // The statements a Redshift Data target runs.
        types::REDSHIFT_DATA_PARAMETERS_SCHEMA,
        // The resources a published event concerns, on either publication's entry.
        types::PUT_EVENTS_REQUEST_ENTRY_SCHEMA,
        types::PUT_PARTNER_EVENTS_REQUEST_ENTRY_SCHEMA,
    ]
};

/// The clause this service states for `violation` when it is a constraint one ELEMENT of a
/// collection broke, or `None` for every other violation — which keeps its own clause and
/// its own path.
///
/// `quoted_collection` answers with the collection that member held, as a clause quotes it,
/// by the member path the clause is stated at; `None` declines the grouping for the reason
/// the module header gives.
pub(crate) fn element_set_clause(
    violation: &Violation,
    quoted_collection: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let (collection, requirement) = stated_collection_set(&violation.path)?;
    let quoted = quoted_collection(collection)?;
    Some(crate::state::constraint_clause(
        collection,
        Some(&quoted),
        &requirement,
    ))
}

/// The collection member a clause about `path` is stated at, and the requirement it nests —
/// for a violation reported at an ELEMENT of a list or at an ENTRY of a map — or `None` for
/// every other violation.
///
/// The two collections are the same rule over the two shapes: the framework reports the
/// constraint the one offending element or value broke, at that element or entry, and this
/// service reports it at the member the collection sat at over the whole declared set of the
/// shape it is about. Only the nesting sentence differs, and each is the shared home's.
fn stated_collection_set(path: &str) -> Option<(&str, String)> {
    if let Some(list) = list_of_element(path) {
        return Some((list, stated_element_set(list)?));
    }
    let map = crate::state::target_maps::map_of_entry(path)?;
    Some((map, stated_map_value_set(map)?))
}

/// The requirement a clause stated at the MAP member `map` nests: the VALUE shape's whole
/// declared set, inside `Map value must satisfy constraint: [ … ]`, or `None` where this
/// model declares no constraint on that member's values — which leaves the clause the
/// framework's own one about the entry.
///
/// The set is read off the MODEL through the one reading of a collection member's element
/// constraints this tree has ([`crate::state::target_maps::value_constraints`], which for a
/// map member answers the value shape's), and each requirement is stated the way this service
/// states one ([`stated_requirement`]), so a requirement nested in a map's clause and the
/// same requirement on a member of its own read alike.
fn stated_map_value_set(map: &str) -> Option<String> {
    let declared = crate::state::target_maps::value_constraints(map)?;
    let requirements: Vec<String> = declared.into_iter().map(stated_requirement).collect();
    Some(map_value_set_requirement(&requirements))
}

/// The requirement a clause stated at the collection member `collection` nests: the element
/// shape's whole declared constraint set, inside `Member must satisfy constraint: [ … ]`, or
/// `None` where no shape of this model declares a constraint on that member's elements —
/// which leaves the clause the framework's own.
///
/// A member of an operation INPUT is looked up by its whole path, and one nested inside a
/// structure by its own member name on the shapes this service nests
/// ([`NESTED_COLLECTION_SHAPES`]).
fn stated_element_set(collection: &str) -> Option<String> {
    let declared = element_constraint_set(INPUT_SCHEMAS, collection).or_else(|| {
        let (_, nested) = collection.rsplit_once('.')?;
        element_constraint_set(NESTED_COLLECTION_SHAPES, nested)
    })?;
    let requirements: Vec<String> = declared.into_iter().map(stated_requirement).collect();
    Some(element_set_requirement(&requirements))
}

/// One constraint of an element shape as this service states that requirement: the
/// framework's own sentence over the two renderings this service chooses — the expression it
/// publishes for the member's shape, and an enumerated set in the order it lists that type's
/// values — so a requirement nested in a collection's clause and the same requirement on a
/// member of its own read alike.
fn stated_requirement(kind: ViolationKind) -> String {
    match kind {
        // The CHECK always used the model's expression as written; only the quoting is this
        // service's ([`crate::state::pattern_requirement`], which states the whole sentence
        // for this class).
        ViolationKind::Pattern(pattern) => crate::state::pattern_requirement(&pattern),
        // The one derivation of this service's listing order, reached through the same door
        // a handler enforcing an unmodelled enum uses
        // ([`crate::state::enum_value_set::requirement_over`]).
        ViolationKind::EnumValue(declared) => {
            crate::state::enum_value_set::requirement_over(&declared)
        }
        other => requirement(other),
    }
}
