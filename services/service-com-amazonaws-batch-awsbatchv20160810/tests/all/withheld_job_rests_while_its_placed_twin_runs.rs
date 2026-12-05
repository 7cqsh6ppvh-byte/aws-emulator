// SPDX-License-Identifier: CC0-1.0

//! What a job WITHHELD by its compute environment's `state` reports while its identically
//! wired twin is being placed and RUN — read while that twin is still live.
//!
//! The RULE under test: **a `MANAGED` compute environment's `CEState` is what gates placement,
//! and the PLACEMENT is what makes a job's task observable. A job on an `ENABLED` environment
//! leaves `RUNNABLE` reporting `ContainerDetail$taskArn` and exactly one attempt carrying that
//! same ARN — "each container attempt receives a task ARN when they reach the `STARTING`
//! status" — and settles on the outcome its own container produced; a job whose only compute
//! environment is `DISABLED` is placed by nothing, so read after read it reports `RUNNABLE`
//! with `attempts` empty and nothing of a run on it, however far its twin's program has got;
//! the withholding environment reports `CEState$DISABLED` with `CEStatus$VALID` throughout, the
//! two being independent members; and `UpdateComputeEnvironment(state=ENABLED)` releases that
//! same job with NO resubmission, which then records exactly one attempt carrying a task and a
//! `startedAt` no earlier than the instant its twin stopped.**
//!
//! `UpdateComputeEnvironmentRequest$state`: "If the state is ENABLED, then the Batch scheduler
//! can attempt to place jobs from an associated job queue on the compute resources within the
//! environment … If the state is DISABLED, then the Batch scheduler doesn't attempt to place
//! jobs within the environment."
//!
//! WHAT ONLY THIS SUITE PINS, beside [`crate::compute_environment_state_and_job_dependencies`]
//! (which asserts the same gate over how an environment CAME to be `DISABLED`, and reads each
//! placed job once it has settled) — whose harness every helper below is taken from rather than
//! written again:
//!
//! * the task of a placed job is reported from the instant that job leaves `RUNNABLE` — not
//!   only once it is terminal — which is the observation a client attaches to a run by, and for
//!   a container that declares a wait of its own that read is of a job still `STARTING` or
//!   `RUNNING`;
//! * the withheld twin is read repeatedly WHILE its twin is still live, so what is asserted is
//!   the differential between the two environments rather than the state of a queue nothing is
//!   running against;
//! * the withholding environment's `state`/`status` pair is read again at the END of that
//!   window, after the twin has been placed, run and settled.
//!
//! The rows differ along what the rule generalises over — the program the container declares: a
//! program that exits at once, one that writes a line first, one that declares a wait of its
//! own, and one that exits non-zero — so the gate's verdict follows from the environment's
//! `state` and each job's outcome from its own container, and neither from one pair of numbers.
//!
//! Nothing here waits a fixed stretch: every wait looks again for the CONDITION it is about,
//! under one generous deadline, and the sampling window is measured by the TWIN's own progress
//! rather than by the clock.
//!
//! Sources: `smithy_query(query="doc",shape="UpdateComputeEnvironmentRequest",member="state")`
//! for the gate; `smithy_query(query="shape",shape="CEState,CEStatus,JobStatus")` for the
//! members read below; `smithy_query(query="shape",shape="AttemptDetail,AttemptContainerDetail")`
//! for the attempt's `taskArn` and `startedAt`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

// The shared Fargate harness: the five services on one engine, one call per protocol, and the
// execution role IAM holds.
use crate::fargate_job_execution_role_and_task_tags::{
    batch, execution_role, router, DEADLINE, FAILED, POLL_INTERVAL, PUBLISHED_EXECUTION_POLICY,
    SUCCEEDED, VALID,
};
// The estate and the readings the sibling suite already holds for exactly this rule: the
// network Amazon EC2 mints, a compute environment with its queue in a stated `CEState`, the
// `CEState`/`JobStatus` members, and the per-job readings.
use crate::compute_environment_state_and_job_dependencies::{
    assert_nothing_ran, describe, environment_and_queue, is_terminal, job_definition, network,
    submit, until_environment, until_job, DISABLED, ENABLED, RUNNABLE,
};

/// The `JobStatus` members a LIVE job reads as, which neither the shared harness nor the
/// sibling suite names. Source: `smithy_query(query="shape",shape="JobStatus")`.
const STARTING: &str = "STARTING";
const RUNNING: &str = "RUNNING";

/// How many times the withheld job is read while its twin is live before the window may close.
///
/// More than one, because "waiting" is a state that has to HOLD rather than be true at the one
/// instant somebody looked; the window itself ends on the twin's own progress, not on this
/// number.
const WITHHELD_READS: usize = 3;

