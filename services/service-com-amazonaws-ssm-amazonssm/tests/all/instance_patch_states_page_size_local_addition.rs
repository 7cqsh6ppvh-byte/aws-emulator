// SPDX-License-Identifier: CC0-1.0

//! The page-size band `DescribeInstancePatchStates` is held to, declared LOCALLY, checked
//! against the published snapshot it restates — and exercised on the wire.
//!
//! The rule asserted here: the `MaxResults` that read admits is the band this service's own
//! model declares — the published snapshot plus the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`), which
//! restates what the snapshot declares EXACTLY and diverges from it only where the live
//! service enforces something else: the band of the page size that read's `MaxResults`
//! targets, which the service holds to 1..50 where the snapshot declares 10..100. So nothing
//! of the restatement — a member, a target, a bound — may drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over: WHICH shape the overlay restates (the read's
//! input, the node id list its `InstanceIds` targets, and the page size its `MaxResults`
//! targets) and WHAT it restates of each (member targets and traits, a length bound, a
//! range); and on the wire, both ends of the band, one value past each end, and the request
//! that names no page size at all.
//!
//! The overlay's other concerns are pinned by the suites that own them
//! ([`RESTATED_ELSEWHERE`]), so each shape of the overlay is pinned exactly once.
//!
//! When a refreshed snapshot declares the band the service enforces, this suite fails and the
//! local declaration should give way to the modelled shape — which is the point: the overlay
//! exists only for what the snapshot does not carry.

use serde_json::{json, Map, Value};

use crate::parameter_store::{call, error_code, error_message, router};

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

/// The shape whose TRAITS the overlay states differently from the snapshot, and the band the
/// service enforces for it: the page size of this read.
const LOCAL_RANGE: (&str, i64, i64) = ("com.amazonaws.ssm#PatchComplianceMaxResults", 1, 50);

/// Every shape of the overlay THIS suite pins: the read's input, the node id list and the
/// page size.
const RESTATED_HERE: &[&str] = &[
    "com.amazonaws.ssm#DescribeInstancePatchStatesRequest",
    "com.amazonaws.ssm#InstanceIdList",
    "com.amazonaws.ssm#PatchComplianceMaxResults",
];

/// Every shape a local type is declared from: this read's input.
const DECLARED_FROM_OVERLAY: &[&str] = &["com.amazonaws.ssm#DescribeInstancePatchStatesRequest"];

/// The rest of the overlay, pinned by the suites that own it
/// (`all/command_filter_local_additions.rs`, `all/node_attribute_local_addition.rs`,
/// `all/automation_execution_filter_local_addition.rs`,
/// `all/compliance_filter_local_addition.rs`,
/// `all/association_filter_local_addition.rs` and
/// `all/document_requires_local_addition.rs`). Named here so a shape added to the overlay
/// that NO suite pins fails this check instead of drifting from the snapshot unnoticed.
const RESTATED_ELSEWHERE: &[&str] = &[
    "com.amazonaws.ssm#ComplianceStringFilter",
    "com.amazonaws.ssm#ComplianceStringFilterKey",
    "com.amazonaws.ssm#ComplianceStringFilterValueList",
    "com.amazonaws.ssm#ComplianceFilterValue",
    "com.amazonaws.ssm#ComplianceQueryOperatorType",
    "com.amazonaws.ssm#AssociationFilter",
    "com.amazonaws.ssm#AssociationFilterKey",
    "com.amazonaws.ssm#AssociationFilterValue",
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

/// RULE: the overlay restates the snapshot declaration for declaration, and diverges from it
/// only where `LOCAL-ADDITIONS.md` states — the page size's own band.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_band_it_enforces() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");
    let (local_shape, minimum, maximum) = LOCAL_RANGE;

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

        // The traits of the SHAPE are what the validating walk enforces for every member
        // targeting it. For the page size they are the band the service enforces, which is
        // the one divergence; for every other shape they must be the snapshot's own, value
        // for value.
        if case == local_shape {
            assert_eq!(
                traits_of(declared),
                json!({ "smithy.api#range": { "min": minimum, "max": maximum } }),
                "case {case}: expected the band the service enforces, got {}",
                declared["traits"]
            );
            assert_ne!(
                traits_of(declared),
                traits_of(modelled),
                "case {case}: the snapshot now declares the band the service enforces, so the \
                 local declaration should give way to the modelled one"
            );
        } else {
            assert_eq!(
                traits_of(declared),
                traits_of(modelled),
                "case {case}: expected the traits the snapshot states for it, got {}",
                declared["traits"]
            );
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
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        assert!(
            added.is_empty(),
            "case {case}: the overlay adds no member here, added {added:?}"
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
}

/// RULE on the wire: the page size this read admits is the band the overlay declares, and a
/// value outside it is refused stating the bound it broke.
///
/// The rows are both ends of the band, one value past each end, a value well past the
/// ceiling, and the request that names no page size at all — which asks for no bound and is
/// served.
#[tokio::test]
async fn the_patch_state_read_admits_the_band_the_service_enforces() {
    let router = router();
    let (_, minimum, maximum) = LOCAL_RANGE;

    // (case, the page size the request names, the bound it broke)
    let rows: Vec<(&str, Option<i64>, Option<String>)> = vec![
        ("no page size at all", None, None),
        ("the band's floor", Some(minimum), None),
        (
            "a page size the published snapshot's floor would refuse",
            Some(9),
            None,
        ),
        ("the published snapshot's floor", Some(10), None),
        ("the band's ceiling", Some(maximum), None),
        (
            "one below the floor",
            Some(minimum - 1),
            Some(format!("Member must have value greater than or equal to {minimum}")),
        ),
        (
            "one above the ceiling",
            Some(maximum + 1),
            Some(format!("Member must have value less than or equal to {maximum}")),
        ),
        (
            "the published snapshot's ceiling, which this read refuses",
            Some(100),
            Some(format!("Member must have value less than or equal to {maximum}")),
        ),
    ];

    for (case, page_size, broken) in rows {
        let mut body = json!({ "InstanceIds": ["i-0123456789abcdef0"] });
        if let Some(page_size) = page_size {
            body["MaxResults"] = json!(page_size);
        }
        let (status, response) = call(&router, "DescribeInstancePatchStates", &body).await;
        match broken {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the read served, got {status} with {response}"
                );
                assert!(
                    response["InstancePatchStates"].is_array(),
                    "case {case:?}: expected a report carrying InstancePatchStates, got \
                     {response}"
                );
            }
            Some(clause) => {
                assert_eq!(
                    (status, error_code(&response)),
                    (400, "ValidationException".to_string()),
                    "case {case:?}: expected the read refused, got {status} with {response}"
                );
                let stated = error_message(&response);
                let page_size = page_size.expect("a refused row names a page size");
                assert_eq!(
                    stated,
                    format!(
                        "1 validation error detected: Value '{page_size}' at 'maxResults' \
                         failed to satisfy constraint: {clause}"
                    ),
                    "case {case:?}: expected the clause about the band, got {stated:?}"
                );
            }
        }
    }
}
