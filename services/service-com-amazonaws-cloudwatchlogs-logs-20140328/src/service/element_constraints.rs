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

use ::aws_smithy_schema::Schema;
use ::service_common::validation_message::{element_constraint_set, element_set_requirement};

/// The operations whose input declares a COLLECTION of constrained scalars — directly, or
/// inside a structure it nests — each with that input's schema.
///
/// One entry per operation a clause of this class can arise in at all: the shape is the one
/// the element set is read off, so an operation whose input declares no such collection has
/// nothing to look up and is absent. Source: the model, as the crate root's `OPERATIONS.md`
/// lists each operation's input members and the crate's `src/ops/types/` renders them.
///
/// Sorted by operation, which [`collection_input_shape`] relies on for `binary_search`.
const COLLECTION_INPUT_SHAPES: &[(&str, &Schema)] = &[
    ("CreateDelivery", crate::ops::types::CREATE_DELIVERY_INPUT_SCHEMA),
    (
        "CreateLogAnomalyDetector",
        crate::ops::types::CREATE_LOG_ANOMALY_DETECTOR_INPUT_SCHEMA,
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
    ("PutIntegration", crate::ops::types::PUT_INTEGRATION_INPUT_SCHEMA),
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
/// scalars: the transformer processors that name the keys they apply to, and the tag filter
/// of the log-group listing.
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
    let declared = input_schema
        .and_then(|schema| element_constraint_set(&[schema], collection))
        .or_else(|| element_constraint_set(NESTED_COLLECTION_SHAPES, declaring_member(collection)))?;
    let requirements: Vec<String> = declared
        .iter()
        .map(super::requirement)
        .collect::<Option<Vec<String>>>()?;
    Some(element_set_requirement(&requirements))
}

/// The name the member `path` is DECLARED under: its last segment, which is how the shape
/// that declares it names it. A top-level member is its own path.
fn declaring_member(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(_outer, member)| member)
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
}
