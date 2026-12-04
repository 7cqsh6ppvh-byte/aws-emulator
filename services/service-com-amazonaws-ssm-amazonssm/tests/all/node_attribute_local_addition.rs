// SPDX-License-Identifier: CC0-1.0

//! The attribute set a node summary groups by and the data type set it counts, declared
//! LOCALLY, checked against the published snapshot they restate and against the wire they
//! produce.
//!
//! RULE: the values an enumerated member admits are the values this service's own model
//! declares for that type — the published snapshot plus the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`), which
//! restates what the snapshot declares EXACTLY and adds only what the service admits beyond
//! it. So every value of the set is an attribute `ListNodesSummary` aggregates by, a value
//! outside the set is refused with the whole set stated, and nothing of the restatement — a
//! member, a bound, a target, a value — may drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over on both halves:
//!
//! * the model: WHICH shape the overlay restates (the aggregator structure, the enumerated
//!   types its members target, the list a nested aggregator sits in) and WHAT it restates of
//!   it (member targets and traits, required markers, enum values, a length bound, an element
//!   name);
//! * the wire: WHICH admitted attribute is aggregated by — every value of the set, each at
//!   the outermost position and nested inside another aggregator — and how a value outside
//!   the set is spelled.
//!
//! The one thing this cannot compare is the traits codegen does not read: the overlay
//! restates what the generated types are built from — targets, types, enum values and the
//! `smithy.api` traits the validating walk enforces — so prose documentation is dropped from
//! both sides before they are compared, and an enumerated type is compared by the VALUES its
//! members carry (what codegen reads) rather than by the names the snapshot happens to spell
//! those members with.
//!
//! The overlay carries one more concern, the filters the Run Command history reads admit,
//! whose shapes the suite that owns them pins ([`RESTATED_ELSEWHERE`]) — so each divergence is
//! pinned exactly once and no shape of the overlay goes unpinned.
//!
//! When a refreshed snapshot declares the local values itself, this suite fails and the local
//! declaration should give way to the modelled shape — which is the point: the overlay exists
//! only for what the snapshot does not carry.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};

use service_com_amazonaws_ssm_amazonssm::ops::types::{
    ADMITTED_NODE_ATTRIBUTE_NAMES, ADMITTED_NODE_TYPE_NAMES, NODE_ATTRIBUTE_NAME_VALUES,
    NODE_TYPE_NAME_VALUES,
};
use service_com_amazonaws_ssm_amazonssm::state::node_summary::{
    UNRECORDED_ATTRIBUTES, UNRECORDED_TYPE_NAMES,
};
use service_com_amazonaws_ssm_amazonssm::state::{
    ComAmazonawsSsmAmazonssmState, ManagedNodeRecord, RESOURCE_TYPE_EC2_INSTANCE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{
    call_in_region, error_code, error_message, router_with_engine, REGION,
};

/// The published model snapshot this crate is generated from, embedded at compile time so the
/// local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-ssm-amazonssm.json"
));

/// The overlay model the local declaration is generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shapes the overlay restates with values of its own, and those values: the enumerated
/// attribute type, which the snapshot declares without the three attributes of a node's
/// extensions, and the enumerated data-type-name type, which it declares without the
/// extension type a summary may count.
const RESTATED_WITH_LOCAL_VALUES: &[(&str, &[&str])] = &[
    (
        "com.amazonaws.ssm#NodeAttributeName",
        &["ExtensionId", "ExtensionStatus", "ExtensionVersion"],
    ),
    ("com.amazonaws.ssm#NodeTypeName", &["Extension"]),
];

/// The shape a local type is declared from: the aggregator a summary's input carries.
const DECLARED_FROM_OVERLAY: &str = "com.amazonaws.ssm#NodeAggregator";

/// Every shape of the overlay THIS suite pins: the aggregator and the shapes its members
/// target.
const RESTATED_HERE: &[&str] = &[
    "com.amazonaws.ssm#NodeAggregator",
    "com.amazonaws.ssm#NodeAggregatorList",
    "com.amazonaws.ssm#NodeAggregatorType",
    "com.amazonaws.ssm#NodeTypeName",
    "com.amazonaws.ssm#NodeAttributeName",
];

