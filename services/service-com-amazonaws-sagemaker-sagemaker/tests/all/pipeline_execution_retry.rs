// SPDX-License-Identifier: CC0-1.0

//! What `RetryPipelineExecution` does with a pipeline execution, and how a status gate over a
//! run is refused.
//!
//! The rules under test:
//!
//! * an action on a pipeline execution whose CURRENT STATUS is not one the action acts on is
//!   refused with HTTP 400 `ValidationException`, whose message names the execution by ARN,
//!   quotes the status state holds for it and lists the statuses that action does act on —
//!   whichever action it is (`StopPipelineExecution`, `RetryPipelineExecution`) and whichever
//!   status the run is in;
//! * a retry of a run in one of those statuses is ACCEPTED, answers that run's own ARN and
//!   re-runs the work the run did not finish: a step that already succeeded keeps the run
//!   that performed it, and every other step is performed again — a later step run, starting
//!   after the previous attempt ended and counting one attempt more;
//! * `ClientRequestToken` makes the retry idempotent: the same token re-runs nothing further,
//!   a new one re-runs the run again;
//! * a retry of an execution nothing holds is the modelled `ResourceNotFound`.
//!
//! The arrangement reaches Amazon SQS (a callback step's work) and IAM (the pipeline's role),
//! so this suite mounts the same three services on one shared engine as its sibling
//! `pipeline_callback_step` does, and every case goes over the wire through the same
//! `MultiServiceRouter` the production router uses.

use std::time::Duration;

use serde_json::{json, Value};

use super::inference_deployment_lifecycle::{error_code, message, str_field, ACCOUNT};
use super::pipeline_callback_step::{callback_step, given_role, Emulator};
use super::pipeline_lifecycle::{token, DEFINITION_VERSION};

/// How long a run is looked at before a case gives up, and how long between looks. What is
/// waited for is the CONDITION — the status a run reports — so a loaded host cannot fail a
/// case the clock would have served; the deadline is far longer than any span this state
/// gives a run.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses `RetryPipelineExecution` acts on, as its refusal lists them.
const RETRYABLE: &str = "'Failed', 'Stopped', or 'CompletedWithFailures'";
/// The statuses `StopPipelineExecution` acts on, as its refusal lists them.
const STOPPABLE: &str = "'Executing'";

/// Register the pipeline `name` around `role`, declaring `parameters` and `steps`, and start
/// a run of it that assigns `assigned`: answers the run's ARN.
async fn given_run_declaring(
    emulator: &Emulator,
    name: &str,
    role: &str,
    parameters: Value,
    steps: Value,
    assigned: Value,
) -> String {
    let definition = json!({
        "Version": DEFINITION_VERSION,
        "Metadata": {},
        "Parameters": parameters,
        "Steps": steps,
    })
    .to_string();
    emulator
        .sagemaker_ok(
            "CreatePipeline",
            &json!({
                "PipelineName": name,
                "ClientRequestToken": token(name),
                "RoleArn": role,
                "PipelineDefinition": definition,
            }),
        )
        .await;
    let started = emulator
        .sagemaker_ok(
            "StartPipelineExecution",
            &json!({
                "PipelineName": name,
                "ClientRequestToken": token(&format!("run{name}")),
                "PipelineParameters": assigned,
            }),
        )
        .await;
    str_field(&started, "PipelineExecutionArn")
}

