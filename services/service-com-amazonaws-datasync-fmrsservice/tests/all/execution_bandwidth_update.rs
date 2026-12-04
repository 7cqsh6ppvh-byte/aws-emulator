// SPDX-License-Identifier: CC0-1.0

//! Changing the bandwidth limit in effect for one run of a transfer task.
//!
//! RULE: `UpdateTaskExecution` writes the `BytesPerSecond` the request carries onto the
//! options in effect for a run that has NOT ended — whichever step of the run the clock has
//! reached, and including one still waiting in its task's queue — leaves every other option
//! of that run, and its task's own options, exactly where they stand, and refuses a run that
//! has already ended, because a run that moves no more data has no bandwidth to throttle. An
//! unresolvable `TaskExecutionArn` earns the one refusal every operation of this surface
//! words for it.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router, and reads what it wrote back through `DescribeTaskExecution`.
//! Nothing reaches into the state struct, and nothing waits for time to pass: this
//! emulator's clock is held still, so a case that needs a span crossed MOVES the clock
//! across it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// The canonical account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// How long each step of a run takes, as this service's own `state::TRANSITION_SPAN`
/// declares it: one span per phase, and one before a queued run launches.
const TRANSITION_SPAN: Duration =
    service_com_amazonaws_datasync_fmrsservice::state::TRANSITION_SPAN;

/// Enough spans to carry any run in this suite — including one that had to wait for the run
/// ahead of it — past its last phase.
const SPANS_PAST_THE_END: u32 = 10;

/// A router with just this service mounted, and the engine whose clock a case drives.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(Arc::clone(&engine)),
    );
    // Every case decides its own time: with the clock held still nothing this service owes
    // falls due until the case moves it, so no status here depends on how fast the host ran
    // the request before it.
    service_common::clock::stop(&*engine).expect("the in-memory engine holds a clock");
    (router, engine)
}

