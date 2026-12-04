// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DESTINATION a `CreateExportTask` is given: which values name a
//! bucket the object store could hold, and the refusal for one that names none.
//!
//! CloudWatch Logs and Amazon S3 are mounted on ONE shared engine
//! ([`crate::export_task_objects::Emulator`]) — the same assembly `core/router` performs — so
//! the destination is resolved against the object store itself and never against anything
//! stated here.
//!
//! The rule under test: a `destination` is "the name of S3 bucket for the exported log data",
//! so an export is created only for a bucket the object store HOLDS — and a value the object
//! store cannot address a bucket by at all holds none, whatever else is in the request. Both
//! are refused with the service's one sentence for a destination that is not there, which is
//! why a task id is never minted for either.
//!
//! The table spans what the rule generalises over: a name no bucket of the store carries, and
//! a value outside the length and the character set a bucket name may have — each of which the
//! object store answers for itself.

use serde_json::{json, Value};

use crate::export_task_objects::Emulator;
use crate::harness::now_ms;

/// Milliseconds in one hour, the unit `CreateExportTask$from` / `$to` carry.
const HOUR: i64 = 60 * 60 * 1_000;

/// The error code a destination that is not there is refused with: a parameter of the request
/// is specified incorrectly.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The whole sentence that refusal carries: fixed text, carrying nothing of the request.
/// Stated here independently of the crate under test.
const BUCKET_MISSING: &str = "The given bucket does not exist. Please make sure the bucket is valid.";

/// The longest a bucket name may be for Amazon S3 to ADDRESS a bucket by it at all: "bucket
/// names must be between 3 and 255 characters long" (Amazon S3 User Guide, *Bucket naming
/// rules*, the legacy US East (N. Virginia) rules). A value longer than this names no bucket in
/// any account.
const MAX_ADDRESSABLE_BUCKET_NAME_CHARS: usize = 255;

/// The shortest it may be, from the same rules.
const MIN_ADDRESSABLE_BUCKET_NAME_CHARS: usize = 3;

/// The log group an export reads, with one event inside the window the cases export.
async fn exported_group(emulator: &Emulator, case: &str, group: &str) -> (i64, i64) {
    emulator
        .logs_ok(case, "CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    emulator
        .logs_ok(
            case,
            "CreateLogStream",
            &json!({"logGroupName": group, "logStreamName": "stream"}),
        )
        .await;
    let clock = now_ms();
    let (from, to) = (clock - 2 * HOUR, clock);
    emulator
        .logs_ok(
            case,
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": "stream",
                "logEvents": [{"timestamp": clock - HOUR, "message": "exported"}],
            }),
        )
        .await;
    (from, to)
}

/// RULE: an export whose `destination` names no bucket the object store holds — a name nothing
/// created, or a value the store cannot address a bucket by — is refused with the one sentence
/// for a destination that is not there, and mints no task.
#[tokio::test]
async fn a_destination_naming_no_bucket_is_refused() {
    let emulator = Emulator::new();
    let group = "/export/destination-refusals";
    let (from, to) = exported_group(&emulator, "the exported group", group).await;

    // One bucket the store DOES hold, so every refusal below is about the destination it names
    // and not about the setup.
    emulator.create_bucket("the held bucket", "export-held-bucket").await;

    let too_long = "b".repeat(MAX_ADDRESSABLE_BUCKET_NAME_CHARS + 1);
    let too_short = "b".repeat(MIN_ADDRESSABLE_BUCKET_NAME_CHARS - 1);
    // (case, the destination)
    let refused: Vec<(&str, String)> = vec![
        ("a name nothing created", "export-absent-bucket".to_string()),
        (
            "a name one character longer than one a bucket can be addressed by",
            too_long,
        ),
        ("a name shorter than one a bucket can carry", too_short),
        (
            "a value carrying a character no bucket name may",
            "export bucket!".to_string(),
        ),
        (
            "a value that is a path rather than a name",
            "export-held-bucket/prefix".to_string(),
        ),
    ];

    for (case, destination) in &refused {
        let (status, body) = emulator
            .logs(
                "CreateExportTask",
                &json!({
                    "logGroupName": group,
                    "from": from,
                    "to": to,
                    "destination": destination,
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected the export to be refused, got {status} {body}"
        );
        assert_eq!(
            crate::harness::error_code(&body),
            INVALID_PARAMETER,
            "case {case}: expected {INVALID_PARAMETER}, got {body}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(BUCKET_MISSING),
            "case {case}: expected {BUCKET_MISSING:?}, got {body}"
        );
        assert!(
            body.get("taskId").is_none(),
            "case {case}: a refused export mints no task id, got {body}"
        );
    }

    // And nothing was started: the account's export-task list is still empty, so the refusals
    // consumed neither a task id nor the one active slot.
    let tasks = emulator
        .logs_ok("the refused exports", "DescribeExportTasks", &json!({}))
        .await;
    let listed = tasks
        .get("exportTasks")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(
        listed, 0,
        "case the refused exports: no export task was created, got {tasks}"
    );

    // The same request against the bucket the store holds is served, which is what makes the
    // refusals above about the destination.
    let started = emulator
        .logs_ok(
            "the held bucket",
            "CreateExportTask",
            &json!({
                "logGroupName": group,
                "from": from,
                "to": to,
                "destination": "export-held-bucket",
            }),
        )
        .await;
    assert!(
        started
            .get("taskId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        "case the held bucket: a served export reports a taskId, got {started}"
    );
}
