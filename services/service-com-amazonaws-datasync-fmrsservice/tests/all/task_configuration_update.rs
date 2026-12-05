// SPDX-License-Identifier: CC0-1.0

//! Reconfiguring a transfer task, and reading the new configuration back.
//!
//! RULE: an update of a resource this service holds STORES what it carried — every member
//! the request declared replaces the value the resource held, a structured member the
//! request declared empty takes away what it held, and a member the request left out keeps
//! the value it had — so the next read of that resource, and the next use the service makes
//! of it, report what the update set. For a transfer task's `Options` the request's members
//! land one by one on the options the task holds, the way a create's land on the modelled
//! defaults, because the model documents one default per OPTION rather than one per call.
//! A request that resolves to nothing, or to a configuration this service refuses, changes
//! nothing at all.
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

/// How long a poll loop waits for the condition it looks for before giving up. Generous on
/// purpose: a case waits for a CONDITION, never for a fixed time, so a loaded host only
/// polls more often.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A router with just this service mounted on a fresh engine.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router
        .register_service(service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(engine));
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

/// The bucket access role every location and configuration in this suite names.
fn bucket_access_role() -> String {
    format!(
        "arn:aws:iam::{account}:role/datasync-bucket-access",
        account = engine::emulator_account_id()
    )
}

/// An Amazon S3 transfer location of its own, created and returned by ARN.
async fn create_location(router: &MultiServiceRouter, bucket: &str, case: &str) -> String {
    let created = ok(
        router,
        "CreateLocationS3",
        json!({
            "S3BucketArn": format!("arn:aws:s3:::{bucket}"),
            "S3Config": { "BucketAccessRoleArn": bucket_access_role() },
        }),
        case,
    )
    .await;
    string(&created, "LocationArn", case)
}

/// A task between two fresh Amazon S3 locations, with `extra` merged into the create
/// request, returned by ARN.
async fn create_task(
    router: &MultiServiceRouter,
    index: usize,
    extra: &Value,
    case: &str,
) -> String {
    let source = create_location(router, &format!("update-source-{index}"), case).await;
    let destination = create_location(router, &format!("update-destination-{index}"), case).await;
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
    string(&created, "TaskArn", case)
}

/// The configuration every row of the table below starts from: a named task carrying one
/// filter rule of each kind and no `Options` of its own, so what an update changes is
/// visible against values the task really holds.
fn baseline_configuration() -> Value {
    json!({
        "Name": "baseline-task",
        "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/baseline" }],
        "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "*.bak" }],
    })
}

/// `DescribeTask` for one task.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    ok(router, "DescribeTask", json!({ "TaskArn": task_arn }), case).await
}

/// Apply one `UpdateTask` to `task_arn` and assert it answered the modelled empty body.
async fn update_task(router: &MultiServiceRouter, task_arn: &str, members: &Value, case: &str) {
    let mut request = members.clone();
    request["TaskArn"] = json!(task_arn);
    let answered = ok(router, "UpdateTask", request, case).await;
    assert_eq!(
        answered,
        json!({}),
        "case {case:?}: UpdateTask models an empty output, got {answered}"
    );
}

/// A manifest configuration naming one object to drive a transfer from.
fn manifest_configuration() -> Value {
    json!({
        "Action": "TRANSFER",
        "Format": "CSV",
        "Source": {
            "S3": {
                "ManifestObjectPath": "manifests/objects.csv",
                "BucketAccessRoleArn": bucket_access_role(),
                "S3BucketArn": "arn:aws:s3:::update-manifests",
            },
        },
    })
}

/// A task report configuration naming where a report is written.
fn task_report_configuration() -> Value {
    json!({
        "Destination": {
            "S3": {
                "Subdirectory": "reports",
                "S3BucketArn": "arn:aws:s3:::update-reports",
                "BucketAccessRoleArn": bucket_access_role(),
            },
        },
        "OutputType": "STANDARD",
        "ReportLevel": "ERRORS_ONLY",
    })
}

/// One update, and what the task must report once it has been applied.
struct Row {
    case: &'static str,
    /// The `UpdateTask` members this row carries, beside the required `TaskArn`.
    update: Value,
    /// The `DescribeTask` members, other than `Options`, that must hold these values
    /// afterwards. Every other member the task reported before the update must be
    /// unchanged.
    reports: Value,
    /// The `Options` members that must hold these values afterwards. Every other option
    /// member must keep the value the task held.
    options: Value,
}

