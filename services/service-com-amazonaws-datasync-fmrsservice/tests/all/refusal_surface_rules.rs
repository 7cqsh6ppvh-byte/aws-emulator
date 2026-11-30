// SPDX-License-Identifier: CC0-1.0

//! What this service refuses, and what it does NOT refuse, on the surface a client
//! branches on.
//!
//! Five rules, each driven end to end over HTTP:
//!
//! 1. A task whose mode is the parallel one cannot be configured to verify that both
//!    locations are fully synchronized — `Options$VerifyMode` documents
//!    `POINT_IN_TIME_CONSISTENT` as "the default option for Basic mode tasks and isn't
//!    currently supported with Enhanced mode tasks" — so wherever a set of effective
//!    options is resolved against that mode the request is refused, with the parameter
//!    class in both code members, and nothing is stored or started.
//! 2. `ListTaskExecutions` takes its `TaskArn` as an optional FILTER and is paginated over
//!    `TaskExecutions`, so an ARN the account holds no task under selects no run and is
//!    answered with an empty page rather than a client error.
//! 3. A refusal of the options in effect for a RUN that names a contradictory pair of sync
//!    options carries the sync-option class in both code members.
//! 4. An operation that cannot resolve a `TaskExecutionArn` refuses it with the
//!    not-found class of the surface that holds runs, and identifies the run by its bare
//!    `exec-…` resource id — never by the ARN that addressed it.
//! 5. When ONE member breaks two of its own requirements, the aggregated validation
//!    message states the EXPRESSION the value had to match before the bound on its length.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass.
//!
//! The sixth rule of the same report — that a location a transfer task still references is
//! deleted like any other — is asserted in `location_deletion`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for.
const SIGNED_REGION: &str = "us-west-2";

/// The class a refusal of a parameter this service will not accept carries, in both
/// `errorCode` and `datasyncErrorCode`.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The class a refusal of a contradictory COMBINATION of sync options carries, in both
/// code members.
const INVALID_SYNC_OPTION: &str = "InvalidSyncOption";

/// The class a refusal naming a task execution the account does not hold carries, in both
/// code members.
const SYNC_TASK_NOT_FOUND: &str = "SyncTaskNotFound";

/// The whole message an Enhanced mode task asking to verify that both locations are fully
/// synchronized is refused with: fixed text for this class, with no slot for a request
/// value — the rule holds for one task mode and one verification option.
const ENHANCED_VERIFY_MODE_MESSAGE: &str =
    "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations \
     are fully synchronized. Specify a different task verification option. We recommend \
     verifying only what DataSync transfers..";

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
) -> Value {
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
    parsed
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

/// A `CreateTask` request body between two locations.
fn create_task_request(source: &str, destination: &str, name: &str) -> Value {
    json!({
        "SourceLocationArn": source,
        "DestinationLocationArn": destination,
        "Name": name,
    })
}

/// A task between two locations, with the mode and options given, created and returned by
/// ARN.
async fn given_task(
    router: &MultiServiceRouter,
    source: &str,
    destination: &str,
    name: &str,
    task_mode: Option<&str>,
    options: Value,
    case: &str,
) -> String {
    let mut request = create_task_request(source, destination, name);
    if let Some(task_mode) = task_mode {
        request["TaskMode"] = json!(task_mode);
    }
    if !options.is_null() {
        request["Options"] = options;
    }
    string(&ok(router, "CreateTask", request, case).await, "TaskArn", case)
}

/// How many tasks this account holds.
async fn task_count(router: &MultiServiceRouter, case: &str) -> usize {
    let listed = ok(router, "ListTasks", json!({}), case).await;
    listed["Tasks"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_else(|| panic!("case {case:?}: expected a Tasks list, got {listed}"))
}

/// The `TaskExecutionArn`s `ListTaskExecutions` reports for `request`, which must answer
/// 200 and carry no `NextToken` (a single page).
async fn listed_runs(router: &MultiServiceRouter, request: Value, case: &str) -> Vec<String> {
    let listed = ok(router, "ListTaskExecutions", request, case).await;
    assert!(
        listed["NextToken"].is_null(),
        "case {case:?}: a single page carries no NextToken, got {listed}"
    );
    let entries = listed["TaskExecutions"].as_array().unwrap_or_else(|| {
        panic!("case {case:?}: expected a TaskExecutions list, got {listed}")
    });
    entries
        .iter()
        .map(|entry| {
            entry["TaskExecutionArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a TaskExecutionArn, got {entry}")
                })
                .to_string()
        })
        .collect()
}