/// `DescribePipelineExecution` for `execution_arn`, read again until it reports `wanted` or
/// [`SETTLE_DEADLINE`] passes.
async fn poll_until_status(
    emulator: &Emulator,
    case: &str,
    execution_arn: &str,
    wanted: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = emulator
            .sagemaker_ok(
                "DescribePipelineExecution",
                &json!({ "PipelineExecutionArn": execution_arn }),
            )
            .await;
        if str_field(&reported, "PipelineExecutionStatus") == wanted {
            return reported;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: expected the run to report {wanted} before the deadline, last \
             read {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A `Condition` step named `name` whose single condition holds, whose if-branch holds
/// `if_steps` and whose else-branch holds none — a step the run PERFORMS and succeeds at.
fn gate(name: &str, if_steps: Value) -> Value {
    json!({
        "Name": name,
        "Type": "Condition",
        "Arguments": {
            "Conditions": [{ "Type": "Equals", "LeftValue": 1, "RightValue": 1 }],
            "IfSteps": if_steps,
            "ElseSteps": [],
        },
    })
}

/// A `Fail` step named `name` ending the run with the message the pipeline parameter
/// `parameter` resolves to, written as the schema's `{"Get": "Parameters.<name>"}` reference.
fn fail_step(name: &str, parameter: &str) -> Value {
    json!({
        "Name": name,
        "Type": "Fail",
        "Arguments": { "ErrorMessage": { "Get": format!("Parameters.{parameter}") } },
    })
}

/// A step of a kind no runtime here performs, so the run holding it ends `Failed`.
fn unperformable_step(name: &str) -> Value {
    json!({
        "Name": name,
        "Type": "Training",
        "Arguments": { "TrainingJobName": name },
    })
}

/// The step named `name` of `steps`, which must be reported exactly once.
fn step_named(case: &str, steps: &[Value], name: &str) -> Value {
    let matching: Vec<&Value> = steps
        .iter()
        .filter(|step| str_field(step, "StepName") == name)
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "case {case:?}: the run reports the step {name} exactly once, got {steps:?}"
    );
    matching[0].clone()
}

/// A step's `AttemptCount`, which every step run carries.
fn attempt_count(case: &str, step: &Value) -> i64 {
    step.get("AttemptCount")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: a step run reports its AttemptCount, got {step}"))
}

/// A step's instant `member`, as the epoch-seconds number the wire carries.
fn instant(case: &str, step: &Value, member: &str) -> f64 {
    step.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: a step run reports its {member}, got {step}"))
}

/// The `Metadata.Fail.ErrorMessage` of a fail step's run, which is the message that step
/// resolved for this execution.
fn fail_message(case: &str, step: &Value) -> String {
    step.get("Metadata")
        .and_then(|metadata| metadata.get("Fail"))
        .and_then(|fail| fail.get("ErrorMessage"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: a fail step reports its resolved ErrorMessage, got {step}")
        })
        .to_string()
}

/// RULE: an action on a pipeline execution the run's CURRENT STATUS is outside is refused
/// with HTTP 400 `ValidationException`, whose message names the execution by the ARN the
/// request carried, quotes the status state holds for the run, and lists the statuses that
/// action acts on.
#[tokio::test]
async fn an_action_outside_a_runs_status_is_refused_with_the_statuses_it_admits() {
    let emulator = Emulator::new();
    let role = given_role(&emulator, "retrygate").await;
    let queue_url = emulator.given_queue("retry-gate-callbacks").await;

    // A run whose only step is a condition step performs that step and succeeds.
    let succeeded = emulator
        .given_run("gatesucceeds", &role, json!([gate("Check", json!([]))]))
        .await;
    poll_until_status(&emulator, "succeeded-fixture", &succeeded, "Succeeded").await;

    // A run holding a step nothing here performs ends Failed.
    let failed = emulator
        .given_run("gatefails", &role, json!([unperformable_step("Train")]))
        .await;
    poll_until_status(&emulator, "failed-fixture", &failed, "Failed").await;

    // A callback step holds its run open until its token is reported back, so this run is
    // Executing for as long as the case needs it to be — no span is waited on.
    let executing = emulator
        .given_run(
            "gateexecutes",
            &role,
            json!([callback_step("HandOver", &queue_url, json!({}))]),
        )
        .await;

    // Asking that run to stop moves it to Stopping, where it stays while its step waits.
    let stopping = emulator
        .given_run(
            "gatestops",
            &role,
            json!([callback_step("HandOver", &queue_url, json!({}))]),
        )
        .await;
    emulator
        .sagemaker_ok(
            "StopPipelineExecution",
            &json!({
                "PipelineExecutionArn": stopping,
                "ClientRequestToken": token("stop-gatestops"),
            }),
        )
        .await;

    // Rows differ along the ACTION refused, the status the run is in (terminal, transient and
    // the non-terminal one a run starts in) and so the status set the refusal lists.
    let rows: Vec<(&str, &str, &String, &str, &str, &str)> = vec![
        (
            "stop-a-succeeded-run",
            "StopPipelineExecution",
            &succeeded,
            "Succeeded",
            STOPPABLE,
            "stopped",
        ),
        (
            "stop-a-failed-run",
            "StopPipelineExecution",
            &failed,
            "Failed",
            STOPPABLE,
            "stopped",
        ),
        (
            "retry-a-succeeded-run",
            "RetryPipelineExecution",
            &succeeded,
            "Succeeded",
            RETRYABLE,
            "retried",
        ),
        (
            "retry-an-executing-run",
            "RetryPipelineExecution",
            &executing,
            "Executing",
            RETRYABLE,
            "retried",
        ),
        (
            "retry-a-stopping-run",
            "RetryPipelineExecution",
            &stopping,
            "Stopping",
            RETRYABLE,
            "retried",
        ),
    ];

    for (case, operation, execution_arn, status, admitted, action) in rows {
        let (code, answered) = emulator
            .sagemaker(
                operation,
                &json!({
                    "PipelineExecutionArn": execution_arn,
                    "ClientRequestToken": token(case),
                }),
            )
            .await;
        assert_eq!(
            (code, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {code} with {answered}"
        );
        assert_eq!(
            message(&answered),
            format!(
                "Pipeline execution with ARN {execution_arn} status '{status}'. Only \
                 pipelines with {admitted} status can be {action}."
            ),
            "case {case:?}: the refusal states the run, its status and the statuses the \
             action acts on, got {answered}"
        );
        // The refusal changes nothing: the run is in the status it was in.
        let reported = emulator
            .sagemaker_ok(
                "DescribePipelineExecution",
                &json!({ "PipelineExecutionArn": execution_arn }),
            )
            .await;
        assert_eq!(
            str_field(&reported, "PipelineExecutionStatus"),
            status,
            "case {case:?}: a refused action leaves the run where it was, got {reported}"
        );
    }

    // An execution nothing holds is the modelled not-found rather than a status refusal,
    // whichever of the two actions names it.
    let absent = format!(
        "arn:aws:sagemaker:us-east-1:{ACCOUNT}:pipeline/gatefails/execution/0123456789abcdef"
    );
    for operation in ["RetryPipelineExecution", "StopPipelineExecution"] {
        let (code, answered) = emulator
            .sagemaker(
                operation,
                &json!({
                    "PipelineExecutionArn": absent,
                    "ClientRequestToken": token(operation),
                }),
            )
            .await;
        assert_eq!(
            (code, error_code(&answered).as_str()),
            (400, "ResourceNotFound"),
            "case {operation:?}: an execution nothing holds is refused as not found, got \
             {code} with {answered}"
        );
    }
}

/// RULE: a retry of a run in one of the statuses it acts on is ACCEPTED, answers that run's
/// own ARN and re-runs the work the run did not finish — a step that already succeeded keeps
/// the run that performed it, and a step that did not is performed again, as a later step run
/// starting after the previous attempt ended and counting one attempt more. A retry presenting
/// the token of the call that already re-ran the run completes no more than once; a new token
/// re-runs it again.
#[tokio::test]
async fn a_retry_re_runs_the_work_the_run_did_not_finish() {
    let emulator = Emulator::new();
    let role = given_role(&emulator, "retryreruns").await;

    // The run performs a condition step (which succeeds) and then the fail step of the branch
    // it hands control to (which fails, with the message the run's own parameter resolves
    // to), so it ends Failed with one succeeded and one failed step behind it.
    let marker = "the-branch-this-run-took";
    let execution_arn = given_run_declaring(
        &emulator,
        "retryrerun",
        &role,
        json!([{ "Name": "Marker", "Type": "String", "DefaultValue": "unset" }]),
        json!([gate("Check", json!([fail_step("StopHere", "Marker")]))]),
        json!([{ "Name": "Marker", "Value": marker }]),
    )
    .await;

    let failed = poll_until_status(&emulator, "first-attempt", &execution_arn, "Failed").await;
    let first = emulator.steps(&execution_arn).await;
    let first_gate = step_named("first-attempt", &first, "Check");
    let first_fail = step_named("first-attempt", &first, "StopHere");
    assert_eq!(
        (
            str_field(&first_gate, "StepStatus"),
            str_field(&first_fail, "StepStatus"),
        ),
        ("Succeeded".to_string(), "Failed".to_string()),
        "case \"first-attempt\": the condition step succeeds and the fail step of the taken \
         branch fails, got {first:?}"
    );
    assert_eq!(
        fail_message("first-attempt", &first_fail),
        marker,
        "case \"first-attempt\": the fail step reports the message its parameter resolved \
         to, got {first_fail}"
    );

    // Each round retries the run once, under the token of that round: the run is re-run, and
    // the steps it did not finish are performed again.
    let mut expected_attempts = attempt_count("first-attempt", &first_fail);
    let mut previous_fail = first_fail.clone();
    let mut previous_report = failed;
    for round in 1..=2_i64 {
        let case = format!("retry-{round}");
        let request_token = token(&format!("retry-round-{round}"));
        let retried = emulator
            .sagemaker_ok(
                "RetryPipelineExecution",
                &json!({
                    "PipelineExecutionArn": execution_arn,
                    "ClientRequestToken": request_token,
                }),
            )
            .await;
        assert_eq!(
            str_field(&retried, "PipelineExecutionArn"),
            execution_arn,
            "case {case:?}: the retry resumes the run it named, so it answers that run's \
             own ARN, got {retried}"
        );

        // A retry of the very same call completes no more than once: it answers the same ARN
        // and re-runs nothing further, which the step runs below are then asserted against.
        let replayed = emulator
            .sagemaker_ok(
                "RetryPipelineExecution",
                &json!({
                    "PipelineExecutionArn": execution_arn,
                    "ClientRequestToken": request_token,
                }),
            )
            .await;
        assert_eq!(
            replayed, retried,
            "case {case:?}: the same ClientRequestToken completes the retry no more than \
             once, got {replayed}"
        );

        let settled = poll_until_status(&emulator, &case, &execution_arn, "Failed").await;
        let steps = emulator.steps(&execution_arn).await;
        let gate_step = step_named(&case, &steps, "Check");
        let fail = step_named(&case, &steps, "StopHere");
        expected_attempts += 1;

        // The step that already succeeded is not run again: the retry resumes from the
        // failure, so that step keeps the run that performed it.
        assert_eq!(
            gate_step, first_gate,
            "case {case:?}: a step that already succeeded keeps the run that performed it, \
             got {gate_step}"
        );
        assert_eq!(
            (
                str_field(&fail, "StepStatus"),
                attempt_count(&case, &fail),
            ),
            ("Failed".to_string(), expected_attempts),
            "case {case:?}: the step the run did not finish is performed again, one attempt \
             further, got {fail}"
        );
        let started_again = instant(&case, &fail, "StartTime");
        assert!(
            started_again >= instant(&case, &previous_fail, "EndTime"),
            "case {case:?}: the later step run starts after the previous attempt ended, got \
             {fail} after {previous_fail}"
        );
        assert!(
            started_again > instant(&case, &previous_fail, "StartTime"),
            "case {case:?}: the later step run is a run of its own, not the one it replaced, \
             got {fail} after {previous_fail}"
        );
        assert_eq!(
            fail_message(&case, &fail),
            marker,
            "case {case:?}: the re-run step resolves its parameter reference again, got {fail}"
        );
        assert!(
            instant(&case, &settled, "LastModifiedTime")
                > instant(&case, &previous_report, "LastModifiedTime"),
            "case {case:?}: re-running the run moves its LastModifiedTime, got {settled}"
        );
        assert_eq!(
            str_field(&settled, "FailureReason"),
            str_field(&previous_report, "FailureReason"),
            "case {case:?}: the re-run ends with the reason its failed step gives it, got \
             {settled}"
        );

        previous_fail = fail;
        previous_report = settled;
    }
}
