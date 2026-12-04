// SPDX-License-Identifier: CC0-1.0

//! WHERE a constraint broken by an ELEMENT of a collection is stated, and WHAT it states.
//!
//! The framework's validating walk reports such a violation at the element it found it on —
//! `<collection>.<1-based position>.member`, naming the one constraint that element broke —
//! because that is where the value is. CloudWatch Logs states it once at the COLLECTION
//! MEMBER, with every requirement the ELEMENT SHAPE declares nested inside
//! `Member must satisfy constraint: [ … ]`: so a request breaking two of an element's
//! constraints, and one whose two elements are both outside them, are ONE validation error
//! about one member, and a caller is told what every element of that collection has to
//! satisfy rather than which constraint one of them happened to miss first.
//!
//! The nested set is read off the MODEL and not off the refusal: the violations carry only
//! the constraints that FAILED, so a set read off them would be missing the ones the value
//! satisfied (a thirteen-character account identifier breaks the twelve-character maximum
//! and the digit class while satisfying the minimum, and the clause states all three).
//! Codegen attaches a collection member's element constraints to that member's schema, which
//! is what [`::service_common::validation_message::element_constraint_set`] reads, and the
//! ORDER the requirements are stated in is that shared reading's: the `@length` maximum, its
//! minimum, the numeric bounds, the `@pattern`, then an enumerated value set.
//!
//! The shape the set is read off is the SERVED OPERATION's own input
//! ([`collection_input_shape`]), because a member NAME does not identify one declaration:
//! `tags` is a list of tag keys on the deprecated log-group untag and a map of tag key-value
//! pairs on every operation that writes tags, and the two declare different element
//! constraints. A collection member nested inside a structure is looked up by its own name in
//! the structures this service's inputs nest ([`NESTED_COLLECTION_SHAPES`]), since a member
//! schema carries its own traits and not the members of the shape it targets.
//!
//! The requirement SENTENCES are [`super::requirement`]'s, so a requirement nested into a
//! collection clause reads exactly like one a reported member gets — the published `@pattern`
//! expression and the published enum value set included.
//!
//! A MAP is the other collection kind, and the same rule holds over it: the walk checks the
//! value shape on each ENTRY and reports what it found at that entry, under the KEY the caller
//! chose (`<map member>.<key>`), while CloudWatch Logs states it once at the MAP MEMBER with
//! the value shape's whole declared set nested inside
//! `Map value must satisfy constraint: [ … ]` ([`map_of_entry`],
//! [`map_value_set_requirement_at`]). The key is the caller's own text and may itself carry a
//! dot, so the map member is read as a PREFIX of the path whose length is a property of this
//! model's nesting ([`MAX_HOLDER_SEGMENTS`]) rather than by splitting at the caller's dots.
//!
//! For one collection member the set is not the model's at all, because the LIVE service
//! holds its elements to a wider character class than the model declares: that half is
//! [`super::element_constraint_clauses`], which [`contents_set`] asks first, and which the
//! member's own handler judges it against — the set a clause STATES is the set the service
//! ADMITS.

use ::aws_smithy_schema::{Schema, ShapeType};
use ::service_common::validation_message::{
    element_constraint_set, element_set_requirement, map_key_set_requirement,
    map_value_set_requirement,
};
use ::smithy_server_runtime::ViolationKind;