/// A well-formed `TaskArn` this service never minted: the modelled pattern is
/// `…:datasync:<region>:<account>:task/task-[0-9a-f]{17}`.
fn never_minted_task(partition: &str, region: &str, account: &str, id: &str) -> String {
    format!("arn:{partition}:datasync:{region}:{account}:task/task-{id}")
}

/// A well-formed `TaskExecutionArn` this service never minted: the modelled pattern puts
/// the run's own `exec-[0-9a-f]{17}` id under a task ARN.
fn never_minted_run(task_arn: &str, id: &str) -> String {
    format!("{task_arn}/execution/exec-{id}")
}

/// The bare resource id an ARN addresses — `task-…`, `exec-…`: how this service identifies
/// a resource in a refusal message.
fn resource_id(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

/// RULE: a task whose mode is `ENHANCED` cannot ask for the verification that compares the
/// whole of both locations (`Options$VerifyMode`: `POINT_IN_TIME_CONSISTENT` "is the
/// default option for Basic mode tasks and isn't currently supported with Enhanced mode
/// tasks"), so a `CreateTask` whose EFFECTIVE options pair the two is refused with the
/// parameter class and stores no task; every other pairing of mode and verification is
/// stored and reads back.
///
/// The rows span what the rule generalises over: each value the modelled `TaskMode` admits
/// plus the request that names none, against each value the modelled `VerifyMode` admits
/// plus the request that names none — so the refusal is shown to depend on the two
/// together and on nothing else.
#[tokio::test]
async fn an_enhanced_task_cannot_ask_for_point_in_time_verification() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "verify-mode", "setup").await;

    // Every value of the modelled `TaskMode` enum (BASIC | ENHANCED), plus no mode at all,
    // against every value of the modelled `VerifyMode` enum (POINT_IN_TIME_CONSISTENT |
    // ONLY_FILES_TRANSFERRED | NONE), plus no verification at all. The effective value of
    // an unnamed `VerifyMode` is the mode's documented default: ONLY_FILES_TRANSFERRED for
    // ENHANCED, POINT_IN_TIME_CONSISTENT for BASIC.
    let modes: [Option<&str>; 3] = [None, Some("BASIC"), Some("ENHANCED")];
    let verify_modes: [Option<&str>; 4] = [
        None,
        Some("POINT_IN_TIME_CONSISTENT"),
        Some("ONLY_FILES_TRANSFERRED"),
        Some("NONE"),
    ];

    let mut accepted = 0;
    for task_mode in modes {
        for verify_mode in verify_modes {
            let case = format!(
                "TaskMode {task_mode:?} with VerifyMode {verify_mode:?}",
            );
            let mut request =
                create_task_request(&source, &destination, "verify-mode-row");
            if let Some(task_mode) = task_mode {
                request["TaskMode"] = json!(task_mode);
            }
            if let Some(verify_mode) = verify_mode {
                request["Options"] = json!({ "VerifyMode": verify_mode });
            }

            let refused = task_mode == Some("ENHANCED")
                && verify_mode == Some("POINT_IN_TIME_CONSISTENT");
            if refused {
                refused_as(
                    &router,
                    "CreateTask",
                    request,
                    INVALID_PARAMETER,
                    ENHANCED_VERIFY_MODE_MESSAGE,
                    &case,
                )
                .await;
            } else {
                let task_arn =
                    string(&ok(&router, "CreateTask", request, &case).await, "TaskArn", &case);
                accepted += 1;
                let described = ok(
                    &router,
                    "DescribeTask",
                    json!({ "TaskArn": task_arn }),
                    &case,
                )
                .await;
                let expected = verify_mode.unwrap_or(if task_mode == Some("ENHANCED") {
                    "ONLY_FILES_TRANSFERRED"
                } else {
                    "POINT_IN_TIME_CONSISTENT"
                });
                assert_eq!(
                    described["Options"]["VerifyMode"].as_str(),
                    Some(expected),
                    "case {case:?}: the accepted task reads back its verification, got \
                     {described}"
                );
            }

            // A refused create stores nothing: the account holds exactly the tasks the
            // accepted rows made.
            assert_eq!(
                task_count(&router, &case).await,
                accepted,
                "case {case:?}: expected {accepted} stored task(s)"
            );
        }
    }
}

