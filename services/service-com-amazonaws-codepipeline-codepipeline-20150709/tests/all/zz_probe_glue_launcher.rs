// SPDX-License-Identifier: CC0-1.0

//! A probe of the LAUNCHER topology an `Invoke`/`Lambda` deploy action is the middle of:
//! CodeCommit holds the change, CodePipeline runs the execution, the action's function
//! starts an AWS Glue job run and reports the job it was handed, and Amazon S3 holds the
//! artifacts — all five mounted on one engine, each reached over the wire its own model
//! declares.
//!
//! The rules under test:
//!
//! * an `Invoke`/`Lambda` action's work is the INVOCATION of the function its configuration
//!   names, and what settles it is the RESULT reported for the job that function was handed:
//!   a function that calls `PutJobSuccessResult` for the envelope's job id leaves the action
//!   `Succeeded` with the invoked function as its `externalExecutionId`, and with no further
//!   stage the pipeline execution `Succeeded`;
//! * one CHANGE is one execution's worth of that work. `SourceRevision` is "information
//!   about the version (or revision) of a source artifact that initiated a pipeline
//!   execution", so only the execution the commit initiated runs it: the Glue job the
//!   launcher starts carries exactly ONE run, and that run is still in flight while the
//!   pipeline is already green. A second execution sourcing the same commit would launch a
//!   second run, which that job's own concurrency ceiling refuses — and the refusal would be
//!   what the action's `errorDetails` then carried.
//!
//! The harness is the one `tests/all/source_revision_at_start.rs` drives the revision rule
//! with, so both suites reach the same five services the same way.

use serde_json::{json, Value};

use crate::source_revision_at_start::{
    declaration, terminal_action, Emulator, ROLE_ARN, WAIT,
};

/// How often a wait for a condition the clock owes looks again.
const LOOK: std::time::Duration = std::time::Duration::from_millis(25);

/// The handler the pipeline's deploy action invokes: the shape AWS documents for an
/// `Invoke`/`Lambda` action — read the job out of `event["CodePipeline.job"]`, do the work,
/// report that job — whose work is starting a run of the Glue job its `UserParameters` name.
const LAUNCHER: &str = r#"
import json

import boto3

GLUE = boto3.client("glue")
PIPELINE = boto3.client("codepipeline")


def lambda_handler(event, context):
    job = event["CodePipeline.job"]
    try:
        declared = json.loads(
            job["data"]["actionConfiguration"]["configuration"]["UserParameters"]
        )
        started = GLUE.start_job_run(JobName=declared["glue_job_name"])
        PIPELINE.put_job_success_result(jobId=job["id"])
        return {"run": started["JobRunId"]}
    except Exception as error:
        PIPELINE.put_job_failure_result(
            jobId=job["id"],
            failureDetails={
                "type": "JobFailed",
                "message": "{}: {}".format(type(error).__name__, error),
                "externalExecutionId": context.aws_request_id,
            },
        )
        return {"reported": "failure"}
"#;

/// The script the Glue job the launcher starts runs.
const ETL: &str = "print(\"the etl ran\")\n";

/// A deploy stage whose action is the `Invoke`/`Lambda` custom job that launches a Glue job
/// run.
fn invoke_deploy(function: &str, glue_job: &str) -> Value {
    json!({
        "name": "Deploy",
        "actions": [{
            "name": "Dep",
            "actionTypeId": {
                "category": "Invoke", "owner": "AWS", "provider": "Lambda", "version": "1"
            },
            "configuration": {
                "FunctionName": function,
                "UserParameters": json!({"glue_job_name": glue_job}).to_string(),
            },
            "inputArtifacts": [{"name": "src"}],
        }],
    })
}

/// RULE: the `Invoke`/`Lambda` deploy action of the execution a commit initiated invokes its
/// function once, that function's reported job success settles the action and the execution
/// `Succeeded`, and the Glue job it launched carries exactly one run.
#[tokio::test]
async fn a_custom_job_deploy_launches_its_glue_run_once_for_one_change() {
    let emulator = Emulator::new();
    let pipeline = "launcher-pipeline";
    let repository = "launcher-repo";
    let artifacts = "launcher-artifacts";
    let function = "launcher-fn";
    let glue_job = "launcher-etl";
    emulator.bucket(artifacts).await;
    emulator
        .put_object(artifacts, "scripts/etl.py", ETL.as_bytes())
        .await;
    emulator
        .glue(
            "CreateJob",
            &json!({
                "Name": glue_job,
                "Role": ROLE_ARN,
                "Command": {
                    "Name": "glueetl",
                    "ScriptLocation": format!("s3://{artifacts}/scripts/etl.py"),
                },
                "GlueVersion": "4.0",
                "NumberOfWorkers": 2,
                "WorkerType": "G.1X",
            }),
        )
        .await;
    emulator.function(function, LAUNCHER).await;
    emulator
        .cc("CreateRepository", &json!({"repositoryName": repository}))
        .await;
    emulator
        .cp(
            "CreatePipeline",
            &declaration(
                pipeline,
                repository,
                artifacts,
                invoke_deploy(function, glue_job),
            ),
        )
        .await;

    // The change: committed after the pipeline exists, so the execution it initiated is the
    // one the start below makes.
    let commit = emulator.commit(repository, b"the change", None).await;
    let execution = emulator
        .cp("StartPipelineExecution", &json!({"name": pipeline}))
        .await["pipelineExecutionId"]
        .as_str()
        .expect("the start reports an execution id")
        .to_string();

    let case = "a CodeCommit source feeding an Invoke/Lambda deploy";
    let source = terminal_action(&emulator, case, pipeline, &execution, "Src").await;
    assert_eq!(
        (
            source["status"].clone(),
            source["output"]["executionResult"]["externalExecutionId"].clone()
        ),
        (json!("Succeeded"), json!(commit)),
        "case {case:?}: expected the source action to run the commit, got {source}"
    );

    // The deploy action is settled by the RESULT its function reported for the job it was
    // handed, and the provider's external execution is the function it invoked.
    let deploy = terminal_action(&emulator, case, pipeline, &execution, "Dep").await;
    assert_eq!(
        (
            deploy["status"].clone(),
            deploy["output"]["executionResult"]["externalExecutionId"].clone()
        ),
        (json!("Succeeded"), json!(function)),
        "case {case:?}: expected the deploy action to report the function's success, got \
         {deploy}"
    );

    // With no further stage, the execution the change initiated is Succeeded...
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let read = emulator
            .cp(
                "GetPipelineExecution",
                &json!({
                    "pipelineName": pipeline,
                    "pipelineExecutionId": execution,
                }),
            )
            .await;
        if read["pipelineExecution"]["status"] == json!("Succeeded") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the execution never reported Succeeded, last {read}"
        );
        tokio::time::sleep(LOOK).await;
    }

    // ... and the launcher ran exactly once for the one change: the Glue job carries one
    // run, which is that service's own record of it.
    let runs = emulator
        .glue("GetJobRuns", &json!({"JobName": glue_job}))
        .await;
    let listed = runs["JobRuns"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: one change must launch one Glue job run, got {runs}"
    );
    let run = &listed[0];
    assert_eq!(
        run["JobName"],
        json!(glue_job),
        "case {case:?}: the run must belong to the job the launcher named, got {run}"
    );
}
