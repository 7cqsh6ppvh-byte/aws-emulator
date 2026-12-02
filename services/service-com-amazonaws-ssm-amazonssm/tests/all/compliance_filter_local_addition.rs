// SPDX-License-Identifier: CC0-1.0

//! The compliance FILTER this crate declares LOCALLY, checked against the published snapshot
//! it restates, and the comparison both of its spellings name.
//!
//! The rule asserted here: the comparison a compliance read's filter names is accepted under
//! either spelling the service publishes for it — the upper-case value its enumerated type
//! declares, and the NAME the documentation of that member lists ("the type of comparison
//! that should be performed for the value: Equal, NotEqual, BeginWith, LessThan, or
//! GreaterThan", `ComplianceStringFilter$Type`) — because both name the same comparison. The
//! snapshot declares the upper-case half alone, so the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`) declares both;
//! it restates everything else of that structure EXACTLY as the snapshot does, so nothing of
//! the restatement — a member, a target, a bound, a value — may drift from the snapshot
//! unnoticed.
//!
//! The rows span what the rule generalises over: WHICH shape the overlay restates (the filter
//! structure, its key type, its value list and value type, and its comparison type) and WHAT
//! it restates of each (member targets and traits, enum values, length bounds); and, on the
//! wire, every spelling of every comparison, over each of the three reads that take such a
//! filter, beside a comparison that is neither spelling.
//!
//! Every wire case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so what is asserted is what a client reads.
//!
//! When a refreshed snapshot declares the five names itself, this suite fails and the local
//! declaration should give way to the modelled shape — which is the point: the overlay exists
//! only for what the snapshot does not carry.

use serde_json::{json, Map, Value};

use service_com_amazonaws_ssm_amazonssm::ops::types::COMPLIANCE_QUERY_OPERATOR_TYPE_VALUES;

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

/// The enumerated type the overlay restates with values of its own, and those values: the
/// comparison a compliance filter names, which the snapshot declares without the five names
/// the service also accepts.
const LOCAL_ENUM_VALUES: (&str, &[&str]) = (
    "com.amazonaws.ssm#ComplianceQueryOperatorType",
    &["Equal", "NotEqual", "BeginWith", "LessThan", "GreaterThan"],
);

/// Every shape of the overlay THIS suite pins: the filter structure, its key type, its value
/// list and value type, and its comparison type.
const RESTATED_HERE: &[&str] = &[
    "com.amazonaws.ssm#ComplianceStringFilter",
    "com.amazonaws.ssm#ComplianceStringFilterKey",
    "com.amazonaws.ssm#ComplianceStringFilterValueList",
    "com.amazonaws.ssm#ComplianceFilterValue",
    "com.amazonaws.ssm#ComplianceQueryOperatorType",
];

/// The shape a local type is declared from: the filter structure, which a nested structure's
/// own schema carries into every read whose `Filters` are a `ComplianceStringFilterList`.
const DECLARED_FROM_OVERLAY: &[&str] = &["com.amazonaws.ssm#ComplianceStringFilter"];

/// The three reads that take such a filter
/// (`smithy_query(query="shape", shape="ComplianceStringFilterList")` is the list each of
/// their `Filters` targets), so the rule is asserted over every operation it holds for.
const COMPLIANCE_READS: &[&str] = &[
    "ListComplianceItems",
    "ListComplianceSummaries",
    "ListResourceComplianceSummaries",
];

/// The comparisons a refusal LISTS, written out here independently of the service: the five
/// values the enumerated type is published with and the five names the same comparisons are
/// also accepted under, which is the whole set a caller is told about.
const LISTED_COMPARISONS: &[&str] = &[
    "EQUAL",
    "NOT_EQUAL",
    "BEGIN_WITH",
    "LESS_THAN",
    "GREATER_THAN",
    "Equal",
    "NotEqual",
    "BeginWith",
    "LessThan",
    "GreaterThan",
];

/// A filter legal but for the comparison it names: `Status` is a member of a compliance
/// item and the value is one a status carries, so the comparison is the one thing a row
/// varies. No resource is named, which is what makes the filter the only thing under test:
/// every read answers the compliance this endpoint holds, and nothing has reported any.
fn filtered(comparison: &str) -> Value {
    json!({ "Filters": [{ "Key": "Status", "Values": ["COMPLIANT"], "Type": comparison }] })
}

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

