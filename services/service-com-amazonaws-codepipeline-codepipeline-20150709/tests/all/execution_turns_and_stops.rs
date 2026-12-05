// SPDX-License-Identifier: CC0-1.0

//! Whose turn it is to run a pipeline, and what a stop does to a run that is waiting for
//! it — end to end over the wire this service speaks (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: CodePipeline_20150709.<Operation>`).
//!
//! Two rules, each asserted over a SET of inputs rather than one recorded case:
//!
//! * **a stop settles at `Stopped` as soon as the execution has no action execution in
//!   flight, wherever the execution had got to** — `PipelineExecution$status` documents
//!   `Stopping` as the status of an execution that is "either completing or abandoning
//!   in-progress actions" and `Stopped` as the one it reaches, so a run that is waiting
//!   its turn at a stage boundary has nothing left to complete and settles at the first
//!   step after the request. A further stop addressed at an execution that is no longer in
//!   progress is refused HTTP 400 `PipelineExecutionNotStoppableException`, whose message
//!   is the one statement AWS makes for both reasons a stop cannot be served, with the
//!   `pipelineExecutionId` and `pipelineName` taken from the request;
//! * **of the executions waiting at one stage boundary, the newest is the one that
//!   continues through the pipeline** (`PipelineExecution$status`, `Superseded`: "while
//!   this pipeline execution was waiting for the next stage to be completed, a newer
//!   pipeline execution advanced and continued through the pipeline instead"), so one run
//!   drives a stage's `runOrder` groups one after another — a later group's action becomes
//!   `InProgress` only once every action of the group before it has been answered — and
//!   `ListActionExecutions` reports exactly one record per action execution of that run,
//!   ordered by `startTime` rather than by `actionName`.
//!
//! The harness is the execution plane's own (`tests/all/execution_engine.rs`), so every
//! assertion here goes through the router, over the wire each service speaks.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::execution_engine::{
    artifact_bucket, creation_run, declaration, deploy_stage, latest_execution, source_stage,
    status_of, wait_for_terminal, Emulator, WAIT,
};

/// The bucket the source object of these pipelines lives in.
const SOURCE_BUCKET: &str = "turns-and-stops-source";

/// That object's key.
const SOURCE_KEY: &str = "source.zip";

/// The bytes it carries.
const PAYLOAD: &[u8] = b"the bytes of a sequenced run";

/// The artifact the source action produces.
const ARTIFACT: &str = "SourceArtifact";

/// The stage the manual approvals wait in.
const GATE_STAGE: &str = "Gate";

/// How long a wait re-reads the operation it polls.
const POLL: Duration = Duration::from_millis(25);