/// The rest of the overlay, pinned by the suites that own it
/// (`all/command_filter_local_additions.rs`,
/// `all/automation_execution_filter_local_addition.rs`,
/// `all/compliance_filter_local_addition.rs`,
/// `all/association_filter_local_addition.rs` and
/// `all/document_requires_local_addition.rs` and
/// `all/instance_patch_states_page_size_local_addition.rs`): the two Run Command history
/// reads'
/// inputs, the execution report's input, the compliance filter, the association listing's
/// filter, the requirement a document declares, the patch-state read's input and the shapes
/// their members
/// target. Named here so a
/// shape added to the overlay that NO suite pins fails this check instead of drifting from
/// the snapshot unnoticed.
const RESTATED_ELSEWHERE: &[&str] = &[
    "com.amazonaws.ssm#ComplianceStringFilter",
    "com.amazonaws.ssm#ComplianceStringFilterKey",
    "com.amazonaws.ssm#ComplianceStringFilterValueList",
    "com.amazonaws.ssm#ComplianceFilterValue",
    "com.amazonaws.ssm#ComplianceQueryOperatorType",
    "com.amazonaws.ssm#ListCommandsRequest",
    "com.amazonaws.ssm#ListCommandInvocationsRequest",
    "com.amazonaws.ssm#CommandFilterList",
    "com.amazonaws.ssm#CommandFilter",
    "com.amazonaws.ssm#CommandFilterKey",
    "com.amazonaws.ssm#CommandFilterValue",
    "com.amazonaws.ssm#CommandId",
    "com.amazonaws.ssm#InstanceId",
    "com.amazonaws.ssm#CommandMaxResults",
    "com.amazonaws.ssm#NextToken",
    "com.amazonaws.ssm#Boolean",
    "com.amazonaws.ssm#DescribeAutomationExecutionsRequest",
    "com.amazonaws.ssm#AutomationExecutionFilterList",
    "com.amazonaws.ssm#AutomationExecutionFilter",
    "com.amazonaws.ssm#AutomationExecutionFilterKey",
    "com.amazonaws.ssm#AutomationExecutionFilterValueList",
    "com.amazonaws.ssm#AutomationExecutionFilterValue",
    "com.amazonaws.ssm#MaxResults",
    "com.amazonaws.ssm#AssociationFilter",
    "com.amazonaws.ssm#AssociationFilterKey",
    "com.amazonaws.ssm#AssociationFilterValue",
    "com.amazonaws.ssm#DocumentRequires",
    "com.amazonaws.ssm#DocumentARN",
    "com.amazonaws.ssm#DocumentVersion",
    "com.amazonaws.ssm#RequireType",
    "com.amazonaws.ssm#DocumentVersionName",
    "com.amazonaws.ssm#DescribeInstancePatchStatesRequest",
    "com.amazonaws.ssm#InstanceIdList",
    "com.amazonaws.ssm#PatchComplianceMaxResults",
];

/// The only `AggregatorType` either model declares (`smithy_query(query="shape",
/// shape="NodeAggregatorType")`: `Count`).
const AGGREGATOR_TYPE: &str = "Count";

/// The `NodeTypeName` a node summary counts the nodes of — the one value the SNAPSHOT
/// declares (`smithy_query(query="shape", shape="NodeTypeName")`: `Instance`), which is the
/// data type the rows below are about.
const TYPE_NAME: &str = "Instance";

/// The key a summary row carries its count under.
const COUNT: &str = "Count";

/// The name of the resource data sync the integrated experience puts in an account: "the name
/// of the supported resource data sync is AWS-QuickSetup-ManagedNode"
/// (`smithy_query(query="doc", shape="ListNodesSummaryRequest", member="SyncName")`).
const MANAGED_NODE_SYNC: &str = "AWS-QuickSetup-ManagedNode";

/// When every seeded node last reported, as its record holds it.
const CAPTURED_AT_SECS: u64 = 1_700_000_000;