/// The operations whose input declares a COLLECTION of constrained scalars — a list or a MAP,
/// directly or inside a structure it nests — each with that input's schema.
///
/// One entry per operation a clause of this class can arise in at all: the shape is the one
/// the element (or value) set is read off, so an operation whose input declares no such
/// collection has nothing to look up and is absent. Source: the model, as the crate root's
/// `OPERATIONS.md` lists each operation's input members and the crate's `src/ops/types/`
/// renders them.
///
/// Sorted by operation, which [`collection_input_shape`] relies on for `binary_search`.
const COLLECTION_INPUT_SHAPES: &[(&str, &Schema)] = &[
    ("CreateDelivery", crate::ops::types::CREATE_DELIVERY_INPUT_SCHEMA),
    (
        "CreateLogAnomalyDetector",
        crate::ops::types::CREATE_LOG_ANOMALY_DETECTOR_INPUT_SCHEMA,
    ),
    ("CreateLogGroup", crate::ops::types::CREATE_LOG_GROUP_INPUT_SCHEMA),
    (
        "CreateLookupTable",
        crate::ops::types::CREATE_LOOKUP_TABLE_INPUT_SCHEMA,
    ),
    (
        "CreateScheduledQuery",
        crate::ops::types::CREATE_SCHEDULED_QUERY_INPUT_SCHEMA,
    ),
    (
        "DescribeAccountPolicies",
        crate::ops::types::DESCRIBE_ACCOUNT_POLICIES_INPUT_SCHEMA,
    ),
    (
        "DescribeConfigurationTemplates",
        crate::ops::types::DESCRIBE_CONFIGURATION_TEMPLATES_INPUT_SCHEMA,
    ),
    (
        "DescribeDeliveries",
        crate::ops::types::DESCRIBE_DELIVERIES_INPUT_SCHEMA,
    ),
    (
        "DescribeDeliveryDestinations",
        crate::ops::types::DESCRIBE_DELIVERY_DESTINATIONS_INPUT_SCHEMA,
    ),
    (
        "DescribeFieldIndexes",
        crate::ops::types::DESCRIBE_FIELD_INDEXES_INPUT_SCHEMA,
    ),
    (
        "DescribeImportTaskBatches",
        crate::ops::types::DESCRIBE_IMPORT_TASK_BATCHES_INPUT_SCHEMA,
    ),
    (
        "DescribeIndexPolicies",
        crate::ops::types::DESCRIBE_INDEX_POLICIES_INPUT_SCHEMA,
    ),
    (
        "DescribeLogGroups",
        crate::ops::types::DESCRIBE_LOG_GROUPS_INPUT_SCHEMA,
    ),
    (
        "FilterLogEvents",
        crate::ops::types::FILTER_LOG_EVENTS_INPUT_SCHEMA,
    ),
    (
        "GetScheduledQueryHistory",
        crate::ops::types::GET_SCHEDULED_QUERY_HISTORY_INPUT_SCHEMA,
    ),
    (
        "ListAggregateLogGroupSummaries",
        crate::ops::types::LIST_AGGREGATE_LOG_GROUP_SUMMARIES_INPUT_SCHEMA,
    ),
    ("ListLogGroups", crate::ops::types::LIST_LOG_GROUPS_INPUT_SCHEMA),
    (
        "PutDeliveryDestination",
        crate::ops::types::PUT_DELIVERY_DESTINATION_INPUT_SCHEMA,
    ),
    (
        "PutDeliverySource",
        crate::ops::types::PUT_DELIVERY_SOURCE_INPUT_SCHEMA,
    ),
    ("PutDestination", crate::ops::types::PUT_DESTINATION_INPUT_SCHEMA),
    ("PutIntegration", crate::ops::types::PUT_INTEGRATION_INPUT_SCHEMA),
    ("PutLogEvents", crate::ops::types::PUT_LOG_EVENTS_INPUT_SCHEMA),
    ("PutMetricFilter", crate::ops::types::PUT_METRIC_FILTER_INPUT_SCHEMA),
    (
        "PutQueryDefinition",
        crate::ops::types::PUT_QUERY_DEFINITION_INPUT_SCHEMA,
    ),
    (
        "PutSubscriptionFilter",
        crate::ops::types::PUT_SUBSCRIPTION_FILTER_INPUT_SCHEMA,
    ),
    ("PutTransformer", crate::ops::types::PUT_TRANSFORMER_INPUT_SCHEMA),
    ("StartLiveTail", crate::ops::types::START_LIVE_TAIL_INPUT_SCHEMA),
    ("StartQuery", crate::ops::types::START_QUERY_INPUT_SCHEMA),
    ("TagLogGroup", crate::ops::types::TAG_LOG_GROUP_INPUT_SCHEMA),
    ("TagResource", crate::ops::types::TAG_RESOURCE_INPUT_SCHEMA),
    (
        "TestMetricFilter",
        crate::ops::types::TEST_METRIC_FILTER_INPUT_SCHEMA,
    ),
    ("TestTransformer", crate::ops::types::TEST_TRANSFORMER_INPUT_SCHEMA),
    ("UntagLogGroup", crate::ops::types::UNTAG_LOG_GROUP_INPUT_SCHEMA),
    ("UntagResource", crate::ops::types::UNTAG_RESOURCE_INPUT_SCHEMA),
    (
        "UpdateDeliveryConfiguration",
        crate::ops::types::UPDATE_DELIVERY_CONFIGURATION_INPUT_SCHEMA,
    ),
    (
        "UpdateScheduledQuery",
        crate::ops::types::UPDATE_SCHEDULED_QUERY_INPUT_SCHEMA,
    ),
];

