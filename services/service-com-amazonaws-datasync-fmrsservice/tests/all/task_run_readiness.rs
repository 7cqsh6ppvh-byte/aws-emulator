// SPDX-License-Identifier: CC0-1.0

//! When a transfer task is ready to run, and what a start does when it is already running.
//!
//! RULE: `CreateTask` makes every check DataSync makes while a task is being created — it
//! resolves both locations, assumes every role the configuration names and refuses a
//! contradictory set of options — so a task it accepted is validated: its FIRST read reports
//! the ready status (`AVAILABLE`), and a run starts on it without waiting for anything. A
//! task runs one execution at a time, so a start while a run is under way does not fail:
//! unless the options in effect for that run turn queueing off (`TaskQueueing` is "`ENABLED`
//! by default"), the new execution is accepted `QUEUED` and launches when the run ahead of it
//! ends — which is why the model documents `LaunchTime` as "typically later than `StartTime`"
//! for a queued run.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// The canonical account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// How long a poll loop waits for the condition it looks for before giving up. Generous on
/// purpose: every case waits for a CONDITION, never for a fixed time, so a loaded host only
/// polls more often.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The slack allowed when two instants the service itself reported are compared, in seconds:
/// the wire carries them as fractional epoch seconds, so an exact comparison would turn a
/// rounding difference into a failure.
const INSTANT_SLACK: f64 = 0.001;

/// A router with just this service mounted on a fresh engine.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(engine),
    );
    router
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
fn instant(body: &Value, member: &str, case: &str) -> f64 {
    body[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} timestamp, got {body}"))
}

/// An S3 location of its own, created and returned by ARN.
async fn create_location(router: &MultiServiceRouter, bucket: &str, case: &str) -> String {
    let created = ok(
        router,
        "CreateLocationS3",
        json!({
            "S3BucketArn": format!("arn:aws:s3:::{bucket}"),
            "S3Config": { "BucketAccessRoleArn": "arn:aws:iam::000000000000:role/datasync" },
        }),
        case,
    )
    .await;
    string(&created, "LocationArn", case)
}

/// A task between two freshly created locations, with `extra` merged into the request.
async fn create_task(
    router: &MultiServiceRouter,
    index: usize,
    extra: &Value,
    case: &str,
) -> String {
    let source = create_location(router, &format!("run-source-{index}"), case).await;
    let destination = create_location(router, &format!("run-destination-{index}"), case).await;
    let mut request = json!({
        "SourceLocationArn": source,
        "DestinationLocationArn": destination,
    });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            request[member] = value.clone();
        }
    }
    let created = ok(router, "CreateTask", request, case).await;
    let task_arn = string(&created, "TaskArn", case);
    let prefix = format!("arn:aws:datasync:{SIGNED_REGION}:{ACCOUNT}:task/task-");
    assert!(
        task_arn.starts_with(&prefix) && task_arn[prefix.len()..].len() == 17,
        "case {case:?}: expected a task ARN starting {prefix:?} with a 17-character id, \
         got {task_arn:?}"
    );
    task_arn
}

/// `DescribeTask` for one task.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await
}

/// `DescribeTaskExecution` for one execution.
async fn describe_execution(
    router: &MultiServiceRouter,
    execution_arn: &str,
    case: &str,
) -> Value {
    ok(
        router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": execution_arn }),
        case,
    )
    .await
}

