// SPDX-License-Identifier: CC0-1.0

//! What the ATTEMPT NUMBER AWS Batch sets in a retried job's container decides, end to end
//! over the wire.
//!
//! RULE under test: every attempt of a job is an independent execution of the one program its
//! container declares, performed with the reserved attempt-number variable set to the 1-based
//! number of THAT attempt — `RetryStrategy$attempts` is "the number of times to move a job to
//! the `RUNNABLE` status ... If the value of `attempts` is greater than one, the job is retried
//! on failure the same number of attempts as the value", and
//! `ContainerProperties$environment` reserves the `AWS_BATCH` prefix ("this naming convention
//! is reserved for variables that Batch sets"). So a program keyed on that number ends each
//! attempt with a status of its own: `RetryStrategy$evaluateOnExit` ("array of up to 5 objects
//! that specify the conditions where jobs are retried or failed") is read against the exit
//! status THAT attempt produced, `JobDetail$attempts` reports one `AttemptDetail` per
//! execution carrying its own `AttemptContainerDetail$exitCode` ("the exit code for the job
//! attempt. A non-zero exit code is considered failed"), its own
//! `AttemptContainerDetail$taskArn` and its own `AttemptContainerDetail$logStreamName` ("each
//! container attempt receives a log stream name when they reach the `RUNNING` status") holding
//! only the lines that attempt printed, and the job's terminal `JobStatus` is the one the LAST
//! attempt's exit status decides.
//!
//! The rows differ along what the rule generalises over: which attempt the program first stops
//! failing at, whether its exit status is constant or computed from the attempt number, how
//! large the `attempts` budget is and whether it is spent, which `evaluateOnExit` entry the
//! attempt's own status matches (a `RETRY`, a later `EXIT`, or none at all), and whether the
//! job carries a retry strategy at all.
//!
//! Sources: `smithy_query(query="shape",shape="RetryStrategy,EvaluateOnExit")`,
//! `smithy_query(query="shape",shape="AttemptDetail,AttemptContainerDetail")` and
//! `smithy_query(query="shape",shape="JobStatus")`.
//!
//! Where a placed job's stream LIVES is another rule, pinned in `job_log_streams.rs`, and
//! which `evaluateOnExit` entry decides a failure is pinned in `job_retry_strategy.rs`; what
//! this suite adds is that each attempt RUNS with its own attempt number, so one job's
//! attempts can differ from one another.

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::array_jobs_and_placement::managed_compute_environment;
use crate::job_lifecycle::{describe_job, job_queue, until_status, Batch};

/// The terminal `JobStatus` values, spelled out rather than imported so a wrong constant in
/// the implementation cannot make this suite pass. Source:
/// `smithy_query(query="shape",shape="JobStatus")`.
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// The reserved variable a container reads its own attempt number from. Source: the AWS Batch
/// User Guide's reserved variables, under `ContainerProperties$environment`'s "This naming
/// convention is reserved for variables that Batch sets".
const ATTEMPT_VARIABLE: &str = "AWS_BATCH_JOB_ATTEMPT";

/// The log group the jobs' `awslogs` configuration delivers to, created through CloudWatch
/// Logs' own API before anything is submitted.
const LOG_GROUP: &str = "/emulator/batch/retry-attempt";

/// How many times a poll looks before it gives up. Each clock-owed move falls due
/// `state::JOB_PHASE_MILLIS` after the one before it and a retried job makes a handful of them
/// PER ATTEMPT, so this is many spans of headroom even on a loaded host. Only the loop's
/// CONDITION decides when it stops.
const POLLS: usize = 2_000;

/// How long one look waits before the next, well under one clock-owed span.
fn poll_interval() -> Duration {
    let span = u64::try_from(state::JOB_PHASE_MILLIS).unwrap_or(500);
    Duration::from_millis((span / 10).max(5))
}