// =============================================================================
// 1. The overlay restates the snapshot exactly, but for the values it adds
// =============================================================================

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — empty where it states
/// none of them.
///
/// What is kept is the `smithy.api` namespace: the `@required`, `@length` and naming traits
/// the validating walk and the codec read. What is dropped is prose documentation, which
/// nothing reads off the overlay.
fn read_traits(declaration: &Value) -> Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| trait_id.starts_with("smithy.api#"))
        .filter(|(trait_id, _)| trait_id.as_str() != "smithy.api#documentation")
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// The declaration of one member, as codegen reads it: its target and the traits above.
fn as_read(declaration: &Value) -> Value {
    match declaration {
        Value::Null => Value::Null,
        _ => {
            let mut read = Map::new();
            read.insert("target".to_string(), declaration["target"].clone());
            read.insert(
                "traits".to_string(),
                Value::Object(read_traits(declaration)),
            );
            Value::Object(read)
        }
    }
}

/// The traits one declaration states, `Null` where it states none but documentation.
fn traits_of(declaration: &Value) -> Value {
    match Value::Object(read_traits(declaration)) {
        Value::Object(traits) if traits.is_empty() => Value::Null,
        other => other,
    }
}

/// The wire values one enumerated declaration carries, sorted — read the way codegen reads
/// them, off each member's `@enumValue` with the member name as the fallback.
fn enum_values(declaration: &Value) -> Vec<String> {
    let mut values: Vec<String> = declaration["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, member)| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or(name)
                .to_string()
        })
        .collect();
    values.sort_unstable();
    values
}

/// The local values the overlay adds to `shape_id`, empty for a shape it restates without
/// adding one.
fn local_values_of(shape_id: &str) -> &'static [&'static str] {
    RESTATED_WITH_LOCAL_VALUES
        .iter()
        .find(|(shape, _)| *shape == shape_id)
        .map(|(_, values)| *values)
        .unwrap_or(&[])
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_values_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        // Every shape of the overlay is pinned by exactly one suite, and this is the half
        // this one owns; the other half's suite pins the rest.
        assert!(
            RESTATED_HERE.contains(&case) || RESTATED_ELSEWHERE.contains(&case),
            "case {case}: a shape of the overlay that no suite pins — add it to this suite's \
             own list or to the one that pins it"
        );
        if !RESTATED_HERE.contains(&case) {
            continue;
        }
        let modelled = &snapshot[case];
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot does not declare"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );
        // The traits of the SHAPE are where a collection's length bound lives, and they are
        // the bounds the validating walk enforces for every member that targets this shape —
        // so they must be the snapshot's own.
        assert_eq!(
            traits_of(declared),
            traits_of(modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        if declared["type"] == json!("enum") {
            // An enumerated type is read by the VALUES its members carry, so it is compared
            // by them: the snapshot's whole set plus the local values and nothing else.
            let mut expected = enum_values(modelled);
            expected.extend(local_values_of(case).iter().map(|value| (*value).to_string()));
            expected.sort_unstable();
            let restated_values = enum_values(declared);
            assert_eq!(
                restated_values, expected,
                "case {case}: expected the snapshot's values plus {:?}, got {restated_values:?}",
                local_values_of(case)
            );
            continue;
        }

        // A list declares one element; a structure declares named members. Both are read for
        // their target and their traits.
        assert_eq!(
            as_read(&declared["member"]),
            as_read(&modelled["member"]),
            "case {case}: the element must be restated as the snapshot declares it, got {}",
            declared["member"]
        );

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_members[member]),
                "case {case}: member {member} must be restated as the snapshot declares it, \
                 got {restated_member}"
            );
        }
        // Nothing the snapshot declares may be dropped: a member left out would be dropped
        // from the wire.
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();
        assert!(
            dropped.is_empty(),
            "case {case}: every modelled member must be restated, dropped {dropped:?}"
        );
    }

    // The shape the local type is declared from is restated by the overlay, and the snapshot
    // still declares none of the local values: when it does, the local declaration should
    // give way to the modelled one.
    assert!(
        restated.contains_key(DECLARED_FROM_OVERLAY),
        "case {DECLARED_FROM_OVERLAY}: the overlay must restate the shape its local type is \
         declared from"
    );
    for (shape_id, locals) in RESTATED_WITH_LOCAL_VALUES {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape it adds {locals:?} to"
        );
        let modelled = enum_values(&snapshot[*shape_id]);
        for local in *locals {
            assert!(
                !modelled.contains(&(*local).to_string()),
                "case {shape_id}: the snapshot now declares {local}, so the local declaration \
                 should give way to the modelled one"
            );
        }
    }
}