/// The structures this service's inputs NEST that declare a collection of constrained
/// scalars: the transformer processors that name the keys they apply to, the tag filter of the
/// log-group listing, the entity a log-event put attributes its events to, the metric
/// transformation of a metric-filter put, and the OpenSearch configuration of an integration
/// put.
///
/// A member schema carries its own traits and not the members of the shape it targets, so a
/// collection declared inside one of these is looked up here by its own name — the last
/// segment of the path a clause about it is stated at.
const NESTED_COLLECTION_SHAPES: &[&Schema] = &[
    crate::ops::types::DELETE_KEYS_SCHEMA,
    crate::ops::types::LOWER_CASE_STRING_SCHEMA,
    crate::ops::types::TRIM_STRING_SCHEMA,
    crate::ops::types::UPPER_CASE_STRING_SCHEMA,
    crate::ops::types::DATE_TIME_CONVERTER_SCHEMA,
    crate::ops::types::TAG_FILTER_SCHEMA,
    crate::ops::types::ENTITY_SCHEMA,
    crate::ops::types::METRIC_TRANSFORMATION_SCHEMA,
    crate::ops::types::OPEN_SEARCH_RESOURCE_CONFIG_SCHEMA,
];

/// The input shape an element constraint set is read off for `operation`, or `None` for one
/// whose input declares no collection of constrained scalars.
pub(super) fn collection_input_shape(operation: &str) -> Option<&'static Schema> {
    COLLECTION_INPUT_SHAPES
        .binary_search_by_key(&operation, |(served, _shape)| *served)
        .ok()
        .and_then(|found| COLLECTION_INPUT_SHAPES.get(found))
        .map(|(_served, shape)| *shape)
}

/// The requirement a clause stated at the collection member `collection` nests: every
/// requirement the ELEMENT shape of that member declares, inside
/// `Member must satisfy constraint: [ … ]`.
///
/// `input_schema` is the served operation's own input ([`collection_input_shape`]); a member
/// it does not declare is looked up among the structures its inputs nest. `None` where
/// neither declares an element constraint set for that member, which leaves the clause the
/// one the framework's walk reported.
pub(super) fn element_set_requirement_at(
    input_schema: Option<&'static Schema>,
    collection: &str,
) -> Option<String> {
    Some(element_set_requirement(&contents_requirements(
        input_schema,
        collection,
    )?))
}

/// The requirement a clause stated at the MAP member `map` nests: every requirement the VALUE
/// shape of that member declares, inside `Map value must satisfy constraint: [ … ]`.
///
/// The map counterpart of [`element_set_requirement_at`], over the same reading of the same
/// schemas: codegen attaches a map member's VALUE constraints to that member in the one
/// element-constraint trait a list member's element constraints arrive in, while a map's KEY
/// constraints reach no schema at all (the walk reads a key as a path segment), so those are
/// carried by [`MAP_KEY_CONSTRAINTS`] and applied by the member's own handler.
pub(super) fn map_value_set_requirement_at(
    input_schema: Option<&'static Schema>,
    map: &str,
) -> Option<String> {
    Some(map_value_set_requirement(&contents_requirements(
        input_schema,
        map,
    )?))
}