/// RULE applied to a transfer task: the next read reports every member the update named,
/// each other member keeps the value it had, and an `Options` member the update left out
/// keeps the value the task held rather than falling back to its default.
///
/// The rows differ along what the rule generalises over: which members the update names
/// (one, several, all of a structure), the KIND of member (text, a list, a structure, an
/// enum, a number), whether a list is replaced or emptied, and how many option members one
/// request carries.
#[tokio::test]
async fn an_update_reports_every_member_it_named_and_leaves_the_rest_alone() {
    let router = service();
    let rows = [
        Row {
            case: "a rename",
            update: json!({ "Name": "renamed-task" }),
            reports: json!({ "Name": "renamed-task" }),
            options: json!({}),
        },
        Row {
            case: "filter rules of both kinds",
            update: json!({
                "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/data" }],
                "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "*.tmp|/scratch" }],
            }),
            reports: json!({
                "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/data" }],
                "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "*.tmp|/scratch" }],
            }),
            options: json!({}),
        },
        Row {
            case: "both filters emptied",
            update: json!({ "Includes": [], "Excludes": [] }),
            reports: json!({ "Includes": [], "Excludes": [] }),
            options: json!({}),
        },
        Row {
            case: "one filter replaced, the other left alone",
            update: json!({
                "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/logs" }],
            }),
            reports: json!({
                "Excludes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/logs" }],
            }),
            options: json!({}),
        },
        Row {
            case: "a bandwidth cap, and nothing else",
            update: json!({ "Options": { "BytesPerSecond": 2_097_152_i64 } }),
            reports: json!({}),
            options: json!({ "BytesPerSecond": 2_097_152_i64 }),
        },
        Row {
            case: "every metadata option turned off",
            update: json!({
                "Options": {
                    "Atime": "NONE",
                    "Mtime": "NONE",
                    "Uid": "NONE",
                    "Gid": "NONE",
                    "PosixPermissions": "NONE",
                    "ObjectTags": "NONE",
                    "VerifyMode": "NONE",
                    "SecurityDescriptorCopyFlags": "NONE",
                    "OverwriteMode": "NEVER",
                    "TaskQueueing": "DISABLED",
                    "BytesPerSecond": 1_048_576_i64,
                },
            }),
            reports: json!({}),
            options: json!({
                "Atime": "NONE",
                "Mtime": "NONE",
                "Uid": "NONE",
                "Gid": "NONE",
                "PosixPermissions": "NONE",
                "ObjectTags": "NONE",
                "VerifyMode": "NONE",
                "SecurityDescriptorCopyFlags": "NONE",
                "OverwriteMode": "NEVER",
                "TaskQueueing": "DISABLED",
                "BytesPerSecond": 1_048_576_i64,
            }),
        },
        Row {
            case: "a name and a filter and an option at once",
            update: json!({
                "Name": "renamed-and-refiltered",
                "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/both" }],
                // An update that turns logging on names the log group the logs go to.
                "CloudWatchLogGroupArn": format!(
                    "arn:aws:logs:{SIGNED_REGION}:{account}:log-group:/aws/datasync:*",
                    account = engine::emulator_account_id()
                ),
                "Options": { "LogLevel": "TRANSFER" },
            }),
            reports: json!({
                "Name": "renamed-and-refiltered",
                "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/both" }],
            }),
            options: json!({ "LogLevel": "TRANSFER" }),
        },
        Row {
            case: "a schedule",
            update: json!({ "Schedule": { "ScheduleExpression": "rate(12 hours)" } }),
            reports: json!({ "Schedule": { "ScheduleExpression": "rate(12 hours)" } }),
            options: json!({}),
        },
        Row {
            case: "a log group to monitor the task with",
            update: json!({
                "CloudWatchLogGroupArn": format!(
                    "arn:aws:logs:{SIGNED_REGION}:{account}:log-group:/aws/datasync:*",
                    account = engine::emulator_account_id()
                ),
            }),
            reports: json!({
                "CloudWatchLogGroupArn": format!(
                    "arn:aws:logs:{SIGNED_REGION}:{account}:log-group:/aws/datasync:*",
                    account = engine::emulator_account_id()
                ),
            }),
            options: json!({}),
        },
        Row {
            case: "a manifest and a task report",
            update: json!({
                "ManifestConfig": manifest_configuration(),
                "TaskReportConfig": task_report_configuration(),
            }),
            reports: json!({
                "ManifestConfig": manifest_configuration(),
                "TaskReportConfig": task_report_configuration(),
            }),
            options: json!({}),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let task_arn = create_task(&router, index, &baseline_configuration(), case).await;
        let before = describe_task(&router, &task_arn, case).await;

        update_task(&router, &task_arn, &row.update, case).await;
        let after = describe_task(&router, &task_arn, case).await;

        for (member, expected) in row
            .reports
            .as_object()
            .expect("every row's expectations are an object")
        {
            assert_eq!(
                &after[member], expected,
                "case {case:?}: expected {member} {expected}, got {actual} in {after}",
                actual = after[member]
            );
        }

        // Every member the task reported BEFORE the update, and this update did not name,
        // still reports the value it had.
        for (member, held) in before
            .as_object()
            .expect("DescribeTask answers an object")
            .iter()
            .filter(|(member, _)| row.reports.get(member).is_none() && *member != "Options")
        {
            assert_eq!(
                &after[member], held,
                "case {case:?}: {member} was not named by the update, expected {held}, \
                 got {actual}",
                actual = after[member]
            );
        }

        // Each option member the update named holds the value it named; each one it did
        // not keeps the value the task held, so nothing fell back to a default.
        let held_options = before["Options"]
            .as_object()
            .expect("DescribeTask reports the task's Options");
        let reported_options = after["Options"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: expected Options, got {after}"));
        assert_eq!(
            reported_options.len(),
            held_options.len(),
            "case {case:?}: an update reports the same option members, got {after}"
        );
        for (member, held) in held_options {
            let expected = row.options.get(member).unwrap_or(held);
            assert_eq!(
                &reported_options[member], expected,
                "case {case:?}: expected Options.{member} {expected}, got {actual}",
                actual = reported_options[member]
            );
        }
    }
}

