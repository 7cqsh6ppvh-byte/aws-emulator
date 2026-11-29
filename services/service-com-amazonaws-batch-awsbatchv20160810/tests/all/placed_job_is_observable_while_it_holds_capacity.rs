// SPDX-License-Identifier: CC0-1.0

//! What an ordinary POLLING client sees of a job this service places, and what that job
//! HOLDS while it is there — end to end over the wire.
//!
//! RULE under test: `JobStatus` enumerates SUBMITTED, PENDING, RUNNABLE, STARTING, RUNNING,
//! SUCCEEDED and FAILED (`smithy_query(query="shape", shape="JobStatus")`), and a job is
//! returned in the non-terminal `SUBMITTED` — so every move out of it is owed by the CLOCK and
//! each non-terminal status is OCCUPIED for a span rather than skipped: a client that polls
//! `DescribeJobs` while the job settles observes it in at least one status past its own submit
//! (`RUNNABLE`, `STARTING` or `RUNNING`), never a job that went from `SUBMITTED` straight to a
//! terminal status, and the statuses it observes only ever move FORWARD through that order.
//! Because the job really occupies those statuses, what it CLAIMED is held for exactly that
//! interval: `ConsumableResourceSummary$inUseQuantity` is "the amount of the consumable
//! resource that is currently in use" (`smithy_query(query="shape",
//! shape="ConsumableResourceSummary")`), so while one job of a single-unit resource is live past
//! its queue that unit reads as in use with none available, a second claimant of it is still
//! waiting to be placed, and the unit goes back once the holder reaches a terminal status —
//! including when the terminal status is the one the SERVICE wrote because the attempt
//! out-ran the `timeout` it was submitted with (`JobTimeout$attemptDurationSeconds`: "After
//! this time passes, Batch terminates your jobs if they aren't finished").
//!
//! The rows differ along what the rule generalises over: how long the job's program declares its
//! work takes (none at all, under a minute, ten minutes), what the program comes to (a zero
//! exit, a non-zero one, a service-terminated attempt), and whether a `timeout` bounds the
//! attempt and whether the work fits inside it — so no row's verdict comes from one recorded
//! pair of values.
//!
//! Nothing here is bounded by how fast the host runs: every loop ends on the CONDITION it waits
//! for, polls far below one span of the clock (`state::JOB_PHASE_MILLIS`), and gives up only
//! after a deadline many spans wide.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::array_jobs_and_placement::managed_compute_environment;
use crate::job_lifecycle::{job_queue, Batch};

/// The `JobStatus` members, in the order AWS Batch moves a job through them, spelled out
/// rather than imported so a wrong constant in the implementation cannot make this suite pass.
/// Source: `smithy_query(query="shape", shape="JobStatus")`, which lists them as SUBMITTED,
/// PENDING, RUNNABLE, STARTING, RUNNING, SUCCEEDED, FAILED — the last two being the terminal
/// pair, which therefore share the final rank.
const STATUS_ORDER: &[(&str, u8)] = &[
    ("SUBMITTED", 0),
    ("PENDING", 1),
    ("RUNNABLE", 2),
    ("STARTING", 3),
    ("RUNNING", 4),
    ("SUCCEEDED", 5),
    ("FAILED", 5),
];

/// The statuses a job occupies PAST its own submit and before it is terminal: what a polling
/// client must be able to observe of a job this service placed.
const LIVE: [&str; 3] = ["RUNNABLE", "STARTING", "RUNNING"];

/// The statuses of a job that is live PAST ITS QUEUE — admitted onto capacity and not finished
/// with it, so it is holding whatever it claimed.
const LIVE_PAST_THE_QUEUE: [&str; 2] = ["STARTING", "RUNNING"];

/// The terminal pair: a job no later call can move again.
const TERMINAL: [&str; 2] = ["SUCCEEDED", "FAILED"];

/// How long one condition of this suite is given to hold, polled for rather than waited out.
///
/// Many spans of the clock (`state::JOB_PHASE_MILLIS` each), so a loaded host delays a case
/// instead of breaking it, and no case asserts anything about the time it actually took.
const WITHIN: Duration = Duration::from_secs(60);