/// What every element of the list member, or every value of the map member, at `collection`
/// has to satisfy: one requirement sentence per constraint of that member's set, in the order
/// a clause states them.
///
/// The set AWS publishes for the member comes first ([`published_contents`]), and otherwise it
/// is the set the MODEL declares, read off the served operation's input and then off the
/// structures its inputs nest.
fn contents_requirements(
    input_schema: Option<&'static Schema>,
    collection: &str,
) -> Option<Vec<String>> {
    let declared = contents_set(input_schema, collection)?;
    declared
        .iter()
        .map(super::requirement)
        .collect::<Option<Vec<String>>>()
}

/// The constraints the contents of `collection` are held to: the set AWS publishes for that
/// member where it publishes one of its own
/// (`super::element_constraint_clauses::published_contents`), and otherwise the set the model
/// declares, through the shared reading.
fn contents_set(
    input_schema: Option<&'static Schema>,
    collection: &str,
) -> Option<Vec<ViolationKind>> {
    super::element_constraint_clauses::published_contents(declaring_member(collection)).or_else(
        || {
            input_schema
                .and_then(|schema| element_constraint_set(&[schema], collection))
                .or_else(|| {
                    element_constraint_set(NESTED_COLLECTION_SHAPES, declaring_member(collection))
                })
        },
    )
}

/// How many leading segments of a violation path this module reads as the MODEL's own before
/// the rest is taken to be the caller's map key.
///
/// The walk spells a path as the model's member names, plus two segments per list step it
/// descended through (`<list>.<position>.member`), plus — for a map entry — the KEY the caller
/// chose, which is that caller's own text and may itself carry a dot
/// (`aws_smithy_schema_server::constraints::path`). So the holder of a map entry is a PREFIX of
/// the path whose length is a property of THIS MODEL's nesting, while everything after it is
/// one request's text: reading at most this many prefixes keeps the work of wording a clause a
/// constant of this crate rather than something a caller's key chooses. The deepest map member
/// of this model sits three segments in
/// (`resourceConfig.openSearchResourceConfig.<member>`), well inside the bound; a map entry
/// deeper than it keeps the clause the walk's own position earns.
const MAX_HOLDER_SEGMENTS: usize = 12;

/// The MAP member a violation's path steps into, or `None` when no model-side prefix of that
/// path names a map member of the shapes in hand.
///
/// The holder is read from the LEFT, prefix by prefix, because the model's own segments come
/// first and the caller's key last ([`MAX_HOLDER_SEGMENTS`]): the first prefix naming a map
/// member answers, and whatever follows it is that entry's key. Which members are MAPS is read
/// off the model and not off the shape of the path, since a key can be spelled like a list
/// element's position.
pub(super) fn map_of_entry<'p>(
    input_schema: Option<&'static Schema>,
    path: &'p str,
) -> Option<&'p str> {
    path.match_indices('.')
        .take(MAX_HOLDER_SEGMENTS)
        .map(|(at, _separator)| &path[..at])
        .find(|holder| is_map_member(input_schema, declaring_member(holder)))
}

/// Whether `member` is declared a MAP by the served operation's input, or by one of the
/// structures this service's inputs nest.
fn is_map_member(input_schema: Option<&'static Schema>, member: &str) -> bool {
    input_schema
        .into_iter()
        .chain(NESTED_COLLECTION_SHAPES.iter().copied())
        .flat_map(Schema::members)
        .any(|declared| {
            declared.shape_type() == ShapeType::Map
                && declared.member_name().is_some_and(|name| {
                    ::aws_smithy_schema_server::constraints::path::member(name) == member
                })
        })
}

/// The name the member `path` is DECLARED under: its last segment, which is how the shape
/// that declares it names it. A top-level member is its own path.
fn declaring_member(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(_outer, member)| member)
}