/// RULE (the same one, wherever a set of effective options is resolved against a mode): an
/// `UpdateTask` that would leave an Enhanced mode task asking for that verification, and a
/// `StartTaskExecution` whose `OverrideOptions` would give the run it, are refused the same
/// way — and neither writes anything.
///
/// The rows differ along what the rule generalises over: the operation that resolves the
/// options, the mode of the task they are resolved against, and whether the task already
/// held the verification the override names.
#[tokio::test]
async fn no_operation_lets_an_enhanced_run_ask_for_point_in_time_verification() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "override-verify", "setup").await;

    // (case, the task's mode, the task's own VerifyMode, whether the override is refused)
    let rows: [(&str, &str, &str, bool); 4] = [
        (
            "an enhanced task verifying only what it transfers",
            "ENHANCED",
            "ONLY_FILES_TRANSFERRED",
            true,
        ),
        ("an enhanced task verifying nothing", "ENHANCED", "NONE", true),
        (
            "a basic task verifying only what it transfers",
            "BASIC",
            "ONLY_FILES_TRANSFERRED",
            false,
        ),
        ("a basic task verifying nothing", "BASIC", "NONE", false),
    ];

    for (case, task_mode, verify_mode, refused) in rows {
        let task_arn = given_task(
            &router,
            &source,
            &destination,
            case,
            Some(task_mode),
            json!({ "VerifyMode": verify_mode }),
            case,
        )
        .await;
        let asked = json!({ "VerifyMode": "POINT_IN_TIME_CONSISTENT" });

        if refused {
            // The update is refused and the task keeps the verification it held.
            refused_as(
                &router,
                "UpdateTask",
                json!({ "TaskArn": &task_arn, "Options": asked.clone() }),
                INVALID_PARAMETER,
                ENHANCED_VERIFY_MODE_MESSAGE,
                &format!("{case}, updated"),
            )
            .await;
            let described = ok(
                &router,
                "DescribeTask",
                json!({ "TaskArn": &task_arn }),
                case,
            )
            .await;
            assert_eq!(
                described["Options"]["VerifyMode"].as_str(),
                Some(verify_mode),
                "case {case:?}: a refused update leaves the task's options alone, got \
                 {described}"
            );

            // And so is the run, which starts nothing.
            refused_as(
                &router,
                "StartTaskExecution",
                json!({ "TaskArn": &task_arn, "OverrideOptions": asked }),
                INVALID_PARAMETER,
                ENHANCED_VERIFY_MODE_MESSAGE,
                &format!("{case}, started"),
            )
            .await;
            assert!(
                listed_runs(&router, json!({ "TaskArn": &task_arn }), case)
                    .await
                    .is_empty(),
                "case {case:?}: a refused start must leave the task with no run"
            );
        } else {
            ok(
                &router,
                "UpdateTask",
                json!({ "TaskArn": &task_arn, "Options": asked.clone() }),
                case,
            )
            .await;
            let described = ok(
                &router,
                "DescribeTask",
                json!({ "TaskArn": &task_arn }),
                case,
            )
            .await;
            assert_eq!(
                described["Options"]["VerifyMode"].as_str(),
                Some("POINT_IN_TIME_CONSISTENT"),
                "case {case:?}: the accepted update reads back, got {described}"
            );
            let started = ok(
                &router,
                "StartTaskExecution",
                json!({ "TaskArn": &task_arn, "OverrideOptions": asked }),
                case,
            )
            .await;
            let run = string(&started, "TaskExecutionArn", case);
            assert_eq!(
                listed_runs(&router, json!({ "TaskArn": &task_arn }), case).await,
                vec![run],
                "case {case:?}: the accepted start is the task's one run"
            );
        }
    }
}

