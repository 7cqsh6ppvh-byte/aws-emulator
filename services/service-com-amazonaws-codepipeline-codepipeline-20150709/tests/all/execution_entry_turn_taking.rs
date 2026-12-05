// SPDX-License-Identifier: CC0-1.0

//! Whose TURN it is to enter a stage, and what the service reports about a run whose turn
//! never came — end to end over the wire this service speaks (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: CodePipeline_20150709.<Operation>`).
//!
//! Two rules, both about a pipeline that has more than one run in flight:
//!
//! * **of the executions WAITING at one stage boundary, the newest is the one that
//!   continues through the pipeline** — `PipelineExecution$status` documents `Superseded`
//!   as "while this pipeline execution was waiting for the next stage to be completed, a
//!   newer pipeline execution advanced and continued through the pipeline instead" — and
//!   an execution waits at a boundary whenever it has not entered the stage beyond it,
//!   whatever keeps it out: another execution holds that stage, the stage's inbound
//!   transition is disabled, or the clock-owed step that takes it in has not fallen due.
//!   A run that has ENTERED a stage waits for nothing and is never superseded, and
//!   `PipelineDeclaration$executionMode` `QUEUED` supersedes nothing at all;
//! * **an execution that has reached a terminal `PipelineExecutionStatus` reports no
//!   action of its own as `InProgress`**: `ActionExecution$status` is "the status of the
//!   action, or for a completed action, the last status of the action", and the last
//!   status of a run nobody will ever report an outcome for is `Abandoned`
//!   (`ActionExecutionStatus` = `InProgress` | `Abandoned` | `Succeeded` | `Failed`),
//!   whether the execution was superseded or stopped.
//!
//! The rows span what those rules generalise over: what holds the boundary (the step that
//! has not fallen due, another execution, a disabled transition), the execution mode, and
//! how a run ended (superseded, stopped, still in flight, ran its action).
//!
//! The harness comes from `tests/all/execution_engine.rs`, so these pipelines run their
//! real actions through the emulated S3 service and every assertion goes through the
//! router.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::execution_engine::{
    artifact_bucket, creation_run, declaration, deploy_stage, latest_execution, source_stage,
    status_of, Emulator, WAIT,
};

/// The bucket the source object lives in.
const SOURCE_BUCKET: &str = "turn-taking-source";

/// The source object's key.
const SOURCE_KEY: &str = "source.zip";

/// The bucket a deploy action delivers into.
const DEPLOY_BUCKET: &str = "turn-taking-deploys";

/// The artifact a source action produces.
const ARTIFACT: &str = "SourceArtifact";

/// The bytes the source object carries.
const PAYLOAD: &[u8] = b"the turn-taking bytes";

/// How long a wait re-reads the operation it polls.
const POLL: Duration = Duration::from_millis(25);

/// The `PipelineExecutionStatus` values an execution never leaves.
const TERMINAL: [&str; 4] = ["Succeeded", "Failed", "Stopped", "Superseded"];

/// Poll `GetPipelineExecution` until `execution` reports `expected`.
///
/// The wait is for the CONDITION, with a generous deadline: a run waiting its turn moves
/// when the run ahead of it is done, and every step of either is one the clock owes.
async fn wait_for_status(
    emulator: &Emulator,
    pipeline: &str,
    execution: &str,
    expected: &str,
    case: &str,
) {
    let deadline = Instant::now() + WAIT;
    let mut last = String::new();
    while Instant::now() < deadline {
        last = status_of(emulator, pipeline, execution).await;
        if last == expected {
            return;
        }
        // A run that settled at some OTHER terminal status will never reach the expected
        // one, so the case is reported at once rather than at the deadline.
        if TERMINAL.contains(&last.as_str()) {
            break;
        }
        tokio::time::sleep(POLL).await;
    }
    panic!("case {case:?}: expected {execution} to report {expected}, got {last:?}");
}