/// One row of the catalogue check: the case, the enumerated shape the overlay restates, the
/// catalogue written out beside the local type, and the catalogue the snapshot declares.
type CatalogueRow<'a> = (&'a str, &'a str, &'a [&'a str], &'a [&'a str]);

/// One row of the unrecorded-set check: the case, what nothing here holds, the values the
/// overlay adds, and the whole admitted set.
type UnrecordedRow<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a [&'a str]);

#[test]
fn the_value_catalogue_is_the_overlays_own_set() {
    // The catalogues the aggregation path reads an attribute and a data type name from are
    // written out beside the types they belong to, so each is held to the overlay's own enum
    // values rather than to whatever the service happens to accept.
    let overlay = model_shapes(OVERLAY);
    // (case, the enumerated shape, the catalogue written out beside it, the catalogue the
    // SNAPSHOT declares)
    let catalogues: [CatalogueRow; 2] = [
        (
            "the attribute catalogue",
            "com.amazonaws.ssm#NodeAttributeName",
            ADMITTED_NODE_ATTRIBUTE_NAMES,
            NODE_ATTRIBUTE_NAME_VALUES,
        ),
        (
            "the data type name catalogue",
            "com.amazonaws.ssm#NodeTypeName",
            ADMITTED_NODE_TYPE_NAMES,
            NODE_TYPE_NAME_VALUES,
        ),
    ];
    for (case, enum_shape, admitted, modelled_set) in catalogues {
        let declared = enum_values(&overlay[enum_shape]);
        let catalogue: Vec<String> = admitted.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(
            catalogue, declared,
            "case {case:?}: expected the overlay's value set {declared:?}, got {catalogue:?}"
        );

        // It holds every value the SNAPSHOT declares too, so the overlay only ever adds: a
        // value a caller could send before is still admitted.
        for modelled in modelled_set {
            assert!(
                admitted.contains(modelled),
                "case {case:?}: the admitted set must hold every value the snapshot declares, \
                 got {admitted:?}"
            );
        }
    }

    // Every attribute nothing about a node records is one of the admitted set, and the three
    // the overlay adds are exactly those: an attribute the service admits and no shape of
    // this model carries is grouped by nothing rather than refused. The data type name the
    // overlay adds is the same rule over the type a count is OF: nothing here holds a node's
    // extensions, so counting them counts nothing.
    // (case, what nothing records, the values the overlay added, the admitted set)
    let unrecorded_sets: [UnrecordedRow; 2] = [
        (
            "the attributes nothing records",
            UNRECORDED_ATTRIBUTES,
            RESTATED_WITH_LOCAL_VALUES[0].1,
            ADMITTED_NODE_ATTRIBUTE_NAMES,
        ),
        (
            "the data types nothing holds",
            UNRECORDED_TYPE_NAMES,
            RESTATED_WITH_LOCAL_VALUES[1].1,
            ADMITTED_NODE_TYPE_NAMES,
        ),
    ];
    for (case, unrecorded, locals, admitted) in unrecorded_sets {
        let mut unrecorded: Vec<&str> = unrecorded.to_vec();
        unrecorded.sort_unstable();
        let mut added: Vec<&str> = locals.to_vec();
        added.sort_unstable();
        assert_eq!(
            unrecorded, added,
            "case {case:?}: expected {added:?}, got {unrecorded:?}"
        );
        for value in &unrecorded {
            assert!(
                admitted.contains(value),
                "case {case:?}: {value:?} must still be admitted, got {admitted:?}"
            );
        }
    }
}

// =============================================================================
// 2. The set on the wire: every admitted attribute aggregated by
// =============================================================================

/// One summary row as it travels on the wire: the modelled `NodeSummary` map.
type SummaryRow = BTreeMap<String, String>;

/// One aggregator naming `attribute`, as the request body writes it.
fn aggregator(attribute: &str) -> Value {
    json!({
        "AggregatorType": AGGREGATOR_TYPE,
        "TypeName": TYPE_NAME,
        "AttributeName": attribute,
    })
}

/// One aggregator by `attribute` refined by an aggregator by `nested`.
fn nested_aggregator(attribute: &str, nested: &str) -> Value {
    let mut outer = aggregator(attribute);
    outer["Aggregators"] = json!([aggregator(nested)]);
    outer
}

/// Register `record` in [`REGION`] the way a node's own registration would.
fn register(engine: &Arc<engine::InMemoryEngine>, record: ManagedNodeRecord) {
    assert!(
        engine
            .state::<ComAmazonawsSsmAmazonssmState>()
            .lock()
            .insert_managed_node(REGION, record),
        "a seeded node must carry the node id it is stored under"
    );
}

/// Two nodes in [`REGION`], each holding a value for every attribute a node record carries,
/// so an aggregation by any of them has groups to report.
fn seed_nodes(engine: &Arc<engine::InMemoryEngine>) {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(CAPTURED_AT_SECS);

    let mut first = ManagedNodeRecord::registering("i-0abc1234", RESOURCE_TYPE_EC2_INSTANCE, at);
    first.properties.agent_version = Some("3.2.0.0".to_string());
    first.properties.availability_zone = Some("us-west-2a".to_string());
    first.properties.platform_name = Some("Amazon Linux".to_string());
    first.properties.platform_type = Some("Linux".to_string());
    first.properties.platform_version = Some("2023".to_string());
    first.properties.source_type = Some("AWS::EC2::Instance".to_string());
    register(engine, first);

    let mut second = ManagedNodeRecord::registering("i-0def5678", RESOURCE_TYPE_EC2_INSTANCE, at);
    second.properties.agent_version = Some("3.1.0.0".to_string());
    second.properties.availability_zone = Some("us-west-2b".to_string());
    second.properties.platform_name = Some("Ubuntu".to_string());
    second.properties.platform_type = Some("Linux".to_string());
    second.properties.platform_version = Some("22.04".to_string());
    second.properties.source_type = Some("AWS::EC2::Instance".to_string());
    register(engine, second);
}

/// Turn the integrated experience on at [`REGION`]'s endpoint through this service's own
/// `CreateResourceDataSync`, which is what puts the managed node sync in the account.
async fn enable_experience(router: &MultiServiceRouter) {
    let (status, body) = call_in_region(
        router,
        REGION,
        "CreateResourceDataSync",
        &json!({
            "SyncName": MANAGED_NODE_SYNC,
            "SyncType": "SyncFromSource",
            "SyncSource": {
                "SourceType": "SingleAccountMultiRegions",
                "SourceRegions": [REGION],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating the managed node sync must succeed, got {status} with {body}"
    );
}

/// `ListNodesSummary` at [`REGION`]'s endpoint.
async fn summarise(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call_in_region(router, REGION, "ListNodesSummary", body).await
}

/// The rows one answered page carries, in the order it carries them.
fn parsed_rows(reported: &Value) -> Vec<SummaryRow> {
    reported["Summary"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|row| {
            row.as_object()
                .map(|entries| {
                    entries
                        .iter()
                        .map(|(key, value)| {
                            (key.clone(), value.as_str().unwrap_or_default().to_string())
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// One expected row: the attribute it groups by, the value, and the count.
fn row(attribute: &str, value: &str, count: usize) -> SummaryRow {
    let mut expected = SummaryRow::new();
    expected.insert(attribute.to_string(), value.to_string());
    expected.insert(COUNT.to_string(), count.to_string());
    expected
}

/// What each admitted attribute counts the two seeded nodes into: one row per value they
/// hold, ascending — and no row at all for an attribute nothing about a node records, since a
/// node that holds no value for the attribute is in no group of it.
fn expected_rows(attribute: &str) -> Vec<SummaryRow> {
    match attribute {
        "AgentVersion" => vec![
            row(attribute, "3.1.0.0", 1),
            row(attribute, "3.2.0.0", 1),
        ],
        "AvailabilityZone" => vec![
            row(attribute, "us-west-2a", 1),
            row(attribute, "us-west-2b", 1),
        ],
        "PlatformName" => vec![
            row(attribute, "Amazon Linux", 1),
            row(attribute, "Ubuntu", 1),
        ],
        "PlatformType" => vec![row(attribute, "Linux", 2)],
        "PlatformVersion" => vec![row(attribute, "2023", 1), row(attribute, "22.04", 1)],
        "Region" => vec![row(attribute, REGION, 2)],
        "ResourceType" => vec![row(attribute, RESOURCE_TYPE_EC2_INSTANCE, 2)],
        "SourceType" => vec![row(attribute, "AWS::EC2::Instance", 2)],
        _ => Vec::new(),
    }
}

/// RULE on the wire: every value of the admitted set is an attribute the summary aggregates
/// by — at the outermost position and nested inside another aggregator alike — counting the
/// nodes that hold a value for it, and nothing invents a group for an attribute nothing
/// records.
#[tokio::test]
async fn every_admitted_attribute_is_aggregated_by() {
    let (router, engine) = router_with_engine();
    seed_nodes(&engine);
    enable_experience(&router).await;

    for attribute in ADMITTED_NODE_ATTRIBUTE_NAMES {
        let case = format!("aggregating by {attribute}");
        let (status, reported) =
            summarise(&router, &json!({ "Aggregators": [aggregator(attribute)] })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an admitted attribute must be served, got {status} with {reported}"
        );
        let rows = parsed_rows(&reported);
        let expected = expected_rows(attribute);
        assert_eq!(
            rows, expected,
            "case {case:?}: expected {expected:?}, got {rows:?}"
        );

        // The same attribute nested inside another aggregator is admitted too, so admission
        // is the member's type at any depth.
        let (nested_status, nested) = summarise(
            &router,
            &json!({ "Aggregators": [nested_aggregator("PlatformType", attribute)] }),
        )
        .await;
        assert_eq!(
            nested_status, 200,
            "case {case:?} nested: it must be served too, got {nested_status} with {nested}"
        );
        // A refinement by an attribute nothing records leaves the group with no row to
        // report; a refinement by any other partitions it.
        let refined = parsed_rows(&nested);
        let counted: usize = refined
            .iter()
            .filter_map(|reported| reported.get(COUNT))
            .filter_map(|count| count.parse::<usize>().ok())
            .sum();
        let expected_counted: usize = expected
            .iter()
            .filter_map(|reported| reported.get(COUNT))
            .filter_map(|count| count.parse::<usize>().ok())
            .sum();
        assert_eq!(
            counted, expected_counted,
            "case {case:?} nested: the refined counts must total the unrefined ones, got \
             {refined:?}"
        );
    }
}

/// RULE, the refusal half: a value outside the admitted set is refused `ValidationException`
/// whose clause states every admitted value, however the submitted value missed the set.
#[tokio::test]
async fn a_value_outside_the_admitted_set_is_refused_stating_every_admitted_value() {
    let (router, engine) = router_with_engine();
    seed_nodes(&engine);
    enable_experience(&router).await;

    // Rows: how a value outside the set is spelled. The set a refusal states belongs to the
    // TYPE, so nothing about the request moves it.
    let spellings = [
        ("a name no node attribute spells", "NotANodeAttribute"),
        ("an admitted value miscased", "extensionstatus"),
        ("an admitted value with a suffix", "ExtensionStatusName"),
        ("the bare prefix of three admitted values", "Extension"),
        ("the empty string", ""),
    ];

    for (case, value) in spellings {
        let (status, refused) =
            summarise(&router, &json!({ "Aggregators": [aggregator(value)] })).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        // The clause lists the whole admitted set — read off the service's own message, so a
        // value missing from it fails the case.
        let message = error_message(&refused);
        let mut listed = stated_values(&message);
        listed.sort_unstable();
        let mut admitted: Vec<String> = ADMITTED_NODE_ATTRIBUTE_NAMES
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        admitted.sort_unstable();
        assert_eq!(
            listed, admitted,
            "case {case:?}: the clause must list every admitted attribute, got {message:?}"
        );
    }
}

/// The values a requirement clause states its enum value set over; empty for a message
/// stating no set.
fn stated_values(message: &str) -> Vec<String> {
    let Some((_, set)) = message.split_once("enum value set: [") else {
        return Vec::new();
    };
    let Some((set, _)) = set.split_once(']') else {
        return Vec::new();
    };
    set.split(", ").map(str::to_string).collect()
}
