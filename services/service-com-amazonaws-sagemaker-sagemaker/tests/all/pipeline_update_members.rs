// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for which MEMBERS `UpdatePipeline` replaces, and on which
//! pipeline.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `inference_deployment_lifecycle` declares, and reads the result back through
//! `DescribePipeline`.
//!
//! The RULES under test, each asserted over a TABLE of inputs rather than one call:
//!
//! * an update replaces exactly the members the request names, whichever of the
//!   pipeline's updatable members those are and whatever value each carries, leaves every
//!   member it does not name as the pipeline holds it, and mints a new version only where
//!   it supplies a definition;
//! * an update changes the one pipeline its `PipelineName` names and no other pipeline the
//!   account holds.
//!
//! `pipeline_versions` covers the versions an update mints and what each one carries; these
//! cases cover the members beside the definition.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, str_field, Emulator, ACCOUNT};
use crate::pipeline_lifecycle::{create_body, definition, step, token};
// The reader `pipeline_versions` already drives `DescribePipeline` through, so the two
// suites read a pipeline back exactly the same way.
use crate::pipeline_versions::described;

/// The members `DescribePipeline` reports for each member an `UpdatePipeline` request may
/// name beside the definition — `PipelineDisplayName`, `PipelineDescription`, `RoleArn` and
/// `ParallelismConfiguration`, as the model's `UpdatePipeline` input declares them
/// (`smithy_query(query="operation",operation="UpdatePipeline")`) — plus the definition
/// itself, so a case that names none of them is seen to leave it alone.
const TRACKED: [&str; 5] = [
    "PipelineDisplayName",
    "PipelineDescription",
    "RoleArn",
    "ParallelismConfiguration",
    "PipelineDefinition",
];

/// What the pipeline holds for each member of [`TRACKED`], as a read reports it.
fn held(read: &Value) -> BTreeMap<&'static str, Option<Value>> {
    TRACKED
        .iter()
        .map(|member| (*member, read.get(*member).cloned()))
        .collect()
}

/// A role ARN in `partition`, within the modelled `RoleArn` pattern
/// (`^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`).
fn role_in(partition: &str, path: &str) -> String {
    format!("arn:{partition}:iam::{ACCOUNT}:role/{path}")
}

/// RULE: an update replaces exactly the members its request names and leaves every other
/// member as the pipeline holds it, and an update that supplies no definition mints no
/// version — so the version it answers is the one the pipeline already holds.
#[tokio::test]
async fn an_update_replaces_only_the_members_it_names() {
    let emulator = Emulator::new();
    let first = definition(json!([step("First", &[])]));
    emulator
        .ok(
            "CreatePipeline",
            &create_body("updatemembers", &first, &token("create-members")),
        )
        .await;

    let (_, created) = described(&emulator, "updatemembers", json!({})).await;
    let creation_time = created
        .get("CreationTime")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case \"created\": expected a creation time, got {created}"));
    let mut expected = held(&created);

    // Rows differ along which updatable member the request names and what value it
    // carries: a name, a description (including the empty one and the longest the modelled
    // length 0..3072 allows), a role in either partition form the modelled pattern spans,
    // and a parallelism configuration at the published minimum and well above it. None
    // supplies a definition, so none mints a version.
    let longest_description = "d".repeat(3072);
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a display name",
            "PipelineDisplayName",
            json!("RenamedPipeline"),
        ),
        (
            "a description",
            "PipelineDescription",
            json!("the pipeline these cases update"),
        ),
        ("an empty description", "PipelineDescription", json!("")),
        (
            "the longest description",
            "PipelineDescription",
            json!(longest_description),
        ),
        (
            "a role",
            "RoleArn",
            json!(role_in("aws", "service-role/other-pipeline-role")),
        ),
        (
            "a role in another partition",
            "RoleArn",
            json!(role_in("aws-us-gov", "pipeline-role")),
        ),
        (
            "a parallelism configuration at the published minimum",
            "ParallelismConfiguration",
            json!({ "MaxParallelExecutionSteps": 1 }),
        ),
        (
            "a wider parallelism configuration",
            "ParallelismConfiguration",
            json!({ "MaxParallelExecutionSteps": 64 }),
        ),
        (
            // The same value again: an update is not a request to change something, so a
            // repeat leaves the pipeline exactly where the row before it left it.
            "the same parallelism configuration again",
            "ParallelismConfiguration",
            json!({ "MaxParallelExecutionSteps": 64 }),
        ),
    ];

    for (case, member, value) in rows {
        let answered = emulator
            .ok(
                "UpdatePipeline",
                &json!({ "PipelineName": "updatemembers", member: value.clone() }),
            )
            .await;
        assert_eq!(
            answered.get("PipelineVersionId").and_then(Value::as_i64),
            Some(1),
            "case {case:?}: an update supplying no definition mints no version, got {answered}"
        );
        assert_eq!(
            str_field(&answered, "PipelineArn"),
            format!("arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/updatemembers"),
            "case {case:?}: the update answers the named pipeline's own ARN, got {answered}"
        );

        expected.insert(member, Some(value.clone()));
        let (status, read) = described(&emulator, "updatemembers", json!({})).await;
        assert_eq!(
            (status, held(&read)),
            (200, expected.clone()),
            "case {case:?}: expected the pipeline to hold {expected:?}, got {status} with \
             {read}"
        );
        // The call that changed the pipeline is the last one to have changed it, and the
        // instant it recorded is never before the pipeline was created.
        let last_modified = read
            .get("LastModifiedTime")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: expected a modification time, got {read}"));
        assert!(
            last_modified >= creation_time,
            "case {case:?}: expected a modification time at or after {creation_time}, got \
             {last_modified}"
        );
        assert!(
            read.get("LastModifiedBy").is_some(),
            "case {case:?}: expected the identity that last changed the pipeline, got {read}"
        );
    }

    // No row supplied a definition, so the pipeline still holds the one version its create
    // minted, carrying what that create supplied.
    let (status, absent) =
        described(&emulator, "updatemembers", json!({ "PipelineVersionId": 2 })).await;
    assert_eq!(
        (status, error_code(&absent).as_str()),
        (400, "ResourceNotFound"),
        "case \"no second version\": an update supplying no definition mints none, got \
         {status} with {absent}"
    );
    let (status, held_version) =
        described(&emulator, "updatemembers", json!({ "PipelineVersionId": 1 })).await;
    assert_eq!(
        (status, str_field(&held_version, "PipelineDefinition")),
        (200, first),
        "case \"the only version\": it keeps what the create minted it with, got {status} \
         with {held_version}"
    );
}