/// RULE: `ListTaskExecutions` FILTERS by its optional `TaskArn` rather than resolving it,
/// so a well-formed ARN the account holds no task under — including one whose task was
/// deleted — is answered with an empty page, and a request naming none reports every run
/// this account holds.
///
/// The rows span what the rule generalises over: a task that exists and has runs, a task
/// that exists with none, a task that was deleted, and ARNs the account never held across
/// each part of the ARN the modelled pattern lets vary (partition, Region, account id and
/// task id).
#[tokio::test]
async fn listing_a_tasks_runs_filters_by_task_arn_rather_than_resolving_it() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "run-listing", "setup").await;
    let account = engine::emulator_account_id();

    // A task with two runs, a task with none, and a task deleted after it was created.
    let busy = given_task(
        &router,
        &source,
        &destination,
        "listing-busy",
        None,
        json!(null),
        "setup",
    )
    .await;
    let mut runs: Vec<String> = Vec::new();
    for round in 0..2 {
        let started = ok(
            &router,
            "StartTaskExecution",
            json!({ "TaskArn": &busy }),
            &format!("setup, run {round}"),
        )
        .await;
        runs.push(string(&started, "TaskExecutionArn", "setup"));
    }
    let idle = given_task(
        &router,
        &source,
        &destination,
        "listing-idle",
        None,
        json!(null),
        "setup",
    )
    .await;
    let deleted = given_task(
        &router,
        &source,
        &destination,
        "listing-deleted",
        None,
        json!(null),
        "setup",
    )
    .await;
    ok(
        &router,
        "DeleteTask",
        json!({ "TaskArn": &deleted }),
        "setup",
    )
    .await;

    // (case, the TaskArn the request filters by, the runs it must report)
    let rows: [(&str, String, Vec<String>); 7] = [
        ("the task that has runs", busy.clone(), runs.clone()),
        ("a task that has none", idle.clone(), Vec::new()),
        ("a task that was deleted", deleted.clone(), Vec::new()),
        (
            "an id this account never held",
            never_minted_task("aws", SIGNED_REGION, account, "0f0e0d0c0b0a09080"),
            Vec::new(),
        ),
        (
            "another id this account never held",
            never_minted_task("aws", SIGNED_REGION, account, "1234567890abcdef0"),
            Vec::new(),
        ),
        (
            "a task of another partition and Region",
            never_minted_task("aws-cn", "cn-north-1", account, "abcdefabcdefabcde"),
            Vec::new(),
        ),
        (
            "a task of another account",
            never_minted_task("aws", SIGNED_REGION, "123456789012", "00000000000000001"),
            Vec::new(),
        ),
    ];

    for (case, task_arn, expected) in rows {
        assert_eq!(
            listed_runs(&router, json!({ "TaskArn": &task_arn }), case).await,
            expected,
            "case {case:?}: wrong page for {task_arn}"
        );
    }

    // And a request that filters by nothing asks about every run this account holds.
    assert_eq!(
        listed_runs(&router, json!({}), "no filter at all").await,
        runs,
        "case \"no filter at all\": every run this account holds is reported"
    );
}

/// RULE: the options in effect for a RUN that name a pair of sync options which contradict
/// each other are refused with the sync-option class in both code members — the
/// discriminator a caller that can fix the pair by changing its overrides branches on —
/// and nothing is started.
///
/// The rows span every pair this service refuses and what the rule generalises over: a
/// contradiction the override completes against the task's stored options, and one the
/// override carries both halves of.
#[tokio::test]
async fn a_runs_contradictory_sync_options_are_refused_as_a_sync_option() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "sync-option", "setup").await;

    // (case, the task's own options, the run's overrides, the pair the refusal names)
    let rows: [(&str, Value, Value, &str); 5] = [
        (
            "the override stops the overwriting of everything",
            json!({ "TransferMode": "ALL", "OverwriteMode": "ALWAYS" }),
            json!({ "OverwriteMode": "NEVER" }),
            "Option: TransferMode,OverwriteMode, Value: ALL,NEVER.",
        ),
        (
            "the override removes what a full transfer cannot scan for",
            json!({ "TransferMode": "ALL" }),
            json!({ "PreserveDeletedFiles": "REMOVE" }),
            "Option: TransferMode,PreserveDeletedFiles, Value: ALL,REMOVE.",
        ),
        (
            "the override preserves a modification time the access time is ignoring",
            json!({ "Atime": "NONE", "Mtime": "NONE" }),
            json!({ "Mtime": "PRESERVE" }),
            "Option: Atime,Mtime, Value: NONE,PRESERVE.",
        ),
        (
            "the override drops a modification time a best-effort access time needs",
            json!(null),
            json!({ "Mtime": "NONE" }),
            "Option: Atime,Mtime, Value: BEST_EFFORT,NONE.",
        ),
        (
            "the override carries both halves of the contradiction",
            json!({ "TransferMode": "CHANGED" }),
            json!({ "TransferMode": "ALL", "OverwriteMode": "NEVER" }),
            "Option: TransferMode,OverwriteMode, Value: ALL,NEVER.",
        ),
    ];

    for (case, options, override_options, pair) in rows {
        let task_arn = given_task(
            &router,
            &source,
            &destination,
            case,
            None,
            options,
            case,
        )
        .await;
        refused_as(
            &router,
            "StartTaskExecution",
            json!({ "TaskArn": &task_arn, "OverrideOptions": override_options }),
            INVALID_SYNC_OPTION,
            &format!("Invalid SyncOption value. {pair}"),
            case,
        )
        .await;
        assert!(
            listed_runs(&router, json!({ "TaskArn": &task_arn }), case)
                .await
                .is_empty(),
            "case {case:?}: a refused start must leave the task with no run"
        );
    }
}