/// One manual-approval action: it holds its stage until `PutApprovalResult` answers the
/// token it publishes, so an execution parked at one keeps the stage for as long as the
/// test needs it.
fn approval_action(name: &str, run_order: i64) -> Value {
    json!({
        "name": name,
        "actionTypeId": {
            "category": "Approval", "owner": "AWS", "provider": "Manual", "version": "1",
        },
        "runOrder": run_order,
    })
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

/// The message `PipelineExecutionNotStoppableException` carries for a stop that cannot be
/// served: fixed text with the two values the REQUEST gave.
fn not_stoppable_message(execution: &str, pipeline: &str) -> String {
    format!(
        "The pipeline execution with ID '{execution}' in '{pipeline}' can't be stopped now. \
         Either it does not exist in the pipeline, or the pipeline execution has no action \
         executions in progress."
    )
}

/// Stop `execution`, answering the status, the error code and the message of the answer
/// (the code and the message empty for an accepted stop).
async fn stop(
    emulator: &Emulator,
    pipeline: &str,
    execution: &str,
    abandon: bool,
    reason: &str,
) -> (u16, String, String) {
    let (status, body) = emulator
        .cp(
            "StopPipelineExecution",
            &json!({
                "pipelineName": pipeline,
                "pipelineExecutionId": execution,
                "abandon": abandon,
                "reason": reason,
            }),
        )
        .await;
    let code = body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string();
    let message = body["message"].as_str().unwrap_or_default().to_string();
    (status, code, message)
}

/// Every action-execution record of `execution`, in the order the listing reports them.
async fn records(emulator: &Emulator, pipeline: &str, execution: &str) -> Vec<Value> {
    let page = emulator
        .ok(
            "ListActionExecutions",
            &json!({"pipelineName": pipeline, "filter": {"pipelineExecutionId": execution}}),
        )
        .await;
    page["actionExecutionDetails"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("a listing reports actionExecutionDetails, got {page}"))
}

/// Poll `GetPipelineState` until `action` is `InProgress` and publishes an approval token,
/// and answer that token.
///
/// The wait is for the CONDITION, with a generous deadline: reaching an action is a step
/// the clock owes, so what the test waits for is the state and never a span of time.
async fn published_token(emulator: &Emulator, pipeline: &str, action: &str, case: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let reported = latest_execution(emulator, pipeline, action).await;
        if reported["status"] == json!("InProgress") {
            if let Some(token) = reported["token"].as_str() {
                return token.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {action} never became InProgress with an approval token, \
             last {reported}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Where the execution a stop is addressed at had got to when the stop arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// At the boundary of the pipeline's first stage: the step that takes it in has not
    /// fallen due, so nothing of it has run.
    FirstBoundary,
    /// Waiting its turn behind the run that holds the approval stage, in `QUEUED` mode,
    /// after running the source stage itself.
    BehindAnotherRun,
    /// Held out of the approval stage by a disabled inbound transition.
    BehindADisabledTransition,
}

/// RULE: a stop settles the execution at `Stopped` as soon as it has no action execution
/// in flight — wherever it had got to, and whichever way the stop was asked for — and a
/// stop that follows it is refused `PipelineExecutionNotStoppableException` with AWS's
/// fixed statement, because the execution is no longer in progress.
///
/// The rows differ along what the rule generalises over: where the execution was when the
/// stop arrived, the `executionMode` it runs in, and whether the stop asked to abandon the
/// in-progress actions or to let them finish.
#[tokio::test]
async fn a_stop_settles_an_execution_with_nothing_in_flight_and_the_next_stop_is_refused() {
    // (case, where the execution under test was, whether the stop abandons)
    let rows: Vec<(&str, At, bool)> = vec![
        (
            "at the first stage's boundary, letting in-progress actions finish",
            At::FirstBoundary,
            false,
        ),
        (
            "at the first stage's boundary, abandoning them",
            At::FirstBoundary,
            true,
        ),
        (
            "waiting its turn behind another run, letting them finish",
            At::BehindAnotherRun,
            false,
        ),
        (
            "waiting its turn behind another run, abandoning them",
            At::BehindAnotherRun,
            true,
        ),
        (
            "held out by a disabled inbound transition, letting them finish",
            At::BehindADisabledTransition,
            false,
        ),
    ];

    for (index, (case, at, abandon)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let pipeline = format!("stop-turn-{index}");
        emulator.bucket(&artifact_bucket(&pipeline)).await;
        emulator.bucket(SOURCE_BUCKET).await;
        emulator.bucket("turns-and-stops-deploy").await;
        emulator.put_object(SOURCE_BUCKET, SOURCE_KEY, PAYLOAD).await;
        // `QUEUED` keeps every waiting run, so an execution can be left waiting its turn
        // behind the one that holds the approval stage; the other rows run in the
        // documented default mode.
        let mode = match at {
            At::BehindAnotherRun => Some("QUEUED"),
            _ => None,
        };
        emulator
            .ok(
                "CreatePipeline",
                &declaration(
                    &pipeline,
                    json!([
                        source_stage(SOURCE_BUCKET, SOURCE_KEY, ARTIFACT),
                        {"name": GATE_STAGE, "actions": [approval_action("Approve", 1)]},
                        deploy_stage(
                            "Deploy",
                            ARTIFACT,
                            "turns-and-stops-deploy",
                            &format!("{pipeline}.zip"),
                            false,
                        ),
                    ]),
                    mode,
                ),
            )
            .await;
        if at == At::BehindADisabledTransition {
            emulator
                .ok(
                    "DisableStageTransition",
                    &json!({
                        "pipelineName": pipeline,
                        "stageName": GATE_STAGE,
                        "transitionType": "Inbound",
                        "reason": "holding the boundary for this row",
                    }),
                )
                .await;
        }

        // The run the creation started, and then the execution this row stops.
        let created = creation_run(&emulator, &pipeline).await;
        let execution = match at {
            // The start catches the creation's run at the first boundary, so it is the
            // start's own run that is still there to be stopped.
            At::FirstBoundary => start(&emulator, &pipeline).await,
            At::BehindADisabledTransition => {
                // The creation's run is held out of the approval stage once it has run
                // the source stage; the start supersedes it, so the run held at the
                // disabled boundary is the start's.
                let started = start(&emulator, &pipeline).await;
                let deadline = Instant::now() + WAIT;
                loop {
                    let reported = records(&emulator, &pipeline, &started).await;
                    let past_source = reported.iter().any(|detail| {
                        detail["stageName"] == json!("Source")
                            && detail["status"] == json!("Succeeded")
                    });
                    if past_source {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "case {case:?}: the run never got past the source stage, got \
                         {reported:?}"
                    );
                    tokio::time::sleep(POLL).await;
                }
                started
            }
            At::BehindAnotherRun => {
                // The creation's run parks at the approval and keeps the stage; in
                // `QUEUED` mode the start below waits its turn behind it.
                published_token(&emulator, &pipeline, "Approve", case).await;
                start(&emulator, &pipeline).await
            }
        };
        assert_ne!(
            execution, created,
            "case {case:?}: the start mints an execution of its own"
        );

        let (status, code, message) =
            stop(&emulator, &pipeline, &execution, abandon, "the first stop").await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (200, "", ""),
            "case {case:?}: the first stop is accepted"
        );

        // The SECOND stop follows with no intervening read: by then the execution has
        // nothing left to complete, so it is no longer in progress and the refusal is the
        // not-stoppable one — not the Stopping-state refusal.
        let (status, code, message) =
            stop(&emulator, &pipeline, &execution, abandon, "the second stop").await;
        assert_eq!(
            (status, code.as_str()),
            (400, "PipelineExecutionNotStoppableException"),
            "case {case:?}: an execution that is no longer in progress is not stoppable, \
             got {message:?}"
        );
        assert_eq!(
            message,
            not_stoppable_message(&execution, &pipeline),
            "case {case:?}: the refusal carries AWS's statement with the request's values"
        );

        // And the execution really is `Stopped`, whichever way the stop was asked for.
        let settled = wait_for_terminal(&emulator, &pipeline, &execution).await;
        assert_eq!(
            settled["pipelineExecution"]["status"],
            json!("Stopped"),
            "case {case:?}: a stopped execution settles at Stopped, got {settled}"
        );
        assert_eq!(
            settled["pipelineExecution"]["statusSummary"],
            json!("the first stop"),
            "case {case:?}: the refused stop recorded nothing, got {settled}"
        );
        // Nothing it had left to do was performed: the delivery of its last stage is not
        // there.
        let (delivered, _) = emulator
            .get_object("turns-and-stops-deploy", &format!("{pipeline}.zip"))
            .await;
        assert_eq!(
            delivered, 404,
            "case {case:?}: a stopped execution delivers nothing"
        );
    }
}

/// One stage's declared approvals: the `runOrder` groups, lowest first, each with the
/// names of the actions declared in it.
type Groups = Vec<(i64, Vec<&'static str>)>;

/// RULE: the newest run waiting at a boundary is the one that continues through the
/// pipeline, and it drives a stage's `runOrder` groups one after another — an action of a
/// later group becomes `InProgress` only once every action of the group before it has been
/// answered — so `ListActionExecutions` reports one record per action execution of that
/// run, ordered by `startTime` and not by `actionName`.
///
/// The rows differ along what the rule generalises over: how many `runOrder` groups the
/// stage declares, how many actions share a group, which values the orders take, and
/// whether the alphabetical order of the names contradicts the declared order (it always
/// does, so an ordering by name could not pass).
#[tokio::test]
async fn one_run_sequences_a_stages_run_order_groups_and_every_action_is_reported() {
    let rows: Vec<(&str, Groups)> = vec![
        (
            "two groups, named against the order",
            vec![(1, vec!["ZebraApprove"]), (2, vec!["AlphaApprove"])],
        ),
        (
            "three groups, named against the order",
            vec![
                (1, vec!["ZuluApprove"]),
                (2, vec!["MikeApprove"]),
                (3, vec!["AlphaApprove"]),
            ],
        ),
        (
            // Orders need not be contiguous nor start at 1, and a group may hold more
            // than one action.
            "a shared group, then a later one",
            vec![
                (7, vec!["YankeeApprove", "ZuluApprove"]),
                (9, vec!["AlphaApprove"]),
            ],
        ),
    ];

    for (index, (case, groups)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let pipeline = format!("sequenced-{index}");
        emulator.bucket(&artifact_bucket(&pipeline)).await;
        emulator.bucket(SOURCE_BUCKET).await;
        emulator.put_object(SOURCE_BUCKET, SOURCE_KEY, PAYLOAD).await;
        // The approvals are declared with the HIGHEST run order first, so neither the
        // declaration order nor the alphabetical order of the names agrees with the order
        // they must run in.
        let declared: Vec<Value> = groups
            .iter()
            .rev()
            .flat_map(|(order, names)| {
                names
                    .iter()
                    .map(move |name| approval_action(name, *order))
                    .collect::<Vec<Value>>()
            })
            .collect();
        emulator
            .ok(
                "CreatePipeline",
                &declaration(
                    &pipeline,
                    json!([
                        source_stage(SOURCE_BUCKET, SOURCE_KEY, ARTIFACT),
                        {"name": GATE_STAGE, "actions": declared},
                    ]),
                    None,
                ),
            )
            .await;

        // The start catches the creation's run at the first stage's boundary, so the
        // newest of the two is the one that runs the pipeline and the older one is
        // reported `Superseded`.
        let created = creation_run(&emulator, &pipeline).await;
        let execution = start(&emulator, &pipeline).await;
        let older = wait_for_terminal(&emulator, &pipeline, &created).await;
        assert_eq!(
            older["pipelineExecution"]["status"],
            json!("Superseded"),
            "case {case:?}: the older run waiting at the boundary is superseded, got {older}"
        );

        // Each group in turn: its actions are reached together, and no action of a LATER
        // group has run at all until this one has been answered.
        for (position, (order, names)) in groups.iter().enumerate() {
            let mut tokens: Vec<(&str, String)> = Vec::new();
            for name in names {
                tokens.push((name, published_token(&emulator, &pipeline, name, case).await));
            }
            let reported = records(&emulator, &pipeline, &execution).await;
            for (later_order, later_names) in &groups[position + 1..] {
                for later in later_names {
                    let seen = reported
                        .iter()
                        .find(|detail| detail["actionName"] == json!(*later));
                    assert!(
                        seen.is_none(),
                        "case {case:?}: run order {later_order}'s {later} must not have \
                         started while run order {order} is still waiting, got {seen:?}"
                    );
                }
            }
            for (name, token) in tokens {
                emulator
                    .ok(
                        "PutApprovalResult",
                        &json!({
                            "pipelineName": pipeline,
                            "stageName": GATE_STAGE,
                            "actionName": name,
                            "result": {"summary": format!("{name} approved"), "status": "Approved"},
                            "token": token,
                        }),
                    )
                    .await;
            }
        }

        let settled = wait_for_terminal(&emulator, &pipeline, &execution).await;
        assert_eq!(
            settled["pipelineExecution"]["status"],
            json!("Succeeded"),
            "case {case:?}: every group was answered, so the run completes, got {settled}"
        );
        assert_eq!(
            status_of(&emulator, &pipeline, &created).await,
            "Superseded",
            "case {case:?}: the superseded run keeps the status it reached"
        );

        // One record per action execution of this run: the source action and every
        // approval, each settled.
        let reported = records(&emulator, &pipeline, &execution).await;
        let declared_count: usize = groups.iter().map(|(_, names)| names.len()).sum();
        let statuses: BTreeMap<String, String> = reported
            .iter()
            .map(|detail| {
                (
                    detail["actionName"].as_str().unwrap_or_default().to_string(),
                    detail["status"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            reported.len(),
            declared_count + 1,
            "case {case:?}: one record per action execution of the run, got {statuses:?}"
        );
        assert_eq!(
            statuses.len(),
            reported.len(),
            "case {case:?}: no action is reported twice, got {statuses:?}"
        );
        for (name, status) in &statuses {
            assert_eq!(
                status, "Succeeded",
                "case {case:?}: {name} must report its outcome, got {statuses:?}"
            );
        }

        // The order is CHRONOLOGICAL (newest first), so each record's startTime is at or
        // after the next one's — and the group an action belongs to decides where it sits,
        // not its name.
        let starts: Vec<(String, f64)> = reported
            .iter()
            .map(|detail| {
                (
                    detail["actionName"].as_str().unwrap_or_default().to_string(),
                    detail["startTime"].as_f64().unwrap_or_else(|| {
                        panic!("case {case:?}: an action execution reports when it started, \
                                got {detail}")
                    }),
                )
            })
            .collect();
        for pair in starts.windows(2) {
            assert!(
                pair[0].1 >= pair[1].1,
                "case {case:?}: the listing is ordered by startTime, but {} ({}) is \
                 reported before {} ({})",
                pair[0].0,
                pair[0].1,
                pair[1].0,
                pair[1].1
            );
        }
        let names: Vec<String> = starts.iter().map(|(name, _)| name.clone()).collect();
        let mut alphabetical = names.clone();
        alphabetical.sort();
        assert_ne!(
            names, alphabetical,
            "case {case:?}: the order must be chronological and not alphabetical"
        );
        let mut reverse_alphabetical = alphabetical.clone();
        reverse_alphabetical.reverse();
        assert_ne!(
            names, reverse_alphabetical,
            "case {case:?}: the order must be chronological and not reverse alphabetical"
        );

        // Each group ran after the one before it: the last action of a group starts after
        // every action of the group before it.
        let started_at = |name: &str| -> f64 {
            starts
                .iter()
                .find(|(reported, _)| reported == name)
                .map(|(_, start)| *start)
                .unwrap_or_else(|| panic!("case {case:?}: {name} has no record, got {starts:?}"))
        };
        for pair in groups.windows(2) {
            let (earlier_order, earlier) = &pair[0];
            let (later_order, later) = &pair[1];
            let finished = earlier
                .iter()
                .map(|name| started_at(name))
                .fold(f64::MIN, f64::max);
            for name in later {
                assert!(
                    started_at(name) > finished,
                    "case {case:?}: run order {later_order}'s {name} must start after run \
                     order {earlier_order} did, got {} against {finished}",
                    started_at(name)
                );
            }
        }
    }
}
