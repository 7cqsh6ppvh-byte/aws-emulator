// SPDX-License-Identifier: CC0-1.0

//! What a training RUN leaves behind, and how a client takes it back down again, end to end
//! over the wire: `CreateTrainingJob` -> `ListTrialComponents(SourceArn=…)` ->
//! `DeleteTrainingJob` / `DeleteTrialComponent`.
//!
//! RULE — SageMaker tracks every job it RUNS: the run has ONE trial component of its own,
//! named after the job and sourced at the job's ARN, so a source-keyed listing reports it
//! with no call of the client's and whether or not the request carried an `ExperimentConfig`
//! (which decides only the trial that holds the component and the name it displays). And the
//! run's artifacts come back down the way their own operations document it: "you can delete
//! only training jobs that are in a terminal state (`Stopped`, `Failed`, or `Completed`) …
//! You cannot delete a job that is in the `InProgress` or `Stopping` state. After deleting
//! the job, you can reuse its name to create another training job"
//! (`smithy_query(query="doc",shape="DeleteTrainingJob")`), while the component is an Amazon
//! SageMaker Experiments entity of its own, released by `DeleteTrialComponent` and outliving
//! the job's own metadata.
//!
//! The rows differ along what the rule generalises over: how long the run's own container
//! states its work takes, which is what decides whether the job is still running when the
//! delete is attempted — a run that states a stretch of work (so the delete meets the
//! documented refusal first) and one that states none at all.
//!
//! Nothing here sleeps for a transition outside a poll loop and nothing asserts on elapsed
//! wall clock: every wait looks again for the CONDITION under a deadline many spans wide.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::model_artifact_admission::{error_code, message, str_field, Emulator};
use crate::sagemaker_job_execution_over_s3::{every_s3_action_on, given_job_role, own_image};

/// The bucket every run of this suite writes its artifact to.
const BUCKET: &str = "training-job-run-artifacts";

/// The `TrainingJobStatus` members nothing leaves on its own
/// (`smithy_query(query="shape",shape="TrainingJobStatus")`).
const TERMINAL: [&str; 3] = ["Completed", "Failed", "Stopped"];

/// How long a wait keeps looking before the suite calls the emulator broken, and how often it
/// looks. The deadline is far longer than any span this service gives a job's work, so it
/// bounds a lifecycle that never settles rather than the condition a row waits for.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
/// See [`SETTLE_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The suffix SageMaker gives the component of a TRAINING job, so the component of one job is
/// identifiable from the job's name alone. Spelled out here rather than imported, so a wrong
/// constant in the implementation fails the suite.
const COMPONENT_SUFFIX: &str = "-aws-training-job";

/// One row: the job's name and how many seconds of work its container program states.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The seconds the row's container program states its work takes, and `None` for a
    /// payload that declares no program of its own.
    works_for: Option<u64>,
    /// Whether the job is expected to be non-terminal when the first delete is attempted,
    /// i.e. whether the row proves the documented refusal as well as the release.
    still_running: bool,
}

/// The rows: a run that states a stretch of work — far more than one span, so the delete
/// attempted straight after the create meets a job that is still running — and one that
/// states none.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a run whose container states a stretch of work",
            name: "artifactslongrun",
            works_for: Some(1_800),
            still_running: true,
        },
        Row {
            case: "a run whose container states no work of its own",
            name: "artifactsnorun",
            works_for: None,
            still_running: false,
        },
    ]
}

/// A `CreateTrainingJob` body for `row` carrying NO `ExperimentConfig`, so the component the
/// listing finds is one the service created because the job exists.
fn training_body(row: &Row, role: &str) -> Value {
    let mut body = json!({
        "TrainingJobName": row.name,
        "AlgorithmSpecification": { "TrainingImage": own_image(), "TrainingInputMode": "File" },
        "RoleArn": role,
        "OutputDataConfig": { "S3OutputPath": format!("s3://{BUCKET}/{}/out/", row.name) },
        "ResourceConfig": {
            "InstanceType": "ml.m5.large",
            "InstanceCount": 1,
            "VolumeSizeInGB": 10,
        },
        // Far past the work any row states, so no row is ended on the cap instead of
        // finishing.
        "StoppingCondition": { "MaxRuntimeInSeconds": 86_400 },
    });
    if let Some(seconds) = row.works_for {
        body["AlgorithmSpecification"]["ContainerEntrypoint"] = json!(["/bin/sh", "-c"]);
        body["AlgorithmSpecification"]["ContainerArguments"] = json!([format!("sleep {seconds}")]);
    }
    body
}