/// How long one look waits before the next: far below one span of the clock (a status occupied
/// for a single span is looked at tens of times), while leaving the machine to the rest of the
/// suite rather than polling it as fast as it will answer.
const POLL_GAP: Duration = Duration::from_millis(20);

/// What the attempt of the holder below is allowed, in seconds: the minimum the member
/// documents (`JobTimeout$attemptDurationSeconds`: "The minimum value for the timeout is 60
/// seconds").
const HOLDER_ALLOWANCE_SECONDS: i64 = 60;

/// How long the second claimant of the single unit is given to settle once the service has
/// terminated the attempt that held it.
///
/// This IS the limit that case tests: the unit is free from the instant the holder's terminal
/// status was WRITTEN, so a claimant still waiting for it after a fraction of the minute that
/// attempt was allowed is waiting for an instant this service's clock has not reached. Far
/// above the handful of spans the claimant's own moves take, so nothing here depends on how
/// fast the host runs.
const RELEASED_WITHIN: Duration = Duration::from_secs(20);

/// The rank of `status` in [`STATUS_ORDER`].
fn rank(status: &str) -> u8 {
    STATUS_ORDER
        .iter()
        .find(|(name, _)| *name == status)
        .map(|(_, rank)| *rank)
        .unwrap_or_else(|| panic!("status {status:?} is not a modelled JobStatus"))
}

/// Whether `status` is one of the terminal pair.
fn is_terminal(status: &str) -> bool {
    TERMINAL.contains(&status)
}

/// `containerProperties` whose container runs `program` under `sh -c`.
fn container_running(program: &str) -> Value {
    json!({
        "image": "busybox",
        "command": ["/bin/sh", "-c", program],
        "resourceRequirements": [
            {"type": "VCPU", "value": "1"},
            {"type": "MEMORY", "value": "512"},
        ],
    })
}

/// Register a `container` job definition called `name` running `program`, claiming `claim` of
/// the consumable resource `resource` when one is named; answers its ARN.
async fn definition_of(
    batch: &Batch,
    name: &str,
    program: &str,
    claim: Option<(&str, i64)>,
) -> String {
    let mut request = json!({
        "jobDefinitionName": name,
        "type": "container",
        "containerProperties": container_running(program),
    });
    if let Some((resource, quantity)) = claim {
        request["consumableResourceProperties"] = json!({
            "consumableResourceList": [
                {"consumableResource": resource, "quantity": quantity},
            ],
        });
    }
    let registered = batch.ok("/v1/registerjobdefinition", request).await;
    registered["jobDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case register {name}: expected a jobDefinitionArn, got {registered}"))
        .to_string()
}

/// Submit one job through `definition`, allowing its attempt `allowance` seconds when one is
/// given; answers its id.
async fn submit(
    batch: &Batch,
    queue: &str,
    definition: &str,
    job_name: &str,
    allowance: Option<i64>,
) -> String {
    let mut request = json!({
        "jobName": job_name,
        "jobQueue": queue,
        "jobDefinition": definition,
    });
    if let Some(seconds) = allowance {
        request["timeout"] = json!({"attemptDurationSeconds": seconds});
    }
    let answered = batch.ok("/v1/submitjob", request).await;
    answered["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case submit {job_name}: expected a jobId, got {answered}"))
        .to_string()
}

/// One `DescribeJobs` naming every id in `ids`, keyed by job id: ONE call, so every status it
/// reports is from one instant of the store.
async fn describe(batch: &Batch, ids: &[String]) -> BTreeMap<String, Value> {
    let body = batch.ok("/v1/describejobs", json!({"jobs": ids})).await;
    let listed = body["jobs"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        listed.len(),
        ids.len(),
        "case describe: expected one JobDetail per id, got {body}"
    );
    listed
        .into_iter()
        .map(|detail| {
            let id = detail["jobId"].as_str().unwrap_or_default().to_string();
            (id, detail)
        })
        .collect()
}

/// `DescribeConsumableResource` for `reference`.
async fn describe_resource(batch: &Batch, reference: &str) -> Value {
    batch
        .ok(
            "/v1/describeconsumableresource",
            json!({"consumableResource": reference}),
        )
        .await
}

