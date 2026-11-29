// SPDX-License-Identifier: CC0-1.0

//! What a task execution owes falls due on the CLOCK, and on nothing else.
//!
//! RULE: every step a run of a transfer task owes — the phase it walks to next, the end
//! that frees its task, and the start of the run queued behind it — is owed at an instant
//! recorded when that run started, measured against the clock this emulator keeps
//! ([`service_common::clock`]). So a step falls due when the clock reaches it and at no
//! other time: with the clock held still, every status stays where it stands however many
//! times, and through whichever operation, it is read; one span moves a run on by exactly
//! one step; and the run queued behind another is scheduled from the instant that run
//! ENDED rather than from the instant somebody looked.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, and nothing waits for time
//! to pass: a case that needs a span crossed moves the clock across it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// How long each step of a run takes, as this service's own `state::TRANSITION_SPAN`
/// declares it: one span per phase, and one before a queued run launches.
const TRANSITION_SPAN: Duration =
    service_com_amazonaws_datasync_fmrsservice::state::TRANSITION_SPAN;

/// How many times a case reads a status that must not move: more than one, so a status that
/// moved because it was READ rather than because the clock did fails the case.
const REPEATED_READS: usize = 4;

/// The slack allowed when two timestamps the service itself reported are compared, in
/// seconds. The derivation is exact; the slack is for the precision an epoch-second
/// timestamp loses as a JSON number, and nothing here measures the host.
const TIMESTAMP_SLACK: f64 = 1e-3;

/// A router with just this service mounted, and the engine whose clock the case drives.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(Arc::clone(&engine)),
    );
    // Every case decides its own time: with the clock held still nothing this service owes
    // falls due until the case moves it, so no status here can depend on how fast the host
    // ran the request before it.
    service_common::clock::stop(&*engine).expect("the in-memory engine holds a clock");
    (router, engine)
}

/// Move this emulator's clock on by `span`, which is how a case crosses a span a step is
/// owed after instead of waiting for it.
fn move_the_clock(engine: &engine::InMemoryEngine, span: Duration) {
    service_common::clock::advance(engine, span).expect("the in-memory engine holds a clock");
}

/// One `awsJson1_1` call, returning the HTTP status and the parsed response body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("FmrsService.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDDATASYNCTEST/20260101/{SIGNED_REGION}\
                 /datasync/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// A call that must succeed, returning its body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// A required string member of a response body.
fn string(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// A timestamp member of a response body, as the fractional epoch seconds the wire carries.
fn timestamp(body: &Value, member: &str, case: &str) -> f64 {
    body[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} timestamp, got {body}"))
}

/// A task between two fresh Amazon S3 locations, created and returned by ARN.
async fn create_task(router: &MultiServiceRouter, name: &str) -> String {
    let mut arns = Vec::new();
    for side in ["source", "destination"] {
        let created = ok(
            router,
            "CreateLocationS3",
            json!({
                "S3BucketArn": format!("arn:aws:s3:::{name}-{side}"),
                "S3Config": {
                    "BucketAccessRoleArn": "arn:aws:iam::000000000000:role/datasync"
                },
            }),
            name,
        )
        .await;
        arns.push(string(&created, "LocationArn", name));
    }
    let created = ok(
        router,
        "CreateTask",
        json!({
            "SourceLocationArn": arns[0],
            "DestinationLocationArn": arns[1],
            "Name": name,
        }),
        name,
    )
    .await;
    string(&created, "TaskArn", name)
}

/// Start a run of `task_arn`, returning its `TaskExecutionArn`.
async fn start_run(router: &MultiServiceRouter, task_arn: &str, case: &str) -> String {
    let started = ok(router, "StartTaskExecution", json!({ "TaskArn": task_arn }), case).await;
    string(&started, "TaskExecutionArn", case)
}

/// The status `DescribeTaskExecution` reports for one run.
async fn run_status(router: &MultiServiceRouter, execution_arn: &str, case: &str) -> String {
    let described = ok(
        router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": execution_arn }),
        case,
    )
    .await;
    string(&described, "Status", case)
}

/// The status `DescribeTask` reports for one task.
async fn task_status(router: &MultiServiceRouter, task_arn: &str, case: &str) -> String {
    let described = ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await;
    string(&described, "Status", case)
}

/// The status the `ListTaskExecutions` summary of `task_arn` reports for `execution_arn`.
async fn listed_status(
    router: &MultiServiceRouter,
    task_arn: &str,
    execution_arn: &str,
    case: &str,
) -> String {
    let page = ok(
        router,
        "ListTaskExecutions",
        json!({ "TaskArn": task_arn }),
        case,
    )
    .await;
    let entry = page["TaskExecutions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a TaskExecutions list, got {page}"))
        .iter()
        .find(|entry| entry["TaskExecutionArn"].as_str() == Some(execution_arn))
        .unwrap_or_else(|| panic!("case {case:?}: {execution_arn} is not listed in {page}"))
        .clone();
    string(&entry, "Status", case)
}

/// Where a run stands after `spans` of this service's own span have been crossed, and the
/// status its task then reports: one span per phase, and the task is busy until the run ends.
struct Step {
    spans: u32,
    run: &'static str,
    task: &'static str,
}