/// The whole refusal message for the `keys` a request carried at the map member `path`, when
/// one of them is outside the constraints that map's keys are held to — and `None` when every
/// key is inside them, and for a map member whose keys this model constrains in no way.
///
/// WHICH constraints those are, and which keys they admit, is [`super::map_key_constraints`]'s:
/// a map's KEY is the one constrained leaf the validating walk judges by nothing (it reads a key
/// as the path segment of the entry it descended into), so the operation carrying the map asks
/// that table and this words what it answers.
///
/// The wording is the key counterpart of [`map_value_set_requirement_at`], stated the same way
/// a clause about a map's VALUES is: ONCE at the map member, carrying every requirement the KEY
/// shape declares rather than the one a key happened to miss, inside
/// `Map keys must satisfy constraint: [ … ]`. The requirement sentences and the envelope are
/// the ones every other refusal of this service carries, so a key a handler refuses reads like
/// a value the walk refused.
pub(crate) fn outside_map_key_constraints<'k>(
    path: &str,
    keys: impl IntoIterator<Item = &'k str>,
) -> Option<String> {
    let constraints = super::map_key_constraints::constraints_of(declaring_member(path))?;
    if keys
        .into_iter()
        .all(|key| super::map_key_constraints::admits(constraints, key))
    {
        return None;
    }
    let requirements = [
        Some(ViolationKind::MaxLength(constraints.max_length)),
        Some(ViolationKind::MinLength(constraints.min_length)),
        constraints
            .pattern
            .map(|pattern| ViolationKind::Pattern(pattern.to_string())),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<ViolationKind>>()
    .iter()
    .map(super::requirement)
    .collect::<Option<Vec<String>>>()?;
    Some(super::one_violation_message(
        path,
        &map_key_set_requirement(&requirements),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table is searched with `binary_search`, so it must be sorted and hold no
    /// duplicate operation.
    #[test]
    fn the_input_shape_table_is_sorted() {
        assert!(
            COLLECTION_INPUT_SHAPES
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0),
            "the collection input-shape table must be sorted and hold no duplicate"
        );
    }

    /// A nested collection is resolved by the name the structure declares it under, so the
    /// structures handed over have to AGREE about any name more than one of them declares:
    /// the shared reading answers NOTHING for a name two of them constrain differently
    /// ([`element_constraint_set`]), which would silently leave the clause the walk reported
    /// at the element. The four processors that name the keys they apply to each declare
    /// `withKeys` over one shape, so every nested collection member resolves to one set.
    #[test]
    fn every_nested_collection_member_resolves_to_one_set() {
        let mut resolved: Vec<String> = Vec::new();
        for shape in NESTED_COLLECTION_SHAPES {
            for member in shape.members() {
                let Some(name) = member.member_name() else {
                    continue;
                };
                let declared = ::aws_smithy_schema_server::constraints::path::member(name);
                // Only the members that ARE collections of constrained scalars: anything else
                // has no element set to state.
                if element_constraint_set(&[shape], &declared).is_none() {
                    continue;
                }
                let stated = element_set_requirement_at(None, &declared);
                assert!(
                    stated.is_some(),
                    "case {declared:?}: the handed-over structures must agree about a member \
                     name more than one of them declares, got {stated:?}"
                );
                resolved.push(declared);
            }
        }
        assert!(
            resolved.len() >= 3,
            "the nested shapes declare the collections this service nests, got {resolved:?}"
        );
    }

    /// The set is the ELEMENT shape's whole declared set, in the order a clause states it,
    /// and it is read off the SERVED operation's own input: `tags` is a list of tag keys on
    /// the deprecated untag and a map of key-value pairs elsewhere, so the two are stated
    /// differently rather than one of them being guessed.
    #[test]
    fn an_element_set_is_read_off_the_served_operations_input() {
        // (case, the operation, the collection member, the requirement it nests)
        let rows = [
            (
                "a twelve-digit account identifier",
                "DescribeLogGroups",
                "accountIdentifiers",
                "Member must satisfy constraint: [Member must have length less than or equal \
                 to 12, Member must have length greater than or equal to 12, Member must \
                 satisfy regular expression pattern: ^\\d{12}$]",
            ),
            (
                "a tag key of the generic untag",
                "UntagResource",
                "tagKeys",
                "Member must satisfy constraint: [Member must have length less than or equal \
                 to 128, Member must have length greater than or equal to 1, Member must \
                 satisfy regular expression pattern: ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]+)$]",
            ),
            (
                "a tag key of the deprecated untag, whose member is a LIST",
                "UntagLogGroup",
                "tags",
                "Member must satisfy constraint: [Member must have length less than or equal \
                 to 128, Member must have length greater than or equal to 1, Member must \
                 satisfy regular expression pattern: ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]+)$]",
            ),
            (
                "a key a transformer processor deletes, nested two collections deep",
                "PutTransformer",
                "transformerConfig.2.member.deleteKeys.withKeys",
                "Member must satisfy constraint: [Member must have length greater than or \
                 equal to 1]",
            ),
        ];
        for (case, operation, collection, expected) in rows {
            let stated = element_set_requirement_at(collection_input_shape(operation), collection);
            assert_eq!(
                stated.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// A member no handed-over shape declares a constrained element for — a list of
    /// unconstrained ARNs, and a member that is not a collection at all — has no set, so the
    /// clause the framework reported stands.
    #[test]
    fn a_member_with_no_declared_element_set_states_none() {
        for (case, operation, collection) in [
            ("a scalar member", "DescribeLogGroups", "logGroupNamePrefix"),
            ("an unknown member", "DescribeLogGroups", "notAMember"),
            ("an operation with no collection", "GetLogEvents", "logStreamName"),
        ] {
            let stated = element_set_requirement_at(collection_input_shape(operation), collection);
            assert_eq!(
                stated, None,
                "case {case:?}: expected no element set, got {stated:?}"
            );
        }
    }

    /// A constraint one of a MAP's VALUES broke is stated at the MAP MEMBER, with the value
    /// shape's whole declared set — and the member a violation path steps into is read off the
    /// MODEL, not off the shape of the path: a key the caller spelled like a list element's
    /// position, or one carrying dots of its own, is still that map's entry.
    #[test]
    fn a_map_entry_is_stated_at_the_map_member() {
        let tag_values = "Map value must satisfy constraint: [Member must have length less than \
                          or equal to 256, Member must have length greater than or equal to 0, \
                          Member must satisfy regular expression pattern: \
                          ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$]";
        // (case, the operation, the path the walk reported, the map member it is stated at)
        let rows = [
            (
                "a tag value of a tagging call",
                "TagResource",
                "tags.owner",
                "tags",
            ),
            (
                "a tag value under a key the caller spelled like a list step",
                "TagResource",
                "tags.1.member",
                "tags",
            ),
            (
                "a tag value under a key carrying dots of its own",
                "TagResource",
                "tags.owner.team.region",
                "tags",
            ),
        ];
        for (case, operation, path, map) in rows {
            let input_schema = collection_input_shape(operation);
            let stated = map_of_entry(input_schema, path);
            assert_eq!(
                stated,
                Some(map),
                "case {case:?}: expected the clause stated at {map:?}, got {stated:?}"
            );
            let requirement = map_value_set_requirement_at(input_schema, map);
            assert_eq!(
                requirement.as_deref(),
                Some(tag_values),
                "case {case:?}: expected {tag_values:?}, got {requirement:?}"
            );
        }
        // A LIST member's element path is no map entry, and neither is a path that steps into
        // a structure.
        for (case, operation, path) in [
            ("a list element", "DescribeLogGroups", "accountIdentifiers.1.member"),
            ("a structure member", "PutLogEvents", "entity.keyAttributes"),
            ("a scalar member", "TagResource", "resourceArn"),
        ] {
            let stated = map_of_entry(collection_input_shape(operation), path);
            assert_eq!(
                stated, None,
                "case {case:?}: expected no map member, got {stated:?}"
            );
        }
    }

    /// A member AWS publishes a set of its own for has that set STATED by this module's
    /// clause renderer as well, so the sentence a refusal carries is the one its handler
    /// judges the member by (`super::element_constraint_clauses`, which owns the set and the
    /// admitting half).
    #[test]
    fn a_published_contents_set_is_the_set_a_clause_states() {
        for published in super::super::element_constraint_clauses::PUBLISHED_CONTENTS {
            let member = published.member;
            let expected = format!(
                "Member must satisfy constraint: [Member must have length less than or equal \
                 to {max}, Member must have length greater than or equal to {min}, Member must \
                 satisfy regular expression pattern: {pattern}]",
                max = published.max_length,
                min = published.min_length,
                pattern = published.pattern,
            );
            let stated = element_set_requirement_at(collection_input_shape("ListLogGroups"), member);
            assert_eq!(
                stated.as_deref(),
                Some(expected.as_str()),
                "case {member}: expected the published set, got {stated:?}"
            );
        }
    }

    /// A constraint one of a map's KEYS broke is stated ONCE at the map member, with the key
    /// shape's whole declared set inside `Map keys must satisfy constraint: [ … ]` — and a key
    /// inside those bounds, or a map member whose keys this model constrains in no way, states
    /// nothing.
    ///
    /// Source: the model's `Dimensions` map, whose keys target `DimensionsKey`
    /// (`@length` 0..255).
    #[test]
    fn a_map_key_outside_its_bounds_is_stated_at_the_map_member() {
        let path = "metricTransformations.1.member.dimensions";
        let expected = format!(
            "1 validation error detected: Value at '{path}' failed to satisfy constraint: Map \
             keys must satisfy constraint: [Member must have length less than or equal to 255, \
             Member must have length greater than or equal to 0]"
        );
        let past = "k".repeat(256);
        // (case, the keys the request carried, the refusal expected)
        let rows: [(&str, Vec<&str>, Option<&str>); 5] = [
            ("one key past the maximum", vec![past.as_str()], Some(expected.as_str())),
            (
                "one of several keys past it",
                vec!["Field", past.as_str()],
                Some(expected.as_str()),
            ),
            ("keys inside the bounds", vec!["Field", "Other"], None),
            ("the empty key, which the minimum admits", vec![""], None),
            ("no key at all", Vec::new(), None),
        ];
        for (case, keys, refused) in rows {
            let stated = outside_map_key_constraints(path, keys.iter().copied());
            assert_eq!(
                stated.as_deref(),
                refused,
                "case {case:?}: expected {refused:?}, got {stated:?}"
            );
        }
        // A map member this model bounds no key of states nothing at all.
        let long = "k".repeat(300);
        let stated = outside_map_key_constraints("deliverySourceConfiguration", [long.as_str()]);
        assert_eq!(
            stated, None,
            "case \"a map with no bounded keys\": expected nothing stated, got {stated:?}"
        );
    }

    /// The same rule over a key shape that declares an EXPRESSION as well as its bounds: the
    /// clause states all three requirements, and the member is reached by the name it is
    /// DECLARED under wherever the map is carried — on an input, and nested inside a structure
    /// the request carried.
    ///
    /// Source: the model's `Tags` map, whose keys target `TagKey` (`@length` 1..128,
    /// `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$`).
    #[test]
    fn a_tag_key_outside_its_shape_is_stated_with_that_shape_s_whole_set() {
        let at_bound = "k".repeat(128);
        let past_bound = "k".repeat(129);
        // (case, the keys the request carried, whether the set is stated)
        let rows: [(&str, Vec<&str>, bool); 7] = [
            ("an ASCII key", vec!["owner"], false),
            (
                "keys carrying a separator, digits, punctuation and a non-ASCII letter",
                vec!["team name", "caf\u{e9}.9_:/=+-@"],
                false,
            ),
            ("a key at the maximum", vec![at_bound.as_str()], false),
            ("a key one past the maximum", vec![past_bound.as_str()], true),
            ("the empty key, which the minimum refuses", vec![""], true),
            ("a key carrying a bang", vec!["owner", "team!"], true),
            ("a key carrying a tab", vec!["team\there"], true),
        ];
        for path in ["tags", "destinationConfiguration.lookupTableConfiguration.tags"] {
            let expected = format!(
                "1 validation error detected: Value at '{path}' failed to satisfy constraint: \
                 Map keys must satisfy constraint: [Member must have length less than or equal \
                 to 128, Member must have length greater than or equal to 1, Member must \
                 satisfy regular expression pattern: \
                 ^([\\p{{L}}\\p{{Z}}\\p{{N}}_.:/=+\\-@]+)$]"
            );
            for (case, keys, outside) in &rows {
                let stated = outside_map_key_constraints(path, keys.iter().copied());
                let refused = outside.then_some(expected.as_str());
                assert_eq!(
                    stated.as_deref(),
                    refused,
                    "case {case:?} at {path}: expected {refused:?}, got {stated:?}"
                );
            }
        }
    }
}
