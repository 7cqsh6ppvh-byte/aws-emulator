// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the AGGREGATE byte ceiling a partition's values are held to, across
//! every Glue operation that takes a partition value list.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour over state the service really holds.
//!
//! The rule under test: the values that address one partition are limited IN AGGREGATE —
//! the UTF-8 bytes of each value plus one per value, up to
//! `MAX_PARTITION_VALUES_AGGREGATE_BYTES` — so a value list over that ceiling is refused
//! `InvalidInputException` with the service's fixed sentence for it, by every operation that
//! stores a partition under such a list and by every one that addresses a partition by it,
//! and nothing is stored. A list exactly AT the ceiling is accepted and readable, which is
//! the control that keeps the refusal from being about length in general.
//!
//! The rows differ along what the rule generalises over: how the aggregate is reached (ASCII
//! values, multi-byte values, one value or several, the separator bytes the aggregate counts),
//! where the list sits relative to the published bound (well inside, exactly at it, one byte
//! past it, far past it), and which operation is asked.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{messages, MAX_PARTITION_VALUES_AGGREGATE_BYTES};

use crate::partitions::seed_table;
use crate::wire::{call, emulator, error_code, error_message, ok};

/// The error class a value list over the ceiling is refused under: "The input provided was
/// not valid" (`InvalidInputException`, modelled on every partition operation — from
/// `smithy_query(query="operation",operation="CreatePartition,GetPartition")`).
const INVALID_INPUT: &str = "InvalidInputException";

/// The two partition keys every table here declares, so a row may spread the aggregate over
/// one value or two.
const KEYS: [&str; 2] = ["site", "tag"];

/// A value list whose aggregate size is exactly `bytes`, built from `filler` repeated.
///
/// The aggregate counts one byte per value on top of each value's own UTF-8 bytes
/// (`partition_values_aggregate_bytes`), so a two-value list spends two of them: the second
/// value is sized to land the pair on the number this helper was asked for.
fn values_of_size(bytes: usize, filler: char, first: usize) -> Vec<String> {
    let head: String = std::iter::repeat_n(filler, first).collect();
    let head_bytes = head.len() + 1;
    assert!(
        bytes > head_bytes,
        "the first value must leave room for the second: {head_bytes} of {bytes}"
    );
    let tail: String = "b".repeat(bytes - head_bytes - 1);
    vec![head, tail]
}

/// The aggregate size of `values`, computed here the way the rule states it rather than read
/// from the service, so the table pins the measure and not just the service's own arithmetic.
fn aggregate(values: &[String]) -> usize {
    values.iter().map(|value| value.len() + 1).sum()
}

/// Every operation that takes a partition value list, as the request body each sends for the
/// list `values` against `database`.`table`.
///
/// Source: the input members of the partition operations
/// (`PartitionInput$Values`, `PartitionValueList$Values`, `GetPartitionRequest$PartitionValues`,
/// `DeletePartitionRequest$PartitionValues`, `UpdatePartitionRequest$PartitionValueList` —
/// `smithy_query(query="operation",operation="CreatePartition,BatchCreatePartition,UpdatePartition,BatchUpdatePartition,GetPartition,BatchGetPartition,DeletePartition,BatchDeletePartition")`).
fn requests(database: &str, table: &str, values: &[String]) -> Vec<(&'static str, bool, Value)> {
    vec![
        (
            "CreatePartition",
            false,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionInput": { "Values": values },
            }),
        ),
        (
            "BatchCreatePartition",
            true,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionInputList": [{ "Values": values }],
            }),
        ),
        (
            "UpdatePartition",
            false,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValueList": values,
                "PartitionInput": { "Values": values },
            }),
        ),
        (
            "BatchUpdatePartition",
            true,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "Entries": [{
                    "PartitionValueList": values,
                    "PartitionInput": { "Values": values },
                }],
            }),
        ),
        (
            "GetPartition",
            false,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        ),
        (
            "BatchGetPartition",
            false,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionsToGet": [{ "Values": values }],
            }),
        ),
        (
            "DeletePartition",
            false,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        ),
        (
            "BatchDeletePartition",
            true,
            json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionsToDelete": [{ "Values": values }],
            }),
        ),
    ]
}

