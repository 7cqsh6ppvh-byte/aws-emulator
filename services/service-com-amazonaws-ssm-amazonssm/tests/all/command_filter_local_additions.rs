// SPDX-License-Identifier: CC0-1.0

//! The command FILTER this crate declares LOCALLY, checked against the published snapshot it
//! restates and against the wire it produces.
//!
//! The rule asserted here: the filters a Run Command history read admits are the ones this
//! service's own model declares — the published snapshot plus the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`), which
//! restates what the snapshot declares EXACTLY and diverges from it only where the live
//! service enforces something else: the two filter keys the service accepts beyond the
//! snapshot's five, and the length of the filter list, which admits one filter per key.
//! So every accepted key narrows a listing, a key outside the set is refused with the whole
//! set stated, and nothing of the restatement — a member, a target, a bound, a value — may
//! drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over on both halves:
//!
//! * the model: WHICH shape the overlay restates (the two operation inputs, the filter
//!   structure, its enumerated key type and its value type, and the four scalar shapes the
//!   inputs' other members target) and WHAT it restates of it (member targets and traits,
//!   enum values, a length bound, a range);
//! * the wire: WHICH key narrows the listing (every value of the set, over both operations)
//!   and how a key outside the set is spelled (a name no key carries, an accepted key
//!   miscased, the empty string).
//!
//! The one thing this cannot compare is the traits codegen does not read: the overlay
//! restates what the generated types are built from — targets, types, enum values and the
//! `smithy.api` traits the validating walk enforces — so prose documentation is dropped from
//! both sides before they are compared.
//!
//! The overlay carries one more concern, the attribute a node summary groups by, whose shapes
//! the suite that owns them pins ([`RESTATED_ELSEWHERE`]) — so each divergence is pinned
//! exactly once and no shape of the overlay goes unpinned.
//!
//! When a refreshed snapshot declares the two keys and the wider list itself, this suite
//! fails and the local declaration should give way to the modelled shape — which is the
//! point: the overlay exists only for what the snapshot does not carry.

use serde_json::{json, Map, Value};

use service_com_amazonaws_ssm_amazonssm::ops::types::COMMAND_FILTER_KEY_VALUES;

use crate::parameter_store::{call, error_code, error_message, router};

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

/// The enumerated type the overlay restates with values of its own, and those values: the
/// filter key, which the snapshot declares without the two identities the service accepts.
const LOCAL_ENUM_VALUES: (&str, &[&str]) = (
    "com.amazonaws.ssm#CommandFilterKey",
    &["COMMAND_ID", "INSTANCE_ID"],
);

/// The shape the overlay restates with a TRAIT of its own, and that trait: the filter list,
/// whose length the service admits one entry per key rather than the snapshot's five.
const LOCAL_TRAITS: (&str, &str) = ("com.amazonaws.ssm#CommandFilterList", "smithy.api#length");

/// Every shape a local type is declared from: the two history reads' inputs and the filter
/// structure they carry.
const DECLARED_FROM_OVERLAY: &[&str] = &[
    "com.amazonaws.ssm#ListCommandsRequest",
    "com.amazonaws.ssm#ListCommandInvocationsRequest",
    "com.amazonaws.ssm#CommandFilter",
];

/// The two operations whose input the overlay declares.
const LISTINGS: &[&str] = &["ListCommands", "ListCommandInvocations"];

/// Every shape of the overlay THIS suite pins: the two history reads' inputs, the filter list,
/// the filter structure, its key and value types, and the four scalar shapes the inputs' other
/// members target.
const RESTATED_HERE: &[&str] = &[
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
];

/// The rest of the overlay, pinned by the suites that own it
/// (`all/node_attribute_local_addition.rs`,
/// `all/automation_execution_filter_local_addition.rs`,
/// `all/compliance_filter_local_addition.rs`,
/// `all/association_filter_local_addition.rs` and
/// `all/document_requires_local_addition.rs` and
/// `all/instance_patch_states_page_size_local_addition.rs`): the aggregator a node summary
/// groups by, the execution report's input, the compliance filter, the association listing's
/// filter, the requirement a document declares, the patch-state read's input and the shapes
/// their
/// members target. Named here
/// so a shape added to the overlay that NO suite pins fails this check instead of drifting
/// from the snapshot unnoticed.
const RESTATED_ELSEWHERE: &[&str] = &[
    "com.amazonaws.ssm#ComplianceStringFilter",
    "com.amazonaws.ssm#ComplianceStringFilterKey",
    "com.amazonaws.ssm#ComplianceStringFilterValueList",
    "com.amazonaws.ssm#ComplianceFilterValue",
    "com.amazonaws.ssm#ComplianceQueryOperatorType",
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
/// What is kept is the `smithy.api` namespace: the `@enumValue`, `@required`, `@length`,
/// `@range`, `@pattern` and `@default` traits the validating walk and the codec read. What is
/// dropped is prose documentation, which nothing reads off the overlay.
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

/// The traits one declaration states, with the one trait the overlay states itself dropped
/// where the shape is the one that states it.
fn traits_of(shape_id: &str, declaration: &Value) -> Value {
    let (local_shape, local_trait) = LOCAL_TRAITS;
    let traits: Map<String, Value> = read_traits(declaration)
        .into_iter()
        .filter(|(trait_id, _)| !(shape_id == local_shape && trait_id == local_trait))
        .collect();
    match Value::Object(traits) {
        Value::Object(traits) if traits.is_empty() => Value::Null,
        other => other,
    }
}

/// The members the overlay adds to `shape_id`, which is empty for every shape but the one
/// enumerated type it adds values to.
fn local_members(shape_id: &str) -> &'static [&'static str] {
    let (local_shape, values) = LOCAL_ENUM_VALUES;
    if shape_id == local_shape {
        values
    } else {
        &[]
    }
}