/// One row: the program the job's container declares, what its attempt is allowed, and the
/// terminal status and exit code the job must come to.
struct Row {
    case: &'static str,
    program: &'static str,
    /// `timeout.attemptDurationSeconds`, or `None` for a submit that states none.
    allowance: Option<i64>,
    ends: &'static str,
    /// The `container.exitCode` the job must report, or `None` where the service ended the
    /// attempt itself and no container exited.
    exit_code: Option<i64>,
}

/// The rows: the declared work spans none at all to ten minutes, the outcomes span a zero
/// exit, a non-zero one and an attempt the service terminated, and the allowance spans none,
/// one the work fits inside and one it out-runs.
const ROWS: &[Row] = &[
    Row {
        case: "a program that waits for nothing",
        program: "echo hi",
        allowance: None,
        ends: "SUCCEEDED",
        exit_code: Some(0),
    },
    Row {
        case: "a program that declares forty seconds of work",
        program: "sleep 40",
        allowance: None,
        ends: "SUCCEEDED",
        exit_code: Some(0),
    },
    Row {
        case: "a program that declares ten minutes of work",
        program: "sleep 600",
        allowance: None,
        ends: "SUCCEEDED",
        exit_code: Some(0),
    },
    Row {
        case: "a program that exits non-zero after waiting",
        program: "sleep 45; exit 3",
        allowance: None,
        ends: "FAILED",
        exit_code: Some(3),
    },
    Row {
        case: "work well inside the timeout it was allowed",
        program: "sleep 30; exit 0",
        allowance: Some(600),
        ends: "SUCCEEDED",
        exit_code: Some(0),
    },
    Row {
        case: "work that out-runs the timeout it was allowed",
        program: "sleep 300",
        allowance: Some(60),
        ends: "FAILED",
        exit_code: None,
    },
];

/// RULE: every non-terminal status is OCCUPIED, so a client polling `DescribeJobs` observes a
/// placed job in at least one status past its own submit — `RUNNABLE`, `STARTING` or `RUNNING` —
/// and never a job that went from `SUBMITTED` straight to a terminal status; the statuses it
/// observes only move forward through the modelled order, and the job it finally reports carries
/// the instants and the outcome of a job that really ran.
#[tokio::test]
async fn a_polling_client_observes_a_placed_job_before_it_is_terminal() {
    let batch = Batch::new();
    let environment =
        managed_compute_environment(&batch, "ce-observable", state::STATE_ENABLED).await;
    let queue = job_queue(&batch, "q-observable", &environment).await;

    // Every row is submitted BEFORE any is watched, and they are then watched TOGETHER: each
    // job's statuses are observed as they happen rather than after the rows before it settled.
    let mut ids: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let definition = definition_of(
            &batch,
            &format!("jd-observable-{index}"),
            row.program,
            None,
        )
        .await;
        ids.push(
            submit(
                &batch,
                &queue,
                &definition,
                &format!("observable-{index}"),
                row.allowance,
            )
            .await,
        );
    }

    // The trace of DISTINCT statuses each job was observed in, in the order they were seen.
    let mut traces: Vec<Vec<String>> = vec![Vec::new(); ids.len()];
    let mut settled: Vec<Option<Value>> = vec![None; ids.len()];
    let deadline = Instant::now() + WITHIN;
    loop {
        let described = describe(&batch, &ids).await;
        for (index, id) in ids.iter().enumerate() {
            let detail = described
                .get(id)
                .unwrap_or_else(|| panic!("case {}: expected a JobDetail for {id}", ROWS[index].case));
            let status = detail["status"].as_str().unwrap_or_default().to_string();
            if traces[index].last() != Some(&status) {
                traces[index].push(status.clone());
            }
            if is_terminal(&status) && settled[index].is_none() {
                settled[index] = Some(detail.clone());
            }
        }
        if settled.iter().all(Option::is_some) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case the watch: every job must reach a terminal status inside {WITHIN:?}, \
             saw {traces:?}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let trace = &traces[index];
        assert!(
            trace.iter().any(|status| LIVE.contains(&status.as_str())),
            "case {case}: a polling client must observe the job in one of {LIVE:?} before it \
             is terminal, got the trace {trace:?}"
        );
        // Forward only: no look ever reported a status earlier in the modelled order than one
        // already seen.
        let ranks: Vec<u8> = trace.iter().map(|status| rank(status)).collect();
        assert!(
            ranks.windows(2).all(|pair| pair[0] < pair[1]),
            "case {case}: a job's status only moves forward through the modelled order, \
             got the trace {trace:?}"
        );
        assert!(
            trace.last().is_some_and(|status| is_terminal(status)),
            "case {case}: expected the walk to end on a terminal status, got {trace:?}"
        );

        let detail = settled[index]
            .as_ref()
            .unwrap_or_else(|| panic!("case {case}: expected a settled JobDetail"));
        assert_eq!(
            detail["status"].as_str(),
            Some(row.ends),
            "case {case}: expected the job to end {}, got {detail}",
            row.ends
        );
        assert_eq!(
            detail["container"]["exitCode"].as_i64(),
            row.exit_code,
            "case {case}: expected the exit code {:?} of what its container did, got {detail}",
            row.exit_code
        );
        // A job that was observed RUNNING transitioned out of STARTING, which is what
        // `JobDetail$startedAt` records, and it stopped no earlier than it started.
        let started_at = detail["startedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case}: a job whose attempt ran reports startedAt, got {detail}")
        });
        let stopped_at = detail["stoppedAt"].as_i64().unwrap_or_else(|| {
            panic!("case {case}: a job that stopped reports stoppedAt, got {detail}")
        });
        assert!(
            stopped_at >= started_at,
            "case {case}: a job stops no earlier than it started, got {detail}"
        );
    }
}

