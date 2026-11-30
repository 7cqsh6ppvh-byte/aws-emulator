// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FSx for Lustre data-repository-task slice, driven over the wire.
//!
//! RULE: a data repository task is a resource of its own, run ON a file system this account
//! holds, and its work is ASYNCHRONOUS — so an accepted `CreateDataRepositoryTask` persists a
//! record in `PENDING` and answers with it, the clock then owes that record its way through
//! `EXECUTING` to `SUCCEEDED`, `DescribeDataRepositoryTasks` reports exactly those stored
//! values (selected by the `TaskIds` and the `Filters` a request names TOGETHER, and paged at
//! `MaxResults` under a cursor scoped to that selection), and `CancelDataRepositoryTask`
//! takes a task that has NOT ended to `CANCELING` while a task that HAS ended is refused with
//! `DataRepositoryTaskEnded` naming the lifecycle it ended in. While a file system still has
//! an unfinished task it cannot be deleted; once the task is finished it can, and the task
//! goes with it.
//!
//! Every case goes through the same front door a client uses, through the helpers in the
//! parent suite: nothing here reaches into the store directly, so a response that is not
//! computed from persisted state cannot pass. The tables span what the rule generalises over
//! — each modelled task `Type`, whether the request names paths, a completion report, a
//! release configuration or tags, which lifecycle a task is in when a cancel arrives, how a
//! listing selects (by id, by each modelled filter name, by both), and where a page boundary
//! falls — rather than one recorded request.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_fsx_awssimbaapiservice_v20180301::state::{
    DATA_REPOSITORY_TASK_FILTER_NAMES, DEFAULT_REPORT_FORMAT, DEFAULT_REPORT_SCOPE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::file_system_lifecycle::{
    call, emulator, ok, tag_pairs, with_client_request_token, Emulator, ACCOUNT, REGION,
};
use crate::not_found_messages::error_of;

/// How long a wait below gives a clock-owed step to be materialised: far longer than the
/// service's own transition span, so what a wait is bounded by is the CONDITION and not how
/// fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
/// How long a wait below pauses between two looks.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// The modelled `DataRepositoryTaskLifecycle` values this suite observes
/// (`smithy_query(query="shape", shape="DataRepositoryTaskLifecycle")`: PENDING | EXECUTING |
/// FAILED | SUCCEEDED | CANCELED | CANCELING).
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const EXECUTING: &str = "EXECUTING";
/// See [`PENDING`].
const SUCCEEDED: &str = "SUCCEEDED";
/// See [`PENDING`].
const CANCELING: &str = "CANCELING";
/// See [`PENDING`].
const CANCELED: &str = "CANCELED";
/// See [`PENDING`].
const FAILED: &str = "FAILED";

/// The modelled `DataRepositoryTaskType` values, every one of which this suite creates
/// (`smithy_query(query="shape", shape="DataRepositoryTaskType")`: EXPORT_TO_REPOSITORY |
/// IMPORT_METADATA_FROM_REPOSITORY | RELEASE_DATA_FROM_FILESYSTEM | AUTO_RELEASE_DATA).
const EXPORT_TO_REPOSITORY: &str = "EXPORT_TO_REPOSITORY";
/// See [`EXPORT_TO_REPOSITORY`].
const IMPORT_METADATA_FROM_REPOSITORY: &str = "IMPORT_METADATA_FROM_REPOSITORY";
/// See [`EXPORT_TO_REPOSITORY`].
const RELEASE_DATA_FROM_FILESYSTEM: &str = "RELEASE_DATA_FROM_FILESYSTEM";
/// See [`EXPORT_TO_REPOSITORY`].
const AUTO_RELEASE_DATA: &str = "AUTO_RELEASE_DATA";

/// A `TaskId` of the shape the model fixes (`^(task-[0-9a-f]{17,})$`, `length 12..128`) that
/// names no task of this account.
const UNHELD_TASK: &str = "task-0ffffffffffffffff";

/// A `FileSystemId` of the shape the model fixes (`^(fs-[0-9a-f]{8,})$`) that names no file
/// system of this account.
const UNHELD_FILE_SYSTEM: &str = "fs-0ffffffffffffffff";

/// Create an FSx for Lustre file system — the type that runs data repository tasks — and
/// answer its `FileSystemId`.
async fn lustre_file_system(account: &Emulator) -> String {
    created_file_system(
        account,
        &json!({
            "FileSystemType": "LUSTRE",
            "FileSystemTypeVersion": "2.12",
            "StorageCapacity": 1200,
            "SubnetIds": [account.subnet_a()],
            "LustreConfiguration": { "DeploymentType": "SCRATCH_2" },
        }),
    )
    .await
}

/// Create the file system `request` describes and answer its `FileSystemId`.
async fn created_file_system(account: &Emulator, request: &Value) -> String {
    ok(
        account,
        "CreateFileSystem",
        &with_client_request_token(request),
    )
    .await["FileSystem"]["FileSystemId"]
        .as_str()
        .expect("CreateFileSystem must answer a FileSystemId")
        .to_string()
}

/// `CreateDataRepositoryTask` as `(status, body)`, so a case can assert on a refusal too.
async fn create_task(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "CreateDataRepositoryTask", request).await
}

/// Start one task of `task_type` on `file_system_id`, requiring it to be served, and answer
/// the stored `DataRepositoryTask` the create reported.
async fn start_task(
    router: &MultiServiceRouter,
    file_system_id: &str,
    task_type: &str,
) -> Value {
    ok(
        router,
        "CreateDataRepositoryTask",
        &json!({
            "FileSystemId": file_system_id,
            "Type": task_type,
            "Report": { "Enabled": false },
        }),
    )
    .await["DataRepositoryTask"]
        .clone()
}