/// RULE: the overlay restates the snapshot declaration for declaration, and diverges from it
/// only in the two places `LOCAL-ADDITIONS.md` states — the filter key's added values and the
/// filter list's length.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_two_divergences() {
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
        // The traits of the SHAPE are where a length bound, a range and an expression live,
        // and they are what the validating walk enforces for every member targeting it — so
        // they must be the snapshot's own, but for the one trait the overlay states itself.
        assert_eq!(
            traits_of(case, declared),
            traits_of(case, modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            if local_members(case).contains(&member.as_str()) {
                continue;
            }
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_members[member]),
                "case {case}: member {member} must be restated as the snapshot declares it, \
                 got {restated_member}"
            );
        }

        // Nothing the snapshot declares may be dropped: a member left out would be dropped
        // from the wire, and an enum value left out would be refused where the service admits
        // it.
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();
        assert!(
            dropped.is_empty(),
            "case {case}: every modelled member must be restated, dropped {dropped:?}"
        );
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        assert_eq!(
            added,
            local_members(case).to_vec(),
            "case {case}: expected only the members the overlay adds, added {added:?}"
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

    // And the snapshot still declares neither divergence: when it does, the local
    // declaration should give way to the modelled one.
    let (local_enum, local_values) = LOCAL_ENUM_VALUES;
    let modelled_values = snapshot[local_enum]["members"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for value in local_values {
        assert!(
            !modelled_values.contains_key(*value),
            "case {local_enum}: the snapshot now declares {value}, so the local declaration \
             should give way to the modelled one"
        );
    }
    let (local_shape, local_trait) = LOCAL_TRAITS;
    assert_ne!(
        overlay[local_shape]["traits"][local_trait], snapshot[local_shape]["traits"][local_trait],
        "case {local_shape}: the snapshot now states the same {local_trait}, so the local \
         declaration should give way to the modelled one"
    );
}

/// RULE: the key catalogue the handlers narrow by is the overlay's own value set, so what a
/// listing accepts and what the model declares cannot drift apart.
#[test]
fn the_key_catalogue_is_the_overlays_own_set() {
    let overlay = model_shapes(OVERLAY);
    let (local_enum, _) = LOCAL_ENUM_VALUES;
    let mut declared: Vec<String> = overlay[local_enum]["members"]
        .as_object()
        .expect("the overlay declares the filter key type's members")
        .values()
        .map(|member| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .expect("every enum member declares its value")
                .to_string()
        })
        .collect();
    declared.sort_unstable();
    let mut catalogue: Vec<String> = COMMAND_FILTER_KEY_VALUES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    catalogue.sort_unstable();
    assert_eq!(
        catalogue, declared,
        "case \"the filter key catalogue\": expected the overlay's value set {declared:?}, got \
         {catalogue:?}"
    );
}

/// RULE: every key of that set narrows a listing — it is ADMITTED and served, over both
/// operations — and a key outside the set is refused with the whole set stated.
#[tokio::test]
async fn every_declared_key_narrows_a_listing_and_a_key_outside_the_set_is_refused() {
    let router = router();

    // One value per accepted key, legal for the key it is carried for: the two instants a
    // timestamp, the status one a command reaches, the stage one of its two values, the
    // document a published name, and the two identities a well-formed id.
    let value_for = |key: &str| match key {
        "InvokedAfter" | "InvokedBefore" => "2024-07-07T00:00:00Z",
        "Status" => "Success",
        "ExecutionStage" => "Complete",
        "DocumentName" => "AWS-RunShellScript",
        "CommandId" => "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        _ => "i-0abc1234",
    };

    for key in COMMAND_FILTER_KEY_VALUES {
        for operation in LISTINGS {
            let body = json!({"Filters": [{"key": key, "value": value_for(key)}]});
            let (status, answered) = call(&router, operation, &body).await;
            assert_eq!(
                status, 200,
                "case {key:?} on {operation}: an accepted filter key must narrow the listing, \
                 got {status} with {answered}"
            );
        }
    }

    // One row per way a key outside the set is spelled. The set a refusal states belongs to
    // the TYPE, so nothing about the request moves it.
    let spellings = [
        ("a name no filter key carries", "NotAFilterKey"),
        ("an accepted key miscased", "commandid"),
        ("a member of the input that is no filter key", "PluginName"),
        ("the empty string", ""),
    ];
    for (case, key) in spellings {
        for operation in LISTINGS {
            let body = json!({"Filters": [{"key": key, "value": "whatever"}]});
            let (status, answered) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?} on {operation}: expected 400 ValidationException, got {status} \
                 with {answered}"
            );
            let mut listed = stated_values(&error_message(&answered));
            let mut declared: Vec<String> = COMMAND_FILTER_KEY_VALUES
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            listed.sort_unstable();
            declared.sort_unstable();
            assert_eq!(
                listed, declared,
                "case {case:?} on {operation}: the clause must list every accepted key, got \
                 {listed:?}"
            );
        }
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