/// The `ErrorDetail` of the single entry a batch answer reports, as `(ErrorCode,
/// ErrorMessage)`.
///
/// A batch reports a per-ENTRY failure inside its 200 answer, so the refusal of an entry's
/// own value list is read out of the entry rather than off the HTTP status.
fn batch_entry_detail(operation: &str, body: &Value) -> (String, String) {
    let entries = body
        .get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{operation} must report an Errors list, got {body}"));
    assert_eq!(
        entries.len(),
        1,
        "{operation}: the one entry sent must be the one reported, got {body}"
    );
    let detail = entries[0]
        .get("ErrorDetail")
        .unwrap_or_else(|| panic!("{operation}: an entry carries an ErrorDetail, got {body}"));
    (
        detail
            .get("ErrorCode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        detail
            .get("ErrorMessage")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// A value list over the aggregate ceiling is refused as invalid input by every operation
/// that takes one — a single call with the modelled exception, a batch in the entry's own
/// `ErrorDetail` — and no partition is stored under it.
#[tokio::test]
async fn a_value_list_over_the_aggregate_ceiling_is_refused_everywhere() {
    let router = emulator();
    let expected = messages::partition_values_too_large();

    // (case, the value list sent)
    let rows: Vec<(String, Vec<String>)> = vec![
        (
            "one byte past the ceiling, in ASCII".to_string(),
            values_of_size(MAX_PARTITION_VALUES_AGGREGATE_BYTES + 1, 'a', 250),
        ),
        (
            // Each 'é' is two UTF-8 bytes, so this list is far inside the member's own
            // CHARACTER length while being over the aggregate BYTE ceiling.
            "one byte past the ceiling, with multi-byte values".to_string(),
            values_of_size(MAX_PARTITION_VALUES_AGGREGATE_BYTES + 1, '\u{e9}', 250),
        ),
        (
            // Twice the aggregate, reached with every single value at its OWN modelled
            // ceiling ("len 0..1024" on the value), so only the aggregate rule can refuse it.
            "far past the ceiling".to_string(),
            vec![
                "a".repeat(MAX_PARTITION_VALUES_AGGREGATE_BYTES),
                "b".repeat(MAX_PARTITION_VALUES_AGGREGATE_BYTES),
            ],
        ),
        (
            // The whole aggregate in ONE value, so the refusal is not about how many
            // values the list carries.
            "one value past the ceiling on its own".to_string(),
            vec!["z".repeat(MAX_PARTITION_VALUES_AGGREGATE_BYTES)],
        ),
    ];

    for (index, (case, values)) in rows.iter().enumerate() {
        let database = format!("aggregate_over_db_{index}");
        let table = format!("aggregate_over_table_{index}");
        // The one-value row addresses a table with one partition key, so the list is refused
        // for its aggregate size and not for its arity.
        let keys: &[&str] = if values.len() == 1 { &KEYS[..1] } else { &KEYS };
        seed_table(&router, &database, &table, keys).await;
        assert!(
            aggregate(values) > MAX_PARTITION_VALUES_AGGREGATE_BYTES,
            "case {case:?}: the row must be over the ceiling, it aggregates to {}",
            aggregate(values)
        );

        for (operation, reports_per_entry, request) in requests(&database, &table, values) {
            let (status, body) = call(&router, operation, &request).await;
            if reports_per_entry {
                assert_eq!(
                    status, 200,
                    "case {case:?}: {operation} reports a per-entry failure inside its \
                     answer, got {status} with {body}"
                );
                let (code, message) = batch_entry_detail(operation, &body);
                assert_eq!(
                    code, INVALID_INPUT,
                    "case {case:?}: {operation} must report {INVALID_INPUT} for the entry, \
                     got {body}"
                );
                assert_eq!(
                    message, expected,
                    "case {case:?}: {operation} must carry the aggregate-limit sentence, got \
                     {message:?}"
                );
                continue;
            }
            assert_eq!(
                status, 400,
                "case {case:?}: {operation} must refuse the list, got {status} with {body}"
            );
            assert!(
                error_code(&body).ends_with(INVALID_INPUT),
                "case {case:?}: {operation} must answer {INVALID_INPUT}, got {} in {body}",
                error_code(&body)
            );
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?}: {operation} must carry the aggregate-limit sentence, got \
                 {body}"
            );
        }

        // Nothing was stored under the refused list: the table still holds no partition at
        // all, so the create really did refuse rather than store and then report.
        let listed = ok(
            &router,
            "GetPartitions",
            &json!({ "DatabaseName": database, "TableName": table }),
        )
        .await;
        assert_eq!(
            listed["Partitions"],
            json!([]),
            "case {case:?}: a refused create must leave the table empty, got {listed}"
        );
    }
}

/// The ceiling itself is INSIDE what the catalog takes: a list whose aggregate is exactly the
/// published number is stored, readable by the single and the batch read, updatable and
/// deletable — and the sentence the over-limit rows get names that same number.
#[tokio::test]
async fn a_value_list_at_the_aggregate_ceiling_is_served() {
    let router = emulator();

    // (case, the value list sent) — each row aggregates to exactly the ceiling, reached a
    // different way.
    let rows: Vec<(&str, Vec<String>)> = vec![
        (
            "at the ceiling, in ASCII",
            values_of_size(MAX_PARTITION_VALUES_AGGREGATE_BYTES, 'a', 250),
        ),
        (
            "at the ceiling, with multi-byte values",
            values_of_size(MAX_PARTITION_VALUES_AGGREGATE_BYTES, '\u{e9}', 250),
        ),
        (
            "well inside the ceiling",
            vec!["eu-west-1".to_string(), "raw".to_string()],
        ),
    ];

    for (index, (case, values)) in rows.iter().enumerate() {
        let database = format!("aggregate_at_db_{index}");
        let table = format!("aggregate_at_table_{index}");
        seed_table(&router, &database, &table, &KEYS).await;
        assert!(
            aggregate(values) <= MAX_PARTITION_VALUES_AGGREGATE_BYTES,
            "case {case:?}: the row must be inside the ceiling, it aggregates to {}",
            aggregate(values)
        );

        ok(
            &router,
            "CreatePartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionInput": { "Values": values },
            }),
        )
        .await;

        // Read back through both reads: what the create stored is what each one serves.
        let read = ok(
            &router,
            "GetPartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        )
        .await;
        assert_eq!(
            read.pointer("/Partition/Values"),
            Some(&json!(values)),
            "case {case:?}: the read must serve the partition the create stored, got {read}"
        );
        let batch = ok(
            &router,
            "BatchGetPartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionsToGet": [{ "Values": values }],
            }),
        )
        .await;
        assert_eq!(
            batch.pointer("/Partitions/0/Values"),
            Some(&json!(values)),
            "case {case:?}: the batch read must serve it too, got {batch}"
        );

        // And the mutations that address it by the same list are served.
        ok(
            &router,
            "UpdatePartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValueList": values,
                "PartitionInput": { "Values": values, "Parameters": { "owner": "etl" } },
            }),
        )
        .await;
        let updated = ok(
            &router,
            "GetPartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        )
        .await;
        assert_eq!(
            updated.pointer("/Partition/Parameters/owner"),
            Some(&json!("etl")),
            "case {case:?}: the update must be readable back, got {updated}"
        );
        ok(
            &router,
            "DeletePartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        )
        .await;
        let (status, gone) = call(
            &router,
            "GetPartition",
            &json!({
                "DatabaseName": database,
                "TableName": table,
                "PartitionValues": values,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the deleted partition must no longer be served, got {status} with \
             {gone}"
        );
        assert_eq!(
            error_message(&gone),
            messages::PARTITION_NOT_FOUND,
            "case {case:?}: a read of the deleted partition answers the read's own miss, got \
             {gone}"
        );
    }
}

/// The refusal names the published ceiling, as fixed text with no part of the request in it.
#[test]
fn the_aggregate_limit_refusal_is_worded_as_glue_words_it() {
    assert_eq!(
        messages::partition_values_too_large(),
        "Aggregated size of partition values cannot exceed 1024 bytes",
        "unexpected aggregate-limit refusal wording"
    );
    assert_eq!(
        MAX_PARTITION_VALUES_AGGREGATE_BYTES, 1_024,
        "the ceiling the sentence names is the one the check enforces"
    );
}