/// One row per step the clock carries a run through, which is every value of the modelled
/// `TaskExecutionStatus` a run that does its work reaches (`LAUNCHING`, `PREPARING`,
/// `TRANSFERRING`, `VERIFYING`, `SUCCESS`), with the modelled `TaskStatus` each leaves its
/// task in.
const STEPS: [Step; 5] = [
    Step { spans: 0, run: "LAUNCHING", task: "RUNNING" },
    Step { spans: 1, run: "PREPARING", task: "RUNNING" },
    Step { spans: 2, run: "TRANSFERRING", task: "RUNNING" },
    Step { spans: 3, run: "VERIFYING", task: "RUNNING" },
    Step { spans: 4, run: "SUCCESS", task: "AVAILABLE" },
];

/// A run moves on when the CLOCK moves and at no other time: at each step of the walk every
/// operation that reports the run agrees on where it stands, and reading it again — through
/// any of them — leaves it exactly there.
#[tokio::test]
async fn a_run_stays_where_the_clock_left_it_however_often_it_is_read() {
    let (router, engine) = service();
    let task_arn = create_task(&router, "clock-walk").await;
    let execution_arn = start_run(&router, &task_arn, "clock-walk").await;

    let mut crossed = 0;
    for step in &STEPS {
        while crossed < step.spans {
            move_the_clock(&engine, TRANSITION_SPAN);
            crossed += 1;
        }
        let case = format!("{spans} spans past the start", spans = step.spans);
        for read in 1..=REPEATED_READS {
            assert_eq!(
                run_status(&router, &execution_arn, &case).await,
                step.run,
                "case {case:?}: read {read} of the run must report {expected:?}",
                expected = step.run
            );
            assert_eq!(
                listed_status(&router, &task_arn, &execution_arn, &case).await,
                step.run,
                "case {case:?}: read {read} of the run's list entry must report {expected:?}",
                expected = step.run
            );
            assert_eq!(
                task_status(&router, &task_arn, &case).await,
                step.task,
                "case {case:?}: read {read} of the task must report {expected:?}",
                expected = step.task
            );
        }
    }
}

/// The run queued behind another is scheduled from the instant that run ENDED: it launches
/// one span after the end of the run ahead of it, whenever anybody looks.
#[tokio::test]
async fn a_queued_run_launches_one_span_after_the_run_ahead_of_it_ended() {
    let case = "two runs of one task";
    let (router, engine) = service();
    let task_arn = create_task(&router, "clock-queue").await;
    let ahead = start_run(&router, &task_arn, case).await;
    let queued = start_run(&router, &task_arn, case).await;

    // A task runs one execution at a time, so the second is waiting rather than running,
    // and nothing it owes is scheduled yet: it has no launch time at all.
    for read in 1..=REPEATED_READS {
        assert_eq!(
            run_status(&router, &queued, case).await,
            "QUEUED",
            "case {case:?}: read {read} of the run behind one under way must report QUEUED"
        );
        assert_eq!(
            task_status(&router, &task_arn, case).await,
            "QUEUED",
            "case {case:?}: read {read} of a task whose latest run is queued must report QUEUED"
        );
    }
    let waiting = ok(
        &router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": queued }),
        case,
    )
    .await;
    assert!(
        waiting["LaunchTime"].is_null(),
        "case {case:?}: a run still in its task's queue has not launched, got {waiting}"
    );

    // Cross the whole of the run ahead: it ends, which is what starts the one behind it.
    for _ in 0..STEPS.len() - 1 {
        move_the_clock(&engine, TRANSITION_SPAN);
    }
    let finished = ok(
        &router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": ahead }),
        case,
    )
    .await;
    assert_eq!(
        string(&finished, "Status", case),
        "SUCCESS",
        "case {case:?}: the run ahead must have ended, got {finished}"
    );
    assert_eq!(
        run_status(&router, &queued, case).await,
        "LAUNCHING",
        "case {case:?}: the run behind it launches where that run ended"
    );

    // Its phases fall due from that end, so the walk the first run made is the walk this
    // one makes — one span per step, from the end of the run ahead of it.
    let mut crossed = 0;
    for step in &STEPS {
        while crossed < step.spans {
            move_the_clock(&engine, TRANSITION_SPAN);
            crossed += 1;
        }
        let step_case = format!("{spans} spans past the end of the run ahead", spans = step.spans);
        assert_eq!(
            run_status(&router, &queued, &step_case).await,
            step.run,
            "case {step_case:?}: the queued run must report {expected:?}",
            expected = step.run
        );
    }

    let launched = ok(
        &router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": queued }),
        case,
    )
    .await;
    let launch_time = timestamp(&launched, "LaunchTime", case);
    let ahead_end = timestamp(&finished, "EndTime", case);
    let expected = ahead_end + TRANSITION_SPAN.as_secs_f64();
    assert!(
        (launch_time - expected).abs() <= TIMESTAMP_SLACK,
        "case {case:?}: the queued run launches one span after {ahead_end}, expected \
         {expected} but got {launch_time}"
    );
    // "For queued tasks, LaunchTime is typically later than StartTime because previously
    // queued tasks must finish running before newer tasks can begin"
    // (`DescribeTaskExecutionOutput$LaunchTime`).
    let start_time = timestamp(&launched, "StartTime", case);
    assert!(
        launch_time > start_time,
        "case {case:?}: a queued run launches after it was asked for, got a start of \
         {start_time} and a launch of {launch_time}"
    );
    assert_eq!(
        task_status(&router, &task_arn, case).await,
        "AVAILABLE",
        "case {case:?}: both runs have ended, so the task is free again"
    );
}
