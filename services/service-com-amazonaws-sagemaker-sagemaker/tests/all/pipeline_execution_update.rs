// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for `UpdatePipelineExecution`.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! The rules under test, asserted over a TABLE of inputs rather than one recorded call:
//!
//! * an update writes the members the call CARRIES onto the run it names and leaves every
//!   member it does not carry as the run already had it, which `DescribePipelineExecution`
//!   then reports — whichever subset of the updatable members the call carries, and however
//!   many updates one run takes;
//! * a run whose ARN the store cannot resolve is refused with the modelled
//!   `ResourceNotFound`, and the store is left alone.

use serde_json::{json, Value};

use super::inference_deployment_lifecycle::{error_code, str_field, Emulator, ACCOUNT};
use super::pipeline_lifecycle::{create_body, definition, step, token};

/// The members `UpdatePipelineExecution` writes onto a run
/// (`smithy_query(query="operation",operation="UpdatePipelineExecution")`), each paired with
/// the member `DescribePipelineExecution` reports it back under.
const UPDATABLE: [(&str, &str); 3] = [
    ("PipelineExecutionDescription", "PipelineExecutionDescription"),
    ("PipelineExecutionDisplayName", "PipelineExecutionDisplayName"),
    ("ParallelismConfiguration", "ParallelismConfiguration"),
];

/// Create the pipeline `name` and start one run of it, answering that run's ARN.
async fn started(emulator: &Emulator, name: &str) -> String {
    emulator
        .ok(
            "CreatePipeline",
            &create_body(
                name,
                &definition(json!([step("Prepare", &[])])),
                &token(name),
            ),
        )
        .await;
    let started = emulator
        .ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": name,
                "ClientRequestToken": token(&format!("run-{name}")),
                "PipelineExecutionDescription": "as started",
                "PipelineExecutionDisplayName": "as-started",
                "ParallelismConfiguration": { "MaxParallelExecutionSteps": 3 },
            }),
        )
        .await;
    str_field(&started, "PipelineExecutionArn")
}

/// `DescribePipelineExecution` for `execution_arn`.
async fn described(emulator: &Emulator, execution_arn: &str) -> Value {
    emulator
        .ok(
            "DescribePipelineExecution",
            &json!({ "PipelineExecutionArn": execution_arn }),
        )
        .await
}

/// RULE: an update writes the members the call carries onto the run it names, leaves the
/// members it does not carry as the run already had them, and answers that run's own ARN —
/// so the reader reports exactly what the updates together wrote.
#[tokio::test]
async fn an_update_writes_the_members_it_carries_and_leaves_the_rest() {
    let emulator = Emulator::new();

    // Rows differ along WHICH of the updatable members the call carries: none, each one on
    // its own, two of the three, and all of them.
    let cases: Vec<(&str, Value)> = vec![
        ("no-member", json!({})),
        (
            "description-only",
            json!({ "PipelineExecutionDescription": "the nightly recovery run" }),
        ),
        (
            "display-name-only",
            json!({ "PipelineExecutionDisplayName": "nightly-recovery" }),
        ),
        (
            "parallelism-only",
            json!({ "ParallelismConfiguration": { "MaxParallelExecutionSteps": 11 } }),
        ),
        (
            "description-and-display-name",
            json!({
                "PipelineExecutionDescription": "both written at once",
                "PipelineExecutionDisplayName": "both-at-once",
            }),
        ),
        (
            "every-updatable-member",
            json!({
                "PipelineExecutionDescription": "everything written at once",
                "PipelineExecutionDisplayName": "everything-at-once",
                "ParallelismConfiguration": { "MaxParallelExecutionSteps": 7 },
            }),
        ),
    ];

    for (case, update) in cases {
        let execution_arn = started(&emulator, case).await;
        let before = described(&emulator, &execution_arn).await;

        let mut body = json!({ "PipelineExecutionArn": execution_arn });
        for (member, value) in update.as_object().expect("the update is an object") {
            body[member.as_str()] = value.clone();
        }
        let answered = emulator.ok("UpdatePipelineExecution", &body).await;
        assert_eq!(
            str_field(&answered, "PipelineExecutionArn"),
            execution_arn,
            "case {case:?}: the update answers the ARN of the run it wrote to, got {answered}"
        );

        let after = described(&emulator, &execution_arn).await;
        for (written, reported) in UPDATABLE {
            let expected = update.get(written).or_else(|| before.get(reported));
            assert_eq!(
                after.get(reported),
                expected,
                "case {case:?}/{reported}: a member the update carried is written and one it \
                 did not carry is left as it was, got {after}"
            );
        }

        // The update is the only thing that writes: reading the run again answers the same.
        let again = described(&emulator, &execution_arn).await;
        assert_eq!(
            again.get("PipelineExecutionDescription"),
            after.get("PipelineExecutionDescription"),
            "case {case:?}: what the update wrote is stable across reads, got {again}"
        );

        // A SECOND update naming one member writes that member and leaves the others where
        // the first update left them.
        let second = emulator
            .ok(
                "UpdatePipelineExecution",
                &json!({
                    "PipelineExecutionArn": execution_arn,
                    "PipelineExecutionDescription": "written by the second update",
                }),
            )
            .await;
        assert_eq!(
            str_field(&second, "PipelineExecutionArn"),
            execution_arn,
            "case {case:?}: the second update answers the same run, got {second}"
        );
        let settled = described(&emulator, &execution_arn).await;
        assert_eq!(
            settled.get("PipelineExecutionDescription"),
            Some(&json!("written by the second update")),
            "case {case:?}: the second update writes the member it carries, got {settled}"
        );
        assert_eq!(
            (
                settled.get("PipelineExecutionDisplayName"),
                settled.get("ParallelismConfiguration"),
            ),
            (
                after.get("PipelineExecutionDisplayName"),
                after.get("ParallelismConfiguration"),
            ),
            "case {case:?}: the members the second update left out keep the values the \
             first wrote, got {settled}"
        );
    }
}

/// RULE: an update of a run the store cannot resolve is refused with the modelled
/// `ResourceNotFound` — an ARN nobody started and one of a pipeline that was deleted alike —
/// and nothing a later caller sees changes.
#[tokio::test]
async fn an_update_of_a_run_the_store_cannot_resolve_is_refused() {
    let emulator = Emulator::new();
    let kept = started(&emulator, "updatable").await;
    let before = described(&emulator, &kept).await;

    let deleted = started(&emulator, "deletable").await;
    emulator
        .ok(
            "DeletePipeline",
            &json!({
                "PipelineName": "deletable",
                "ClientRequestToken": token("delete-deletable"),
            }),
        )
        .await;

    let rows: Vec<(&str, String)> = vec![
        (
            "an execution nobody started",
            format!(
                "arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/updatable/execution/0123456789ab"
            ),
        ),
        ("an execution of a deleted pipeline", deleted),
    ];
    for (case, execution_arn) in rows {
        let (status, answered) = emulator
            .call(
                "UpdatePipelineExecution",
                &json!({
                    "PipelineExecutionArn": execution_arn,
                    "PipelineExecutionDescription": "nothing to write to",
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ResourceNotFound"),
            "case {case:?}: expected 400 ResourceNotFound, got {status} with {answered}"
        );
    }

    let after = described(&emulator, &kept).await;
    assert_eq!(
        (
            after.get("PipelineExecutionDescription"),
            after.get("PipelineExecutionDisplayName"),
        ),
        (
            before.get("PipelineExecutionDescription"),
            before.get("PipelineExecutionDisplayName"),
        ),
        "case \"refused\": a refused update writes nothing to another run, got {after}"
    );
}
