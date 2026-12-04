// SPDX-License-Identifier: CC0-1.0

//! The REQUIREMENT a document declares, as this crate declares it LOCALLY — checked against
//! the published snapshot it restates, and on the wire.
//!
//! The rule asserted here: the `Name` of a `Requires` entry is held to the expression the live
//! service publishes for a document a request ADDRESSES,
//! `^[a-zA-Z0-9_\-.:/]{3,200}$` — so a name of up to 200 characters names a document, and a
//! name outside that expression is refused quoting it. The snapshot's `DocumentARN` stops at
//! 128, which refuses names the service admits, so the overlay beside it
//! (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`) declares the
//! wider expression; it restates everything else of that structure and of the shapes its
//! members target EXACTLY as the snapshot does, so nothing of the restatement — a member, a
//! target, a bound, an expression — may drift from the snapshot unnoticed.
//!
//! The rows span what the rule generalises over: WHICH shape the overlay restates (the
//! requirement structure, the name's target and the three other targets its members name) and
//! WHAT it restates of each (member targets and traits, length bounds, expressions); and, on
//! the wire, name lengths on either side of both bounds the expression spells, a name carrying
//! a character it does not admit, and the ARN spelling of a name — each over the one operation
//! that carries a `Requires` list.
//!
//! Every wire case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so what is asserted is what a client reads.
//!
//! When a refreshed snapshot declares the wider expression itself, this suite fails and the
//! local declaration should give way to the modelled shape — which is the point: the overlay
//! exists only for what the snapshot does not carry.

use serde_json::{json, Map, Value};

use crate::parameter_store::{call, error_code, error_message, router, ACCOUNT, REGION};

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

/// The shape the overlay restates with an EXPRESSION of its own, the expression it states for
/// it, and the one the snapshot declares: the name a requirement addresses a document by,
/// which the service admits 200 characters of.
const LOCAL_PATTERN: (&str, &str, &str) = (
    "com.amazonaws.ssm#DocumentARN",
    r"^[a-zA-Z0-9_\-.:/]{3,200}$",
    r"^[a-zA-Z0-9_\-.:/]{3,128}$",
);

/// Every shape of the overlay THIS suite pins: the requirement structure and the four shapes
/// its members target.
const RESTATED_HERE: &[&str] = &[
    "com.amazonaws.ssm#DocumentRequires",
    "com.amazonaws.ssm#DocumentARN",
    "com.amazonaws.ssm#DocumentVersion",
    "com.amazonaws.ssm#RequireType",
    "com.amazonaws.ssm#DocumentVersionName",
];

/// The rest of the overlay, pinned by the suites that own it
/// (`all/command_filter_local_additions.rs`, `all/node_attribute_local_addition.rs`,
/// `all/automation_execution_filter_local_addition.rs`,
/// `all/compliance_filter_local_addition.rs` and
/// `all/association_filter_local_addition.rs` and
/// `all/instance_patch_states_page_size_local_addition.rs`): the two Run Command history
/// reads' inputs, the
/// aggregator a node summary groups by, the execution report's input, the compliance filter,
/// the association listing's filter, the patch-state read's input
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
    "com.amazonaws.ssm#DescribeAutomationExecutionsRequest",
    "com.amazonaws.ssm#AutomationExecutionFilterList",
    "com.amazonaws.ssm#AutomationExecutionFilter",
    "com.amazonaws.ssm#AutomationExecutionFilterKey",
    "com.amazonaws.ssm#AutomationExecutionFilterValueList",
    "com.amazonaws.ssm#AutomationExecutionFilterValue",
    "com.amazonaws.ssm#MaxResults",
    "com.amazonaws.ssm#NodeAggregator",
    "com.amazonaws.ssm#NodeAggregatorList",
    "com.amazonaws.ssm#NodeAggregatorType",
    "com.amazonaws.ssm#NodeTypeName",
    "com.amazonaws.ssm#NodeAttributeName",
    "com.amazonaws.ssm#AssociationFilter",
    "com.amazonaws.ssm#AssociationFilterKey",
    "com.amazonaws.ssm#AssociationFilterValue",
    "com.amazonaws.ssm#DescribeInstancePatchStatesRequest",
    "com.amazonaws.ssm#InstanceIdList",
    "com.amazonaws.ssm#PatchComplianceMaxResults",
];

/// The shape a local type is declared from: the requirement structure, whose own schema a
/// nested structure is validated against — which is what carries the wider expression into
/// every operation that takes a `Requires` list.
const DECLARED_FROM_OVERLAY: &[&str] = &["com.amazonaws.ssm#DocumentRequires"];

/// The least and the most characters the published expression admits a name of.
const MIN_NAME: usize = 3;

/// See [`MIN_NAME`].
const MAX_NAME: usize = 200;

/// The schema document the rows require, which is created first so a name the boundary admits
/// reaches the handler.
const REQUIRED_SCHEMA: &str = "RequiredSchemaForRequires";

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map: the `smithy.api` namespace
/// the validating walk and the codec read, with prose documentation dropped from both sides
/// because nothing reads it off the overlay.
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

/// A name of `length` characters the published expression admits every character of.
fn name_of_length(length: usize) -> String {
    "r".repeat(length)
}