/// RULE applied twice over: each update lands on what the task holds at the time, so two
/// updates of different members leave a task carrying both, and a second update of one
/// member replaces what the first put there.
#[tokio::test]
async fn updates_accumulate_on_the_configuration_the_task_holds() {
    let case = "two updates of one task";
    let router = service();
    let task_arn = create_task(&router, 0, &baseline_configuration(), case).await;

    update_task(
        &router,
        &task_arn,
        &json!({
            "Name": "first-rename",
            "Options": { "OverwriteMode": "NEVER" },
        }),
        case,
    )
    .await;
    update_task(
        &router,
        &task_arn,
        &json!({
            "Name": "second-rename",
            "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/second" }],
        }),
        case,
    )
    .await;

    let described = describe_task(&router, &task_arn, case).await;
    assert_eq!(
        described["Name"].as_str(),
        Some("second-rename"),
        "case {case:?}: the later rename stands, got {described}"
    );
    assert_eq!(
        described["Options"]["OverwriteMode"].as_str(),
        Some("NEVER"),
        "case {case:?}: the option the first update set survives the second, got {described}"
    );
    assert_eq!(
        described["Includes"],
        json!([{ "FilterType": "SIMPLE_PATTERN", "Value": "/second" }]),
        "case {case:?}: the filter the second update set stands, got {described}"
    );
    assert_eq!(
        described["Excludes"],
        baseline_configuration()["Excludes"],
        "case {case:?}: neither update named Excludes, got {described}"
    );
}

