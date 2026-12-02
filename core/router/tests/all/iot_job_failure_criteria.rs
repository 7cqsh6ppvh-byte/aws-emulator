// SPDX-License-Identifier: CC0-1.0

//! A job's CRITERIA ABOUT FAILURE, driven end to end: what its `jobExecutionsRetryConfig`
//! and its `abortConfig` do when a device reports that an execution went wrong.
//!
//! The rule under test: when an execution of a job reaches a terminal FAILURE, the job's own
//! criteria decide what happens next, in this order.
//!
//! * `jobExecutionsRetryConfig` — a `RetryCriteria` naming the execution's failure type
//!   (`FAILED`, `TIMED_OUT`, or `ALL`, the values `RetryableFailureType` declares) requeues
//!   the execution for another attempt by its device, up to its `numberOfRetries`; a failure
//!   no criterion covers — a REJECTED report among them, which that enum declares no value
//!   for — stays terminal.
//! * `abortConfig` — a `CANCEL` criterion whose `minNumberOfExecutedThings` and
//!   `thresholdPercentage` the job's own executions both satisfy cancels the JOB (not
//!   force-cancelled) and every execution still waiting in a device's queue, so the rollout
//!   reaches no further device, the cancelled executions leave that device's pending set and
//!   the job's `jobProcessDetails` counts settle on what became of each thing.
//!
//! An execution the retries requeue has NOT failed for the rollout: it is pending again, so
//! it counts towards no abort criterion until its retries are spent.
//!
//! It needs the WHOLE router: the job and its criteria are created and read by the IoT
//! control-plane crate while the device's own report is served by the IoT Jobs data plane, so
//! both halves have to be the same record.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router and its runtime, and the two signed calls this suite drives, are the ones the
// sibling IoT suites already have.
use crate::iot_command_execution_over_reserved_mqtt_topics::{control, jobs_data, ACCOUNT_ID, REGION};
use crate::iot_shadow_reserved_topic_push::on_the_emulator;

/// `POST /things/{thingName}` — the devices a job targets have to be things of the account.
async fn create_thing(router: &MultiServiceRouter, case: &str, thing_name: &str) {
    let (status, _, rendered, _) =
        control(router, "POST", format!("/things/{thing_name}"), "{}".to_string()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateThing({thing_name}) must answer 200, got {status} with {rendered}"
    );
}

/// `PUT /jobs/{jobId}` over `things`, with the criteria the case configures.
async fn create_job(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
    things: &[&str],
    abort: Option<Value>,
    retry: Option<Value>,
) {
    let targets: Vec<String> = things
        .iter()
        .map(|thing_name| format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}"))
        .collect();
    let mut body = json!({
        "targets": targets,
        "targetSelection": "SNAPSHOT",
        "document": r#"{"operation":"install"}"#,
    });
    if let Some(abort) = abort {
        body["abortConfig"] = abort;
    }
    if let Some(retry) = retry {
        body["jobExecutionsRetryConfig"] = retry;
    }
    let (status, _, rendered, _) =
        control(router, "PUT", format!("/jobs/{job_id}"), body.to_string()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateJob({job_id}) must answer 200, got {status} with {rendered}"
    );
}

/// `POST /things/{thingName}/jobs/{jobId}` on the Jobs data plane — the device's own report.
async fn report(
    router: &MultiServiceRouter,
    case: &str,
    thing_name: &str,
    job_id: &str,
    status: &str,
) -> (u16, Value) {
    let (answered, _, rendered, parsed) = jobs_data(
        router,
        "POST",
        format!("/things/{thing_name}/jobs/{job_id}"),
        json!({ "status": status, "includeJobExecutionState": true }).to_string(),
    )
    .await;
    assert!(
        answered == 200 || answered >= 400,
        "case {case:?}: the report on {thing_name} answered {answered} with {rendered}"
    );
    (answered, parsed)
}

/// The device's report, asserted to have been applied.
async fn report_accepted(
    router: &MultiServiceRouter,
    case: &str,
    thing_name: &str,
    job_id: &str,
    status: &str,
) {
    let (answered, body) = report(router, case, thing_name, job_id, status).await;
    assert_eq!(
        answered, 200,
        "case {case:?}: the {status} report on {thing_name} must be applied, got {answered} with \
         {body}"
    );
}

