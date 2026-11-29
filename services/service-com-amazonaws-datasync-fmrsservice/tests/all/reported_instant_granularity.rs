// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of every instant this service reports, and when a run of a task begins.
//!
//! RULE: a timestamp member of a response is an instant at millisecond granularity — the
//! finest granularity DataSync reports one at — whatever resolution the host clock the
//! emulator read happens to have, so a client that formats an epoch-seconds instant reads
//! back exactly the value the service reported. And a run of a transfer task BEGINS when
//! nothing holds it back any longer: "For non-queued tasks, `LaunchTime` and `StartTime`
//! are typically the same. For queued tasks, `LaunchTime` is typically later than
//! `StartTime` because previously queued tasks must finish running before newer tasks can
//! begin" (`DescribeTaskExecutionResponse$LaunchTime`) — so a run nothing delayed launches
//! at the instant it was asked for, and one that waited launches where the run ahead of it
//! ended.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing waits for time to pass: a case that needs a span crossed
//! moves this emulator's own clock across it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// How long each phase of a run takes, as this service's own `state::TRANSITION_SPAN`
/// declares it.
const TRANSITION_SPAN: Duration =
    service_com_amazonaws_datasync_fmrsservice::state::TRANSITION_SPAN;

/// How many phases a run that does its work walks through, so crossing this many spans
/// carries it to its terminal status.
const PHASES: u32 = 4;

/// The slack allowed when a reported instant is checked for being a whole number of
/// milliseconds, in milliseconds. Far below the sub-millisecond digits a raw host clock
/// reading carries, and far above the error of representing fractional epoch seconds as the
/// JSON number the wire carries — and nothing here measures the host.
const MILLISECOND_SLACK: f64 = 0.01;

/// A router with just this service mounted, and the engine whose clock a case drives.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(Arc::clone(&engine)),
    );
    // Every case decides its own time: with the clock held still nothing this service owes
    // falls due until the case moves it, so no instant here depends on how fast the host
    // ran the request before it.
    service_common::clock::stop(&*engine).expect("the in-memory engine holds a clock");
    (router, engine)
}

/// Move this emulator's clock on by `span`, which is how a case crosses a span a step of a
/// run is owed after instead of waiting for it.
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
fn instant(body: &Value, member: &str, case: &str) -> f64 {
    body[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} instant, got {body}"))
}

/// Assert `seconds` is a whole number of milliseconds since the epoch, which is the
/// granularity this service reports an instant at.
fn assert_millisecond_granularity(seconds: f64, member: &str, case: &str) {
    let millis = seconds * 1_000.0;
    let whole = millis.round();
    assert!(
        (millis - whole).abs() <= MILLISECOND_SLACK,
        "case {case:?}: expected {member} at millisecond granularity, got {seconds} \
         ({millis} ms, {excess} ms past a whole millisecond)",
        excess = millis - whole
    );
}

/// An Amazon S3 transfer location of its own, created and returned by ARN.
async fn create_location(router: &MultiServiceRouter, bucket: &str, case: &str) -> String {
    let created = ok(
        router,
        "CreateLocationS3",
        json!({
            "S3BucketArn": format!("arn:aws:s3:::{bucket}"),
            "S3Config": {
                "BucketAccessRoleArn": format!(
                    "arn:aws:iam::{account}:role/datasync-bucket-access",
                    account = engine::emulator_account_id()
                ),
            },
        }),
        case,
    )
    .await;
    string(&created, "LocationArn", case)
}

/// A task between two fresh Amazon S3 locations, returned by ARN.
async fn create_task(router: &MultiServiceRouter, index: usize, case: &str) -> String {
    let source = create_location(router, &format!("instant-source-{index}"), case).await;
    let destination = create_location(router, &format!("instant-destination-{index}"), case).await;
    let created = ok(
        router,
        "CreateTask",
        json!({
            "SourceLocationArn": source,
            "DestinationLocationArn": destination,
            "Name": format!("instant-task-{index}"),
        }),
        case,
    )
    .await;
    string(&created, "TaskArn", case)
}

/// Start a run of `task_arn`, returning its `TaskExecutionArn`.
async fn start_run(router: &MultiServiceRouter, task_arn: &str, case: &str) -> String {
    let started = ok(router, "StartTaskExecution", json!({ "TaskArn": task_arn }), case).await;
    string(&started, "TaskExecutionArn", case)
}

/// `DescribeTaskExecution` for one run.
async fn describe_run(router: &MultiServiceRouter, execution_arn: &str, case: &str) -> Value {
    ok(
        router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": execution_arn }),
        case,
    )
    .await
}