/// One row: the program a job's container runs, the strategy the job carries, and what its
/// attempts must then report.
struct Row {
    case: &'static str,
    /// The program every attempt runs, as the `sh -c` text of its container's command. Each
    /// one prints `ATTEMPT=<n>` from the reserved variable before deciding its exit status.
    program: &'static str,
    /// The `retryStrategy` the job definition carries, or `Value::Null` for a job with none.
    strategy: fn() -> Value,
    /// The exit status each attempt must report, in order — so the LENGTH is how many attempts
    /// the job must have had.
    exit_codes: &'static [i64],
    /// The terminal `JobStatus` the job must reach.
    status: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a program that fails on its first attempt only, matched by a RETRY",
        program: "echo ATTEMPT=$AWS_BATCH_JOB_ATTEMPT; \
                  [ \"$AWS_BATCH_JOB_ATTEMPT\" = \"1\" ] && exit 42; exit 0",
        strategy: || {
            json!({
                "attempts": 2,
                "evaluateOnExit": [
                    {"onExitCode": "42", "action": "RETRY"},
                    {"onReason": "*", "action": "EXIT"},
                ],
            })
        },
        exit_codes: &[42, 0],
        status: SUCCEEDED,
    },
    Row {
        case: "a program that keeps failing until its third attempt, inside a larger budget",
        program: "echo ATTEMPT=$AWS_BATCH_JOB_ATTEMPT; \
                  [ \"$AWS_BATCH_JOB_ATTEMPT\" -lt 3 ] && exit 7; exit 0",
        strategy: || json!({"attempts": 4, "evaluateOnExit": [{"onExitCode": "7", "action": "RETRY"}]}),
        exit_codes: &[7, 7, 0],
        status: SUCCEEDED,
    },
    Row {
        case: "a program whose exit status IS the attempt number it read, up to the budget",
        program: "echo ATTEMPT=$AWS_BATCH_JOB_ATTEMPT; exit $((AWS_BATCH_JOB_ATTEMPT))",
        strategy: || json!({"attempts": 3, "evaluateOnExit": [{"onExitCode": "*", "action": "RETRY"}]}),
        exit_codes: &[1, 2, 3],
        status: FAILED,
    },
    Row {
        case: "the status the second attempt produces matches an EXIT, leaving the budget unspent",
        program: "echo ATTEMPT=$AWS_BATCH_JOB_ATTEMPT; \
                  [ \"$AWS_BATCH_JOB_ATTEMPT\" = \"1\" ] && exit 42; exit 9",
        strategy: || {
            json!({
                "attempts": 5,
                "evaluateOnExit": [
                    {"onExitCode": "42", "action": "RETRY"},
                    {"onExitCode": "9", "action": "EXIT"},
                ],
            })
        },
        exit_codes: &[42, 9],
        status: FAILED,
    },
    Row {
        case: "a job with no retry strategy at all, whose one attempt reads 1",
        program: "echo ATTEMPT=$AWS_BATCH_JOB_ATTEMPT",
        strategy: || Value::Null,
        exit_codes: &[0],
        status: SUCCEEDED,
    },
];

/// `containerProperties` running `program` under `sh -c`, delivering its output to
/// [`LOG_GROUP`] through the `awslogs` driver.
fn container_running(program: &str) -> Value {
    json!({
        "image": "busybox",
        "command": ["sh", "-c", program],
        "resourceRequirements": [
            {"type": "VCPU", "value": "1"},
            {"type": "MEMORY", "value": "512"},
        ],
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {"awslogs-group": LOG_GROUP},
        },
    })
}

/// Register a `container` job definition called `name` running `program`, carrying
/// `strategy` when one is given; answers its ARN.
async fn definition(batch: &Batch, name: &str, program: &str, strategy: Option<&Value>) -> String {
    let mut body = json!({
        "jobDefinitionName": name,
        "type": "container",
        "containerProperties": container_running(program),
    });
    if let Some(strategy) = strategy {
        body["retryStrategy"] = strategy.clone();
    }
    let answered = batch.ok("/v1/registerjobdefinition", body).await;
    answered["jobDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case register {name}: expected an ARN, got {answered}"))
        .to_string()
}

/// Submit one job called `name` against `definition_arn` on `queue`; answers its id.
async fn submit(batch: &Batch, queue: &str, definition_arn: &str, name: &str) -> String {
    let answered = batch
        .ok(
            "/v1/submitjob",
            json!({
                "jobName": name,
                "jobQueue": queue,
                "jobDefinition": definition_arn,
            }),
        )
        .await;
    answered["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case submit {name}: expected a jobId, got {answered}"))
        .to_string()
}

/// The messages CloudWatch Logs holds in `stream`, oldest first — and none at all for a
/// stream it does not hold yet.
async fn delivered(batch: &Batch, stream: &str) -> Vec<String> {
    let (status, body) = batch
        .logs(
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream,
                "startFromHead": true,
            }),
        )
        .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Poll until `stream` holds at least one line, then answer every line it holds.
async fn until_delivered(batch: &Batch, case: &str, stream: &str) -> Vec<String> {
    for _ in 0..POLLS {
        let held = delivered(batch, stream).await;
        if !held.is_empty() {
            return held;
        }
        tokio::time::sleep(poll_interval()).await;
    }
    panic!("case {case}: expected {stream:?} to hold the line its container printed, got nothing");
}