/// RULE: a `TaskExecutionArn` that resolves to no run this account holds is refused with
/// the run surface's not-found class in both code members, and the message identifies the
/// run by its bare `exec-…` resource id — the ARN that addressed it is no part of the
/// sentence.
///
/// The rows span what the rule generalises over: a run id under a task this account holds,
/// under a task it does not, and under a task whose own runs exist — plus several run ids,
/// so the one variable part is shown to track the request. A run this service really
/// minted resolves, which is what makes the refusal a report of state.
#[tokio::test]
async fn an_unresolvable_run_is_refused_by_its_bare_execution_id() {
    let router = service();
    let (source, destination) = given_endpoints(&router, "run-not-found", "setup").await;
    let held = given_task(
        &router,
        &source,
        &destination,
        "run-not-found",
        None,
        json!(null),
        "setup",
    )
    .await;
    let started = ok(
        &router,
        "StartTaskExecution",
        json!({ "TaskArn": &held }),
        "setup",
    )
    .await;
    let run = string(&started, "TaskExecutionArn", "setup");
    let unheld = never_minted_task(
        "aws",
        SIGNED_REGION,
        engine::emulator_account_id(),
        "0f0e0d0c0b0a09080",
    );

    // (case, the TaskExecutionArn the request named)
    let rows: [(&str, String); 4] = [
        (
            "a run id under a task this account holds",
            never_minted_run(&held, "0f0e0d0c0b0a09080"),
        ),
        (
            "another run id under the same task",
            never_minted_run(&held, "1234567890abcdef0"),
        ),
        (
            "a run id under a task this account does not hold",
            never_minted_run(&unheld, "0f0e0d0c0b0a09080"),
        ),
        (
            "a run id under a task with runs of its own",
            never_minted_run(&held, "abcdefabcdefabcde"),
        ),
    ];

    for (case, run_arn) in rows {
        let refusal = refused_as(
            &router,
            "DescribeTaskExecution",
            json!({ "TaskExecutionArn": &run_arn }),
            SYNC_TASK_NOT_FOUND,
            &format!("Task execution {} is not found.", resource_id(&run_arn)),
            case,
        )
        .await;
        let message = string(&refusal, "message", case);
        assert!(
            !message.contains("arn:"),
            "case {case:?}: the refusal names the run by its id alone, got {message:?}"
        );
    }

    // The run this service minted still resolves: the refusal reports state.
    let described = ok(
        &router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": &run }),
        "the run it started",
    )
    .await;
    assert_eq!(
        described["TaskExecutionArn"].as_str(),
        Some(run.as_str()),
        "case \"the run it started\": expected the run to read back, got {described}"
    );
}

/// One row of the constraint-ordering table: the request that breaks two requirements of
/// ONE member, and the three variable parts of the message that reports them.
struct TwoRequirements {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The member path the two clauses name, as the validation layer spells one.
    member_path: &'static str,
    /// How a clause about this member opens — `Value` alone for a member whose value is
    /// not quoted, and the quoted value otherwise. The framework's half of the sentence.
    subject: &'static str,
    /// The expression the value had to match, as the model declares it.
    pattern: &'static str,
    /// The member's minimum length, as the model declares it.
    min_length: u32,
}

