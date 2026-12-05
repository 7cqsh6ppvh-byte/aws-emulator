// SPDX-License-Identifier: CC0-1.0

//! The dependencies BETWEEN the members of a task's `Options`, and between one of them and
//! the task members beside it, wherever this service resolves a set of options.
//!
//! Two rules are asserted here, each through every operation that resolves options —
//! `CreateTask`, `UpdateTask` and `StartTaskExecution`:
//!
//! * a contradictory PAIR of sync options is refused with the sync-option class in both
//!   code members, and when the options in effect name more than one refused pair the
//!   message names the pair whose dependency a member's own documentation states;
//! * a set of options that asks DataSync to PUBLISH logs — any `LogLevel` other than the
//!   `OFF` the member documents as publishing nothing — is refused unless a CloudWatch log
//!   group is in force for the task, and the message names the level that was asked for.
//!
//! A refused request stores nothing: every case reads the task back to show the options it
//! held are untouched. Each case goes through the same front door a client uses: `POST /`
//! with `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// The class a refusal of a contradictory COMBINATION of sync options carries, in both
/// `errorCode` and `datasyncErrorCode`.
const INVALID_SYNC_OPTION: &str = "InvalidSyncOption";

/// The class a refusal of a member this service will not accept carries, in both code
/// members.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The values `Options$LogLevel` admits, from the model's `LogLevel` enum
/// [OFF, BASIC, TRANSFER]; `OFF` is the one the member documents as "No logs are
/// published".
const LOG_LEVELS: [&str; 3] = ["OFF", "BASIC", "TRANSFER"];

/// A router with just this service mounted on a fresh engine.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(
        engine,
    ));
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

/// A call that must be refused with the whole envelope a modelled client-error class
/// carries: HTTP 400, the one modelled client error, `class` in BOTH code members and
/// exactly `message`.
async fn refused_as(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    class: &str,
    message: &str,
    case: &str,
) {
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
        "case {case:?}: expected an InvalidRequestException from {operation}, got {parsed}"
    );
    for member in ["errorCode", "datasyncErrorCode"] {
        assert_eq!(
            parsed[member].as_str(),
            Some(class),
            "case {case:?}: expected {member} {class:?} from {operation}, got {parsed}"
        );
    }
    assert_eq!(
        parsed["message"].as_str(),
        Some(message),
        "case {case:?}: wrong refusal wording from {operation}, got {parsed}"
    );
}