/// RULE applied to every instant a read of this service reports: each is a whole number of
/// milliseconds since the epoch.
///
/// The rows differ along what the rule generalises over: which resource the instant belongs
/// to (an agent, a location, a task, a run of a task), which member carries it, and whether
/// it is the instant the resource was created, last heard from, started, began or ended.
#[tokio::test]
async fn every_instant_a_read_reports_is_a_whole_number_of_milliseconds() {
    let case = "every reported instant";
    let (router, engine) = service();

    let agent = ok(
        &router,
        "CreateAgent",
        json!({ "ActivationKey": "AAAAA-BBBBB-CCCCC-DDDDD-EEEEE", "AgentName": "instants" }),
        case,
    )
    .await;
    let agent_arn = string(&agent, "AgentArn", case);
    let location_arn = create_location(&router, "instant-standalone", case).await;
    let task_arn = create_task(&router, 0, case).await;
    let execution_arn = start_run(&router, &task_arn, case).await;
    // Carry the run to its end, so the instants only a finished run reports are there too.
    move_the_clock(&engine, PHASES * TRANSITION_SPAN);
    let finished = describe_run(&router, &execution_arn, case).await;
    assert_eq!(
        string(&finished, "Status", case),
        "SUCCESS",
        "case {case:?}: the run must have ended, got {finished}"
    );

    // (the read, the request, the timestamp members it reports)
    let rows: [(&str, Value, &[&str]); 4] = [
        (
            "DescribeAgent",
            json!({ "AgentArn": agent_arn }),
            &["CreationTime", "LastConnectionTime"],
        ),
        (
            "DescribeLocationS3",
            json!({ "LocationArn": location_arn }),
            &["CreationTime"],
        ),
        (
            "DescribeTask",
            json!({ "TaskArn": task_arn }),
            &["CreationTime"],
        ),
        (
            "DescribeTaskExecution",
            json!({ "TaskExecutionArn": execution_arn }),
            &["StartTime", "LaunchTime", "EndTime"],
        ),
    ];

    for (operation, request, members) in rows {
        let read = ok(&router, operation, request, operation).await;
        for member in members {
            let reported = instant(&read, member, operation);
            assert_millisecond_granularity(reported, member, operation);
            assert!(
                reported > 0.0,
                "case {operation:?}: expected {member} to be an instant since the epoch, \
                 got {read}"
            );
        }
    }
}

/// RULE applied to when a run begins: a run nothing held back begins at the instant it was
/// asked for, so it reports the same instant as its `StartTime` and reports it from its
/// first read; a run that waited in its task's queue begins where the run ahead of it ended,
/// which is later than it was asked for.
#[tokio::test]
async fn a_run_begins_when_nothing_holds_it_back_any_longer() {
    let case = "two runs of one task";
    let (router, engine) = service();
    let task_arn = create_task(&router, 0, case).await;
    let ahead = start_run(&router, &task_arn, case).await;
    let behind = start_run(&router, &task_arn, case).await;

    // The first run was asked for while its task was free, so it began then — and says so
    // while it is still LAUNCHING, before any phase of it is behind it.
    let launching = describe_run(&router, &ahead, case).await;
    assert_eq!(
        string(&launching, "Status", case),
        "LAUNCHING",
        "case {case:?}: a run reports its first phase before the clock moves, got {launching}"
    );
    let started_at = instant(&launching, "StartTime", case);
    let began_at = instant(&launching, "LaunchTime", case);
    assert_eq!(
        began_at, started_at,
        "case {case:?}: a run nothing delayed begins when it was asked for, got a start of \
         {started_at} and a launch of {began_at}"
    );
    assert_millisecond_granularity(began_at, "LaunchTime", case);

    // The second run was asked for while the first was under way, so it has not begun at
    // all until the run ahead of it ends.
    let queued = describe_run(&router, &behind, case).await;
    assert_eq!(
        string(&queued, "Status", case),
        "QUEUED",
        "case {case:?}: the run behind one under way is QUEUED, got {queued}"
    );
    assert!(
        queued["LaunchTime"].is_null(),
        "case {case:?}: a run that has not begun reports no LaunchTime, got {queued}"
    );
    let asked_for_at = instant(&queued, "StartTime", case);

    move_the_clock(&engine, PHASES * TRANSITION_SPAN);
    let ended = describe_run(&router, &ahead, case).await;
    assert_eq!(
        string(&ended, "Status", case),
        "SUCCESS",
        "case {case:?}: the run ahead must have ended, got {ended}"
    );
    let ended_at = instant(&ended, "EndTime", case);
    assert_eq!(
        instant(&ended, "StartTime", case),
        started_at,
        "case {case:?}: a run's StartTime is the instant it was asked for, whenever it is \
         read, got {ended}"
    );
    assert_eq!(
        instant(&ended, "LaunchTime", case),
        began_at,
        "case {case:?}: a run's LaunchTime is the instant it began, whenever it is read, \
         got {ended}"
    );
    assert_eq!(
        ended["Result"]["TotalDuration"].as_i64(),
        Some(i64::from(PHASES) * i64::try_from(TRANSITION_SPAN.as_millis()).unwrap_or(i64::MAX)),
        "case {case:?}: a run that walked every phase took one span per phase, got {ended}"
    );

    let launched = describe_run(&router, &behind, case).await;
    let waited_until = instant(&launched, "LaunchTime", case);
    assert_eq!(
        waited_until, ended_at,
        "case {case:?}: a queued run begins where the run ahead of it ended, which ended at \
         {ended_at}, got {waited_until}"
    );
    assert!(
        waited_until > asked_for_at,
        "case {case:?}: a queued run begins later than it was asked for, got a start of \
         {asked_for_at} and a launch of {waited_until}"
    );
    assert_millisecond_granularity(waited_until, "LaunchTime", case);
}
