// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal `DescribeImportTaskBatches` answers first, when a request breaks more than one
//! precondition at once.
//!
//! RULE: the refusals of this read are decided in a fixed order, from the ones that are about
//! the REQUEST to the one that is about STATE — the modelled constraint of the filter's elements
//! (the boundary walk's clause over the whole `ImportStatus` enum), then the operation's own
//! narrower batch-status gate, then the resolution of the `importId` against the imports the
//! account holds. So a request that breaks two of them is told about the earlier one, and the
//! missing-import refusal is reached only by a request whose parameters the service takes.
//!
//! WHICH statuses that gate takes, and the sentence it refuses the others with, belong to
//! [`crate::batch_status_filter_values`]; this suite is about the ORDER the three answers come
//! in, which is what decides the code a client branches on.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.DescribeImportTaskBatches` through the router that mounts it.

use serde_json::{json, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::{
    IMPORT_STATUS_CANCELLED, IMPORT_STATUS_COMPLETED, IMPORT_STATUS_IN_PROGRESS,
};

use crate::harness::Logs;

/// The operation every case calls.
const OP: &str = "DescribeImportTaskBatches";

/// CloudWatch Logs' own error for a parameter it will not accept, which both request-level
/// refusals of this operation carry.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The code a request naming an import the account holds none under is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence that missing import is reported with: fixed text for the condition, carrying not
/// even the id it was handed.
const NO_MATCHING_IMPORT: &str = "No matching import found.";

/// The sentence the operation's own batch-status gate refuses a value it does not take with,
/// pinned literally here rather than built from the crate.
const FILTER_REFUSAL: &str = "BatchStatus must be one of: IN_PROGRESS, COMPLETED, FAILED";

/// The clause the BOUNDARY walk states for a value outside the modelled `ImportStatus` enum:
/// the constraint set the filter's elements must satisfy, over every value the enum declares
/// (`smithy_query(query="shape",shape="ImportStatus")`) in the order this service lists them.
const ENUM_REFUSAL: &str = "1 validation error detected: Value at 'batchImportStatus' failed to \
                            satisfy constraint: Member must satisfy constraint: [Member must \
                            satisfy enum value set: [IN_PROGRESS, COMPLETED, CANCELLED, FAILED]]";

/// A CloudTrail Lake event data store to import from.
const SOURCE: &str =
    "arn:aws:cloudtrail:eu-west-2:123456789012:eventdatastore/33333333-3333-3333-3333-333333333333";

/// An id in the form an import id is written in that the account holds nothing under, so it is
/// not refused for its form.
const UNHELD: &str = "0e1d2c3b-0000-4000-8000-00000000dcba";

/// A value no value of the modelled enum spells.
const OUTSIDE_THE_ENUM: &str = "NOT_A_STATUS";

/// The role an import runs under, in the caller's own account.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/CloudWatchLogsImport",
        ::engine::emulator_account_id()
    )
}

/// One import task created over the wire, answering the `importId` the service minted for it.
async fn create_import(logs: &Logs) -> String {
    let created = logs
        .ok(
            "CreateImportTask",
            &json!({"importSourceArn": SOURCE, "importRoleArn": role_arn()}),
        )
        .await;
    created
        .get("importId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a created import carries an importId, got {created}"))
        .to_string()
}

/// Each of the three refusals wins over the ones below it, and the import is resolved only once
/// the request's own parameters are taken.
#[tokio::test]
async fn the_refusals_of_a_batch_read_are_answered_in_one_order() {
    let logs = Logs::new();
    let held = create_import(&logs).await;

    // (case, the importId, the statuses filtered on, the code, the message)
    let rows: Vec<(&str, String, Vec<&str>, &str, &str)> = vec![
        // A value outside the ENUM, on an import that is not there: the modelled clause wins
        // over both the gate and the lookup.
        (
            "outside the enum, on an unheld import",
            UNHELD.to_string(),
            vec![OUTSIDE_THE_ENUM],
            INVALID_PARAMETER,
            ENUM_REFUSAL,
        ),
        // The same value beside one the gate does not take: still the modelled clause.
        (
            "outside the enum beside a value the gate refuses",
            held.clone(),
            vec![OUTSIDE_THE_ENUM, IMPORT_STATUS_CANCELLED],
            INVALID_PARAMETER,
            ENUM_REFUSAL,
        ),
        // Inside the enum but outside the gate's set, on an import that is not there: the gate
        // wins over the lookup.
        (
            "inside the enum but outside the gate, on an unheld import",
            UNHELD.to_string(),
            vec![IMPORT_STATUS_CANCELLED],
            INVALID_PARAMETER,
            FILTER_REFUSAL,
        ),
        // Every parameter taken, on an import that is not there: the lookup is reached.
        (
            "a filter the gate takes, on an unheld import",
            UNHELD.to_string(),
            vec![IMPORT_STATUS_IN_PROGRESS, IMPORT_STATUS_COMPLETED],
            NOT_FOUND,
            NO_MATCHING_IMPORT,
        ),
    ];

    for (case, import_id, statuses, expected_code, expected_message) in rows {
        let (code, message) = logs
            .refusal(
                OP,
                &json!({"importId": import_id, "batchImportStatus": statuses}),
            )
            .await;
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected {expected_code}, got {code} / {message:?}"
        );
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected {expected_message:?}, got {message:?}"
        );
    }

    // And the read the account's own import answers, so no row above passed because the
    // operation refuses everything.
    let page = logs
        .ok(
            OP,
            &json!({"importId": held, "batchImportStatus": [IMPORT_STATUS_IN_PROGRESS]}),
        )
        .await;
    assert_eq!(
        page.get("importId").and_then(Value::as_str),
        Some(held.as_str()),
        "case a taken filter on a held import: expected the task's own report, got {page}"
    );
}