/// `GET /jobs/{jobId}` on the control plane: the job as a reader reports it.
async fn describe_job(router: &MultiServiceRouter, case: &str, job_id: &str) -> Value {
    let (status, _, rendered, parsed) =
        control(router, "GET", format!("/jobs/{job_id}"), String::new()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeJob({job_id}) must answer 200, got {status} with {rendered}"
    );
    parsed
        .get("job")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: DescribeJob answered no job: {rendered}"))
}

/// `GET /things/{thingName}/jobs/{jobId}` on the control plane: one device's execution.
async fn describe_execution(
    router: &MultiServiceRouter,
    case: &str,
    thing_name: &str,
    job_id: &str,
) -> Value {
    let (status, _, rendered, parsed) = control(
        router,
        "GET",
        format!("/things/{thing_name}/jobs/{job_id}"),
        String::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeJobExecution({job_id}, {thing_name}) must answer 200, got \
         {status} with {rendered}"
    );
    parsed
        .get("execution")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: DescribeJobExecution answered none: {rendered}"))
}

/// The job ids a device's own pending set names: `GET /things/{thingName}/jobs` on the Jobs
/// data plane, over both the queued and the in-progress halves.
async fn pending_job_ids(router: &MultiServiceRouter, case: &str, thing_name: &str) -> Vec<String> {
    let (status, _, rendered, parsed) = jobs_data(
        router,
        "GET",
        format!("/things/{thing_name}/jobs"),
        String::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPendingJobExecutions({thing_name}) must answer 200, got {status} with \
         {rendered}"
    );
    ["queuedJobs", "inProgressJobs"]
        .iter()
        .filter_map(|member| parsed.get(*member).and_then(Value::as_array).cloned())
        .flatten()
        .filter_map(|summary| {
            summary
                .get("jobId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// An `abortConfig` with one `CANCEL` criterion.
fn abort_config(failure_type: &str, threshold: f64, minimum: i64) -> Value {
    json!({
        "criteriaList": [{
            "failureType": failure_type,
            "action": "CANCEL",
            "thresholdPercentage": threshold,
            "minNumberOfExecutedThings": minimum,
        }],
    })
}

/// A `jobExecutionsRetryConfig` with one criterion.
fn retry_config(failure_type: &str, retries: i64) -> Value {
    json!({ "criteriaList": [{ "failureType": failure_type, "numberOfRetries": retries }] })
}

/// One row of the abort table.
struct AbortRow {
    case: &'static str,
    job_id: &'static str,
    /// The failure type the single criterion names.
    failure_type: &'static str,
    threshold: f64,
    minimum: i64,
    /// The status the first device reports, which the second device never reaches: its
    /// execution stays QUEUED.
    reported: &'static str,
    /// Whether the criterion must have aborted the job.
    aborts: bool,
}

/// The rows differ along what the rule generalises over: the failure type the criterion
/// names against the one the device reported (its own, another, `ALL`), the threshold
/// percentage (the published maximum, a middling value, one with decimal digits), the minimum
/// number of executed things (its published floor, and one no single report can satisfy), and
/// the terminal status the device reached.
const ABORT_ROWS: &[AbortRow] = &[
    AbortRow {
        case: "a FAILED report under a 50% / 1 thing criterion on FAILED",
        job_id: "abort-failed-half",
        failure_type: "FAILED",
        threshold: 50.0,
        minimum: 1,
        reported: "FAILED",
        aborts: true,
    },
    AbortRow {
        case: "a REJECTED report under an ALL criterion at the maximum threshold",
        job_id: "abort-rejected-all",
        failure_type: "ALL",
        threshold: 100.0,
        minimum: 1,
        reported: "REJECTED",
        aborts: true,
    },
    AbortRow {
        case: "a FAILED report under a criterion naming REJECTED",
        job_id: "abort-other-failure-type",
        failure_type: "REJECTED",
        threshold: 1.0,
        minimum: 1,
        reported: "FAILED",
        aborts: false,
    },
    AbortRow {
        case: "a FAILED report short of the minimum number of executed things",
        job_id: "abort-minimum-not-met",
        failure_type: "FAILED",
        threshold: 10.99,
        minimum: 2,
        reported: "FAILED",
        aborts: false,
    },
    AbortRow {
        case: "a SUCCEEDED report, which is no failure at all",
        job_id: "abort-no-failure",
        failure_type: "ALL",
        threshold: 1.0,
        minimum: 1,
        reported: "SUCCEEDED",
        aborts: false,
    },
];

/// A job whose abort criteria a device's failure satisfies is cancelled with every execution
/// still queued for it; one they do not satisfy keeps rolling out.
#[test]
fn a_jobs_abort_criteria_cancel_the_job_and_the_executions_still_queued() {
    on_the_emulator("iot-job-abort-criteria", |router, runtime| {
        runtime.block_on(async {
            for row in ABORT_ROWS {
                let case = row.case;
                let reporting = format!("{}-first", row.job_id);
                let waiting = format!("{}-second", row.job_id);
                create_thing(&router, case, &reporting).await;
                create_thing(&router, case, &waiting).await;
                create_job(
                    &router,
                    case,
                    row.job_id,
                    &[&reporting, &waiting],
                    Some(abort_config(row.failure_type, row.threshold, row.minimum)),
                    None,
                )
                .await;

                // Both devices start with the job queued for them, and the first takes it up
                // and then reaches the row's terminal status.
                for thing_name in [&reporting, &waiting] {
                    let pending = pending_job_ids(&router, case, thing_name).await;
                    assert!(
                        pending.iter().any(|job_id| job_id == row.job_id),
                        "case {case:?}: {thing_name} must have the job pending, got {pending:?}"
                    );
                }
                if row.reported != "REJECTED" {
                    report_accepted(&router, case, &reporting, row.job_id, "IN_PROGRESS").await;
                }
                report_accepted(&router, case, &reporting, row.job_id, row.reported).await;

                let job = describe_job(&router, case, row.job_id).await;
                let details = job.get("jobProcessDetails").cloned().unwrap_or(Value::Null);
                let sibling = describe_execution(&router, case, &waiting, row.job_id).await;
                let reported = describe_execution(&router, case, &reporting, row.job_id).await;
                let pending = pending_job_ids(&router, case, &waiting).await;
                if row.aborts {
                    assert_eq!(
                        (
                            job.get("status").and_then(Value::as_str),
                            job.get("forceCanceled").and_then(Value::as_bool),
                            sibling.get("status").and_then(Value::as_str),
                            reported.get("status").and_then(Value::as_str),
                        ),
                        (
                            Some("CANCELED"),
                            Some(false),
                            Some("CANCELED"),
                            Some(row.reported)
                        ),
                        "case {case:?}: expected the job and its queued execution cancelled, got \
                         {job} and {sibling}"
                    );
                    assert!(
                        pending.iter().all(|job_id| job_id != row.job_id),
                        "case {case:?}: a cancelled execution leaves the device's pending set, \
                         got {pending:?}"
                    );
                    // The counts settle on what became of each thing: one thing in the
                    // failure the device reported, one cancelled with the job, none queued.
                    let counted = |member: &str| details.get(member).and_then(Value::as_i64);
                    let failure_member = match row.reported {
                        "REJECTED" => "numberOfRejectedThings",
                        _ => "numberOfFailedThings",
                    };
                    assert_eq!(
                        (
                            counted(failure_member),
                            counted("numberOfCanceledThings"),
                            counted("numberOfQueuedThings"),
                        ),
                        (Some(1), Some(1), Some(0)),
                        "case {case:?}: expected the process details of an aborted job, got \
                         {details}"
                    );
                } else {
                    assert_eq!(
                        (
                            job.get("status").and_then(Value::as_str),
                            sibling.get("status").and_then(Value::as_str),
                        ),
                        (Some("IN_PROGRESS"), Some("QUEUED")),
                        "case {case:?}: expected the rollout to continue, got {job} and {sibling}"
                    );
                    assert!(
                        pending.iter().any(|job_id| job_id == row.job_id),
                        "case {case:?}: the queued execution stays pending, got {pending:?}"
                    );
                }
                // Every job reports the criteria it was created with, whatever became of it.
                let criteria = job
                    .get("abortConfig")
                    .and_then(|config| config.get("criteriaList"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                assert_eq!(
                    criteria.len(),
                    1,
                    "case {case:?}: expected the job to report its abort criteria, got {job}"
                );
                assert_eq!(
                    (
                        criteria[0].get("failureType").and_then(Value::as_str),
                        criteria[0].get("action").and_then(Value::as_str),
                        criteria[0]
                            .get("minNumberOfExecutedThings")
                            .and_then(Value::as_i64),
                    ),
                    (Some(row.failure_type), Some("CANCEL"), Some(row.minimum)),
                    "case {case:?}: expected the criterion as created, got {}",
                    criteria[0]
                );
            }
        });
    });
}

/// One row of the retry table.
struct RetryRow {
    case: &'static str,
    job_id: &'static str,
    /// The failure type the single retry criterion names.
    failure_type: &'static str,
    /// How many retries it allows.
    retries: i64,
    /// The status the device reports.
    reported: &'static str,
    /// Whether that report must requeue the execution.
    requeues: bool,
}

/// The rows differ along what the rule generalises over: the failure type the criterion names
/// against the one reported (its own, another, `ALL`), the number of retries it allows (the
/// floor of `range 0..10`, and one), and the terminal status the device reached — including
/// the REJECTED report `RetryableFailureType` declares no value for, which no criterion can
/// cover.
const RETRY_ROWS: &[RetryRow] = &[
    RetryRow {
        case: "a FAILED report under a criterion on FAILED with one retry",
        job_id: "retry-failed-once",
        failure_type: "FAILED",
        retries: 1,
        reported: "FAILED",
        requeues: true,
    },
    RetryRow {
        case: "a FAILED report under an ALL criterion",
        job_id: "retry-all",
        failure_type: "ALL",
        retries: 1,
        reported: "FAILED",
        requeues: true,
    },
    RetryRow {
        case: "a REJECTED report under an ALL criterion",
        job_id: "retry-rejected",
        failure_type: "ALL",
        retries: 1,
        reported: "REJECTED",
        requeues: false,
    },
    RetryRow {
        case: "a FAILED report under a criterion naming TIMED_OUT",
        job_id: "retry-other-failure-type",
        failure_type: "TIMED_OUT",
        retries: 1,
        reported: "FAILED",
        requeues: false,
    },
    RetryRow {
        case: "a FAILED report under a criterion allowing no retry at all",
        job_id: "retry-none-allowed",
        failure_type: "FAILED",
        retries: 0,
        reported: "FAILED",
        requeues: false,
    },
    RetryRow {
        case: "a SUCCEEDED report, which is no failure at all",
        job_id: "retry-succeeded",
        failure_type: "ALL",
        retries: 1,
        reported: "SUCCEEDED",
        requeues: false,
    },
];

/// A failure a job's retry criteria cover is requeued for another attempt, counted against
/// the retries the criterion allows; one they do not cover stays terminal.
#[test]
fn a_jobs_retry_criteria_requeue_the_failures_they_cover_until_the_retries_are_spent() {
    on_the_emulator("iot-job-retry-criteria", |router, runtime| {
        runtime.block_on(async {
            for row in RETRY_ROWS {
                let case = row.case;
                let thing_name = format!("{}-device", row.job_id);
                create_thing(&router, case, &thing_name).await;
                create_job(
                    &router,
                    case,
                    row.job_id,
                    &[&thing_name],
                    None,
                    Some(retry_config(row.failure_type, row.retries)),
                )
                .await;
                if row.reported != "REJECTED" {
                    report_accepted(&router, case, &thing_name, row.job_id, "IN_PROGRESS").await;
                }
                report_accepted(&router, case, &thing_name, row.job_id, row.reported).await;

                let execution = describe_execution(&router, case, &thing_name, row.job_id).await;
                let expected = if row.requeues { "QUEUED" } else { row.reported };
                assert_eq!(
                    execution.get("status").and_then(Value::as_str),
                    Some(expected),
                    "case {case:?}: expected the execution in {expected}, got {execution}"
                );
                let pending = pending_job_ids(&router, case, &thing_name).await;
                assert_eq!(
                    pending.iter().any(|job_id| job_id == row.job_id),
                    row.requeues,
                    "case {case:?}: expected the device's pending set to carry the job: {}, got \
                     {pending:?}",
                    row.requeues
                );

                // A requeued execution has another attempt to take, and the retries are
                // SPENT by it: the next failure of the same kind is terminal.
                if row.requeues {
                    report_accepted(&router, case, &thing_name, row.job_id, "IN_PROGRESS").await;
                    report_accepted(&router, case, &thing_name, row.job_id, row.reported).await;
                    let execution =
                        describe_execution(&router, case, &thing_name, row.job_id).await;
                    assert_eq!(
                        execution.get("status").and_then(Value::as_str),
                        Some(row.reported),
                        "case {case:?}: expected the second failure terminal, got {execution}"
                    );
                    let pending = pending_job_ids(&router, case, &thing_name).await;
                    assert!(
                        pending.iter().all(|job_id| job_id != row.job_id),
                        "case {case:?}: a terminal execution is no longer pending, got {pending:?}"
                    );
                }
                // The job reports the retry configuration it was created with.
                let job = describe_job(&router, case, row.job_id).await;
                let criteria = job
                    .get("jobExecutionsRetryConfig")
                    .and_then(|config| config.get("criteriaList"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                assert_eq!(
                    criteria.len(),
                    1,
                    "case {case:?}: expected the job to report its retry criteria, got {job}"
                );
                assert_eq!(
                    (
                        criteria[0].get("failureType").and_then(Value::as_str),
                        criteria[0].get("numberOfRetries").and_then(Value::as_i64),
                    ),
                    (Some(row.failure_type), Some(row.retries)),
                    "case {case:?}: expected the criterion as created, got {}",
                    criteria[0]
                );
            }
        });
    });
}

/// An execution the retries requeue counts towards no abort criterion: the job keeps rolling
/// out until the retries are spent, and the failure that spends them aborts it.
#[test]
fn an_execution_its_retries_requeue_counts_towards_no_abort_until_they_are_spent() {
    const CASE: &str = "a job configuring both a retry and an abort criterion";
    const JOB_ID: &str = "retry-then-abort";

    on_the_emulator("iot-job-retry-then-abort", |router, runtime| {
        runtime.block_on(async {
            let reporting = format!("{JOB_ID}-first");
            let waiting = format!("{JOB_ID}-second");
            create_thing(&router, CASE, &reporting).await;
            create_thing(&router, CASE, &waiting).await;
            create_job(
                &router,
                CASE,
                JOB_ID,
                &[&reporting, &waiting],
                Some(abort_config("FAILED", 50.0, 1)),
                Some(retry_config("FAILED", 1)),
            )
            .await;

            // The FIRST failure is requeued, so the job is still rolling out and the other
            // device's execution is still queued for it.
            report_accepted(&router, CASE, &reporting, JOB_ID, "IN_PROGRESS").await;
            report_accepted(&router, CASE, &reporting, JOB_ID, "FAILED").await;
            let job = describe_job(&router, CASE, JOB_ID).await;
            let requeued = describe_execution(&router, CASE, &reporting, JOB_ID).await;
            let sibling = describe_execution(&router, CASE, &waiting, JOB_ID).await;
            assert_eq!(
                (
                    job.get("status").and_then(Value::as_str),
                    requeued.get("status").and_then(Value::as_str),
                    sibling.get("status").and_then(Value::as_str),
                ),
                (Some("IN_PROGRESS"), Some("QUEUED"), Some("QUEUED")),
                "case {CASE:?}: a retried failure aborts nothing, got {job}, {requeued} and \
                 {sibling}"
            );

            // The failure that SPENDS the retries is the one the abort criterion counts.
            report_accepted(&router, CASE, &reporting, JOB_ID, "IN_PROGRESS").await;
            report_accepted(&router, CASE, &reporting, JOB_ID, "FAILED").await;
            let job = describe_job(&router, CASE, JOB_ID).await;
            let failed = describe_execution(&router, CASE, &reporting, JOB_ID).await;
            let sibling = describe_execution(&router, CASE, &waiting, JOB_ID).await;
            assert_eq!(
                (
                    job.get("status").and_then(Value::as_str),
                    job.get("forceCanceled").and_then(Value::as_bool),
                    failed.get("status").and_then(Value::as_str),
                    sibling.get("status").and_then(Value::as_str),
                ),
                (
                    Some("CANCELED"),
                    Some(false),
                    Some("FAILED"),
                    Some("CANCELED")
                ),
                "case {CASE:?}: the failure that spent the retries must abort the job, got {job}, \
                 {failed} and {sibling}"
            );
        });
    });
}