/// The tasks one `DescribeDataRepositoryTasks` request reports.
async fn described(router: &MultiServiceRouter, request: &Value) -> Vec<Value> {
    ok(router, "DescribeDataRepositoryTasks", request).await["DataRepositoryTasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `TaskId`s one `DescribeDataRepositoryTasks` request reports, in the order it reported
/// them.
async fn described_ids(router: &MultiServiceRouter, request: &Value) -> Vec<String> {
    described(router, request)
        .await
        .iter()
        .map(|task| task["TaskId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The stored task `task_id`, as `DescribeDataRepositoryTasks` reports it when asked for that
/// one id.
async fn described_one(router: &MultiServiceRouter, task_id: &str) -> Value {
    let reported = described(router, &json!({ "TaskIds": [task_id] })).await;
    assert_eq!(
        reported.len(),
        1,
        "case {task_id:?}: exactly the task asked about must be reported, got {reported:?}"
    );
    reported[0].clone()
}

/// Look again until the task `task_id` reports `expected`, or [`SETTLE_DEADLINE`] passes, and
/// answer the task as it then stands.
///
/// A step this service owes the clock is never slept for: the condition is polled, so a case
/// is bounded by what the store reports and not by how fast the host runs.
async fn await_lifecycle(router: &MultiServiceRouter, task_id: &str, expected: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = described_one(router, task_id).await;
        if reported["Lifecycle"] == json!(expected) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {expected:?}: {task_id} never reported it, last {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The modelled `TaskId` pattern `^(task-[0-9a-f]{17,})$`, with `length 12..128`.
fn is_well_formed_task_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix("task-") else {
        return false;
    };
    (12..=128).contains(&id.len())
        && hex.len() >= 17
        && hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
}

/// One row of the create table: the task a request asks for, and what the stored record must
/// carry back.
struct CreateRow {
    case: &'static str,
    /// The modelled `Type` of the task.
    task_type: &'static str,
    /// The `Paths` the request names, if any.
    paths: &'static [&'static str],
    /// The `Report` the request names.
    report: fn() -> Value,
    /// The `Report` the stored task must carry.
    stored_report: fn() -> Value,
    /// The `CapacityToRelease` the request names, if any.
    capacity_to_release: Option<i64>,
    /// The `ReleaseConfiguration` the request names, if any.
    release_configuration: Option<fn() -> Value>,
    /// The tags the request names.
    tags: &'static [(&'static str, &'static str)],
}

/// RULE: an accepted create persists a task of the file system it names, in `PENDING` with no
/// start or end time yet, and answers the stored record — which is exactly what a following
/// `DescribeDataRepositoryTasks` reports.
///
/// The rows differ along what the rule generalises over: each modelled task `Type`, whether
/// the request names paths (none, one, several), whether it asks for a completion report (and
/// whether it names that report's format and scope, which have one supported value each),
/// whether it names a release capacity or a release configuration, and whether it carries
/// tags.
#[tokio::test]
async fn a_created_task_is_the_stored_record_a_later_read_reports() {
    let account = emulator().await;
    let rows: &[CreateRow] = &[
        CreateRow {
            case: "an export task with no paths and no report",
            task_type: EXPORT_TO_REPOSITORY,
            paths: &[],
            report: || json!({ "Enabled": false }),
            stored_report: || json!({ "Enabled": false }),
            capacity_to_release: None,
            release_configuration: None,
            tags: &[],
        },
        CreateRow {
            case: "an export task with one path and a report whose format and scope are stated",
            task_type: EXPORT_TO_REPOSITORY,
            paths: &["/mnt/fsx/project"],
            report: || {
                json!({
                    "Enabled": true,
                    "Path": "s3://amzn-s3-demo-bucket/reports",
                    "Format": DEFAULT_REPORT_FORMAT,
                    "Scope": DEFAULT_REPORT_SCOPE,
                })
            },
            stored_report: || {
                json!({
                    "Enabled": true,
                    "Path": "s3://amzn-s3-demo-bucket/reports",
                    "Format": DEFAULT_REPORT_FORMAT,
                    "Scope": DEFAULT_REPORT_SCOPE,
                })
            },
            capacity_to_release: None,
            release_configuration: None,
            tags: &[("owner", "storage")],
        },
        CreateRow {
            case: "an import task with several paths and a report that states neither format \
                   nor scope",
            task_type: IMPORT_METADATA_FROM_REPOSITORY,
            paths: &["/mnt/fsx/a", "/mnt/fsx/b", "/mnt/fsx/c/d"],
            report: || json!({ "Enabled": true, "Path": "s3://amzn-s3-demo-bucket/r" }),
            // The one supported value of each is MATERIALISED, so the stored task reports the
            // report it really has.
            stored_report: || {
                json!({
                    "Enabled": true,
                    "Path": "s3://amzn-s3-demo-bucket/r",
                    "Format": DEFAULT_REPORT_FORMAT,
                    "Scope": DEFAULT_REPORT_SCOPE,
                })
            },
            capacity_to_release: None,
            release_configuration: None,
            tags: &[],
        },
        CreateRow {
            case: "a release task with a last-accessed-time criterion",
            task_type: RELEASE_DATA_FROM_FILESYSTEM,
            paths: &["/mnt/fsx/cold"],
            report: || json!({ "Enabled": false }),
            stored_report: || json!({ "Enabled": false }),
            capacity_to_release: None,
            release_configuration: Some(|| {
                json!({ "DurationSinceLastAccess": { "Unit": "DAYS", "Value": 9 } })
            }),
            tags: &[("retention", "cold"), ("owner", "storage")],
        },
        CreateRow {
            case: "an auto-release task with a capacity to release",
            task_type: AUTO_RELEASE_DATA,
            paths: &[],
            report: || json!({ "Enabled": false }),
            stored_report: || json!({ "Enabled": false }),
            capacity_to_release: Some(1024),
            release_configuration: None,
            tags: &[],
        },
    ];

    for row in rows {
        // One file system per row: at most one unfinished task runs on a file system at a
        // time, which the refusal table below is about.
        let file_system_id = lustre_file_system(&account).await;
        let mut request = json!({
            "FileSystemId": file_system_id,
            "Type": row.task_type,
            "Report": (row.report)(),
        });
        if !row.paths.is_empty() {
            request["Paths"] = json!(row.paths);
        }
        if let Some(capacity) = row.capacity_to_release {
            request["CapacityToRelease"] = json!(capacity);
        }
        if let Some(configuration) = row.release_configuration {
            request["ReleaseConfiguration"] = configuration();
        }
        if !row.tags.is_empty() {
            request["Tags"] = Value::Array(
                row.tags
                    .iter()
                    .map(|(key, value)| json!({ "Key": key, "Value": value }))
                    .collect(),
            );
        }

        let (status, answered) = create_task(&account, &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: the create must be served, got HTTP {status} with body {answered}",
            row.case
        );
        let created = answered["DataRepositoryTask"].clone();

        let task_id = created["TaskId"].as_str().unwrap_or_default().to_string();
        assert!(
            is_well_formed_task_id(&task_id),
            "case {:?}: expected a modelled TaskId, got {task_id:?}",
            row.case
        );
        assert_eq!(
            created["Lifecycle"],
            json!(PENDING),
            "case {:?}: expected the task to start PENDING, got {:?}",
            row.case,
            created["Lifecycle"]
        );
        assert_eq!(
            created["Type"],
            json!(row.task_type),
            "case {:?}: expected the Type the request stated, got {:?}",
            row.case,
            created["Type"]
        );
        assert_eq!(
            created["FileSystemId"],
            json!(file_system_id),
            "case {:?}: expected the file system the task runs on, got {:?}",
            row.case,
            created["FileSystemId"]
        );
        assert_eq!(
            created["ResourceARN"],
            json!(format!("arn:aws:fsx:{REGION}:{ACCOUNT}:task/{task_id}")),
            "case {:?}: expected the task's own ARN, got {:?}",
            row.case,
            created["ResourceARN"]
        );
        assert!(
            created["CreationTime"].is_number(),
            "case {:?}: expected a CreationTime, got {:?}",
            row.case,
            created["CreationTime"]
        );
        assert_eq!(
            (
                created.get("StartTime").cloned(),
                created.get("EndTime").cloned()
            ),
            (None, None),
            "case {:?}: a task that has not started reports no StartTime or EndTime, got \
             {created:?}",
            row.case
        );
        assert_eq!(
            created["Report"],
            (row.stored_report)(),
            "case {:?}: expected the stored CompletionReport, got {:?}",
            row.case,
            created["Report"]
        );
        let expected_paths = if row.paths.is_empty() {
            None
        } else {
            Some(json!(row.paths))
        };
        assert_eq!(
            created.get("Paths").cloned(),
            expected_paths,
            "case {:?}: expected the Paths the request stated, got {:?}",
            row.case,
            created.get("Paths")
        );
        assert_eq!(
            created.get("CapacityToRelease").and_then(Value::as_i64),
            row.capacity_to_release,
            "case {:?}: expected the CapacityToRelease the request stated, got {:?}",
            row.case,
            created.get("CapacityToRelease")
        );
        assert_eq!(
            created.get("ReleaseConfiguration").cloned(),
            row.release_configuration.map(|configuration| configuration()),
            "case {:?}: expected the ReleaseConfiguration the request stated, got {:?}",
            row.case,
            created.get("ReleaseConfiguration")
        );
        let mut expected_tags: Vec<(String, String)> = row
            .tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        expected_tags.sort();
        assert_eq!(
            tag_pairs(created.get("Tags")),
            expected_tags,
            "case {:?}: expected the tags the request stated, got {:?}",
            row.case,
            created.get("Tags")
        );
        // Nothing failed and nothing was processed: the file systems this emulator serves
        // carry no files, so the task's running totals are zero and the documented invariant
        // (TotalCount = SucceededCount + FailedCount) holds.
        assert_eq!(
            (
                created["Status"]["TotalCount"].as_i64(),
                created["Status"]["SucceededCount"].as_i64(),
                created["Status"]["FailedCount"].as_i64(),
            ),
            (Some(0), Some(0), Some(0)),
            "case {:?}: expected zero running totals, got {:?}",
            row.case,
            created["Status"]
        );
        assert!(
            created["Status"]["LastUpdatedTime"].is_number(),
            "case {:?}: expected a Status.LastUpdatedTime, got {:?}",
            row.case,
            created["Status"]
        );
        assert_eq!(
            created.get("FailureDetails").cloned(),
            None,
            "case {:?}: a task that has not failed reports no FailureDetails, got {created:?}",
            row.case
        );

        // The create answered the STORED record: the read reports the very same object.
        assert_eq!(
            described_one(&account, &task_id).await,
            created,
            "case {:?}: the stored task must be what the create answered",
            row.case
        );
    }
}

/// RULE: the work is asynchronous, so the clock owes a created task its way out of `PENDING`,
/// through `EXECUTING`, to `SUCCEEDED` — and each step is reported with the timestamps that
/// step writes: a `StartTime` once the task begins, an `EndTime` once it completes, and a
/// `Status.LastUpdatedTime` that never moves backwards.
///
/// The rows differ along what the rule generalises over: the task type whose work the clock
/// runs.
#[tokio::test]
async fn the_clock_takes_a_created_task_to_succeeded() {
    let account = emulator().await;
    for task_type in [
        EXPORT_TO_REPOSITORY,
        IMPORT_METADATA_FROM_REPOSITORY,
        RELEASE_DATA_FROM_FILESYSTEM,
        AUTO_RELEASE_DATA,
    ] {
        let file_system_id = lustre_file_system(&account).await;
        let created = start_task(&account, &file_system_id, task_type).await;
        let task_id = created["TaskId"].as_str().unwrap_or_default().to_string();
        let created_at = created["CreationTime"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {task_type:?}: a task carries a CreationTime"));

        let finished = await_lifecycle(&account, &task_id, SUCCEEDED).await;
        let started_at = finished["StartTime"].as_f64().unwrap_or_else(|| {
            panic!("case {task_type:?}: a task that ran carries a StartTime, got {finished:?}")
        });
        let ended_at = finished["EndTime"].as_f64().unwrap_or_else(|| {
            panic!("case {task_type:?}: a completed task carries an EndTime, got {finished:?}")
        });
        assert!(
            created_at <= started_at && started_at <= ended_at,
            "case {task_type:?}: expected CreationTime <= StartTime <= EndTime, got \
             {created_at} / {started_at} / {ended_at}"
        );
        assert_eq!(
            finished["Status"]["LastUpdatedTime"].as_f64(),
            Some(ended_at),
            "case {task_type:?}: the status was last updated when the task ended, got {:?}",
            finished["Status"]
        );
        // Still the stored record, with nothing else changed by the steps the clock ran.
        assert_eq!(
            finished["Type"],
            json!(task_type),
            "case {task_type:?}: the Type must not change as the task runs, got {:?}",
            finished["Type"]
        );
        assert_eq!(
            finished["FileSystemId"],
            json!(file_system_id),
            "case {task_type:?}: the task must stay on its file system, got {:?}",
            finished["FileSystemId"]
        );
    }
}

/// RULE: `CancelDataRepositoryTask` stops a task that has NOT ended — the task answers
/// `CANCELING` and the clock owes it `CANCELED` — while a task that HAS ended is refused with
/// `DataRepositoryTaskEnded` at HTTP 400, whose message names the lifecycle it ended in; a
/// `TaskId` this account holds no task for is `DataRepositoryTaskNotFound`.
///
/// The rows differ along what the rule generalises over: the lifecycle the task is in when the
/// cancel arrives.
#[tokio::test]
async fn a_cancel_stops_an_unfinished_task_and_is_refused_once_it_has_ended() {
    let account = emulator().await;

    // A task that is still PENDING is canceled, and the clock finishes the cancellation.
    let file_system_id = lustre_file_system(&account).await;
    let pending = start_task(&account, &file_system_id, EXPORT_TO_REPOSITORY).await;
    let pending_id = pending["TaskId"].as_str().unwrap_or_default().to_string();
    let canceled = ok(
        &account,
        "CancelDataRepositoryTask",
        &json!({ "TaskId": pending_id }),
    )
    .await;
    assert_eq!(
        (canceled["TaskId"].clone(), canceled["Lifecycle"].clone()),
        (json!(pending_id), json!(CANCELING)),
        "case \"a PENDING task\": expected the task to answer CANCELING, got {canceled}"
    );
    assert_eq!(
        described_one(&account, &pending_id).await["Lifecycle"],
        json!(CANCELING),
        "case \"a PENDING task\": the stored task must report what the cancel answered"
    );

    // `@idempotent`: a retried cancel of a task that is already being canceled answers as the
    // first one did rather than refusing it.
    let retried = ok(
        &account,
        "CancelDataRepositoryTask",
        &json!({ "TaskId": pending_id }),
    )
    .await;
    assert_eq!(
        retried["Lifecycle"],
        json!(CANCELING),
        "case \"a CANCELING task\": a retried cancel answers as the first one did, got {retried}"
    );

    let ended = await_lifecycle(&account, &pending_id, CANCELED).await;
    assert!(
        ended["EndTime"].is_number(),
        "case \"a CANCELED task\": a task that ended carries an EndTime, got {ended:?}"
    );

    // A task that has ended, in each lifecycle a task of this slice can end in: the refusal
    // names that lifecycle.
    let succeeded_file_system = lustre_file_system(&account).await;
    let succeeded = start_task(&account, &succeeded_file_system, EXPORT_TO_REPOSITORY).await;
    let succeeded_id = succeeded["TaskId"].as_str().unwrap_or_default().to_string();
    await_lifecycle(&account, &succeeded_id, SUCCEEDED).await;

    for (case, task_id, lifecycle) in [
        ("a CANCELED task", pending_id.clone(), CANCELED),
        ("a SUCCEEDED task", succeeded_id.clone(), SUCCEEDED),
    ] {
        let (status, code, message) = error_of(
            &account,
            "CancelDataRepositoryTask",
            &json!({ "TaskId": task_id }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "DataRepositoryTaskEnded"),
            "case {case:?}: expected 400 DataRepositoryTaskEnded, got {status} {code} \
             with {message:?}"
        );
        assert_eq!(
            message,
            format!(
                "Data repository task cannot be canceled if it is in the lifecycle state of \
                 {lifecycle}."
            ),
            "case {case:?}: expected the refusal to name the lifecycle the task ended in, got \
             {message:?}"
        );
        assert_eq!(
            described_one(&account, &task_id).await["Lifecycle"],
            json!(lifecycle),
            "case {case:?}: a refused cancel must not change the task"
        );
    }

    // A task id this account holds nothing for.
    let (status, code, message) = error_of(
        &account,
        "CancelDataRepositoryTask",
        &json!({ "TaskId": UNHELD_TASK }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "DataRepositoryTaskNotFound"),
        "case \"an unheld task\": expected 400 DataRepositoryTaskNotFound, got {status} {code} \
         with {message:?}"
    );
    assert_eq!(
        message,
        format!("Data repository task '{UNHELD_TASK}' does not exist."),
        "case \"an unheld task\": expected the refusal to name the id asked about, got \
         {message:?}"
    );
}

/// RULE: `DescribeDataRepositoryTasks` reports the stored tasks a request selects — the
/// `TaskIds` and the `Filters` it names select TOGETHER, a filter value that matches nothing
/// selects nothing, a `TaskIds` entry this account holds no task for is
/// `DataRepositoryTaskNotFound`, a filter name the listing does not select by is `BadRequest`,
/// and a page is `MaxResults` long under a cursor scoped to that selection.
///
/// The rows differ along what the rule generalises over: how the selection is written (no
/// selection, by id, by each modelled filter name, by both), how many tasks it admits, and
/// where the page boundary falls.
#[tokio::test]
async fn a_listing_reports_the_tasks_the_request_selects() {
    let account = emulator().await;

    // Three tasks on three file systems, each let run to SUCCEEDED so the selection below is
    // decided by the request and not by a step the clock still owes.
    let mut file_systems: Vec<String> = Vec::new();
    let mut task_ids: Vec<String> = Vec::new();
    for task_type in [
        EXPORT_TO_REPOSITORY,
        IMPORT_METADATA_FROM_REPOSITORY,
        RELEASE_DATA_FROM_FILESYSTEM,
    ] {
        let file_system_id = lustre_file_system(&account).await;
        let created = start_task(&account, &file_system_id, task_type).await;
        let task_id = created["TaskId"].as_str().unwrap_or_default().to_string();
        await_lifecycle(&account, &task_id, SUCCEEDED).await;
        file_systems.push(file_system_id);
        task_ids.push(task_id);
    }
    // Minted ids sort in creation order, which is the order a listing walks them in.
    let mut all = task_ids.clone();
    all.sort();
    assert_eq!(
        all, task_ids,
        "the minted ids must sort in creation order for the page assertions below"
    );

    let selections: &[(&str, Value, Vec<String>)] = &[
        ("no selection at all", json!({}), task_ids.clone()),
        (
            "one id",
            json!({ "TaskIds": [task_ids[1]] }),
            vec![task_ids[1].clone()],
        ),
        (
            "two ids, named out of order",
            json!({ "TaskIds": [task_ids[2], task_ids[0]] }),
            vec![task_ids[0].clone(), task_ids[2].clone()],
        ),
        (
            "the file-system-id filter",
            json!({ "Filters": [{ "Name": "file-system-id", "Values": [file_systems[0]] }] }),
            vec![task_ids[0].clone()],
        ),
        (
            "the file-system-id filter over two file systems",
            json!({
                "Filters": [{
                    "Name": "file-system-id",
                    "Values": [file_systems[0], file_systems[2]],
                }],
            }),
            vec![task_ids[0].clone(), task_ids[2].clone()],
        ),
        (
            "the task-lifecycle filter",
            json!({ "Filters": [{ "Name": "task-lifecycle", "Values": [SUCCEEDED] }] }),
            task_ids.clone(),
        ),
        (
            "a task-lifecycle filter no stored task is in",
            json!({
                "Filters": [{
                    "Name": "task-lifecycle",
                    "Values": [FAILED, PENDING, EXECUTING],
                }],
            }),
            Vec::new(),
        ),
        (
            "an id and a filter that both admit it",
            json!({
                "TaskIds": [task_ids[1]],
                "Filters": [{ "Name": "task-lifecycle", "Values": [SUCCEEDED] }],
            }),
            vec![task_ids[1].clone()],
        ),
        (
            "a file-cache-id filter, which no task of a file system carries a value for",
            json!({ "Filters": [{ "Name": "file-cache-id", "Values": ["fc-0123456789abcdef0"] }] }),
            Vec::new(),
        ),
        (
            "a data-repository-association-id filter, likewise",
            json!({
                "Filters": [{
                    "Name": "data-repository-association-id",
                    "Values": ["dra-0123456789abcdef0"],
                }],
            }),
            Vec::new(),
        ),
    ];
    for (case, request, expected) in selections {
        assert_eq!(
            &described_ids(&account, request).await,
            expected,
            "case {case:?}: expected exactly the selected tasks"
        );
    }

    // A named id the account holds no task for, and one the filters exclude: both are the
    // modelled refusal rather than a shorter page.
    for (case, request) in [
        ("an unheld id", json!({ "TaskIds": [UNHELD_TASK] })),
        (
            "a held id the filters exclude",
            json!({
                "TaskIds": [task_ids[0]],
                "Filters": [{ "Name": "task-lifecycle", "Values": [PENDING] }],
            }),
        ),
    ] {
        let (status, code, message) =
            error_of(&account, "DescribeDataRepositoryTasks", &request).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "DataRepositoryTaskNotFound"),
            "case {case:?}: expected 400 DataRepositoryTaskNotFound, got {status} {code} with \
             {message:?}"
        );
    }

    // A filter name outside the modelled `DataRepositoryTaskFilterName` enum: the value no
    // modelled type can be read from is refused by that type, before the listing selects
    // anything, with this service's own `BadRequest`.
    let (status, code, message) = error_of(
        &account,
        "DescribeDataRepositoryTasks",
        &json!({ "Filters": [{ "Name": "task-type", "Values": [EXPORT_TO_REPOSITORY] }] }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"an unsupported filter name\": expected 400 BadRequest, got {status} {code} with \
         {message:?}"
    );
    // Every name the listing DOES select by is one of the modelled enum's, so each of them is
    // read rather than refused.
    for supported in DATA_REPOSITORY_TASK_FILTER_NAMES {
        let (status, answered) = call(
            &account,
            "DescribeDataRepositoryTasks",
            &json!({ "Filters": [{ "Name": supported, "Values": ["no-such-value"] }] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {supported:?}: a modelled filter name must be read, got HTTP {status} with \
             body {answered}"
        );
    }

    // A `Filter` that names nothing at all: it cannot be read as a selection either, and this
    // refusal is the listing's own, so it states the names the listing accepts.
    let (status, code, message) = error_of(
        &account,
        "DescribeDataRepositoryTasks",
        &json!({ "Filters": [{ "Values": [SUCCEEDED] }] }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"a filter with no name\": expected 400 BadRequest, got {status} {code} with \
         {message:?}"
    );
    for supported in DATA_REPOSITORY_TASK_FILTER_NAMES {
        assert!(
            message.contains(supported),
            "case \"a filter with no name\": the refusal must state the supported names, got \
             {message:?}"
        );
    }

    // One task per page, walked by the cursor the listing mints.
    let mut walked: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    loop {
        let mut request = json!({ "MaxResults": 1 });
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let page = ok(&account, "DescribeDataRepositoryTasks", &request).await;
        let reported: Vec<String> = page["DataRepositoryTasks"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|task| task["TaskId"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            reported.len(),
            1,
            "case \"MaxResults=1\": expected one task per page, got {page}"
        );
        walked.extend(reported);
        next_token = page["NextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            break;
        }
        assert!(
            walked.len() <= task_ids.len(),
            "case \"MaxResults=1\": the walk must end, walked {walked:?}"
        );
    }
    assert_eq!(
        walked, task_ids,
        "case \"MaxResults=1\": the pages together must be the whole listing"
    );

    // A cursor only means something over the selection it was minted for.
    let first_page = ok(
        &account,
        "DescribeDataRepositoryTasks",
        &json!({ "MaxResults": 1 }),
    )
    .await;
    let token = first_page["NextToken"]
        .as_str()
        .expect("an unfinished listing mints a NextToken");
    let (status, code, message) = error_of(
        &account,
        "DescribeDataRepositoryTasks",
        &json!({
            "MaxResults": 1,
            "NextToken": token,
            "Filters": [{ "Name": "task-lifecycle", "Values": [SUCCEEDED] }],
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"a cursor from another selection\": expected 400 BadRequest, got {status} {code} \
         with {message:?}"
    );
}

/// RULE: a create is refused, and stores nothing, when the request names a file system this
/// account does not hold, a file system of a type that runs no data repository task, a file
/// system that already has an unfinished task, or a completion report that is enabled without
/// the location it would be delivered to.
///
/// The rows differ along what the rule generalises over: which class of request is refused and
/// which error the model declares for it.
#[tokio::test]
async fn a_create_is_refused_for_each_class_the_model_declares_an_error_for() {
    let account = emulator().await;

    // A file system id this account holds nothing for.
    let (status, code, message) = error_of(
        &account,
        "CreateDataRepositoryTask",
        &json!({
            "FileSystemId": UNHELD_FILE_SYSTEM,
            "Type": EXPORT_TO_REPOSITORY,
            "Report": { "Enabled": false },
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "FileSystemNotFound"),
        "case \"an unheld file system\": expected 400 FileSystemNotFound, got {status} {code} \
         with {message:?}"
    );
    assert_eq!(
        message,
        format!("File system '{UNHELD_FILE_SYSTEM}' does not exist."),
        "case \"an unheld file system\": expected the refusal to name the id asked about, got \
         {message:?}"
    );

    // A file system of a type that runs no data repository task: the rows span the other
    // modelled `FileSystemType`s this service creates.
    let unsupported: &[(&str, Value)] = &[
        (
            "WINDOWS",
            json!({
                "FileSystemType": "WINDOWS",
                "StorageCapacity": 32,
                "SubnetIds": [account.subnet_a()],
            }),
        ),
        (
            "OPENZFS",
            json!({
                "FileSystemType": "OPENZFS",
                "StorageCapacity": 64,
                "SubnetIds": [account.subnet_a()],
                "OpenZFSConfiguration": {
                    "DeploymentType": "SINGLE_AZ_1",
                    "ThroughputCapacity": 64,
                },
            }),
        ),
    ];
    for (case, request) in unsupported {
        let file_system_id = created_file_system(&account, request).await;
        let (status, code, message) = error_of(
            &account,
            "CreateDataRepositoryTask",
            &json!({
                "FileSystemId": file_system_id,
                "Type": EXPORT_TO_REPOSITORY,
                "Report": { "Enabled": false },
            }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "UnsupportedOperation"),
            "case {case:?}: expected 400 UnsupportedOperation, got {status} {code} with \
             {message:?}"
        );
        assert!(
            message.contains(case),
            "case {case:?}: the refusal must name the type that runs no task, got {message:?}"
        );
        assert_eq!(
            described_ids(&account, &json!({})).await,
            Vec::<String>::new(),
            "case {case:?}: a refused create must store nothing"
        );
    }

    // A completion report that is enabled with no location to deliver it to.
    let file_system_id = lustre_file_system(&account).await;
    let (status, code, message) = error_of(
        &account,
        "CreateDataRepositoryTask",
        &json!({
            "FileSystemId": file_system_id,
            "Type": EXPORT_TO_REPOSITORY,
            "Report": { "Enabled": true },
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"an enabled report with no Path\": expected 400 BadRequest, got {status} {code} \
         with {message:?}"
    );
    assert_eq!(
        described_ids(&account, &json!({})).await,
        Vec::<String>::new(),
        "case \"an enabled report with no Path\": a refused create must store nothing"
    );

    // A file system that already has a task which has not ended, in each unfinished lifecycle
    // a task of this slice goes through.
    let running = start_task(&account, &file_system_id, EXPORT_TO_REPOSITORY).await;
    let running_id = running["TaskId"].as_str().unwrap_or_default().to_string();
    let (status, code, message) = error_of(
        &account,
        "CreateDataRepositoryTask",
        &json!({
            "FileSystemId": file_system_id,
            "Type": IMPORT_METADATA_FROM_REPOSITORY,
            "Report": { "Enabled": false },
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "DataRepositoryTaskExecuting"),
        "case \"a file system with an unfinished task\": expected 400 \
         DataRepositoryTaskExecuting, got {status} {code} with {message:?}"
    );
    assert_eq!(
        described_ids(&account, &json!({})).await,
        vec![running_id.clone()],
        "case \"a file system with an unfinished task\": a refused create must store nothing"
    );

    // Once the task has ended, the same file system takes the next one.
    await_lifecycle(&account, &running_id, SUCCEEDED).await;
    let (status, answered) = create_task(
        &account,
        &json!({
            "FileSystemId": file_system_id,
            "Type": IMPORT_METADATA_FROM_REPOSITORY,
            "Report": { "Enabled": false },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a file system whose task has ended\": the next task must be served, got HTTP \
         {status} with body {answered}"
    );
    assert_eq!(
        described_ids(&account, &json!({})).await.len(),
        2,
        "case \"a file system whose task has ended\": both tasks stay readable"
    );
}

/// RULE: a file system with a data repository task IN PROGRESS cannot be deleted — the delete
/// is refused with `BadRequest` at HTTP 400, naming the two lifecycles the rule is stated for,
/// and the file system stays as it was — while a task that is no longer in one of them holds
/// nothing back; a served delete takes the file system's tasks with it.
///
/// The rows differ along what the rule generalises over: the lifecycle the task is in when the
/// delete arrives — one the rule names, and one it does not.
#[tokio::test]
async fn a_task_in_progress_blocks_deleting_its_file_system() {
    let account = emulator().await;

    // A task the rule names: still PENDING, so the delete is refused.
    let blocked_file_system = lustre_file_system(&account).await;
    let blocking = start_task(&account, &blocked_file_system, EXPORT_TO_REPOSITORY).await;
    let blocking_id = blocking["TaskId"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        blocking["Lifecycle"],
        json!(PENDING),
        "case \"a PENDING task\": the task must still be in a lifecycle the rule names, got \
         {blocking}"
    );
    let (status, code, message) = error_of(
        &account,
        "DeleteFileSystem",
        &json!({ "FileSystemId": blocked_file_system }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"a PENDING task\": expected 400 BadRequest, got {status} {code} with {message:?}"
    );
    assert!(
        message.contains("PENDING or EXECUTING"),
        "case \"a PENDING task\": the refusal must state the rule it enforces, got {message:?}"
    );
    // The refused delete left the file system alone: it is still reported, and still on its way
    // up or available rather than on its way out.
    let described_file_systems = ok(
        &account,
        "DescribeFileSystems",
        &json!({ "FileSystemIds": [blocked_file_system] }),
    )
    .await;
    let lifecycle = described_file_systems["FileSystems"][0]["Lifecycle"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        lifecycle == "CREATING" || lifecycle == "AVAILABLE",
        "case \"a PENDING task\": a refused delete must not move the file system, got \
         {described_file_systems}"
    );

    // Once that task has ended the delete is served, and the task goes with the file system.
    await_lifecycle(&account, &blocking_id, SUCCEEDED).await;
    let deleted = ok(
        &account,
        "DeleteFileSystem",
        &json!({ "FileSystemId": blocked_file_system }),
    )
    .await;
    assert_eq!(
        deleted["Lifecycle"],
        json!("DELETING"),
        "case \"a task that has ended\": expected the delete to report DELETING, got {deleted}"
    );
    await_task_gone(&account, &blocking_id, "a task that has ended").await;

    // A task in a lifecycle the rule does NOT name: one being canceled is already on its way
    // out, so it holds the delete back no longer.
    let canceling_file_system = lustre_file_system(&account).await;
    let canceling = start_task(&account, &canceling_file_system, EXPORT_TO_REPOSITORY).await;
    let canceling_id = canceling["TaskId"].as_str().unwrap_or_default().to_string();
    let answered = ok(
        &account,
        "CancelDataRepositoryTask",
        &json!({ "TaskId": canceling_id }),
    )
    .await;
    assert_eq!(
        answered["Lifecycle"],
        json!(CANCELING),
        "case \"a CANCELING task\": the task must be on its way out, got {answered}"
    );
    let deleted = ok(
        &account,
        "DeleteFileSystem",
        &json!({ "FileSystemId": canceling_file_system }),
    )
    .await;
    assert_eq!(
        deleted["Lifecycle"],
        json!("DELETING"),
        "case \"a CANCELING task\": expected the delete to report DELETING, got {deleted}"
    );
    await_task_gone(&account, &canceling_id, "a CANCELING task").await;
}

/// Look again until the account holds no task with `task_id`, or [`SETTLE_DEADLINE`] passes.
async fn await_task_gone(router: &MultiServiceRouter, task_id: &str, case: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let held = described_ids(router, &json!({})).await;
        if !held.iter().any(|id| id == task_id) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the tasks of a removed file system must go with it, still {held:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// RULE: a task carries its own tags on its own ARN, so the tagging operations work on it
/// exactly as they do on every other FSx resource, and what they change is what the task
/// reports.
#[tokio::test]
async fn the_tagging_operations_work_on_a_tasks_own_arn() {
    let account = emulator().await;
    let file_system_id = lustre_file_system(&account).await;
    let created = ok(
        &account,
        "CreateDataRepositoryTask",
        &json!({
            "FileSystemId": file_system_id,
            "Type": EXPORT_TO_REPOSITORY,
            "Report": { "Enabled": false },
            "Tags": [{ "Key": "owner", "Value": "storage" }],
        }),
    )
    .await["DataRepositoryTask"]
        .clone();
    let task_id = created["TaskId"].as_str().unwrap_or_default().to_string();
    let task_arn = created["ResourceARN"]
        .as_str()
        .expect("a created task carries its own ARN")
        .to_string();

    let listed = ok(
        &account,
        "ListTagsForResource",
        &json!({ "ResourceARN": task_arn }),
    )
    .await;
    assert_eq!(
        tag_pairs(listed.get("Tags")),
        vec![("owner".to_string(), "storage".to_string())],
        "case \"a running task\": the tags on the task's ARN are the ones it was created \
         with, got {listed}"
    );

    ok(
        &account,
        "TagResource",
        &json!({
            "ResourceARN": task_arn,
            "Tags": [{ "Key": "retention", "Value": "nightly" }],
        }),
    )
    .await;
    assert_eq!(
        tag_pairs(described_one(&account, &task_id).await.get("Tags")),
        vec![
            ("owner".to_string(), "storage".to_string()),
            ("retention".to_string(), "nightly".to_string()),
        ],
        "case \"a tagged task\": the task reports the tags the tagging operation added"
    );

    // Once the task has ended, its tags are still its own.
    await_lifecycle(&account, &task_id, SUCCEEDED).await;
    ok(
        &account,
        "UntagResource",
        &json!({ "ResourceARN": task_arn, "TagKeys": ["owner"] }),
    )
    .await;
    assert_eq!(
        tag_pairs(described_one(&account, &task_id).await.get("Tags")),
        vec![("retention".to_string(), "nightly".to_string())],
        "case \"an ended task\": the task reports the tags the tagging operation removed"
    );
}

/// RULE: `ClientRequestToken` makes the create idempotent — a retry carrying the same token
/// and the same parameters replays the first call's task instead of starting a second, and one
/// carrying the same token with different parameters is `IncompatibleParameterError`.
///
/// The rows differ along what the rule generalises over: which parameter the second call
/// changes.
#[tokio::test]
async fn a_client_request_token_replays_the_task_it_created() {
    let account = emulator().await;
    let file_system_id = lustre_file_system(&account).await;
    let request = json!({
        "FileSystemId": file_system_id,
        "Type": EXPORT_TO_REPOSITORY,
        "Report": { "Enabled": false },
        "ClientRequestToken": "task-token-1",
    });
    let created = ok(&account, "CreateDataRepositoryTask", &request).await
        ["DataRepositoryTask"]
        .clone();
    let task_id = created["TaskId"].as_str().unwrap_or_default().to_string();

    let replayed = ok(&account, "CreateDataRepositoryTask", &request).await
        ["DataRepositoryTask"]
        .clone();
    assert_eq!(
        replayed["TaskId"],
        json!(task_id),
        "case \"the same token and the same parameters\": the first task must be replayed, got \
         {replayed}"
    );
    assert_eq!(
        described_ids(&account, &json!({})).await,
        vec![task_id.clone()],
        "case \"the same token and the same parameters\": no second task may be started"
    );

    // The rows differ in which parameter the retry changes.
    let incompatible: &[(&str, Value)] = &[
        (
            "a different Type",
            json!({
                "FileSystemId": file_system_id,
                "Type": IMPORT_METADATA_FROM_REPOSITORY,
                "Report": { "Enabled": false },
                "ClientRequestToken": "task-token-1",
            }),
        ),
        (
            "different Paths",
            json!({
                "FileSystemId": file_system_id,
                "Type": EXPORT_TO_REPOSITORY,
                "Paths": ["/mnt/fsx/other"],
                "Report": { "Enabled": false },
                "ClientRequestToken": "task-token-1",
            }),
        ),
        (
            "a different Report",
            json!({
                "FileSystemId": file_system_id,
                "Type": EXPORT_TO_REPOSITORY,
                "Report": { "Enabled": true, "Path": "s3://amzn-s3-demo-bucket/reports" },
                "ClientRequestToken": "task-token-1",
            }),
        ),
        (
            "different Tags",
            json!({
                "FileSystemId": file_system_id,
                "Type": EXPORT_TO_REPOSITORY,
                "Report": { "Enabled": false },
                "Tags": [{ "Key": "owner", "Value": "storage" }],
                "ClientRequestToken": "task-token-1",
            }),
        ),
    ];
    for (case, request) in incompatible {
        let (status, code, message) =
            error_of(&account, "CreateDataRepositoryTask", request).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "IncompatibleParameterError"),
            "case {case:?}: expected 400 IncompatibleParameterError, got {status} {code} with \
             {message:?}"
        );
        assert_eq!(
            described_ids(&account, &json!({})).await,
            vec![task_id.clone()],
            "case {case:?}: a refused retry must not start a task"
        );
    }

    // The lifecycle a replay reports is the stored one, so a replay after the clock ran the
    // task answers what a read answers.
    await_lifecycle(&account, &task_id, SUCCEEDED).await;
    let replayed = ok(&account, "CreateDataRepositoryTask", &request).await
        ["DataRepositoryTask"]
        .clone();
    assert_eq!(
        replayed,
        described_one(&account, &task_id).await,
        "case \"a replay after the task ended\": the replay must be the stored record"
    );
    assert_eq!(
        replayed["Lifecycle"],
        json!(SUCCEEDED),
        "case \"a replay after the task ended\": expected the stored lifecycle, got {replayed}"
    );
}