/// RULE: a job holds what it CLAIMED for exactly the interval it is live past its queue — the
/// single unit of a consumable resource reads as in use with none available while one job has
/// it, a second claimant of the same unit is still waiting to be placed, and the unit goes back
/// when the holder reaches a terminal status, even when the status is the one the SERVICE wrote
/// because the attempt out-ran its `timeout`.
#[tokio::test]
async fn a_held_unit_is_given_back_when_the_service_terminates_the_attempt() {
    let batch = Batch::new();
    let environment = managed_compute_environment(&batch, "ce-held", state::STATE_ENABLED).await;
    let queue = job_queue(&batch, "q-held", &environment).await;
    // One unit, claimed whole by each of two jobs: only one of them can hold it at a time.
    batch
        .ok(
            "/v1/createconsumableresource",
            json!({
                "consumableResourceName": "cr-held",
                "resourceType": state::RESOURCE_TYPE_REPLENISHABLE,
                "totalQuantity": 1,
            }),
        )
        .await;
    // The holder's work out-runs the minute its attempt is allowed, so the SERVICE ends it; the
    // waiter's work is nothing at all, so what decides when it runs is only the unit.
    let holding = definition_of(&batch, "jd-held-holder", "sleep 600", Some(("cr-held", 1))).await;
    let waiting = definition_of(&batch, "jd-held-waiter", "echo after", Some(("cr-held", 1))).await;
    let holder = submit(
        &batch,
        &queue,
        &holding,
        "held-holder",
        Some(HOLDER_ALLOWANCE_SECONDS),
    )
    .await;
    let waiter = submit(&batch, &queue, &waiting, "held-waiter", None).await;
    let ids = vec![holder.clone(), waiter.clone()];

    // The unit in use by the holder WHILE the waiter is still queued, looked for rather than
    // waited out: each pass reads both jobs in one `DescribeJobs` and the resource beside it,
    // and a pass that falls in a narrower window of the same run is taken again.
    let deadline = Instant::now() + WITHIN;
    let held = loop {
        let described = describe(&batch, &ids).await;
        let resource = describe_resource(&batch, "cr-held").await;
        let holder_status = described[&holder]["status"].as_str().unwrap_or_default();
        let waiter_status = described[&waiter]["status"].as_str().unwrap_or_default();
        if LIVE_PAST_THE_QUEUE.contains(&holder_status)
            && resource["inUseQuantity"].as_i64() == Some(1)
            && rank(waiter_status) <= rank("RUNNABLE")
        {
            break resource;
        }
        assert!(
            !is_terminal(holder_status) && Instant::now() < deadline,
            "case the hold: the single unit was never observed in use by the live holder \
             while the second claimant waited, last holder {holder_status}, waiter \
             {waiter_status}, resource {resource}"
        );
        tokio::time::sleep(POLL_GAP).await;
    };
    assert_eq!(
        (
            held["totalQuantity"].as_i64(),
            held["inUseQuantity"].as_i64(),
            held["availableQuantity"].as_i64(),
        ),
        (Some(1), Some(1), Some(0)),
        "case the hold: the single unit in use leaves none of the total available, got {held}"
    );

    // The holder's attempt out-ran the minute it was allowed, so the SERVICE ended it.
    let holder_detail = until_terminal(&batch, "the holder", &holder, WITHIN).await;
    assert_eq!(
        holder_detail["status"].as_str(),
        Some("FAILED"),
        "case the holder: work past the time its attempt was allowed ends FAILED, \
         got {holder_detail}"
    );
    let reason = holder_detail["statusReason"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    assert!(
        reason.contains("timeout") || reason.contains("timed out"),
        "case the holder: the reason must name the attempt timeout, got {holder_detail}"
    );
    assert_eq!(
        holder_detail["attempts"][0]["statusReason"].as_str(),
        holder_detail["statusReason"].as_str(),
        "case the holder: the attempt reports the same reason it ended for, got {holder_detail}"
    );
    // What the job reports of its OWN work is the deadline the allowance named, measured from
    // the attempt's `startedAt` ("the job timeout time (in seconds) that's measured from the job
    // attempt's startedAt timestamp") — the account of the work the attempt was allowed, which
    // is a different thing from the instant the capacity it held came back.
    let holder_started = holder_detail["startedAt"].as_i64().unwrap_or_else(|| {
        panic!("case the holder: a job whose attempt ran reports startedAt, got {holder_detail}")
    });
    assert_eq!(
        holder_detail["stoppedAt"].as_i64(),
        Some(holder_started + HOLDER_ALLOWANCE_SECONDS * 1_000),
        "case the holder: expected the stop to be the deadline its allowance named, \
         got {holder_detail}"
    );

    // The unit it held goes BACK — a replenishable resource is "available to be re-used after a
    // job completes" — and the waiter, which nothing but the unit was holding up, then runs:
    // from the instant the holder's terminal status was written, and not from the deadline
    // instant that status REPORTS, which is the account of the work the attempt was allowed and
    // nothing this service's clock has to pass.
    let waiter_detail = until_terminal(&batch, "the waiter", &waiter, RELEASED_WITHIN).await;
    assert_eq!(
        waiter_detail["status"].as_str(),
        Some("SUCCEEDED"),
        "case the waiter: a job admitted once the unit came back runs its own program, \
         got {waiter_detail}"
    );
    assert!(
        waiter_detail["startedAt"].as_i64().unwrap_or_default() > 0,
        "case the waiter: a job that was admitted and ran reports when it started, \
         got {waiter_detail}"
    );
    let after = until_resource(&batch, "cr-held", 0).await;
    assert_eq!(
        (
            after["inUseQuantity"].as_i64(),
            after["availableQuantity"].as_i64(),
        ),
        (Some(0), Some(1)),
        "case the hold: the whole total is offered again once both claimants are done, \
         got {after}"
    );
    // A read moves no quantity: the same answer twice.
    let again = describe_resource(&batch, "cr-held").await;
    assert_eq!(
        again["inUseQuantity"], after["inUseQuantity"],
        "case the hold: a second describe reports the same quantity, got {again}"
    );
}

/// Look again until `job_id` reports a terminal status, and answer that `JobDetail`.
async fn until_terminal(batch: &Batch, case: &str, job_id: &str, within: Duration) -> Value {
    let deadline = Instant::now() + within;
    loop {
        let described = describe(batch, &[job_id.to_string()]).await;
        let detail = described
            .get(job_id)
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: expected a JobDetail for {job_id}"));
        if is_terminal(detail["status"].as_str().unwrap_or_default()) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected a terminal status inside {within:?}, last {detail}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}

/// Look again until `reference` reports `in_use` of its quantity in use, and answer that
/// record.
async fn until_resource(batch: &Batch, reference: &str, in_use: i64) -> Value {
    let deadline = Instant::now() + WITHIN;
    loop {
        let described = describe_resource(batch, reference).await;
        if described["inUseQuantity"].as_i64() == Some(in_use) {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {reference}: expected {in_use} of the quantity in use inside {WITHIN:?}, \
             last {described}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}