/// The `TrialComponentName`s `ListTrialComponents` reports for the source ARN `source`.
async fn sourced_at(emulator: &Emulator, case: &str, source: &str) -> Vec<String> {
    let listed = emulator
        .sagemaker_ok(case, "ListTrialComponents", &json!({ "SourceArn": source }))
        .await;
    listed
        .get("TrialComponentSummaries")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .map(|summary| str_field(summary, "TrialComponentName"))
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until the training job `name` reports a terminal status, and answer that read.
async fn settled(emulator: &Emulator, case: &str, name: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = emulator
            .sagemaker_ok(case, "DescribeTrainingJob", &json!({ "TrainingJobName": name }))
            .await;
        if TERMINAL.contains(&str_field(&read, "TrainingJobStatus").as_str()) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach a terminal status, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a training run's component exists because the run does; the job itself is released
/// only once its run is over, and its component — an Experiments entity of its own — outlives
/// that release until `DeleteTrialComponent` takes it too.
#[tokio::test(flavor = "multi_thread")]
async fn a_training_runs_artifacts_are_listable_and_then_deletable() {
    let emulator = Emulator::new();
    let role = given_job_role(&emulator, &every_s3_action_on(BUCKET)).await;
    emulator.given_bucket(BUCKET).await;

    for row in &rows() {
        let case = row.case;
        let component = format!("{}{COMPONENT_SUFFIX}", row.name);
        let created = emulator
            .sagemaker_ok(case, "CreateTrainingJob", &training_body(row, &role))
            .await;
        let job_arn = str_field(&created, "TrainingJobArn");
        assert!(
            !job_arn.is_empty(),
            "case {case:?}: the create answers the job's ARN, got {created}"
        );

        // The component the service created FOR the run, with no call of the client's and no
        // `ExperimentConfig` in the request.
        assert_eq!(
            sourced_at(&emulator, case, &job_arn).await,
            vec![component.clone()],
            "case {case:?}: the run's own component must be reported for its source ARN"
        );

        // While the run is not over the job is not released: the delete answers the modelled
        // `ResourceInUse`, naming the job and the condition the caller has to clear, and the
        // job survives it.
        if row.still_running {
            let (status, refused) = emulator
                .sagemaker("DeleteTrainingJob", &json!({ "TrainingJobName": row.name }))
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: a run that is still going is not deletable, got {status} with \
                 {refused}"
            );
            assert_eq!(
                error_code(&refused),
                "ResourceInUse",
                "case {case:?}: the documented in-use refusal, got {refused}"
            );
            let said = message(&refused);
            assert!(
                said.contains(row.name)
                    && said.contains(
                        "You can delete only training jobs that are in a terminal state"
                    ),
                "case {case:?}: the refusal names the job and the condition to clear, got \
                 {said:?}"
            );
            emulator
                .sagemaker_ok(case, "DescribeTrainingJob", &json!({ "TrainingJobName": row.name }))
                .await;
        }

        // Once the run is over the job goes, and nothing of its metadata is reported
        // afterwards: its reader answers the training-job family's not-found refusal.
        settled(&emulator, case, row.name).await;
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, answered) = emulator
                .sagemaker("DeleteTrainingJob", &json!({ "TrainingJobName": row.name }))
                .await;
            if status == 200 {
                break;
            }
            // A job whose stop is still in flight is not terminal yet; nothing else may
            // refuse a settled job's delete.
            assert_eq!(
                error_code(&answered),
                "ResourceInUse",
                "case {case:?}: a settled job's delete is refused by nothing but the \
                 documented in-use condition, got {status} with {answered}"
            );
            assert!(
                Instant::now() < deadline,
                "case {case:?}: a settled job must be deletable, last {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        let (status, gone) = emulator
            .sagemaker("DescribeTrainingJob", &json!({ "TrainingJobName": row.name }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a deleted job is reported by nothing, got {status} with {gone}"
        );
        assert_eq!(
            message(&gone),
            "Requested resource not found.",
            "case {case:?}: the training-job family's not-found refusal, got {gone}"
        );

        // The component is a resource of its own, so losing the job's metadata leaves it
        // listed — and `DeleteTrialComponent` is what takes it.
        assert_eq!(
            sourced_at(&emulator, case, &job_arn).await,
            vec![component.clone()],
            "case {case:?}: the run's component outlives the job's own metadata"
        );
        emulator
            .sagemaker_ok(
                case,
                "DeleteTrialComponent",
                &json!({ "TrialComponentName": &component }),
            )
            .await;
        assert_eq!(
            sourced_at(&emulator, case, &job_arn).await,
            Vec::<String>::new(),
            "case {case:?}: the released component is reported by no source-keyed listing"
        );

        // "After deleting the job, you can reuse its name to create another training job."
        let again = emulator
            .sagemaker_ok(case, "CreateTrainingJob", &training_body(row, &role))
            .await;
        assert_eq!(
            str_field(&again, "TrainingJobArn"),
            job_arn,
            "case {case:?}: the freed name mints the same ARN again, got {again}"
        );
    }
}

/// RULE: a name no training job answers to names nothing to release, so the delete is the
/// training-job family's not-found refusal and nothing is reported as having been deleted.
#[tokio::test]
async fn deleting_a_training_job_that_does_not_exist_is_refused() {
    let emulator = Emulator::new();
    // The rows differ along the SHAPE of the name: one nothing created, and one that only
    // differs from a job that does exist in its case — training-job names are matched as
    // sent (`TrainingJobName` is unique within an account and Region).
    let role = given_job_role(&emulator, &every_s3_action_on(BUCKET)).await;
    emulator.given_bucket(BUCKET).await;
    let held = Row {
        case: "a held job",
        name: "artifactsheld",
        works_for: None,
        still_running: false,
    };
    emulator
        .sagemaker_ok(held.case, "CreateTrainingJob", &training_body(&held, &role))
        .await;

    for (case, name) in [
        ("a name nothing created", "artifactsnosuchjob"),
        ("a held job's name in another case", "ArtifactsHeld"),
    ] {
        let (status, refused) = emulator
            .sagemaker("DeleteTrainingJob", &json!({ "TrainingJobName": name }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the not-found refusal, got {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            "Requested resource not found.",
            "case {case:?}: the training-job family's not-found refusal, got {refused}"
        );
    }
    // And the job that IS held is untouched by either refusal.
    emulator
        .sagemaker_ok(
            held.case,
            "DescribeTrainingJob",
            &json!({ "TrainingJobName": held.name }),
        )
        .await;
}
