// SPDX-License-Identifier: CC0-1.0

//! WHAT this service's CLOCK owes, and so what the pass that materialises its transitions has
//! to wait for.
//!
//! The RULE under test: **every transient status this service stores is a transition its own
//! clock owes, so while any of them is outstanding the store reports the instant it is due and
//! the pass that materialises them is not stood down — whether the record waiting on it is a
//! JOB or a resource of the capacity plane.** A compute environment is reported `CREATING`
//! after a create and `UPDATING` after an update ("the update is applied asynchronously"), a
//! job queue the same, and each of them comes to rest in `CEStatus$VALID`/`JQStatus$VALID` one
//! span later — none of which any client call causes: AWS Batch applies them itself. And the
//! settling of a compute environment is not only its own status: an environment that settles
//! back `ENABLED` is what releases the jobs resting on its queues, because "if the state is
//! ENABLED, then the Batch scheduler can attempt to place jobs from an associated job queue on
//! the compute resources within the environment"
//! (`UpdateComputeEnvironmentRequest$state`) — a move that no job's own due instant records,
//! since a job resting on a `DISABLED` environment is waiting for nothing it knows about.
//!
//! So a pass that waits only for the jobs' due instants stands down with an environment's
//! settle still owed, and nothing then applies the update until whatever call a client happens
//! to make next. The rows below pin the instant the store reports for each kind of transient
//! record, and the second test pins the chain the environment's settle releases.
//!
//! The rows differ along what the rule generalises over: WHICH resource is settling (a compute
//! environment, a job queue) and which transient status it is settling out of (`CREATING` after
//! a create, `UPDATING` after an update) — with no job in the store at all, which is what shows
//! the instant comes from the resource itself.
//!
//! Sources: `smithy_query(query="shape",shape="CEStatus,JQStatus")` for the statuses each
//! resource takes, `smithy_query(query="doc",shape="UpdateComputeEnvironmentRequest",
//! member="state")` for what an `ENABLED` environment does for the jobs of its queues, and
//! `smithy_query(query="shape",shape="JobStatus")` for the statuses the released job walks.
//!
//! WHAT ONLY THIS SUITE ASSERTS. `clock_owed_spans_are_per_resource.rs` pins the transient
//! STATUS each kind of record reports and the span it holds it for, and
//! `array_jobs_and_placement.rs` pins the release of a waiting job by a re-enable as a client
//! polling throughout observes it. Neither reads what the store OWES, which is what decides
//! whether anything happens when the client stops calling: that is what the two tests below
//! assert, through the one reading the pass that materialises the clock's transitions takes.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::job_lifecycle::{
    bracketed, container_properties, describe_compute_environment, describe_job,
    describe_job_queue, job_definition, Batch,
};

/// How many times a wait below looks before it gives up, and how long one look waits.
///
/// Each clock-owed move falls due [`state::JOB_PHASE_MILLIS`] after the one before it, so this
/// is many spans of headroom on a loaded machine; every wait looks again for the CONDITION
/// rather than sleeping a fixed stretch.
const POLLS: usize = 400;

/// How long one look waits before the next.
fn poll_gap() -> Duration {
    Duration::from_millis(25)
}

/// What the store owes, read in ONE critical section so the three readings cannot disagree
/// about the instant they were taken at.
struct Owed {
    /// The earliest instant at which the store owes ANY transition.
    any: Option<i64>,
    /// The earliest instant at which it owes a JOB one, which is all a pass that watches the
    /// jobs alone would see.
    jobs: Option<i64>,
    /// Whether the pass that materialises them is kept running, which is the question the
    /// clock pump asks. The generation is one no pump holds, so asking cannot stand a running
    /// pump down.
    pump_kept: bool,
}

/// What the store owes at `now`.
fn owed(batch: &Batch, now: i64) -> Owed {
    let store = batch.store();
    let mut store = store.lock();
    Owed {
        any: store.next_owed_due_at(),
        jobs: store.next_job_due_at(),
        pump_kept: store.next_job_due_or_release_pump(now, 0).is_some(),
    }
}

/// Look again until `environment` reports `VALID`, and answer its detail.
async fn until_environment_valid(batch: &Batch, case: &str, environment: &str) -> Value {
    for _ in 0..POLLS {
        let described = describe_compute_environment(batch, environment).await;
        if described["status"].as_str() == Some(state::STATUS_VALID) {
            return described;
        }
        tokio::time::sleep(poll_gap()).await;
    }
    panic!("case {case}: the compute environment never came to rest in {}", state::STATUS_VALID);
}

/// Look again until the queue `queue` reports `VALID`, and answer its detail.
async fn until_queue_valid(batch: &Batch, case: &str, queue: &str) -> Value {
    for _ in 0..POLLS {
        let described = describe_job_queue(batch, queue).await;
        if described["status"].as_str() == Some(state::STATUS_VALID) {
            return described;
        }
        tokio::time::sleep(poll_gap()).await;
    }
    panic!("case {case}: the job queue never came to rest in {}", state::STATUS_VALID);
}