/// Poll until `DescribeJobs` reports `wanted` attempts for `job_id`, then answer the detail;
/// a job that reached its terminal status is reported with every attempt it had.
async fn until_attempts(batch: &Batch, case: &str, job_id: &str, wanted: usize) -> Value {
    let mut detail = Value::Null;
    for _ in 0..POLLS {
        detail = describe_job(batch, job_id).await;
        if detail["attempts"].as_array().map(Vec::len) == Some(wanted) {
            return detail;
        }
        tokio::time::sleep(poll_interval()).await;
    }
    panic!("case {case}: expected {wanted} attempt(s), got {detail}");
}

/// RULE: each attempt of a job runs the one declared program with its OWN attempt number, so
/// the exit status, the retry decision, the attempt record and the log stream of every attempt
/// follow from that number — and the job's terminal status is the last attempt's outcome.
#[tokio::test]
async fn each_attempt_runs_the_declared_program_with_its_own_attempt_number() {
    let batch = Batch::new();
    let (status, body) = batch
        .logs("CreateLogGroup", json!({"logGroupName": LOG_GROUP}))
        .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup {LOG_GROUP:?} answered {status} {body}"
    );
    let environment =
        managed_compute_environment(&batch, "ce-retry-attempt", state::STATE_ENABLED).await;
    let queue_arn = job_queue(&batch, "q-retry-attempt", &environment).await;

    // Every row's job is submitted FIRST and read after, so the rows' attempts run beside each
    // other rather than one table-length wait after another. The environment's `maxvCpus`
    // holds far more than these jobs reserve, so none of them waits for another.
    let mut submitted: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let strategy = (row.strategy)();
        let strategy = (!strategy.is_null()).then_some(strategy);
        let definition_arn = definition(
            &batch,
            &format!("jd-retry-attempt-{index}"),
            row.program,
            strategy.as_ref(),
        )
        .await;
        submitted.push(
            submit(
                &batch,
                &queue_arn,
                &definition_arn,
                &format!("j-retry-attempt-{index}"),
            )
            .await,
        );
    }

    for (row, job_id) in ROWS.iter().zip(&submitted) {
        let case = row.case;
        let detail = until_status(&batch, case, job_id, row.status).await;
        assert_eq!(
            detail["status"].as_str(),
            Some(row.status),
            "case {case}: expected the job to end {}, got {detail}",
            row.status
        );
        // The last attempt's outcome is the job's own.
        let last = *row
            .exit_codes
            .last()
            .expect("every row states at least one attempt");
        assert_eq!(
            detail["container"]["exitCode"].as_i64(),
            Some(last),
            "case {case}: the job reports the exit status of its last run, got {detail}"
        );

        let detail = until_attempts(&batch, case, job_id, row.exit_codes.len()).await;
        let attempts = detail["attempts"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            attempts.len(),
            row.exit_codes.len(),
            "case {case}: expected one attempt per execution, got {detail}"
        );

        let mut tasks: Vec<String> = Vec::new();
        let mut streams: Vec<String> = Vec::new();
        for (index, attempt) in attempts.iter().enumerate() {
            let attempt_case = format!("{case}: attempt {}", index + 1);
            assert_eq!(
                attempt["container"]["exitCode"].as_i64(),
                Some(row.exit_codes[index]),
                "case {attempt_case}: expected the status this attempt's own run produced, \
                 got {attempt}"
            );
            assert!(
                attempt["startedAt"].as_i64().unwrap_or_default() > 0,
                "case {attempt_case}: an attempt whose container ran reports when it started, \
                 got {attempt}"
            );
            assert!(
                attempt["stoppedAt"].as_i64().unwrap_or_default() > 0,
                "case {attempt_case}: an attempt that has ended reports when it stopped, got \
                 {attempt}"
            );
            let task = attempt["container"]["taskArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {attempt_case}: an attempt names its own task, got {attempt}")
                })
                .to_string();
            let stream = attempt["container"]["logStreamName"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {attempt_case}: an attempt names its own stream, got {attempt}")
                })
                .to_string();

            // What this attempt's container PRINTED is the attempt number the service set for
            // it: the 1-based position of this attempt in the job's own list.
            let printed = until_delivered(&batch, &attempt_case, &stream).await;
            let wanted = format!("ATTEMPT={}", index + 1);
            assert_eq!(
                printed,
                vec![wanted.clone()],
                "case {attempt_case}: expected this attempt's stream to hold exactly the one \
                 line its run printed from {ATTEMPT_VARIABLE} ({wanted:?}), got {printed:?}"
            );
            tasks.push(task);
            streams.push(stream);
        }

        // Each attempt is its OWN execution, so each was placed as its own task and wrote to
        // its own stream.
        for (what, values) in [("task", tasks), ("log stream", streams)] {
            let total = values.len();
            let mut unique = values.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(
                unique.len(),
                total,
                "case {case}: every attempt must report its own {what}, got {values:?}"
            );
        }
    }
}
