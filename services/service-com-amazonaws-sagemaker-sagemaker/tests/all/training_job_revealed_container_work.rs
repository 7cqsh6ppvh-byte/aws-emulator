// SPDX-License-Identifier: CC0-1.0

//! How much of a container's OWN stated work the clock reveals a training job over.
//!
//! RULE — a training job's work takes as long as its algorithm container works for, so the
//! stage that TRAINS is in effect for the time that container's program stated its work took
//! (`AlgorithmSpecification$ContainerEntrypoint` "takes precedence over the default train
//! processing instructions", and the program's own waits are its account of its work), up to
//! the ceiling this emulator reveals of it — which exists so a client waiting a job out, and
//! every lifecycle waiting on this one, still settles inside one budget. Past the ceiling the
//! work is still COUNTED in full: the runtime the job reports is the whole stated time.
//!
//! The rule matters beyond the stage's own name: a job that is still running is a job whose
//! capacity is still TAKEN, so what a client can observe about a resource occupied by this
//! job — a queue's capacity utilization, a quota share's unit, the next claimant waiting
//! behind it — is observable for exactly as long as this window.
//!
//! The table spans what the rule generalises over: a container stating less work than the
//! ceiling, one stating exactly it, and one stating far more.
//!
//! Every window below is weighed against the instants the JOB reports
//! (`SecondaryStatusTransitions`), never against how fast this host ran the poller, and every
//! wait is a poll for the condition rather than a sleep for a span.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::model_artifact_admission::{str_field, Emulator};
use crate::sagemaker_job_execution_over_s3::{every_s3_action_on, given_job_role, own_image};

/// The bucket every job of this suite writes its artifact to.
const BUCKET: &str = "training-job-revealed-work";

/// How long the clock keeps a job in each stage of its work, and how much of a container's
/// stated work it reveals — both out of the crate's own state rather than restated here.
const STAGE_SPAN: Duration =
    service_com_amazonaws_sagemaker_sagemaker::state::TRAINING_JOB_PHASE_SPAN;
/// See [`STAGE_SPAN`].
const REVEALED: Duration =
    service_com_amazonaws_sagemaker_sagemaker::state::MAX_REVEALED_CONTAINER_WORK;

/// How long a poll keeps looking before the suite calls the emulator broken, and how often it
/// looks. Far longer than any span this state gives a job's work, so it bounds a lifecycle
/// that never settles rather than the condition a row waits for.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
/// See [`SETTLE_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `SecondaryStatus` member of the stage that runs the container's own program
/// ("Training - Training is in progress", `DescribeTrainingJob$SecondaryStatus`).
const TRAINING_STAGE: &str = "Training";

/// The `TrainingJobStatus` members nothing leaves on its own.
const TERMINAL: [&str; 3] = ["Completed", "Failed", "Stopped"];

/// How much slack an assertion on two reported instants allows, for the fractional second a
/// timestamp carries over the wire. It is not a timing budget: the instants compared are the
/// job's own, not this host's clock.
const TIMESTAMP_SLACK: f64 = 1.0;

/// How coarsely a CLIENT of this emulator looks again while it waits: the cadence an SDK
/// waiter polls a job on.
///
/// Nothing below sleeps for it and nothing is timed against it: it is the interval the
/// revealed window has to be WIDER than for a client that polls that coarsely to read the
/// work in progress at all — the property the rule is about, and what a window of one stage's
/// span (the whole stage gone between two looks) fails.
const CLIENT_POLL_CADENCE: Duration = Duration::from_secs(5);

/// One row: how many seconds of work the container program states.
struct Row {
    case: &'static str,
    name: &'static str,
    works_for: u64,
}

/// The rows: a container stating less work than the clock reveals, one stating exactly it,
/// and one stating far more.
fn rows() -> Vec<Row> {
    let revealed = REVEALED.as_secs();
    vec![
        Row {
            case: "a container stating less work than the clock reveals",
            name: "revealedunder",
            works_for: revealed.saturating_sub(1).max(1),
        },
        Row {
            case: "a container stating exactly the work the clock reveals",
            name: "revealedexact",
            works_for: revealed.max(1),
        },
        Row {
            case: "a container stating far more work than the clock reveals",
            name: "revealedover",
            works_for: revealed.saturating_mul(100).max(1_800),
        },
    ]
}

/// A `CreateTrainingJob` body for `row`: no channel to bring down, so the stage that TRAINS
/// is the only one whose window the row's program decides.
fn training_body(row: &Row, role: &str) -> Value {
    json!({
        "TrainingJobName": row.name,
        "AlgorithmSpecification": {
            "TrainingImage": own_image(),
            "TrainingInputMode": "File",
            "ContainerEntrypoint": ["/bin/sh", "-c"],
            "ContainerArguments": [format!("sleep {}", row.works_for)],
        },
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
    })
}