/// Assert an execution ARN is the modelled `TaskExecutionArn`: its task's own ARN plus
/// `/execution/exec-` and a 17-character hexadecimal id.
fn assert_execution_arn(execution_arn: &str, task_arn: &str, case: &str) {
    let prefix = format!("{task_arn}/execution/exec-");
    let id = execution_arn.strip_prefix(&prefix);
    let shaped = id.is_some_and(|id| {
        id.len() == 17 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    assert!(
        shaped,
        "case {case:?}: expected an execution ARN {prefix:?} plus a 17-character hexadecimal \
         id, got {execution_arn:?}"
    );
}

/// Poll `DescribeTaskExecution` until the execution reports `status`, and return that read.
async fn await_execution_status(
    router: &MultiServiceRouter,
    execution_arn: &str,
    status: &str,
    case: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = describe_execution(router, execution_arn, case).await;
        if string(&described, "Status", case) == status {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the execution never reported {status}, last read {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A task `CreateTask` accepted is validated: its FIRST read — with no waiting of any kind —
/// reports the ready status, both through `DescribeTask` and in the `ListTasks` summary, and
/// a run starts on it straight away.
///
/// The rows span what a task can be configured with, because readiness follows from the
/// create having been accepted and from nothing else: a task that configured nothing at all,
/// one of each `TaskMode`, one carrying filter rules, one carrying a schedule, and one whose
/// `Options` are spelled out.
#[tokio::test]
async fn a_created_task_is_ready_to_run_on_its_first_read() {
    struct Row {
        case: &'static str,
        /// The members this row adds to the `CreateTask` request.
        extra: Value,
    }

    let rows = [
        Row {
            case: "nothing configured beyond the two locations",
            extra: json!({}),
        },
        Row {
            case: "a named Basic mode task",
            extra: json!({ "Name": "ready-basic", "TaskMode": "BASIC" }),
        },
        Row {
            case: "an Enhanced mode task",
            extra: json!({ "Name": "ready-enhanced", "TaskMode": "ENHANCED" }),
        },
        Row {
            case: "filter rules on both lists",
            extra: json!({
                "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/data" }],
                "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "*.tmp" }],
            }),
        },
        Row {
            case: "a schedule and a bandwidth cap",
            extra: json!({
                "Schedule": { "ScheduleExpression": "rate(1 hour)" },
                // A task that asks for logs names the log group they go to.
                "CloudWatchLogGroupArn": format!(
                    "arn:aws:logs:{SIGNED_REGION}:{ACCOUNT}:log-group:/aws/datasync:*"
                ),
                "Options": { "BytesPerSecond": 1_048_576, "LogLevel": "TRANSFER" },
            }),
        },
    ];

    let router = service();
    for (index, row) in rows.iter().enumerate() {
        let task_arn = create_task(&router, index, &row.extra, row.case).await;

        // The FIRST read, with nothing in between: the create finished the task.
        let described = describe_task(&router, &task_arn, row.case).await;
        assert_eq!(
            string(&described, "Status", row.case),
            "AVAILABLE",
            "case {:?}: the first read of a created task reports it ready, got {described}",
            row.case
        );
        assert!(
            described["CurrentTaskExecutionArn"].is_null(),
            "case {:?}: a task that never ran names no current execution, got {described}",
            row.case
        );

        let listed = ok(&router, "ListTasks", json!({}), row.case).await;
        let entry = listed["Tasks"]
            .as_array()
            .unwrap_or_else(|| panic!("case {:?}: expected a Tasks list, got {listed}", row.case))
            .iter()
            .find(|entry| entry["TaskArn"].as_str() == Some(task_arn.as_str()))
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected {task_arn} among the listed tasks, got {listed}",
                    row.case
                )
            })
            .clone();
        assert_eq!(
            string(&entry, "Status", row.case),
            "AVAILABLE",
            "case {:?}: the list summary reports the same ready status, got {entry}",
            row.case
        );

        // And the run starts, with no poll, no retry and no wait.
        let started = ok(
            &router,
            "StartTaskExecution",
            json!({ "TaskArn": task_arn }),
            row.case,
        )
        .await;
        let execution_arn = string(&started, "TaskExecutionArn", row.case);
        assert_execution_arn(&execution_arn, &task_arn, row.case);

        let execution = describe_execution(&router, &execution_arn, row.case).await;
        let status = string(&execution, "Status", row.case);
        assert_ne!(
            status, "QUEUED",
            "case {:?}: the only run of a task starts rather than queueing, got {execution}",
            row.case
        );
        let _ = instant(&execution, "StartTime", row.case);

        let running = describe_task(&router, &task_arn, row.case).await;
        assert_eq!(
            string(&running, "Status", row.case),
            "RUNNING",
            "case {:?}: a task with a run under way reports RUNNING, got {running}",
            row.case
        );
        assert_eq!(
            string(&running, "CurrentTaskExecutionArn", row.case),
            execution_arn,
            "case {:?}: the task names the run just started, got {running}",
            row.case
        );
    }
}

