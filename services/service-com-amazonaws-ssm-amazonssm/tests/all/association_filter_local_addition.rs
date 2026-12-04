// SPDX-License-Identifier: CC0-1.0

//! The association listing's FILTER this crate declares LOCALLY, checked against the
//! published snapshot it restates.
//!
//! The rule asserted here: the keys an association listing admits are the ones this service's
//! own model declares — the published snapshot plus the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`), which
//! restates what the snapshot declares EXACTLY and diverges from it only where the live
//! service enforces something else: the step name a per-node execution reports under, which
//! the service accepts beyond the snapshot's nine keys. So nothing of the restatement — a
//! member, a target, a bound, a value — may drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over: WHICH shape the overlay restates (the filter
//! structure, its enumerated key type and its value type) and WHAT it restates of each
//! (member targets and traits, enum values, a length floor).
//!
//! The WIRE half — every key the set admits narrowing a listing, and a key outside it refused
//! with the whole set stated — is `all/association_targets_and_refusals.rs`; the overlay's
//! other concerns are pinned by the suites that own them ([`RESTATED_ELSEWHERE`]), so each
//! shape of the overlay is pinned exactly once.
//!
//! When a refreshed snapshot declares the key itself, this suite fails and the local
//! declaration should give way to the modelled shape — which is the point: the overlay exists
//! only for what the snapshot does not carry.

use serde_json::{Map, Value};

use service_com_amazonaws_ssm_amazonssm::ops::types::ADMITTED_ASSOCIATION_FILTER_KEYS;

/// The published model snapshot this crate is generated from, embedded at compile time so the
/// local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-ssm-amazonssm.json"
));

/// The overlay model the local declarations are generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The enumerated type the overlay restates with a value of its own, and that value: the
/// association filter key, which the snapshot declares without the plugin name the service
/// accepts.
const LOCAL_ENUM_VALUES: (&str, &[&str]) =
    ("com.amazonaws.ssm#AssociationFilterKey", &["PluginName"]);

/// Every shape a local type is declared from: the filter structure the listing's input
/// carries.
const DECLARED_FROM_OVERLAY: &[&str] = &["com.amazonaws.ssm#AssociationFilter"];

/// Every shape of the overlay THIS suite pins: the filter structure, its key type and its
/// value type.
const RESTATED_HERE: &[&str] = &[
    "com.amazonaws.ssm#AssociationFilter",
    "com.amazonaws.ssm#AssociationFilterKey",
    "com.amazonaws.ssm#AssociationFilterValue",
];

/// The rest of the overlay, pinned by the suites that own it
/// (`all/command_filter_local_additions.rs`, `all/node_attribute_local_addition.rs`,
/// `all/automation_execution_filter_local_addition.rs`,
/// `all/compliance_filter_local_addition.rs` and
/// `all/document_requires_local_addition.rs` and
/// `all/instance_patch_states_page_size_local_addition.rs`): the two Run Command history
/// reads' inputs, the
/// aggregator a node summary groups by, the execution report's input, the compliance filter,
/// the requirement a document declares, the patch-state read's input,
/// and the shapes their members target. Named here so a shape added to the overlay that NO
/// suite pins fails this check instead of drifting from the snapshot unnoticed.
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
    "com.amazonaws.ssm#NodeAggregator",
    "com.amazonaws.ssm#NodeAggregatorList",
    "com.amazonaws.ssm#NodeAggregatorType",
    "com.amazonaws.ssm#NodeTypeName",
    "com.amazonaws.ssm#NodeAttributeName",
    "com.amazonaws.ssm#DescribeAutomationExecutionsRequest",
    "com.amazonaws.ssm#AutomationExecutionFilterList",
    "com.amazonaws.ssm#AutomationExecutionFilter",
    "com.amazonaws.ssm#AutomationExecutionFilterKey",
    "com.amazonaws.ssm#AutomationExecutionFilterValueList",
    "com.amazonaws.ssm#AutomationExecutionFilterValue",
    "com.amazonaws.ssm#MaxResults",
    "com.amazonaws.ssm#DocumentRequires",
    "com.amazonaws.ssm#DocumentARN",
    "com.amazonaws.ssm#DocumentVersion",
    "com.amazonaws.ssm#RequireType",
    "com.amazonaws.ssm#DocumentVersionName",
    "com.amazonaws.ssm#DescribeInstancePatchStatesRequest",
    "com.amazonaws.ssm#InstanceIdList",
    "com.amazonaws.ssm#PatchComplianceMaxResults",
];

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — the `smithy.api`
/// namespace the validating walk and the codec read, with prose documentation dropped from
/// both sides because nothing reads it off the overlay.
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
            read.insert("traits".to_string(), Value::Object(read_traits(declaration)));
            Value::Object(read)
        }
    }
}