/// An Amazon S3 transfer location on `bucket`, created and returned by ARN.
async fn given_location(router: &MultiServiceRouter, bucket: &str, case: &str) -> String {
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

/// Two Amazon S3 locations a task can copy between, named for `label`.
async fn given_endpoints(router: &MultiServiceRouter, label: &str, case: &str) -> (String, String) {
    let source = given_location(router, &format!("{label}-source"), case).await;
    let destination = given_location(router, &format!("{label}-destination"), case).await;
    (source, destination)
}

/// A CloudWatch log group ARN of the form `LogGroupArn`'s pattern admits.
fn log_group_arn() -> String {
    format!(
        "arn:aws:logs:{SIGNED_REGION}:{account}:log-group:/aws/datasync:*",
        account = engine::emulator_account_id()
    )
}

/// A `CreateTask` body between two locations, carrying `members` on top.
fn create_request(source: &str, destination: &str, name: &str, members: &Value) -> Value {
    let mut request = json!({
        "SourceLocationArn": source,
        "DestinationLocationArn": destination,
        "Name": name,
    });
    for (member, value) in members
        .as_object()
        .expect("every case's extra members are an object")
    {
        request[member] = value.clone();
    }
    request
}

/// A task between two locations carrying `members`, created and returned by ARN.
async fn given_task(
    router: &MultiServiceRouter,
    source: &str,
    destination: &str,
    name: &str,
    members: &Value,
    case: &str,
) -> String {
    let created = ok(
        router,
        "CreateTask",
        create_request(source, destination, name, members),
        case,
    )
    .await;
    string(&created, "TaskArn", case)
}

/// The `Options` a task reports.
async fn task_options(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let described = ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await;
    described["Options"].clone()
}

/// How many runs this account holds for `task_arn`.
async fn run_count(router: &MultiServiceRouter, task_arn: &str, case: &str) -> usize {
    let listed = ok(
        router,
        "ListTaskExecutions",
        json!({ "TaskArn": task_arn }),
        case,
    )
    .await;
    listed["TaskExecutions"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_else(|| panic!("case {case:?}: expected a TaskExecutions list, got {listed}"))
}

/// The message a contradictory pair earns, worded the way DataSync words it.
fn sync_option_message(members: &str, values: &str) -> String {
    format!("Invalid SyncOption value. Option: {members}, Value: {values}.")
}

/// The message a set of options asking for logs with no log group earns.
fn log_level_message(level: &str) -> String {
    format!(
        "No LogLevel may be set without a CloudWatch Log Group ARN. LogLevel was set to \
         {level}."
    )
}

/// RULE: a set of options whose effective values name a pair this service refuses is
/// refused with the sync-option class in both code members, and when the set names more
/// than one refused pair the message names the pair whose dependency a member's own
/// documentation states — `PreserveDeletedFiles` ("If you set this parameter to REMOVE, you
/// can't set TransferMode to ALL") and `Atime` ("If Atime is set to BEST_EFFORT, Mtime must
/// be set to PRESERVE… If Atime is set to NONE, Mtime must also be NONE") — ahead of the
/// undocumented full-transfer/never-overwrite pair. Nothing is stored.
///
/// The rows span every pair this service refuses, both ways the metadata pair can break,
/// which half of a pair the update spells and which half it inherits from the task, and a
/// set that names two refused pairs at once.
#[tokio::test]
async fn an_update_naming_a_refused_option_pair_reports_the_documented_pair() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "sync-option", "setup").await;

    // (case, the task's own options, the update's options, the members and values named)
    let rows: [(&str, Value, Value, &str, &str); 7] = [
        (
            "a full transfer that removes what it cannot scan for",
            json!({}),
            json!({ "TransferMode": "ALL", "PreserveDeletedFiles": "REMOVE" }),
            "TransferMode,PreserveDeletedFiles",
            "ALL,REMOVE",
        ),
        (
            "the same contradiction completed against the task's stored options",
            json!({ "TransferMode": "ALL" }),
            json!({ "PreserveDeletedFiles": "REMOVE" }),
            "TransferMode,PreserveDeletedFiles",
            "ALL,REMOVE",
        ),
        (
            "two refused pairs at once: the documented one is the one reported",
            json!({}),
            json!({
                "TransferMode": "ALL",
                "PreserveDeletedFiles": "REMOVE",
                "OverwriteMode": "NEVER",
            }),
            "TransferMode,PreserveDeletedFiles",
            "ALL,REMOVE",
        ),
        (
            "a full transfer that may not overwrite",
            json!({}),
            json!({ "TransferMode": "ALL", "OverwriteMode": "NEVER" }),
            "TransferMode,OverwriteMode",
            "ALL,NEVER",
        ),
        (
            "a modification time preserved where the access time is ignored",
            json!({}),
            json!({ "Atime": "NONE", "Mtime": "PRESERVE" }),
            "Atime,Mtime",
            "NONE,PRESERVE",
        ),
        (
            "a modification time dropped where a best-effort access time needs it",
            json!({}),
            json!({ "Atime": "BEST_EFFORT", "Mtime": "NONE" }),
            "Atime,Mtime",
            "BEST_EFFORT,NONE",
        ),
        (
            "the metadata contradiction completed against the stored access time",
            json!({ "Atime": "NONE", "Mtime": "NONE" }),
            json!({ "Mtime": "PRESERVE" }),
            "Atime,Mtime",
            "NONE,PRESERVE",
        ),
    ];

    for (index, (case, options, update, members, values)) in rows.into_iter().enumerate() {
        let task_arn = given_task(
            &router,
            &source,
            &destination,
            &format!("sync-option-{index}"),
            &json!({ "Options": options }),
            case,
        )
        .await;
        let held = task_options(&router, &task_arn, case).await;

        let mut request = json!({ "TaskArn": &task_arn });
        request["Options"] = update;
        refused_as(
            &router,
            "UpdateTask",
            request,
            INVALID_SYNC_OPTION,
            &sync_option_message(members, values),
            case,
        )
        .await;

        assert_eq!(
            task_options(&router, &task_arn, case).await,
            held,
            "case {case:?}: a refused update must leave every option where it was"
        );
    }
}