/// A start on a task that is already running one is accepted and QUEUED, and the queued run
/// launches once the run ahead of it has ended — unless the options in effect for the new run
/// turn queueing off, which leaves the busy status as the refusal.
///
/// The rows span both places `TaskQueueing` can be set and both of its values: the task's own
/// `Options`, the run's `OverrideOptions`, and the member left unspecified — which queues,
/// because the model documents `ENABLED` as the default.
#[tokio::test]
async fn a_start_on_a_busy_task_is_queued_unless_queueing_is_off() {
    struct Row {
        case: &'static str,
        /// The task's `Options.TaskQueueing`, or `None` to configure none.
        task_queueing: Option<&'static str>,
        /// The second run's `OverrideOptions.TaskQueueing`, or `None` to override nothing.
        run_queueing: Option<&'static str>,
        /// Whether the second start is queued rather than refused.
        queues: bool,
    }

    let rows = [
        Row {
            case: "queueing left to its documented default",
            task_queueing: None,
            run_queueing: None,
            queues: true,
        },
        Row {
            case: "queueing enabled on the task",
            task_queueing: Some("ENABLED"),
            run_queueing: None,
            queues: true,
        },
        Row {
            case: "queueing off on the task but enabled for this run",
            task_queueing: Some("DISABLED"),
            run_queueing: Some("ENABLED"),
            queues: true,
        },
        Row {
            case: "queueing off on the task",
            task_queueing: Some("DISABLED"),
            run_queueing: None,
            queues: false,
        },
        Row {
            case: "queueing on the task but off for this run",
            task_queueing: Some("ENABLED"),
            run_queueing: Some("DISABLED"),
            queues: false,
        },
        Row {
            case: "queueing off for this run only",
            task_queueing: None,
            run_queueing: Some("DISABLED"),
            queues: false,
        },
    ];

    let router = service();
    for (index, row) in rows.iter().enumerate() {
        let extra = match row.task_queueing {
            Some(value) => json!({ "Options": { "TaskQueueing": value } }),
            None => json!({}),
        };
        let task_arn = create_task(&router, 100 + index, &extra, row.case).await;

        let first = string(
            &ok(
                &router,
                "StartTaskExecution",
                json!({ "TaskArn": task_arn }),
                row.case,
            )
            .await,
            "TaskExecutionArn",
            row.case,
        );

        let mut second_request = json!({ "TaskArn": task_arn });
        if let Some(value) = row.run_queueing {
            second_request["OverrideOptions"] = json!({ "TaskQueueing": value });
        }
        let (status, body) = call(&router, "StartTaskExecution", second_request).await;

        if !row.queues {
            assert_eq!(
                status, 400,
                "case {:?}: a second run with queueing off is refused, got {status} with {body}",
                row.case
            );
            assert!(
                body["__type"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("InvalidRequestException"),
                "case {:?}: expected an InvalidRequestException, got {body}",
                row.case
            );
            assert_eq!(
                body["message"].as_str().unwrap_or_default(),
                format!("Task {task_arn} is in status RUNNING and cannot start an execution."),
                "case {:?}: wrong refusal wording, got {body}",
                row.case
            );
            // A refused start stored nothing: the task still has exactly the one run.
            let listed = ok(
                &router,
                "ListTaskExecutions",
                json!({ "TaskArn": task_arn }),
                row.case,
            )
            .await;
            let arns: Vec<&str> = listed["TaskExecutions"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry["TaskExecutionArn"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                arns,
                vec![first.as_str()],
                "case {:?}: a refused start must leave the one run it had, got {listed}",
                row.case
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {:?}: a second run queues rather than failing, got {status} with {body}",
            row.case
        );
        let second = string(&body, "TaskExecutionArn", row.case);
        assert_execution_arn(&second, &task_arn, row.case);
        assert_ne!(
            second, first,
            "case {:?}: the queued run is an execution of its own",
            row.case
        );

        let queued = describe_execution(&router, &second, row.case).await;
        assert_eq!(
            string(&queued, "Status", row.case),
            "QUEUED",
            "case {:?}: the run behind one already under way is QUEUED, got {queued}",
            row.case
        );
        assert!(
            queued["LaunchTime"].is_null(),
            "case {:?}: a run that has not begun reports no LaunchTime, got {queued}",
            row.case
        );
        let queued_start = instant(&queued, "StartTime", row.case);
        for phase in ["PrepareStatus", "TransferStatus", "VerifyStatus"] {
            assert_eq!(
                queued["Result"][phase].as_str(),
                Some("PENDING"),
                "case {:?}: no phase of a queued run has run, so {phase} is PENDING, \
                 got {queued}",
                row.case
            );
        }

        let waiting = describe_task(&router, &task_arn, row.case).await;
        assert_eq!(
            string(&waiting, "Status", row.case),
            "QUEUED",
            "case {:?}: a task whose most recent run is queued reports QUEUED, got {waiting}",
            row.case
        );
        assert_eq!(
            string(&waiting, "CurrentTaskExecutionArn", row.case),
            second,
            "case {:?}: the task names its most recent run, got {waiting}",
            row.case
        );

        // The queue moves on the clock: the run ahead ends, and the queued one runs.
        let ahead = await_execution_status(&router, &first, "SUCCESS", row.case).await;
        let behind = await_execution_status(&router, &second, "SUCCESS", row.case).await;
        let ahead_end = instant(&ahead, "EndTime", row.case);
        let behind_launch = instant(&behind, "LaunchTime", row.case);
        assert!(
            behind_launch + INSTANT_SLACK >= ahead_end,
            "case {:?}: a queued run launches no earlier than the run ahead of it ended: \
             launched at {behind_launch}, the run ahead ended at {ahead_end}",
            row.case
        );
        assert!(
            queued_start <= behind_launch + INSTANT_SLACK,
            "case {:?}: a queued run was asked for before it launched: StartTime \
             {queued_start}, LaunchTime {behind_launch}",
            row.case
        );

        // Both runs are there, in the order they were started, and the task is free again.
        let listed = ok(
            &router,
            "ListTaskExecutions",
            json!({ "TaskArn": task_arn }),
            row.case,
        )
        .await;
        let arns: Vec<&str> = listed["TaskExecutions"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry["TaskExecutionArn"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            arns,
            vec![first.as_str(), second.as_str()],
            "case {:?}: both runs are listed in the order they were started, got {listed}",
            row.case
        );

        let free = describe_task(&router, &task_arn, row.case).await;
        assert_eq!(
            string(&free, "Status", row.case),
            "AVAILABLE",
            "case {:?}: a task whose runs have all ended is ready again, got {free}",
            row.case
        );

        // And a run started now is not queued behind anything.
        let third = string(
            &ok(
                &router,
                "StartTaskExecution",
                json!({ "TaskArn": task_arn }),
                row.case,
            )
            .await,
            "TaskExecutionArn",
            row.case,
        );
        let started = describe_execution(&router, &third, row.case).await;
        assert_ne!(
            string(&started, "Status", row.case),
            "QUEUED",
            "case {:?}: a run on a free task waits for nothing, got {started}",
            row.case
        );
    }
}