/// Start an execution of `pipeline` and answer the id the start minted.
async fn start(emulator: &Emulator, pipeline: &str) -> String {
    let started = emulator
        .ok("StartPipelineExecution", &json!({"name": pipeline}))
        .await;
    started["pipelineExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("starting {pipeline} must report an execution id: {started}"))
        .to_string()
}

/// Poll `GetPipelineState` until `action` is `InProgress`.
///
/// The run that has started an action has ENTERED that action's stage and HOLDS it, which
/// is the boundary the runs started after it wait at. Entering is a step the clock owes,
/// so the wait is for that CONDITION with a generous deadline rather than for a span.
async fn wait_until_holding(emulator: &Emulator, pipeline: &str, action: &str, case: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let reported = latest_execution(emulator, pipeline, action).await;
        if reported["status"] == json!("InProgress") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {action} never started, so no run holds its stage; last \
             {reported}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// A first stage whose action is a `Custom`-owned source action: CodePipeline does not
/// perform it, so the execution that enters that stage HOLDS it until a job worker reports
/// a result — which is what makes the stage a boundary the runs behind it are held at.
fn custom_source_stage(provider: &str) -> Value {
    json!({
        "name": "Source",
        "actions": [{
            "name": "Src",
            "actionTypeId": {
                "category": "Source",
                "owner": "Custom",
                "provider": provider,
                "version": "1",
            },
            "outputArtifacts": [{"name": ARTIFACT}],
        }],
    })
}

/// Register the custom source action type `provider`.
async fn register_custom_source(emulator: &Emulator, provider: &str) {
    emulator
        .ok(
            "CreateCustomActionType",
            &json!({
                "category": "Source",
                "provider": provider,
                "version": "1",
                "inputArtifactDetails": {"minimumCount": 0, "maximumCount": 0},
                "outputArtifactDetails": {"minimumCount": 1, "maximumCount": 1},
            }),
        )
        .await;
}

/// What holds the boundary the runs of one row wait at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Nothing but the clock: the step that takes a run into the stage has not fallen due,
    /// so every run of the row is still waiting at that boundary.
    Nothing,
    /// Another execution holds the stage, because its action waits for a job worker.
    AnotherRun,
    /// The stage's inbound transition is disabled.
    DisabledTransition,
}

/// RULE: of the runs WAITING at one stage boundary, the newest is the one that continues
/// through the pipeline and every older one there is superseded — so the run that has
/// ENTERED a stage keeps it, and `QUEUED` supersedes nothing.
///
/// The rows differ along what holds the boundary and along the execution mode; each row
/// states the status every run of its pipeline settles at.
#[tokio::test]
async fn the_newest_run_waiting_at_a_boundary_is_the_one_that_continues() {
    // (case, what holds the boundary, the executionMode declared, the status the run the
    //  CREATION started reaches, the status the next start reaches, the status a third
    //  start reaches — `None` where the row starts only two runs)
    #[allow(clippy::type_complexity)]
    let rows: Vec<(&str, Hold, Option<&str>, &str, &str, Option<&str>)> = vec![
        (
            "both runs wait at the first stage boundary",
            Hold::Nothing,
            None,
            "Superseded",
            "Succeeded",
            None,
        ),
        (
            "another run holds the stage",
            Hold::AnotherRun,
            None,
            "InProgress",
            "Superseded",
            Some("InProgress"),
        ),
        (
            "a disabled inbound transition holds the stage",
            Hold::DisabledTransition,
            None,
            "Superseded",
            "InProgress",
            None,
        ),
        (
            "a disabled inbound transition, in QUEUED mode",
            Hold::DisabledTransition,
            Some("QUEUED"),
            "InProgress",
            "InProgress",
            None,
        ),
    ];

    for (row, (case, hold, mode, created_status, second_status, third_status)) in
        rows.into_iter().enumerate()
    {
        let emulator = Emulator::new();
        // Short, because the artifact bucket is derived from the pipeline name and an S3
        // bucket name is at most 63 characters.
        let pipeline = format!("turn-{row}");
        let provider = format!("TurnWorker{row}");
        emulator.bucket(&artifact_bucket(&pipeline)).await;
        emulator.bucket(SOURCE_BUCKET).await;
        emulator.bucket(DEPLOY_BUCKET).await;
        emulator.put_object(SOURCE_BUCKET, SOURCE_KEY, PAYLOAD).await;
        let delivered = format!("{pipeline}.zip");
        let first_stage = match hold {
            Hold::AnotherRun => {
                register_custom_source(&emulator, &provider).await;
                custom_source_stage(&provider)
            }
            _ => source_stage(SOURCE_BUCKET, SOURCE_KEY, ARTIFACT),
        };
        emulator
            .ok(
                "CreatePipeline",
                &declaration(
                    &pipeline,
                    json!([
                        first_stage,
                        deploy_stage("Deploy", ARTIFACT, DEPLOY_BUCKET, &delivered, false),
                    ]),
                    mode,
                ),
            )
            .await;
        if hold == Hold::DisabledTransition {
            emulator
                .ok(
                    "DisableStageTransition",
                    &json!({
                        "pipelineName": pipeline,
                        "stageName": "Deploy",
                        "transitionType": "Inbound",
                        "reason": "holding the boundary for this row",
                    }),
                )
                .await;
        }

        // Creating a pipeline runs it once; the starts below reach the same pipeline.
        let created = creation_run(&emulator, &pipeline).await;
        // A row whose boundary is held by ANOTHER RUN needs that run to have entered the
        // stage first: a run still at the boundary is itself one a later start catches up
        // with.
        if hold == Hold::AnotherRun {
            wait_until_holding(&emulator, &pipeline, "Src", case).await;
        }
        let second = start(&emulator, &pipeline).await;
        let third = match third_status {
            Some(_) => Some(start(&emulator, &pipeline).await),
            None => None,
        };

        wait_for_status(&emulator, &pipeline, &second, second_status, case).await;
        wait_for_status(&emulator, &pipeline, &created, created_status, case).await;
        if let (Some(third), Some(expected)) = (third.as_deref(), third_status) {
            wait_for_status(&emulator, &pipeline, third, expected, case).await;
        }

        // A run superseded at a boundary says why; one that is still in flight, or that
        // ran, says nothing of the kind.
        for (execution, status) in [(&created, created_status), (&second, second_status)] {
            let answer = emulator
                .ok(
                    "GetPipelineExecution",
                    &json!({"pipelineName": pipeline, "pipelineExecutionId": execution}),
                )
                .await;
            let summary = answer["pipelineExecution"]["statusSummary"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert_eq!(
                summary.contains("superseded"),
                status == "Superseded",
                "case {case:?}: {execution} reports {status}, so its statusSummary must \
                 say whether it was superseded, got {summary:?}"
            );
        }

        // Releasing the boundary lets the run holding the turn through: what the deploy
        // bucket holds is delivered by a run that was NOT superseded.
        if hold == Hold::DisabledTransition {
            emulator
                .ok(
                    "EnableStageTransition",
                    &json!({
                        "pipelineName": pipeline,
                        "stageName": "Deploy",
                        "transitionType": "Inbound",
                    }),
                )
                .await;
            wait_for_status(&emulator, &pipeline, &second, "Succeeded", case).await;
            let (status, bytes) = emulator.get_object(DEPLOY_BUCKET, &delivered).await;
            assert_eq!(
                (status, bytes.as_slice()),
                (200, PAYLOAD),
                "case {case:?}: the run that kept its turn delivers once the boundary is \
                 released"
            );
        }
    }
}

/// The action executions `ListActionExecutions` reports for one execution, by action
/// name.
async fn action_statuses(emulator: &Emulator, pipeline: &str, execution: &str) -> Vec<(String, String)> {
    let page = emulator
        .ok(
            "ListActionExecutions",
            &json!({"pipelineName": pipeline, "filter": {"pipelineExecutionId": execution}}),
        )
        .await;
    page["actionExecutionDetails"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|detail| {
            (
                detail["actionName"].as_str().unwrap_or_default().to_string(),
                detail["status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// RULE: a run that has reached a terminal status reports no action of its own as
/// `InProgress` — the action of a run that was given up is `Abandoned` — while a run still
/// in flight reports the action it is about to perform as `InProgress` and one that
/// performed it reports its outcome.
///
/// The cases span how a run ended: superseded at a boundary, stopped there, still waiting
/// there, and holding the stage with its action really running.
#[tokio::test]
async fn a_terminal_run_reports_no_action_of_its_own_as_in_progress() {
    let emulator = Emulator::new();
    let pipeline = "turn-abandoned";
    let provider = "TurnAbandonedWorker";
    emulator.bucket(&artifact_bucket(pipeline)).await;
    emulator.bucket(DEPLOY_BUCKET).await;
    register_custom_source(&emulator, provider).await;
    emulator
        .ok(
            "CreatePipeline",
            &declaration(
                pipeline,
                json!([
                    custom_source_stage(provider),
                    deploy_stage("Deploy", ARTIFACT, DEPLOY_BUCKET, "abandoned.zip", false),
                ]),
                None,
            ),
        )
        .await;

    // The run the creation started holds the first stage once it has ENTERED it: its
    // action then waits for a job worker, so the two runs started next are held at that
    // boundary — and the newer of them supersedes the older.
    let holding = creation_run(&emulator, pipeline).await;
    wait_until_holding(&emulator, pipeline, "Src", "the run holding the stage").await;
    let superseded = start(&emulator, pipeline).await;
    let waiting = start(&emulator, pipeline).await;
    wait_for_status(&emulator, pipeline, &superseded, "Superseded", "superseded").await;

    // (case, the execution, the status its first action must report)
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "the run holding the stage, its action really running",
            &holding,
            "InProgress",
        ),
        (
            "a run superseded before its action started",
            &superseded,
            "Abandoned",
        ),
        (
            "a run still waiting its turn",
            &waiting,
            "InProgress",
        ),
    ];
    for (case, execution, expected) in rows {
        let reported = action_statuses(&emulator, pipeline, execution).await;
        assert_eq!(
            reported,
            vec![("Src".to_string(), expected.to_string())],
            "case {case:?}: unexpected action executions for {execution}"
        );
    }

    // Stopping the run that is still waiting ends it the other way: its action was never
    // performed either, so what it reports is the same.
    emulator
        .ok(
            "StopPipelineExecution",
            &json!({
                "pipelineName": pipeline,
                "pipelineExecutionId": waiting,
                "abandon": true,
                "reason": "nothing of it ran",
            }),
        )
        .await;
    wait_for_status(&emulator, pipeline, &waiting, "Stopped", "stopped").await;
    assert_eq!(
        action_statuses(&emulator, pipeline, &waiting).await,
        vec![("Src".to_string(), "Abandoned".to_string())],
        "case \"a run stopped before its action started\": unexpected action executions"
    );

    // And nothing a terminal run reports is `InProgress`, whichever way it ended.
    for (case, execution) in [
        ("a superseded run", &superseded),
        ("a stopped run", &waiting),
    ] {
        let reported = action_statuses(&emulator, pipeline, execution).await;
        assert!(
            reported.iter().all(|(_, status)| status != "InProgress"),
            "case {case:?}: a terminal execution has no action still running, got \
             {reported:?}"
        );
    }
}