/// RULE: the same refused pair earns the same class and the same wording wherever the
/// options are resolved — at the create that configures a task and at the start of a run
/// whose overrides complete the contradiction — and neither stores anything.
#[tokio::test]
async fn a_create_and_a_run_report_a_refused_option_pair_the_same_way() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "sync-option-shared", "setup").await;
    let contradiction = json!({
        "TransferMode": "ALL",
        "PreserveDeletedFiles": "REMOVE",
        "OverwriteMode": "NEVER",
    });
    let documented = sync_option_message("TransferMode,PreserveDeletedFiles", "ALL,REMOVE");

    let case = "a create whose options contradict each other";
    refused_as(
        &router,
        "CreateTask",
        create_request(
            &source,
            &destination,
            "refused-create",
            &json!({ "Options": contradiction }),
        ),
        INVALID_SYNC_OPTION,
        &documented,
        case,
    )
    .await;
    let listed = ok(&router, "ListTasks", json!({}), case).await;
    assert_eq!(
        listed["Tasks"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: a refused create must store no task, got {listed}"
    );

    let case = "a run whose overrides complete the contradiction";
    let task_arn = given_task(
        &router,
        &source,
        &destination,
        "run-overrides",
        &json!({ "Options": { "TransferMode": "ALL" } }),
        case,
    )
    .await;
    refused_as(
        &router,
        "StartTaskExecution",
        json!({
            "TaskArn": &task_arn,
            "OverrideOptions": { "PreserveDeletedFiles": "REMOVE", "OverwriteMode": "NEVER" },
        }),
        INVALID_SYNC_OPTION,
        &documented,
        case,
    )
    .await;
    assert_eq!(
        run_count(&router, &task_arn, case).await,
        0,
        "case {case:?}: a refused start must leave the task with no run"
    );
}

/// RULE: `Options$LogLevel` "[s]pecifies the type of logs that DataSync publishes to a
/// Amazon CloudWatch Logs log group", and `OFF` is the one value that publishes nothing —
/// so a configuration whose effective `LogLevel` is any other value is refused unless a log
/// group is in force for the task, with a message naming the level that was asked for.
/// Nothing is stored.
///
/// The rows span the whole `LogLevel` enum (the publishing values and `OFF`), a request
/// that declares no `LogLevel` at all, and both ways a group can be in force at a create:
/// declared beside the level, or not declared at all.
#[tokio::test]
async fn a_create_that_publishes_logs_needs_a_log_group() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "log-level-create", "setup").await;

    // (case, the create's members, the level the refusal names, if it is refused)
    let mut rows: Vec<(String, Value, Option<&str>)> = vec![
        (
            "no options at all: the task publishes nothing".to_string(),
            json!({}),
            None,
        ),
        (
            "options that name no LogLevel".to_string(),
            json!({ "Options": { "TransferMode": "CHANGED" } }),
            None,
        ),
    ];
    for level in LOG_LEVELS {
        rows.push((
            format!("LogLevel {level} with no log group"),
            json!({ "Options": { "LogLevel": level } }),
            (level != "OFF").then_some(level),
        ));
        rows.push((
            format!("LogLevel {level} with the log group beside it"),
            json!({
                "CloudWatchLogGroupArn": log_group_arn(),
                "Options": { "LogLevel": level },
            }),
            None,
        ));
    }

    let mut accepted = 0;
    for (index, (case, members, refused_level)) in rows.iter().enumerate() {
        let case = case.as_str();
        let request = create_request(&source, &destination, &format!("log-{index}"), members);
        match refused_level {
            Some(level) => {
                refused_as(
                    &router,
                    "CreateTask",
                    request,
                    INVALID_PARAMETER,
                    &log_level_message(level),
                    case,
                )
                .await;
            }
            None => {
                let task_arn = string(&ok(&router, "CreateTask", request, case).await, "TaskArn", case);
                accepted += 1;
                let options = task_options(&router, &task_arn, case).await;
                let expected = members["Options"]["LogLevel"].as_str().unwrap_or("OFF");
                assert_eq!(
                    options["LogLevel"].as_str(),
                    Some(expected),
                    "case {case:?}: expected the task to report LogLevel {expected:?}, got \
                     {options}"
                );
            }
        }
    }

    let case = "every accepted create, and only those, stored a task";
    let listed = ok(&router, "ListTasks", json!({}), case).await;
    assert_eq!(
        listed["Tasks"].as_array().map(Vec::len),
        Some(accepted),
        "case {case:?}: expected {accepted} stored tasks, got {listed}"
    );
}