/// RULE applied to the two structured configurations a task carries: "To remove a manifest
/// configuration, specify this parameter as empty" (`UpdateTaskRequest$ManifestConfig`, and
/// the same sentence for `TaskReportConfig`), so a configuration declared EMPTY takes away
/// the one the task held while one left out keeps it.
#[tokio::test]
async fn an_empty_configuration_removes_the_one_the_task_held() {
    let router = service();
    let configured = json!({
        "ManifestConfig": manifest_configuration(),
        "TaskReportConfig": task_report_configuration(),
    });

    // (case, the update, the members that must read back absent afterwards)
    let rows: [(&str, Value, &[&str]); 4] = [
        (
            "both configurations declared empty",
            json!({ "ManifestConfig": {}, "TaskReportConfig": {} }),
            &["ManifestConfig", "TaskReportConfig"],
        ),
        (
            "only the manifest declared empty",
            json!({ "ManifestConfig": {} }),
            &["ManifestConfig"],
        ),
        (
            "only the task report declared empty",
            json!({ "TaskReportConfig": {} }),
            &["TaskReportConfig"],
        ),
        ("neither named at all", json!({ "Name": "kept" }), &[]),
    ];

    for (index, (case, update, removed)) in rows.into_iter().enumerate() {
        let mut create = baseline_configuration();
        for (member, value) in configured.as_object().expect("an object") {
            create[member] = value.clone();
        }
        let task_arn = create_task(&router, index, &create, case).await;
        let before = describe_task(&router, &task_arn, case).await;
        for member in ["ManifestConfig", "TaskReportConfig"] {
            assert_eq!(
                &before[member], &configured[member],
                "case {case:?}: the task was created with a {member}, got {before}"
            );
        }

        update_task(&router, &task_arn, &update, case).await;
        let after = describe_task(&router, &task_arn, case).await;
        for member in ["ManifestConfig", "TaskReportConfig"] {
            if removed.contains(&member) {
                assert!(
                    after[member].is_null(),
                    "case {case:?}: an empty {member} removes the one the task held, \
                     got {after}"
                );
            } else {
                assert_eq!(
                    &after[member], &configured[member],
                    "case {case:?}: {member} was not named, so it is unchanged, got {after}"
                );
            }
        }
    }
}

/// RULE applied to the details a task reports for its schedule: a schedule turned off
/// through this surface is reported as disabled BY the caller that asked for it, with the
/// reason the model words and the instant its status was set; a schedule that is running
/// has no such details.
#[tokio::test]
async fn a_schedule_turned_off_reports_how_and_when_it_was_disabled() {
    let router = service();

    // (case, the Schedule the update carries, whether details are expected)
    let rows: [(&str, Value, bool); 3] = [
        (
            "a schedule with no status at all",
            json!({ "ScheduleExpression": "rate(1 hours)" }),
            false,
        ),
        (
            "a schedule left enabled",
            json!({ "ScheduleExpression": "rate(4 hours)", "Status": "ENABLED" }),
            false,
        ),
        (
            "a schedule turned off",
            json!({ "ScheduleExpression": "cron(0 8 * * 3#1)", "Status": "DISABLED" }),
            true,
        ),
    ];

    for (index, (case, schedule, disabled)) in rows.into_iter().enumerate() {
        let task_arn = create_task(&router, index, &baseline_configuration(), case).await;
        let created = describe_task(&router, &task_arn, case).await;
        update_task(&router, &task_arn, &json!({ "Schedule": schedule }), case).await;
        let after = describe_task(&router, &task_arn, case).await;
        assert_eq!(
            after["Schedule"], schedule,
            "case {case:?}: the schedule the update set reads back, got {after}"
        );

        if !disabled {
            assert!(
                after["ScheduleDetails"].is_null(),
                "case {case:?}: a running schedule has nothing disabled to describe, \
                 got {after}"
            );
            continue;
        }
        let details = &after["ScheduleDetails"];
        assert_eq!(
            details["DisabledBy"].as_str(),
            Some("USER"),
            "case {case:?}: the caller disabled this schedule, got {after}"
        );
        assert_eq!(
            details["DisabledReason"].as_str(),
            Some("Manually disabled by user."),
            "case {case:?}: wrong disabled reason, got {after}"
        );
        let updated_at = details["StatusUpdateTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: expected a StatusUpdateTime instant, got {after}")
        });
        let created_at = created["CreationTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: expected a CreationTime instant, got {created}")
        });
        assert!(
            updated_at >= created_at,
            "case {case:?}: the schedule's status was set after the task was created, \
             got a status update at {updated_at} and a create at {created_at}"
        );
    }
}

