// SPDX-License-Identifier: CC0-1.0

//! The statuses `DescribeImportTaskBatches` TAKES as a filter on an import task's batches.
//!
//! RULE: a filter member whose admitted values are FEWER than the enum the model has it target
//! is judged against the set the service applies, by the operation carrying it: a value inside
//! the enum but outside that set is the incorrectly specified parameter it is, refused in the
//! sentence this surface states for one — the parameter at fault and the values it takes —
//! before the resource the request names is resolved. A value outside the ENUM is a different
//! refusal, the modelled-constraint clause the boundary walk states
//! ([`crate::container_member_constraint_clauses`]).
//!
//! The batch-status filter is the member this holds for: `batchImportStatus` targets
//! `ImportStatusList`, whose member targets `ImportStatus` (`IN_PROGRESS`, `CANCELLED`,
//! `COMPLETED`, `FAILED` — `smithy_query(query="shape", shape="ImportStatus")`), and the
//! service takes `IN_PROGRESS`, `COMPLETED` and `FAILED` at it. The task-status filter of
//! `DescribeImportTasks` takes every value of the same enum, which is why this is a fact about
//! the MEMBER and not about the enum.
//!
//! The rows span what the rule generalises over: the refused value alone, before an admitted
//! one and after one, each admitted value on its own, all of them together, and no filter at
//! all — and the same filter on the task-status member of the sibling read, which takes the
//! value this one refuses.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so what is
//! asserted here is what a client reads off the wire.

use serde_json::{json, Value};

use crate::harness::Logs;

/// The operation whose filter is under test.
const OP: &str = "DescribeImportTaskBatches";

/// CloudWatch Logs' own error for a parameter it will not accept.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// A CloudTrail Lake event data store to import from — "the ARN of the source to import from"
/// (`CreateImportTask$importSourceArn`).
const SOURCE: &str =
    "arn:aws:cloudtrail:eu-west-2:123456789012:eventdatastore/22222222-2222-2222-2222-222222222222";

/// The statuses this filter takes, in the order the sentence that refuses the others states
/// them: the one an import's batch is in while the import is still moving data, then the two it
/// settles at.
const TAKEN: [&str; 3] = ["IN_PROGRESS", "COMPLETED", "FAILED"];

/// A value of the same enum that this filter does NOT take. Source:
/// `smithy_query(query="shape", shape="ImportStatus")` declares it, and the filter's own
/// refusal does not list it.
const NOT_TAKEN: &str = "CANCELLED";

/// The whole sentence a `batchImportStatus` value this filter does not take is refused with: the
/// parameter at fault and the values it takes, in the order the service lists them. It carries
/// nothing of the request — neither the value rejected nor the import the call names.
fn expected_refusal() -> String {
    format!("BatchStatus must be one of: {}", TAKEN.join(", "))
}

/// The role an import runs under, in the CALLER's own account: a role of another account cannot
/// be passed to the service, so a create meant to be accepted names one of this account's own.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/CloudWatchLogsImport",
        ::engine::emulator_account_id()
    )
}

/// One import task created over the wire, answering the `importId` the service minted for it —
/// so every read below names a task this account really holds.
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

/// RULE: a `batchImportStatus` value the filter does not take is refused with the sentence
/// naming the values it does, whatever else the filter names and whether or not the import
/// exists.
#[tokio::test]
async fn a_batch_status_the_filter_does_not_take_is_refused() {
    let logs = Logs::new();
    let import_id = create_import(&logs).await;
    let expected = expected_refusal();

    // (case, the importId the request names, the statuses it filters on)
    let rows: Vec<(&str, String, Vec<&str>)> = vec![
        (
            "the value alone",
            import_id.clone(),
            vec![NOT_TAKEN],
        ),
        (
            "the value after a taken one",
            import_id.clone(),
            vec!["IN_PROGRESS", NOT_TAKEN],
        ),
        (
            "the value before a taken one",
            import_id.clone(),
            vec![NOT_TAKEN, "COMPLETED"],
        ),
        (
            "the value twice",
            import_id.clone(),
            vec![NOT_TAKEN, NOT_TAKEN],
        ),
        // The filter is judged before the import is resolved, so an id in the right form that
        // names no task of this account is still refused for the filter.
        (
            "an import this account does not hold",
            "9d1b9b3e-0000-4000-8000-00000000000d".to_string(),
            vec![NOT_TAKEN],
        ),
    ];
    for (case, id, statuses) in rows {
        let (code, message) = logs
            .refusal(OP, &json!({"importId": id, "batchImportStatus": statuses}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} / {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// Every status the refusal lists IS taken: each one on its own, all of them together, and a
/// request that names none at all, all served from the created task's own batches.
#[tokio::test]
async fn every_status_the_filter_states_is_taken() {
    let logs = Logs::new();
    let import_id = create_import(&logs).await;

    let mut filters: Vec<(String, Value)> = TAKEN
        .iter()
        .map(|status| ((*status).to_string(), json!([status])))
        .collect();
    filters.push(("all of them".to_string(), json!(TAKEN)));
    filters.push(("none at all".to_string(), json!([])));

    for (case, statuses) in filters {
        let body = json!({"importId": import_id, "batchImportStatus": statuses});
        let (status, parsed) = logs.call(OP, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the read served, got {status} {parsed}"
        );
        assert!(
            parsed.get("importBatches").is_some(),
            "case {case:?}: the response reports the task's batches, got {parsed}"
        );
    }

    // A read naming no filter member at all is served too.
    let (status, parsed) = logs.call(OP, &json!({"importId": import_id})).await;
    assert_eq!(
        status, 200,
        "case no filter member: expected the read served, got {status} {parsed}"
    );
}

/// The narrower set belongs to the BATCH filter alone: `DescribeImportTasks` filters TASKS by
/// the same enum and takes every value of it, the refused one included.
#[tokio::test]
async fn the_task_status_filter_takes_every_value_of_the_enum() {
    let logs = Logs::new();
    create_import(&logs).await;
    for status in TAKEN.iter().copied().chain(std::iter::once(NOT_TAKEN)) {
        let (code, parsed) = logs
            .call("DescribeImportTasks", &json!({"importStatus": status}))
            .await;
        assert_eq!(
            code, 200,
            "case {status:?}: expected the task listing served, got {code} {parsed}"
        );
    }
}