/// RULE: an update changes the one pipeline its `PipelineName` names, and no other pipeline
/// the account holds — whether or not it supplies a definition.
#[tokio::test]
async fn an_update_changes_only_the_pipeline_it_names() {
    let emulator = Emulator::new();

    // Rows differ along position relative to the pipeline the update names: one registered
    // before it and one after, so neither ordering hides a write that reached the wrong
    // record.
    let names = ["updatebefore", "updatetarget", "updateafter"];
    let mut originals = BTreeMap::new();
    for name in names {
        let body = definition(json!([step("First", &[])]));
        emulator
            .ok(
                "CreatePipeline",
                &create_body(name, &body, &token(&format!("create-{name}"))),
            )
            .await;
        let (_, read) = described(&emulator, name, json!({})).await;
        originals.insert(name, held(&read));
    }

    let second = definition(json!([step("Second", &[]), step("Third", &["Second"])]));
    let answered = emulator
        .ok(
            "UpdatePipeline",
            &json!({
                "PipelineName": "updatetarget",
                "PipelineDefinition": second.clone(),
                "PipelineDisplayName": "TargetPipeline",
                "PipelineDescription": "the only pipeline this update names",
                "RoleArn": role_in("aws", "service-role/target-pipeline-role"),
            }),
        )
        .await;
    assert_eq!(
        answered.get("PipelineVersionId").and_then(Value::as_i64),
        Some(2),
        "case \"the named pipeline\": the supplied definition mints its second version, got \
         {answered}"
    );

    for name in names {
        let (status, read) = described(&emulator, name, json!({})).await;
        let original = originals
            .get(name)
            .expect("every created pipeline was read back");
        if name == "updatetarget" {
            assert_eq!(
                (status, held(&read)),
                (
                    200,
                    held(&json!({
                        "PipelineDisplayName": "TargetPipeline",
                        "PipelineDescription": "the only pipeline this update names",
                        "RoleArn": role_in("aws", "service-role/target-pipeline-role"),
                        "PipelineDefinition": second.clone(),
                    }))
                ),
                "case {name:?}: the named pipeline holds what the update supplied, got \
                 {status} with {read}"
            );
        } else {
            assert_eq!(
                (status, held(&read)),
                (200, original.clone()),
                "case {name:?}: a pipeline the update did not name is left as it was, got \
                 {status} with {read}"
            );
            let (status, absent) =
                described(&emulator, name, json!({ "PipelineVersionId": 2 })).await;
            assert_eq!(
                (status, error_code(&absent).as_str()),
                (400, "ResourceNotFound"),
                "case {name:?}: no version was minted for it, got {status} with {absent}"
            );
        }
    }
}