/// The traits one declaration states, as a value a comparison can read — `Null` where it
/// states none of them.
fn traits_of(declaration: &Value) -> Value {
    match Value::Object(read_traits(declaration)) {
        Value::Object(traits) if traits.is_empty() => Value::Null,
        other => other,
    }
}

/// The values one declaration admits, read off either form a Smithy model states an
/// enumerated type in: the members of an `enum` shape, each naming its own value, and the
/// `smithy.api#enum` trait of a string shape, each entry naming one — so the comparison is by
/// the values the type admits rather than by the dialect the model happens to state them in.
fn admitted_values(declaration: &Value) -> Vec<String> {
    if let Some(members) = declaration["members"].as_object() {
        let mut values: Vec<String> = members
            .values()
            .filter_map(|member| member["traits"]["smithy.api#enumValue"].as_str())
            .map(str::to_string)
            .collect();
        values.sort_unstable();
        return values;
    }
    let mut values: Vec<String> = declaration["traits"]["smithy.api#enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["value"].as_str())
        .map(str::to_string)
        .collect();
    values.sort_unstable();
    values
}

/// RULE: the overlay restates the snapshot declaration for declaration, and diverges from it
/// only where `LOCAL-ADDITIONS.md` states — the filter key's one added value.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_key_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");
    let (local_enum, local_values) = LOCAL_ENUM_VALUES;

    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        // Every shape of the overlay is pinned by exactly one suite, and this is the half
        // this one owns; the other halves' suites pin the rest.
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
        // The traits of the SHAPE are where a length bound lives, and they are what the
        // validating walk enforces for every member targeting it — so they must be the
        // snapshot's own, value for value.
        assert_eq!(
            traits_of(declared),
            traits_of(modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        // The enumerated type is compared by the VALUES it admits: the snapshot's own, plus
        // the one value the overlay adds and nothing else.
        if case == local_enum {
            let mut expected = admitted_values(modelled);
            expected.extend(local_values.iter().map(|value| (*value).to_string()));
            expected.sort_unstable();
            assert_eq!(
                admitted_values(declared),
                expected,
                "case {case}: expected the snapshot's values and only the value the overlay \
                 adds"
            );
            continue;
        }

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

    // Every shape a local type is declared from is restated by the overlay.
    for shape_id in DECLARED_FROM_OVERLAY {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape its local type is declared \
             from"
        );
    }

    // And the snapshot still admits neither the added key: when it does, the local
    // declaration should give way to the modelled one.
    let modelled_values = admitted_values(&snapshot[local_enum]);
    for value in local_values {
        assert!(
            !modelled_values.contains(&(*value).to_string()),
            "case {local_enum}: the snapshot now declares {value}, so the local declaration \
             should give way to the modelled one"
        );
    }
}

/// RULE: the key catalogue the listing narrows by is the overlay's own value set, so what a
/// listing admits and what the model declares cannot drift apart.
#[test]
fn the_association_filter_key_catalogue_is_the_overlays_own_set() {
    let overlay = model_shapes(OVERLAY);
    let (local_enum, _) = LOCAL_ENUM_VALUES;
    let declared = admitted_values(&overlay[local_enum]);
    let mut catalogue: Vec<String> = ADMITTED_ASSOCIATION_FILTER_KEYS
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    catalogue.sort_unstable();
    assert_eq!(
        catalogue, declared,
        "case \"the association filter key catalogue\": expected the overlay's value set \
         {declared:?}, got {catalogue:?}"
    );
}