/// The values one declaration admits, read off either form a Smithy model states an
/// enumerated type in: the members of an `enum` shape, each naming its own value, and the
/// `smithy.api#enum` trait of a string shape, each entry naming one. The published snapshot
/// states the comparison type the second way and the overlay the first, which is a difference
/// in the model's own DIALECT rather than in what the type admits — codegen reads both — so the
/// two are compared by the values they admit.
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
/// only where `LOCAL-ADDITIONS.md` states — the comparison type's five added names.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_names_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");
    let (local_enum, local_values) = LOCAL_ENUM_VALUES;

    for case in RESTATED_HERE {
        let declared = &overlay[*case];
        assert!(
            !declared.is_null(),
            "case {case}: the overlay must declare the shape this suite pins"
        );
        let modelled = &snapshot[*case];
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot does not declare"
        );

        // The enumerated type is compared by the VALUES it admits, for the dialect reason
        // [`admitted_values`] states: the snapshot's own values, plus the names the overlay
        // adds and nothing else.
        if case == &local_enum {
            let mut expected = admitted_values(modelled);
            expected.extend(local_values.iter().map(|value| (*value).to_string()));
            expected.sort_unstable();
            assert_eq!(
                admitted_values(declared),
                expected,
                "case {case}: expected the snapshot's values and only the names the overlay \
                 adds"
            );
            continue;
        }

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

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            if local_members(case).contains(&member.as_str()) {
                continue;
            }
            let modelled_member = modelled_members
                .get(member)
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_member),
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
        let mut added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        let mut expected = local_members(case).to_vec();
        added.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            added, expected,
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

    // And the snapshot still declares none of the added names: when it does, the local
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

/// RULE: the comparison catalogue the handlers read a filter by is the set stated here, and
/// so is the overlay's own value set — so what a read accepts, what the model declares and
/// what a refusal lists cannot drift apart.
#[test]
fn the_comparison_catalogue_is_the_overlays_own_set() {
    let overlay = model_shapes(OVERLAY);
    let (local_enum, _) = LOCAL_ENUM_VALUES;
    let declared = admitted_values(&overlay[local_enum]);
    let mut stated: Vec<String> = LISTED_COMPARISONS
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    stated.sort_unstable();
    assert_eq!(
        stated, declared,
        "case \"the comparisons a refusal lists\": expected the overlay's value set \
         {declared:?}, got {stated:?}"
    );
    let mut catalogue: Vec<String> = COMPLIANCE_QUERY_OPERATOR_TYPE_VALUES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    catalogue.sort_unstable();
    assert_eq!(
        catalogue, declared,
        "case \"the comparison catalogue\": expected the overlay's value set {declared:?}, got \
         {catalogue:?}"
    );
}

/// RULE: every spelling of every comparison the set admits is SERVED by each of the three
/// reads that take such a filter, and a value that is neither spelling is refused with the
/// whole set stated.
#[tokio::test]
async fn every_spelling_of_a_comparison_narrows_a_read_and_anything_else_is_refused() {
    let router = router();

    for comparison in LISTED_COMPARISONS {
        for operation in COMPLIANCE_READS {
            let (status, answered) = call(&router, operation, &filtered(comparison)).await;
            assert_eq!(
                status, 200,
                "case {comparison:?} on {operation}: a comparison the service accepts must \
                 narrow the read, got {status} with {answered}"
            );
        }
    }

    // One row per way a value names no comparison: a comparison of ANOTHER filter language of
    // this service, a name in the wrong case, the upper-case spelling of a comparison the type
    // does not have, and a name no comparison carries.
    let spellings = [
        ("a comparison of another filter language", "Contains"),
        ("an accepted name miscased", "equal"),
        ("an upper-case spelling the type does not have", "EXISTS"),
        ("a name no comparison carries", "NotAComparison"),
    ];
    for (case, comparison) in spellings {
        for operation in COMPLIANCE_READS {
            let (status, answered) = call(&router, operation, &filtered(comparison)).await;
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, "ValidationException"),
                "case {case:?} on {operation}: expected 400 ValidationException, got {status} \
                 with {answered}"
            );
            let mut listed = stated_values(&error_message(&answered));
            let mut admitted: Vec<String> = LISTED_COMPARISONS
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            listed.sort_unstable();
            admitted.sort_unstable();
            assert_eq!(
                listed, admitted,
                "case {case:?} on {operation}: the clause must list every comparison the \
                 service accepts, got {listed:?}"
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