/// RULE, through the operations that resolve options against a task this service already
/// holds: an update that leaves the task publishing logs with no log group in force is
/// refused and stores NOTHING — the task reads back the level it held — while one that
/// names the group in the same request, or applies to a task that already holds one, is
/// accepted; and a run's overrides are judged against the group its task was configured
/// with.
#[tokio::test]
async fn an_update_or_a_run_that_publishes_logs_needs_a_log_group() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "log-level-update", "setup").await;

    // A task with no log group: every publishing level is refused, whichever it is, and
    // the task keeps the level it holds.
    let case = "a group-less task asked to publish logs";
    let task_arn = given_task(&router, &source, &destination, "no-group", &json!({}), case).await;
    for level in LOG_LEVELS.iter().filter(|level| **level != "OFF") {
        let case = &format!("{case}: LogLevel {level}");
        refused_as(
            &router,
            "UpdateTask",
            json!({ "TaskArn": &task_arn, "Options": { "LogLevel": level } }),
            INVALID_PARAMETER,
            &log_level_message(level),
            case,
        )
        .await;
        let options = task_options(&router, &task_arn, case).await;
        assert_eq!(
            options["LogLevel"].as_str(),
            Some("OFF"),
            "case {case:?}: a refused update must leave the stored LogLevel alone, got \
             {options}"
        );
    }

    // The same level is accepted when the update brings the log group with it, and the
    // task then reports both.
    let case = "an update that names the level and the group together";
    ok(
        &router,
        "UpdateTask",
        json!({
            "TaskArn": &task_arn,
            "CloudWatchLogGroupArn": log_group_arn(),
            "Options": { "LogLevel": "BASIC" },
        }),
        case,
    )
    .await;
    let described = ok(&router, "DescribeTask", json!({ "TaskArn": &task_arn }), case).await;
    assert_eq!(
        described["Options"]["LogLevel"].as_str(),
        Some("BASIC"),
        "case {case:?}: expected the task to report the level it was given, got {described}"
    );
    assert_eq!(
        described["CloudWatchLogGroupArn"].as_str(),
        Some(log_group_arn().as_str()),
        "case {case:?}: expected the task to report the log group it was given, got {described}"
    );

    // And a later update that only raises the level is accepted against the group the task
    // already holds.
    let case = "an update against the group the task already holds";
    ok(
        &router,
        "UpdateTask",
        json!({ "TaskArn": &task_arn, "Options": { "LogLevel": "TRANSFER" } }),
        case,
    )
    .await;
    let options = task_options(&router, &task_arn, case).await;
    assert_eq!(
        options["LogLevel"].as_str(),
        Some("TRANSFER"),
        "case {case:?}: expected the raised level, got {options}"
    );

    // A run is judged against its task's group: the group-less task refuses an override
    // that asks for logs and starts nothing, while the task that holds a group accepts it.
    let case = "a run of a group-less task asked to publish logs";
    let group_less = given_task(
        &router,
        &source,
        &destination,
        "run-no-group",
        &json!({}),
        case,
    )
    .await;
    refused_as(
        &router,
        "StartTaskExecution",
        json!({ "TaskArn": &group_less, "OverrideOptions": { "LogLevel": "TRANSFER" } }),
        INVALID_PARAMETER,
        &log_level_message("TRANSFER"),
        case,
    )
    .await;
    assert_eq!(
        run_count(&router, &group_less, case).await,
        0,
        "case {case:?}: a refused start must leave the task with no run"
    );

    let case = "a run of a task that holds a log group";
    ok(
        &router,
        "StartTaskExecution",
        json!({ "TaskArn": &task_arn, "OverrideOptions": { "LogLevel": "BASIC" } }),
        case,
    )
    .await;
    assert_eq!(
        run_count(&router, &task_arn, case).await,
        1,
        "case {case:?}: the accepted start must leave the task with its run"
    );
}