/// Move this emulator's clock on by `spans` of a run's own step, which is how a case crosses
/// a span instead of waiting for it.
fn move_the_clock(engine: &engine::InMemoryEngine, spans: u32) {
    service_common::clock::advance(engine, TRANSITION_SPAN * spans)
        .expect("the in-memory engine holds a clock");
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

/// A call that must be refused as a client error, returning the error body.
async fn refused(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected {operation} to answer 400, got {status} with {parsed}"
    );
    assert!(
        parsed["__type"]
            .as_str()
            .unwrap_or_default()
            .contains("InvalidRequestException"),
        "case {case:?}: expected an InvalidRequestException, got {parsed}"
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

/// A task between two fresh Amazon S3 locations, with `options` (when given) as its own
/// `Options`, created and returned by ARN.
async fn create_task(router: &MultiServiceRouter, name: &str, options: Option<Value>) -> String {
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
    let mut request = json!({
        "SourceLocationArn": arns[0],
        "DestinationLocationArn": arns[1],
        "Name": name,
    });
    if let Some(options) = options {
        request["Options"] = options;
    }
    let created = ok(router, "CreateTask", request, name).await;
    string(&created, "TaskArn", name)
}

/// Start a run of `task_arn`, returning its `TaskExecutionArn`.
async fn start_run(router: &MultiServiceRouter, task_arn: &str, case: &str) -> String {
    let started = ok(
        router,
        "StartTaskExecution",
        json!({ "TaskArn": task_arn }),
        case,
    )
    .await;
    string(&started, "TaskExecutionArn", case)
}

/// What `DescribeTaskExecution` reports for one run.
async fn describe_run(router: &MultiServiceRouter, execution_arn: &str, case: &str) -> Value {
    ok(
        router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": execution_arn }),
        case,
    )
    .await
}

/// The `Options` one run reports as being in effect for it.
async fn run_options(router: &MultiServiceRouter, execution_arn: &str, case: &str) -> Value {
    describe_run(router, execution_arn, case).await["Options"].clone()
}

/// The bare resource id of a `TaskExecutionArn`: the `exec-…` segment this service's refusals
/// name an execution by.
fn execution_id(execution_arn: &str) -> &str {
    execution_arn
        .rsplit('/')
        .next()
        .expect("an ARN has at least one segment")
}

/// A `TaskExecutionArn` that is well formed for the model's pattern — a 17-character
/// hexadecimal task id and the same for the execution — and that no run answers to.
fn unknown_execution_arn(task: &str, execution: &str) -> String {
    format!(
        "arn:aws:datasync:{SIGNED_REGION}:{ACCOUNT}:task/task-{task}/execution/exec-{execution}"
    )
}

/// The bandwidth limit this request asks for is the one the run then applies, whichever step
/// of the run the clock has reached and whether or not the run has even launched — and it
/// stays the run's limit once the run has ended.
///
/// The rows differ along what the rule generalises over: how far the clock has carried the run
/// (every non-terminal step of the modelled `TaskExecutionStatus`, including the queue), the
/// value asked for (the no-limit sentinel the member's `range` admits at `min: -1`, the
/// smallest positive cap, the `1048576` its own documentation gives for one megabyte a second,
/// and a cap far above it) and whether the task carried a bandwidth limit of its own.
#[tokio::test]
async fn a_bandwidth_update_applies_to_every_run_that_has_not_ended() {
    struct Row {
        case: &'static str,
        /// How many of a run's steps the clock crosses before the update.
        spans: u32,
        /// Whether the run updated is one waiting behind another run of the same task.
        queued: bool,
        /// The status the run must report when the update reaches it.
        status: &'static str,
        /// The `BytesPerSecond` this row asks for.
        bytes_per_second: i64,
        /// The `BytesPerSecond` the task itself was created with, if any.
        task_limit: Option<i64>,
    }

    let rows = [
        Row {
            case: "a run the clock has not moved at all, asked for the no-limit sentinel",
            spans: 0,
            queued: false,
            status: "LAUNCHING",
            bytes_per_second: -1,
            task_limit: None,
        },
        Row {
            case: "a run that is preparing, asked for the smallest positive cap",
            spans: 1,
            queued: false,
            status: "PREPARING",
            bytes_per_second: 1,
            task_limit: None,
        },
        Row {
            case: "a run that is transferring, asked for a megabyte a second",
            spans: 2,
            queued: false,
            status: "TRANSFERRING",
            bytes_per_second: 1_048_576,
            task_limit: None,
        },
        Row {
            case: "a run that is verifying, asked for a cap far above a megabyte",
            spans: 3,
            queued: false,
            status: "VERIFYING",
            bytes_per_second: 10_737_418_240,
            task_limit: None,
        },
        Row {
            case: "a run waiting in its task's queue",
            spans: 0,
            queued: true,
            status: "QUEUED",
            bytes_per_second: 2_097_152,
            task_limit: None,
        },
        Row {
            case: "a task that carried a cap of its own, changed for this run only",
            spans: 1,
            queued: false,
            status: "PREPARING",
            bytes_per_second: 512_000,
            task_limit: Some(1_048_576),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine) = service();
        let task_arn = create_task(
            &router,
            &format!("bandwidth-{index}"),
            row.task_limit
                .map(|limit| json!({ "BytesPerSecond": limit })),
        )
        .await;

        // A queued run is the SECOND run of the task: the one ahead of it holds the task.
        let ahead = if row.queued {
            Some(start_run(&router, &task_arn, row.case).await)
        } else {
            None
        };
        let execution_arn = start_run(&router, &task_arn, row.case).await;
        move_the_clock(&engine, row.spans);

        let before = describe_run(&router, &execution_arn, row.case).await;
        assert_eq!(
            string(&before, "Status", row.case),
            row.status,
            "case {:?}: expected the run to stand at {} when the update reaches it, got {before}",
            row.case,
            row.status
        );
        let options_before = before["Options"].clone();

        let updated = ok(
            &router,
            "UpdateTaskExecution",
            json!({
                "TaskExecutionArn": execution_arn,
                "Options": { "BytesPerSecond": row.bytes_per_second },
            }),
            row.case,
        )
        .await;
        assert_eq!(
            updated,
            json!({}),
            "case {:?}: the update's own response models no member, got {updated}",
            row.case
        );

        // The run reports the limit asked for, and every other option where it stood.
        let mut expected = options_before.clone();
        expected["BytesPerSecond"] = json!(row.bytes_per_second);
        let after = run_options(&router, &execution_arn, row.case).await;
        assert_eq!(
            after, expected,
            "case {:?}: expected only BytesPerSecond to change from {options_before}, got {after}",
            row.case
        );

        // The TASK's own options are its configuration, which one run's limit does not touch.
        let task = ok(
            &router,
            "DescribeTask",
            json!({ "TaskArn": task_arn }),
            row.case,
        )
        .await;
        assert_eq!(
            task["Options"]["BytesPerSecond"],
            json!(row.task_limit.unwrap_or(-1)),
            "case {:?}: the task keeps the limit it was configured with, got {task}",
            row.case
        );

        // And the limit is the run's own: it is still reported once the run has ended, and a
        // run that was waiting behind another is unaffected by the one ahead of it ending.
        move_the_clock(&engine, SPANS_PAST_THE_END);
        let ended = describe_run(&router, &execution_arn, row.case).await;
        assert_eq!(
            string(&ended, "Status", row.case),
            "SUCCESS",
            "case {:?}: expected the run to have ended once its spans were crossed, got {ended}",
            row.case
        );
        assert_eq!(
            ended["Options"]["BytesPerSecond"],
            json!(row.bytes_per_second),
            "case {:?}: an ended run still reports the limit it applied, got {ended}",
            row.case
        );
        if let Some(ahead) = ahead {
            let ahead_options = run_options(&router, &ahead, row.case).await;
            assert_eq!(
                ahead_options["BytesPerSecond"],
                json!(-1),
                "case {:?}: the run ahead keeps its own limit, got {ahead_options}",
                row.case
            );
        }
    }
}

/// `BytesPerSecond` is the only option this call modifies: every other member the request
/// carries leaves the run's option where it stands, and a request that names no bandwidth
/// limit at all changes nothing.
///
/// The member names each row submits are the `Options` members of this service's own model
/// (`smithy_query(query="shape",shape="Options")`), including ones no row of the suite above
/// touches.
#[tokio::test]
async fn an_update_changes_no_option_but_the_bandwidth_limit() {
    struct Row {
        case: &'static str,
        /// The `Options` this row submits.
        submitted: Value,
        /// The `BytesPerSecond` the run must report afterwards, or `None` when the run keeps
        /// the one it already had.
        expected_limit: Option<i64>,
    }

    let rows = [
        Row {
            case: "only the bandwidth limit",
            submitted: json!({ "BytesPerSecond": 4096 }),
            expected_limit: Some(4096),
        },
        Row {
            case: "the bandwidth limit beside options this call cannot modify",
            submitted: json!({
                "BytesPerSecond": 8192,
                "LogLevel": "TRANSFER",
                "TransferMode": "ALL",
                "OverwriteMode": "NEVER",
                "Uid": "NONE",
                "ObjectTags": "NONE",
            }),
            expected_limit: Some(8192),
        },
        Row {
            case: "options that name no bandwidth limit",
            submitted: json!({ "LogLevel": "BASIC", "Mtime": "NONE", "Atime": "NONE" }),
            expected_limit: None,
        },
        Row {
            case: "options that name nothing at all",
            submitted: json!({}),
            expected_limit: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine) = service();
        let task_arn = create_task(&router, &format!("only-bandwidth-{index}"), None).await;
        let execution_arn = start_run(&router, &task_arn, row.case).await;
        // One step crossed, so the run is under way rather than only just asked for.
        move_the_clock(&engine, 1);
        let options_before = run_options(&router, &execution_arn, row.case).await;

        ok(
            &router,
            "UpdateTaskExecution",
            json!({ "TaskExecutionArn": execution_arn, "Options": row.submitted }),
            row.case,
        )
        .await;

        let mut expected = options_before.clone();
        if let Some(limit) = row.expected_limit {
            expected["BytesPerSecond"] = json!(limit);
        }
        let after = run_options(&router, &execution_arn, row.case).await;
        assert_eq!(
            after, expected,
            "case {:?}: expected {expected} after submitting {}, got {after}",
            row.case, row.submitted
        );
    }
}

/// The one message an update of a run that has already ENDED is refused with: the whole
/// sentence is fixed text of the error class, naming the rule it broke and no request value,
/// status or run.
const COMPLETED_RUN_REFUSAL: &str = "Invalid parameter: When dynamically updating \
     syncOptions, one cannot specify a task that's already completed.";

/// The class this service reports in both code members for a refusal of the bad-parameter
/// family, which this message's own prefix names.
const INVALID_PARAMETER_CODE: &str = "InvalidParameter";

/// A run that has ENDED is refused: it moves no more data, so there is no bandwidth left to
/// throttle, and the refusal leaves the limit the run applied where it stands.
///
/// The rows differ along how the run ended, how far past its end the clock has carried it, and
/// whether the refusal is the first one the caller has had for it — and every row earns the
/// same fixed sentence, because the error class words one.
#[tokio::test]
async fn an_update_of_a_run_that_has_ended_is_refused() {
    struct Row {
        case: &'static str,
        /// How many of a run's steps the clock crosses before the update — four is the
        /// instant the last phase of a run ends.
        spans: u32,
        /// Whether the run is STOPPED rather than left to finish its work, which is the
        /// other way a run can end.
        stopped: bool,
        /// The status `DescribeTaskExecution` reports for the ended run.
        status: &'static str,
        /// Whether the case asks twice, so a refusal that armed something on the first call
        /// fails the row.
        twice: bool,
    }

    let rows = [
        Row {
            case: "the run has just ended",
            spans: 4,
            stopped: false,
            status: "SUCCESS",
            twice: false,
        },
        Row {
            case: "the clock is far past the end of the run",
            spans: SPANS_PAST_THE_END,
            stopped: false,
            status: "SUCCESS",
            twice: false,
        },
        Row {
            case: "the same ended run asked twice",
            spans: 4,
            stopped: false,
            status: "SUCCESS",
            twice: true,
        },
        Row {
            case: "the run was stopped rather than left to finish",
            spans: 1,
            stopped: true,
            status: "ERROR",
            twice: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine) = service();
        let task_arn = create_task(&router, &format!("ended-run-{index}"), None).await;
        let execution_arn = start_run(&router, &task_arn, row.case).await;

        // The limit the run applied while it was under way, set before it ended.
        ok(
            &router,
            "UpdateTaskExecution",
            json!({
                "TaskExecutionArn": execution_arn,
                "Options": { "BytesPerSecond": 65_536 },
            }),
            row.case,
        )
        .await;
        if row.stopped {
            ok(
                &router,
                "CancelTaskExecution",
                json!({ "TaskExecutionArn": execution_arn }),
                row.case,
            )
            .await;
        }
        move_the_clock(&engine, row.spans);
        let ended = describe_run(&router, &execution_arn, row.case).await;
        assert_eq!(
            string(&ended, "Status", row.case),
            row.status,
            "case {:?}: expected the run to have ended in {:?} before the update, got {ended}",
            row.case,
            row.status
        );

        let attempts = if row.twice { 2 } else { 1 };
        for attempt in 1..=attempts {
            let body = refused(
                &router,
                "UpdateTaskExecution",
                json!({
                    "TaskExecutionArn": execution_arn,
                    "Options": { "BytesPerSecond": 1 },
                }),
                row.case,
            )
            .await;
            assert_eq!(
                body["message"].as_str(),
                Some(COMPLETED_RUN_REFUSAL),
                "case {:?}, attempt {attempt}: wrong refusal wording, got {body}",
                row.case
            );
            assert!(
                !body["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(execution_id(&execution_arn)),
                "case {:?}, attempt {attempt}: the refusal names no run, got {body}",
                row.case
            );
            for member in ["errorCode", "datasyncErrorCode"] {
                assert_eq!(
                    body[member].as_str(),
                    Some(INVALID_PARAMETER_CODE),
                    "case {:?}, attempt {attempt}: {member} carries the class the message's \
                     own prefix names, got {body}",
                    row.case
                );
            }
        }

        let after = run_options(&router, &execution_arn, row.case).await;
        assert_eq!(
            after["BytesPerSecond"],
            json!(65_536),
            "case {:?}: a refused update leaves the limit the run applied, got {after}",
            row.case
        );
    }
}

/// A `TaskExecutionArn` no run answers to earns the one refusal this service words for an
/// unresolvable execution reference, with the class discriminator every other operation of
/// this surface carries in both code members.
///
/// The rows differ along why the reference resolves to nothing: no task of that id at all, a
/// task that exists but holds no such run, and a run of a task that was deleted.
#[tokio::test]
async fn an_update_of_a_run_this_account_does_not_hold_is_refused() {
    /// The class discriminator DataSync reports for a request naming an execution the account
    /// does not hold, as this service's state declares it.
    const NOT_FOUND_CODE: &str = "SyncTaskNotFound";

    let (router, engine) = service();
    let task_arn = create_task(&router, "unknown-run", None).await;
    let execution_arn = start_run(&router, &task_arn, "unknown-run").await;
    // The run of a task that is then deleted, so nothing it belonged to is left either.
    let doomed_task = create_task(&router, "deleted-run", None).await;
    let doomed_run = start_run(&router, &doomed_task, "deleted-run").await;
    move_the_clock(&engine, SPANS_PAST_THE_END);
    ok(
        &router,
        "DeleteTask",
        json!({ "TaskArn": doomed_task }),
        "deleted-run",
    )
    .await;

    let task_id = task_arn
        .rsplit("task-")
        .next()
        .expect("a task ARN carries its id");
    let cases = [
        (
            "no task of that id at all",
            unknown_execution_arn("0a1b2c3d4e5f60718", "0f0e0d0c0b0a09080"),
        ),
        (
            "a task that holds no run of that id",
            unknown_execution_arn(task_id, "1234567890abcdef0"),
        ),
        ("a run of a task that was deleted", doomed_run.clone()),
    ];

    for (case, arn) in cases {
        let body = refused(
            &router,
            "UpdateTaskExecution",
            json!({ "TaskExecutionArn": arn, "Options": { "BytesPerSecond": 1 } }),
            case,
        )
        .await;
        assert_eq!(
            body["message"].as_str().unwrap_or_default(),
            format!("Task execution {} is not found.", execution_id(&arn)),
            "case {case:?}: wrong refusal wording, got {body}"
        );
        for member in ["errorCode", "datasyncErrorCode"] {
            assert_eq!(
                body[member].as_str(),
                Some(NOT_FOUND_CODE),
                "case {case:?}: expected {member} to carry the not-found class, got {body}"
            );
        }
    }

    // The run this account DOES hold is untouched by any of that.
    let held = describe_run(&router, &execution_arn, "unknown-run").await;
    assert_eq!(
        string(&held, "TaskExecutionArn", "unknown-run"),
        execution_arn,
        "case \"unknown-run\": the run this account holds still reads back, got {held}"
    );
}