/// A `MANAGED` Fargate compute environment called `name`, created in `ce_state`.
///
/// The two required members of `ComputeResource` plus the networking a Fargate environment
/// needs, as the crate's capacity suites create one.
async fn managed_environment(batch: &Batch, name: &str, ce_state: &str) -> Value {
    batch
        .ok(
            "/v1/createcomputeenvironment",
            json!({
                "computeEnvironmentName": name,
                "type": "MANAGED",
                "state": ce_state,
                "computeResources": {
                    "type": "FARGATE",
                    "maxvCpus": 4,
                    "subnets": ["subnet-1111"],
                    "securityGroupIds": ["sg-1111"],
                },
            }),
        )
        .await
}

/// RULE: the store reports the instant of every transient status it holds, and keeps the pass
/// that materialises them running while one is outstanding — with no job in the store, so the
/// instant can only be the resource's own.
#[tokio::test]
async fn the_clock_owes_the_settling_of_every_transient_resource() {
    let batch = Batch::new();
    let environment = "clockowed-ce";
    let queue = "clockowed-queue";

    /// One row: what the call that started a settle was, and the record it settles.
    struct Row {
        case: &'static str,
        /// The transient status the record carries while the settle is owed.
        transient: &'static str,
    }

    // A compute environment and a job queue, each settling out of the transient status a
    // create leaves it in and the one an update leaves it in: the four ways this service's
    // clock comes to owe a capacity-plane transition.
    let rows: [Row; 4] = [
        Row {
            case: "a compute environment leaving CREATING",
            transient: state::STATUS_CREATING,
        },
        Row {
            case: "a job queue leaving CREATING",
            transient: state::STATUS_CREATING,
        },
        Row {
            case: "a compute environment leaving UPDATING",
            transient: state::STATUS_UPDATING,
        },
        Row {
            case: "a job queue leaving UPDATING",
            transient: state::STATUS_UPDATING,
        },
    ];

    let mut asserted = 0_usize;
    for row in &rows {
        let case = row.case;
        // The call that starts this row's settle, bracketed by the clock the emulator reads.
        let call = match case {
            "a compute environment leaving CREATING" => {
                bracketed(managed_environment(&batch, environment, state::STATE_ENABLED)).await
            }
            "a job queue leaving CREATING" => {
                bracketed(batch.ok(
                    "/v1/createjobqueue",
                    json!({
                        "jobQueueName": queue,
                        "priority": 1,
                        "computeEnvironmentOrder": [
                            {"order": 1, "computeEnvironment": environment},
                        ],
                    }),
                ))
                .await
            }
            "a compute environment leaving UPDATING" => {
                bracketed(batch.ok(
                    "/v1/updatecomputeenvironment",
                    json!({
                        "computeEnvironment": environment,
                        "state": state::STATE_DISABLED,
                    }),
                ))
                .await
            }
            _ => {
                bracketed(batch.ok(
                    "/v1/updatejobqueue",
                    json!({"jobQueue": queue, "priority": 2}),
                ))
                .await
            }
        };
        let (earliest_due, latest_due) = call.due_window();
        let read_at = state::now_millis();
        let reading = owed(&batch, read_at);

        // A reading taken before the settle could fall due MUST find it owed; one taken at or
        // after that instant may legitimately find it already materialised, so it asserts
        // nothing and is not counted.
        if read_at < earliest_due {
            let due = reading.any.unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the store must owe the settle of a record it reports \
                     {} at {read_at}, and it owes nothing",
                    row.transient
                )
            });
            assert!(
                (earliest_due..=latest_due).contains(&due),
                "case {case:?}: expected the settle owed in {earliest_due}..={latest_due}, got \
                 {due}"
            );
            assert!(
                reading.jobs.is_none(),
                "case {case:?}: no job is in this store, so the instant the clock owes can only \
                 be the resource's own; a job one was reported at {:?}",
                reading.jobs
            );
            assert!(
                reading.pump_kept,
                "case {case:?}: the pass that materialises the clock's transitions must be kept \
                 running while the settle owed at {due} is outstanding"
            );
            asserted += 1;
        }

        // And the record does come to rest, which is what was owed.
        let settled = match case {
            "a compute environment leaving CREATING" | "a compute environment leaving UPDATING" => {
                until_environment_valid(&batch, case, environment).await
            }
            _ => until_queue_valid(&batch, case, queue).await,
        };
        assert_eq!(
            settled["status"].as_str(),
            Some(state::STATUS_VALID),
            "case {case:?}: the record comes to rest in {}, got {settled}",
            state::STATUS_VALID
        );
    }

    assert!(
        asserted >= rows.len(),
        "expected every row to have read the store before its settle could fall due, {asserted} \
         of {} did",
        rows.len()
    );

    // Nothing is left owed once every record has settled, which is what lets the pass that
    // materialises them stand down.
    let read_at = state::now_millis();
    let reading = owed(&batch, read_at);
    assert!(
        reading.any.is_none(),
        "with every record settled the store owes no transition, got {:?}",
        reading.any
    );
}