/// RULE applied to a request that resolves to nothing: an update of a task this account
/// does not hold is refused in the words the task surface refuses any unresolvable
/// `TaskArn` with, and stores nothing.
#[tokio::test]
async fn an_update_of_a_task_this_account_does_not_hold_is_refused() {
    let case = "an unheld task";
    let router = service();
    let absent = format!(
        "arn:aws:datasync:{SIGNED_REGION}:{account}:task/task-0abcdef1234567890",
        account = engine::emulator_account_id()
    );

    let (status, parsed) = call(
        &router,
        "UpdateTask",
        json!({ "TaskArn": absent, "Name": "nowhere" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected a refusal, got {status} with {parsed}"
    );
    assert_eq!(
        parsed["message"].as_str(),
        Some("Task task-0abcdef1234567890 is not found."),
        "case {case:?}: wrong refusal wording, got {parsed}"
    );
    for member in ["errorCode", "datasyncErrorCode"] {
        assert_eq!(
            parsed[member].as_str(),
            Some("SyncSetNotFound"),
            "case {case:?}: expected {member} to carry the refusal class, got {parsed}"
        );
    }
}

/// RULE applied to a configuration this service refuses: an update whose resulting options
/// contradict each other is refused exactly as a create carrying them is, and the task
/// keeps the configuration it had.
#[tokio::test]
async fn an_update_whose_options_contradict_is_refused_and_changes_nothing() {
    let case = "options that cancel out";
    let router = service();
    // "If `Mtime` is set to `NONE`, `Atime` must also be set to `NONE`" (`Options$Mtime`).
    let contradictory = json!({ "Atime": "BEST_EFFORT", "Mtime": "NONE" });

    let source = create_location(&router, "contradiction-source", case).await;
    let destination = create_location(&router, "contradiction-destination", case).await;
    let (create_status, refused_create) = call(
        &router,
        "CreateTask",
        json!({
            "SourceLocationArn": source,
            "DestinationLocationArn": destination,
            "Options": contradictory,
        }),
    )
    .await;
    assert_eq!(
        create_status, 400,
        "case {case:?}: a create carrying them is refused, got {create_status} with \
         {refused_create}"
    );

    let task_arn = create_task(&router, 0, &baseline_configuration(), case).await;
    let before = describe_task(&router, &task_arn, case).await;
    let (status, refused_update) = call(
        &router,
        "UpdateTask",
        json!({ "TaskArn": task_arn, "Name": "never-stored", "Options": contradictory }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected a refusal, got {status} with {refused_update}"
    );
    assert_eq!(
        refused_update["message"], refused_create["message"],
        "case {case:?}: one wording for one contradiction, got {refused_update} from the \
         update and {refused_create} from the create"
    );
    for member in ["errorCode", "datasyncErrorCode"] {
        assert_eq!(
            refused_update[member], refused_create[member],
            "case {case:?}: one {member} for one contradiction, got {refused_update}"
        );
    }
    assert_eq!(
        describe_task(&router, &task_arn, case).await,
        before,
        "case {case:?}: a refused update stores nothing"
    );
}

/// RULE applied to what the service DOES with a task after an update: the next run of the
/// task is configured by the options the update stored, not by the ones the create did.
#[tokio::test]
async fn the_next_run_of_a_task_uses_the_options_the_update_stored() {
    let case = "a run after a reconfiguration";
    let router = service();
    let task_arn = create_task(&router, 0, &baseline_configuration(), case).await;
    update_task(
        &router,
        &task_arn,
        &json!({
            "Options": {
                "OverwriteMode": "NEVER",
                "TaskQueueing": "DISABLED",
                "BytesPerSecond": 2_097_152_i64,
                "VerifyMode": "NONE",
            },
            "Includes": [{ "FilterType": "SIMPLE_PATTERN", "Value": "/data" }],
        }),
        case,
    )
    .await;

    let started = ok(
        &router,
        "StartTaskExecution",
        json!({ "TaskArn": task_arn }),
        case,
    )
    .await;
    let execution_arn = string(&started, "TaskExecutionArn", case);
    let described = ok(
        &router,
        "DescribeTaskExecution",
        json!({ "TaskExecutionArn": execution_arn }),
        case,
    )
    .await;
    for (member, expected) in [
        ("OverwriteMode", json!("NEVER")),
        ("TaskQueueing", json!("DISABLED")),
        ("BytesPerSecond", json!(2_097_152_i64)),
        ("VerifyMode", json!("NONE")),
    ] {
        assert_eq!(
            described["Options"][member], expected,
            "case {case:?}: the run applies the stored {member}, got {described}"
        );
    }
    assert_eq!(
        described["Includes"],
        json!([{ "FilterType": "SIMPLE_PATTERN", "Value": "/data" }]),
        "case {case:?}: the run filters by the rules the update stored, got {described}"
    );

    // The run is real work this service does, so it is followed to its end: nothing about
    // the reconfiguration leaves a task that cannot run.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = ok(
            &router,
            "DescribeTaskExecution",
            json!({ "TaskExecutionArn": execution_arn }),
            case,
        )
        .await;
        if string(&read, "Status", case) == "SUCCESS" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the run never reached SUCCESS, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