/// One row: the program the container declares, and the terminal `JobStatus` the job that ran it
/// must settle on.
struct Row {
    case: &'static str,
    /// The `sh -c` text the container runs.
    program: &'static str,
    /// What a job whose container ran that program ends as.
    status: &'static str,
    /// Whether that program declares a WAIT of its own, which is what makes the job's own live
    /// statuses guaranteed rather than merely likely to be caught. The seconds it names are not
    /// spent on this emulator's clock (`job_settles_whatever_wait_its_container_states.rs`): what
    /// holds the container is the span the service gives one such wait, which is bounded below by
    /// the span a task's work takes — long enough that a reader polling at this suite's interval
    /// sees the job live, where a container that exits at once may be over by the first read.
    declares_a_wait: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a program that exits at once",
        program: "exit 0",
        status: SUCCEEDED,
        declares_a_wait: false,
    },
    Row {
        case: "a program that writes a line and then exits",
        program: "echo placed; exit 0",
        status: SUCCEEDED,
        declares_a_wait: false,
    },
    Row {
        case: "a program that declares a wait of its own and then exits",
        program: "sleep 9; exit 0",
        status: SUCCEEDED,
        declares_a_wait: true,
    },
    Row {
        case: "a program that exits non-zero",
        program: "exit 3",
        status: FAILED,
        declares_a_wait: false,
    },
];

/// The `ComputeEnvironmentDetail` of one environment.
async fn describe_environment(
    router: &smithy_server_runtime::MultiServiceRouter,
    environment: &str,
) -> Value {
    let body = batch(
        router,
        "/v1/describecomputeenvironments",
        json!({"computeEnvironments": [environment]}),
    )
    .await;
    body["computeEnvironments"][0].clone()
}