/// The `(status, start, end)` entries a read reports, in the order it reports them.
fn history(read: &Value, case: &str) -> Vec<(String, f64, Option<f64>)> {
    read.get("SecondaryStatusTransitions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected SecondaryStatusTransitions in {read}"))
        .iter()
        .map(|entry| {
            let start = entry
                .get("StartTime")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("case {case:?}: expected a StartTime in {entry}"));
            (
                str_field(entry, "Status"),
                start,
                entry.get("EndTime").and_then(Value::as_f64),
            )
        })
        .collect()
}

/// RULE: the stage that runs the container is in effect for the work its program stated, up
/// to the ceiling the clock reveals — and the runtime the job reports counts the whole of
/// that stated work either way.
#[tokio::test(flavor = "multi_thread")]
async fn the_clock_reveals_a_containers_stated_work_up_to_its_ceiling() {
    // The window a long statement is revealed over is what a client READS the work in
    // progress through, so it has to outlast both one stage of the walk and a coarse
    // client's own look. Asserted on the constants themselves, so a ceiling narrowed back
    // under a client's cadence fails here and not only as a race in the suites that watch
    // what a running job occupies.
    assert!(
        REVEALED > STAGE_SPAN,
        "case \"the revealed window\": a container's stated work must be revealed over more \
         than the one stage span {STAGE_SPAN:?} every stage already gets, got {REVEALED:?}"
    );
    assert!(
        REVEALED > CLIENT_POLL_CADENCE,
        "case \"the revealed window\": a client looking again every {CLIENT_POLL_CADENCE:?} \
         must find the work in progress, so the window must outlast that, got {REVEALED:?}"
    );

    let emulator = Emulator::new();
    let role = given_job_role(&emulator, &every_s3_action_on(BUCKET)).await;
    emulator.given_bucket(BUCKET).await;

    let rows = rows();
    // Every job is accepted before anything is polled, so one poll loop settles all of them.
    for row in &rows {
        emulator
            .sagemaker_ok(row.case, "CreateTrainingJob", &training_body(row, &role))
            .await;
    }

    for row in &rows {
        let case = row.case;
        let deadline = Instant::now() + SETTLE_DEADLINE;
        let settled = loop {
            let read = emulator
                .sagemaker_ok(
                    case,
                    "DescribeTrainingJob",
                    &json!({ "TrainingJobName": row.name }),
                )
                .await;
            if TERMINAL.contains(&str_field(&read, "TrainingJobStatus").as_str()) {
                break read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the job must reach a terminal status, last read {read}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        assert_eq!(
            str_field(&settled, "TrainingJobStatus"),
            "Completed",
            "case {case:?}: a run whose program exited zero ends Completed, got {settled}"
        );

        // The window the job itself reports for the stage that ran the container: it opens
        // when that stage began and closes where the stage after it opens.
        let walked = history(&settled, case);
        let opened = walked
            .iter()
            .position(|(status, ..)| status == TRAINING_STAGE)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a {TRAINING_STAGE} stage in {settled}")
            });
        let (_, began, ended) = walked[opened].clone();
        let closed = ended.unwrap_or_else(|| {
            panic!(
                "case {case:?}: the {TRAINING_STAGE} stage must report when it ended in {settled}"
            )
        });
        // The stage is owed its own span beside the work the clock reveals of the program's
        // own statement, which is the whole statement for a row inside the ceiling and the
        // ceiling for one past it.
        let revealed = REVEALED.as_secs_f64().min(row.works_for as f64);
        let expected = revealed + STAGE_SPAN.as_secs_f64();
        let window = closed - began;
        assert!(
            (window - expected).abs() <= TIMESTAMP_SLACK,
            "case {case:?}: the stage that runs a container stating {} seconds of work must be \
             in effect for {expected} seconds, got {window} in {settled}",
            row.works_for
        );
        if REVEALED.as_secs_f64() <= row.works_for as f64 {
            // A statement at or past the ceiling is revealed over the whole ceiling, which is
            // what a client polling on its own cadence reads the work through.
            assert!(
                window > CLIENT_POLL_CADENCE.as_secs_f64(),
                "case {case:?}: a client looking again every {CLIENT_POLL_CADENCE:?} must find \
                 this work in progress, so the stage must be in effect longer than that, got \
                 {window} seconds in {settled}"
            );
        }

        // And the runtime the job reports COUNTS the whole of what its work stated, however
        // much of it the clock revealed ("TrainingTimeInSeconds: the training time in
        // seconds"), with the span the clock laid the stages out over as its floor.
        let reported = settled["TrainingTimeInSeconds"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: expected TrainingTimeInSeconds in {settled}"));
        let stated = i64::try_from(row.works_for).unwrap_or(i64::MAX);
        assert!(
            reported >= stated,
            "case {case:?}: the runtime counts the whole of the {stated} seconds the program \
             stated, got {reported} in {settled}"
        );
        if REVEALED.as_secs_f64() < row.works_for as f64 {
            // Past the ceiling the work is counted in full and not clamped to what was
            // revealed of it.
            assert_eq!(
                reported, stated,
                "case {case:?}: work past the revealed ceiling is still counted in full, got \
                 {reported} in {settled}"
            );
        }
    }
}