/// RULE: an environment settling back `ENABLED` is a transition the clock owes and is what
/// RELEASES the jobs resting on its queues — so while that settle is outstanding the store owes
/// it even though no job's own due instant records it, and the job it releases then runs.
#[tokio::test]
async fn a_reenabled_environment_owes_the_release_of_the_jobs_resting_on_its_queues() {
    let batch = Batch::new();
    let environment = "release-ce";
    let queue = "release-queue";
    let case = "the released job";

    // An environment the scheduler places nothing on, and a queue over it. AWS refuses
    // `state=DISABLED` at create, so it is created ENABLED and then disabled.
    managed_environment(&batch, environment, state::STATE_ENABLED).await;
    until_environment_valid(&batch, case, environment).await;
    batch
        .ok(
            "/v1/createjobqueue",
            json!({
                "jobQueueName": queue,
                "priority": 1,
                "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": environment}],
            }),
        )
        .await;
    until_queue_valid(&batch, case, queue).await;
    batch
        .ok(
            "/v1/updatecomputeenvironment",
            json!({"computeEnvironment": environment, "state": state::STATE_DISABLED}),
        )
        .await;
    let disabled = until_environment_valid(&batch, case, environment).await;
    assert_eq!(
        disabled["state"].as_str(),
        Some(state::STATE_DISABLED),
        "case {case:?}: the environment holds the state the update wrote, got {disabled}"
    );

    let (definition, _) = job_definition(&batch, "release-jd", container_properties()).await;
    let job_id = batch
        .ok(
            "/v1/submitjob",
            json!({"jobName": "release-job", "jobQueue": queue, "jobDefinition": definition}),
        )
        .await["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a jobId"))
        .to_string();

    // The job RESTS: its queue's only environment is DISABLED, so the clock owes it nothing at
    // all — which is exactly why the environment's own settle is what has to be waited for.
    let mut resting = None;
    for _ in 0..POLLS {
        let detail = describe_job(&batch, &job_id).await;
        let read_at = state::now_millis();
        if detail["status"].as_str() == Some(state::JOB_RUNNABLE)
            && owed(&batch, read_at).jobs.is_none()
        {
            resting = Some(detail);
            break;
        }
        tokio::time::sleep(poll_gap()).await;
    }
    let resting = resting.unwrap_or_else(|| {
        panic!("case {case:?}: the withheld job never came to rest in {}", state::JOB_RUNNABLE)
    });
    assert_eq!(
        resting["attempts"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: a job nothing has placed has made no attempt, got {resting}"
    );

    // Re-ENABLING it: the settle that releases the job is owed from this instant, and no job's
    // own due instant records it.
    let call = bracketed(batch.ok(
        "/v1/updatecomputeenvironment",
        json!({"computeEnvironment": environment, "state": state::STATE_ENABLED}),
    ))
    .await;
    let (earliest_due, latest_due) = call.due_window();
    let read_at = state::now_millis();
    if read_at < earliest_due {
        let reading = owed(&batch, read_at);
        let due = reading.any.unwrap_or_else(|| {
            panic!("case {case:?}: the store must owe the environment's settle at {read_at}")
        });
        assert!(
            (earliest_due..=latest_due).contains(&due),
            "case {case:?}: expected the settle owed in {earliest_due}..={latest_due}, got {due}"
        );
        assert!(
            reading.jobs.is_none(),
            "case {case:?}: the job is resting, so no job's due instant records the release; one \
             was reported at {:?}",
            reading.jobs
        );
        assert!(
            reading.pump_kept,
            "case {case:?}: the pass that materialises the clock's transitions must be kept \
             running while the release owed at {due} is outstanding"
        );
    }

    // And the release is REAL: the job that was already submitted is placed and runs, with no
    // resubmission.
    let mut released = None;
    for _ in 0..POLLS {
        let detail = describe_job(&batch, &job_id).await;
        if matches!(
            detail["status"].as_str(),
            Some(state::JOB_SUCCEEDED) | Some(state::JOB_FAILED)
        ) {
            released = Some(detail);
            break;
        }
        tokio::time::sleep(poll_gap()).await;
    }
    let released = released
        .unwrap_or_else(|| panic!("case {case:?}: the released job never reached a terminal status"));
    assert_eq!(
        released["status"].as_str(),
        Some(state::JOB_SUCCEEDED),
        "case {case:?}: the released job runs its container and ends {}, got {released}",
        state::JOB_SUCCEEDED
    );
    assert_eq!(
        released["attempts"].as_array().map(Vec::len),
        Some(1),
        "case {case:?}: the release placed the job once, got {released}"
    );
}