/// RULE: the compute environment's `state` decides which of two identically wired jobs is
/// placed; the placed one reports its task from the instant it leaves `RUNNABLE`; the withheld
/// one reports nothing of a run read after read while that happens; and the re-enable releases
/// it with no resubmission.
#[tokio::test]
async fn a_withheld_job_rests_while_its_identically_wired_twin_is_placed_and_run() {
    let router = router();
    let network = network(&router, "withheld-twin").await;
    let role = execution_role(&router, "WithheldTwinExec", &[PUBLISHED_EXECUTION_POLICY]).await;
    for (index, row) in ROWS.iter().enumerate() {
        job_definition(
            &router,
            &format!("withheld-twin-jd-{index}"),
            &role,
            json!(["/bin/sh", "-c", row.program]),
        )
        .await;
    }

    // The POSITIVE CONTROL and the withholding environment are wired identically and differ in
    // their `state` alone — which is what lets a withheld job be told from a job this emulator
    // simply never places.
    let (_, control_queue) =
        environment_and_queue(&router, "withheld-twin-on", &network, Some(ENABLED)).await;
    let (withholding, withheld_queue) =
        environment_and_queue(&router, "withheld-twin-off", &network, Some(DISABLED)).await;
    let described = describe_environment(&router, &withholding).await;
    assert_eq!(
        described["status"].as_str(),
        Some(VALID),
        "setup: a {DISABLED} environment still comes to rest in {VALID}, got {described}"
    );

    // Both legs of every row are submitted BEFORE any of them is waited on, so the spans the
    // clock owes them run together — and the release the rule is about is of a job that was
    // already submitted.
    let mut submitted: Vec<(&Row, String, String)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let definition = format!("withheld-twin-jd-{index}");
        let control = submit(
            &router,
            &format!("withheld-twin-control-{index}"),
            &control_queue,
            &definition,
            &[],
        )
        .await;
        let withheld = submit(
            &router,
            &format!("withheld-twin-{index}"),
            &withheld_queue,
            &definition,
            &[],
        )
        .await;
        submitted.push((row, control, withheld));
    }

    // The PLACEMENT is what makes the task observable: the first read that reports a task is a
    // read of a job that has LEFT `RUNNABLE` — the task comes with the placement, not with the
    // ending — and the attempt it records names the same task.
    //
    // Every row is looked at on EVERY turn of this loop, so each one's first read carrying a
    // task is taken from the moment its own placement happened: no row waits behind another's
    // whole lifecycle.
    let mut placements: Vec<Option<Value>> = vec![None; submitted.len()];
    let deadline = Instant::now() + DEADLINE;
    loop {
        for (index, (_, control, _)) in submitted.iter().enumerate() {
            if placements[index].is_some() {
                continue;
            }
            let detail = describe(&router, control).await;
            if !detail["container"]["taskArn"].is_null() {
                placements[index] = Some(detail);
            }
        }
        if placements.iter().all(Option::is_some) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "every twin on the {ENABLED} environment must report the task its placement made; \
             {} of {} had done so",
            placements.iter().filter(|placed| placed.is_some()).count(),
            placements.len()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    for ((row, _, _), detail) in submitted.iter().zip(&placements) {
        let case = row.case;
        let detail = detail
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: the loop above answered for every row"));
        let status = detail["status"].as_str().unwrap_or_default();
        assert!(
            matches!(status, STARTING | RUNNING | SUCCEEDED | FAILED),
            "case {case:?}: a job reporting the task it was placed as has left {RUNNABLE}, got \
             {status:?} in {detail}"
        );
        // A container that declares a wait of its own is still running when its task is first
        // reported — the span the service holds one such wait for is at least the span a task's
        // work takes — so for that row the read is of a LIVE job rather than of a settled one,
        // which is the observation a client that attaches to a run depends on.
        if row.declares_a_wait {
            assert!(
                matches!(status, STARTING | RUNNING),
                "case {case:?}: a job whose container declares a wait reports its task while it \
                 is still {STARTING} or {RUNNING}, got {status:?} in {detail}"
            );
        }
        assert_eq!(
            detail["attempts"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: a placed job reports the one attempt its placement started, got \
             {detail}"
        );
        assert_eq!(
            detail["attempts"][0]["container"]["taskArn"],
            detail["container"]["taskArn"],
            "case {case:?}: the attempt and the job's container name the same task, got {detail}"
        );
    }

    // The WITHHELD twins: read again and again while their twins are still live — the window is
    // measured by the twins' own progress, so what is asserted is the differential between the
    // two environments. One span of this service's own clock between reads.
    let span = Duration::from_millis(u64::try_from(state::JOB_PHASE_MILLIS).unwrap_or(500));
    let deadline = Instant::now() + DEADLINE;
    let mut reads = 0_usize;
    // Whether any of those reads was taken while a twin was still LIVE: without one the window
    // says nothing about the differential, so it is asserted rather than assumed.
    let mut read_beside_a_live_twin = false;
    loop {
        for (row, _, withheld) in &submitted {
            let case = row.case;
            let detail = describe(&router, withheld).await;
            assert_eq!(
                detail["status"].as_str(),
                Some(RUNNABLE),
                "case {case:?} on read {reads}: a withheld job waits in {RUNNABLE}, got {detail}"
            );
            assert_nothing_ran(case, &detail);
        }
        reads += 1;
        let mut twins_settled = true;
        for (_, control, _) in &submitted {
            if !is_terminal(&describe(&router, control).await) {
                twins_settled = false;
            }
        }
        read_beside_a_live_twin = read_beside_a_live_twin || !twins_settled;
        if reads >= WITHHELD_READS && twins_settled {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the twins on the {ENABLED} environment never all settled while the withheld jobs \
             were being read; {reads} read(s) taken"
        );
        tokio::time::sleep(span).await;
    }
    assert!(
        read_beside_a_live_twin,
        "at least one of the {reads} read(s) of the withheld jobs must have been taken while a \
         twin on the {ENABLED} environment was still live, or the window says nothing about the \
         differential between the two environments"
    );

    // The withholding environment is unchanged by all of that: still `DISABLED`, still `VALID`.
    let described = describe_environment(&router, &withholding).await;
    assert_eq!(
        described["state"].as_str(),
        Some(DISABLED),
        "the withholding environment is still {DISABLED} at the end of the window, got \
         {described}"
    );
    assert_eq!(
        described["status"].as_str(),
        Some(VALID),
        "the withholding environment is still {VALID} at the end of the window, got {described}"
    );

    // Each twin settled on what its OWN container produced, and the latest of their stops is
    // what the release below has to come after.
    let mut twins_stopped = i64::MIN;
    for (row, control, _) in &submitted {
        let case = row.case;
        let detail = until_job(&router, case, control, is_terminal).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(row.status),
            "case {case:?}: a placed job settles on its own container's outcome, expected {}, \
             got {detail}",
            row.status
        );
        let stopped = detail["stoppedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case:?}: expected the instant the twin stopped, got {detail}")
        });
        twins_stopped = twins_stopped.max(stopped);
    }

    // Re-ENABLING is what releases the withheld jobs, with no resubmission and no further
    // mutating call of any kind.
    batch(
        &router,
        "/v1/updatecomputeenvironment",
        json!({"computeEnvironment": &withholding, "state": ENABLED}),
    )
    .await;
    until_environment(&router, "the re-enabled environment", &withholding, ENABLED).await;

    for (row, _, withheld) in &submitted {
        let case = row.case;
        let detail = until_job(&router, case, withheld, is_terminal).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(row.status),
            "case {case:?}: the released job runs its own program, expected {}, got {detail}",
            row.status
        );
        assert_eq!(
            detail["attempts"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: the release places the job once, got {detail}"
        );
        assert!(
            !detail["attempts"][0]["container"]["taskArn"].is_null(),
            "case {case:?}: the one attempt names the task the release placed it as, got {detail}"
        );
        let started = detail["startedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case:?}: expected the instant the released job started, got {detail}")
        });
        assert!(
            started >= twins_stopped,
            "case {case:?}: the release happened after every twin had stopped, so the released \
             job started at or after {twins_stopped}, got {started} in {detail}"
        );
        assert_eq!(
            detail["attempts"][0]["startedAt"].as_i64(),
            Some(started),
            "case {case:?}: the attempt reports the same start as the job, got {detail}"
        );
    }
}