/// RULE: when one member breaks two of its own requirements, the aggregated validation
/// message lists the EXPRESSION the value had to match before the bound on its length —
/// the expression is the shape of the value and every other requirement is a bound on it —
/// in the count envelope the framework states, joined by `; `.
///
/// The rows span what the rule generalises over: four members of three operations, each
/// with a `@length` minimum of 1 and a `@pattern` an empty value cannot match, at the top
/// level of a request and nested inside a configuration structure, with a `@sensitive`
/// value and with values that are quoted. The member paths, the expressions and the
/// minimum are the model's (`AzureBlobSasConfiguration$Token`, `KmsKeyProviderUri`,
/// `HdfsUser` and `KerberosPrincipal`).
#[tokio::test]
async fn one_members_requirements_are_stated_pattern_before_length() {
    let router = service();
    let location_arn = format!(
        "arn:aws:datasync:{SIGNED_REGION}:{account}:location/loc-0123456789abcdef0",
        account = engine::emulator_account_id()
    );

    let rows = [
        TwoRequirements {
            case: "the SAS token of an updated Azure Blob Storage location",
            operation: "UpdateLocationAzureBlob",
            body: json!({
                "LocationArn": &location_arn,
                "SasConfiguration": { "Token": "" },
            }),
            member_path: "sasConfiguration.token",
            subject: "Value",
            pattern: "^.+$",
            min_length: 1,
        },
        TwoRequirements {
            case: "the SAS token of a created Azure Blob Storage location",
            operation: "CreateLocationAzureBlob",
            body: json!({
                "ContainerUrl": "https://datasyncaccount.blob.core.windows.net/transfers",
                "AuthenticationType": "SAS",
                "SasConfiguration": { "Token": "" },
            }),
            member_path: "sasConfiguration.token",
            subject: "Value",
            pattern: "^.+$",
            min_length: 1,
        },
        TwoRequirements {
            case: "the key provider URI of an updated HDFS location",
            operation: "UpdateLocationHdfs",
            body: json!({ "LocationArn": &location_arn, "KmsKeyProviderUri": "" }),
            member_path: "kmsKeyProviderUri",
            subject: "Value ''",
            pattern: "^kms:\\/\\/http[s]?@(([a-zA-Z0-9\\-]*[a-zA-Z0-9])\\.)*([A-Za-z0-9\\-]*[A-Za-z0-9])(;(([a-zA-Z0-9\\-]*[a-zA-Z0-9])\\.)*([A-Za-z0-9\\-]*[A-Za-z0-9]))*:[0-9]{1,5}\\/kms$",
            min_length: 1,
        },
        TwoRequirements {
            case: "the simple user of an updated HDFS location",
            operation: "UpdateLocationHdfs",
            body: json!({ "LocationArn": &location_arn, "SimpleUser": "" }),
            member_path: "simpleUser",
            subject: "Value ''",
            pattern: "^[_.A-Za-z0-9][-_.A-Za-z0-9]*$",
            min_length: 1,
        },
        TwoRequirements {
            case: "the Kerberos principal of an updated HDFS location",
            operation: "UpdateLocationHdfs",
            body: json!({ "LocationArn": &location_arn, "KerberosPrincipal": "" }),
            member_path: "kerberosPrincipal",
            subject: "Value ''",
            pattern: "^.+$",
            min_length: 1,
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, parsed) = call(&router, row.operation, row.body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {operation} to answer 400, got {status} with {parsed}",
            operation = row.operation
        );
        let clause = |requirement: String| {
            format!(
                "{subject} at '{path}' failed to satisfy constraint: {requirement}",
                subject = row.subject,
                path = row.member_path
            )
        };
        let expected = format!(
            "2 validation errors detected: {pattern_clause}; {length_clause}",
            pattern_clause = clause(format!(
                "Member must satisfy regular expression pattern: {}",
                row.pattern
            )),
            length_clause = clause(format!(
                "Member must have length greater than or equal to {}",
                row.min_length
            )),
        );
        assert_eq!(
            parsed["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: the expression must be stated before the length bound, got \
             {parsed}"
        );
    }
}