/// The body of a `CreateDocument` of `name` whose `Requires` names `required`.
fn creating(name: &str, required: &str) -> Value {
    json!({
        "Name": name,
        "Content": r#"{"flags":{"checkout":{"enabled":false}}}"#,
        "DocumentType": "ApplicationConfiguration",
        "Requires": [{ "Name": required }],
    })
}

/// The clause a refusal of a requirement's name states: the member and the expression the
/// service publishes, with nothing of the value.
fn name_clause() -> String {
    format!(
        "Value at 'requires.1.member.name' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {}",
        LOCAL_PATTERN.1
    )
}

/// RULE: the overlay restates the snapshot declaration for declaration, and diverges from it
/// only where `LOCAL-ADDITIONS.md` states — the one expression it widens.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_expression_it_widens() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");
    let (local_shape, stated, modelled_expression) = LOCAL_PATTERN;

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
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );

        // The one shape whose EXPRESSION the overlay widens carries that expression and
        // nothing else; every other shape's traits are the snapshot's own, value for value.
        if case == &local_shape {
            assert_eq!(
                declared["traits"]["smithy.api#pattern"].as_str(),
                Some(stated),
                "case {case}: the overlay must state the expression the service publishes"
            );
            assert_eq!(
                read_traits(declared).len(),
                1,
                "case {case}: the overlay states that expression and no other trait, got {}",
                declared["traits"]
            );
            continue;
        }
        assert_eq!(
            traits_of(declared),
            traits_of(modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            let modelled_member = modelled_members.get(member).cloned().unwrap_or(Value::Null);
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_member),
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

    // Every shape of the overlay is pinned by exactly one suite, and this is the half of
    // that check this suite can make.
    for case in restated.keys() {
        assert!(
            RESTATED_HERE.contains(&case.as_str()) || RESTATED_ELSEWHERE.contains(&case.as_str()),
            "case {case}: no suite pins this shape of the overlay"
        );
    }

    // And the snapshot still declares the narrower expression: when it declares the wider
    // one, the local declaration should give way to the modelled one.
    assert_eq!(
        snapshot[local_shape]["traits"]["smithy.api#pattern"].as_str(),
        Some(modelled_expression),
        "case {local_shape}: the snapshot's expression has changed, so the local declaration \
         should give way to the modelled one"
    );
}

/// RULE: a requirement's name is held to the expression the service publishes — every length
/// the expression admits reaches the handler, and a name outside it is refused quoting that
/// expression.
#[tokio::test]
async fn a_requirements_name_is_held_to_the_published_expression() {
    let router = router();
    let (status, created) = call(
        &router,
        "CreateDocument",
        &json!({
            "Name": REQUIRED_SCHEMA,
            "Content": r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object"}"#,
            "DocumentType": "ApplicationConfigurationSchema",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the required schema must be created first, got {status} with {created}"
    );

    // (case, the name the requirement carries) — every one inside the published expression,
    // so each reaches the handler and is answered about the DOCUMENT rather than the name.
    let admitted: Vec<(&str, String)> = vec![
        ("a name at the expression's floor", name_of_length(MIN_NAME)),
        (
            "a name one past the bound the snapshot stops at",
            name_of_length(129),
        ),
        (
            "a name between the two bounds",
            name_of_length((129 + MAX_NAME) / 2),
        ),
        ("a name at the expression's ceiling", name_of_length(MAX_NAME)),
        ("the ARN spelling of a name", format!(
            "arn:aws:ssm:{REGION}:{ACCOUNT}:document/{}",
            name_of_length(129)
        )),
    ];
    for (case, required) in &admitted {
        let (status, response) = call(
            &router,
            "CreateDocument",
            &creating(&format!("Requiring{}", required.len()), required),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the create to be refused about the document, got {status} \
             {response}"
        );
        let stated = error_message(&response);
        assert!(
            !stated.contains("regular expression pattern"),
            "case {case:?}: a name the expression admits is not refused for the expression, \
             got {stated:?}"
        );
        assert!(
            stated.starts_with("Document with name "),
            "case {case:?}: expected the sentence a document read answers a miss with, got \
             {stated:?}"
        );
    }

    // (case, the name the requirement carries) — every one OUTSIDE the published expression.
    let refused: Vec<(&str, String)> = vec![
        (
            "a name one character short of the floor",
            name_of_length(MIN_NAME - 1),
        ),
        ("the empty name", String::new()),
        (
            "a name one character past the ceiling",
            name_of_length(MAX_NAME + 1),
        ),
        (
            "a name carrying a character the expression does not admit",
            format!("{}*", name_of_length(MIN_NAME)),
        ),
        (
            "a name carrying a space",
            format!("{} {}", name_of_length(MIN_NAME), name_of_length(MIN_NAME)),
        ),
    ];
    for (case, required) in &refused {
        let (status, response) = call(
            &router,
            "CreateDocument",
            &creating("RequiringSomethingRefused", required),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let stated = error_message(&response);
        assert!(
            stated.contains(&name_clause()),
            "case {case:?}: expected a clause quoting the published expression, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: no clause of this create quotes a value, got {stated:?}"
        );
    }
}
