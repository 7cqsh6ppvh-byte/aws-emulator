// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VALUE half of the constraint clause a Glue request past a
//! collection member's modelled `@length` maximum is refused with.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: AWS's constraint-violation clause quotes the offending value — the
//! only place the server reports the rejected input back to the caller — whatever shape
//! that value had, so a clause about a COLLECTION member states the collection the request
//! carried: a list as its bracketed, comma-separated elements, and an element of structure
//! type as `<Shape>(<member>=<value>, …)`, the form a modelled structure is printed in.
//! The fixed text around it, the member path and the modelled maximum are the requirement;
//! only the value half is the request's.
//!
//! The rows differ along what the rule generalises over: which operation carried the
//! collection, what its elements are (an identifier string, a structure holding a list),
//! how many elements the request carried past the bound, and how long and how many values
//! each element holds.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::partitions::seed_table;
use crate::wire::{call, constraint_message, emulator, error_code, ok};

/// The largest `JobRunIds` one batch stop may name: `BatchStopJobRunJobRunIdList`,
/// `length 1..25` (`smithy_query(query="operation",operation="BatchStopJobRun")`). Written
/// here independently of the service, so the suite pins the bound and not the code.
const MAX_RUN_IDS: usize = 25;

/// The largest `PartitionsToDelete` one batch delete may carry:
/// `BatchDeletePartitionValueList`, `length 0..25`
/// (`smithy_query(query="shape",shape="BatchDeletePartitionValueList")`).
const MAX_PARTITIONS_TO_DELETE: usize = 25;

/// The shape name a `PartitionsToDelete` element is printed under: the structure the list's
/// member targets (`smithy_query(query="shape",shape="BatchDeletePartitionValueList")`).
const PARTITION_VALUE_LIST: &str = "PartitionValueList";

/// The refusal a collection past its modelled maximum must carry: AWS's validation-error
/// envelope over the one clause that fired, quoting the collection the request carried, the
/// member path it was sent at and the maximum it was held to.
fn expected_clause(collection: &str, member_path: &str, max: usize) -> String {
    format!(
        "1 validation error detected: Value '{collection}' at '{member_path}' failed to \
         satisfy constraint: Member must have length less than or equal to {max}"
    )
}

/// `elements` as a list is quoted inside a clause: the elements in order, comma-separated,
/// in brackets.
fn rendered_list(elements: &[String]) -> String {
    format!("[{}]", elements.join(", "))
}

/// One `PartitionValueList` as it is printed inside that list: the shape's name over the
/// one member it carries, whose value is itself a list.
fn rendered_partition_value_list(values: &[String]) -> String {
    format!("{PARTITION_VALUE_LIST}(values={})", rendered_list(values))
}

/// Submit one request and assert it is refused with the constraint validator's
/// `ValidationException` carrying exactly `expected`.
async fn assert_constraint_clause(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
    expected: &str,
) {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a collection past its maximum is refused, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("ValidationException"),
        "case {case:?}: expected the validator's ValidationException, got {} in {body}",
        error_code(&body)
    );
    assert_eq!(
        constraint_message(&body),
        expected,
        "case {case:?}: the clause must quote the collection the request carried"
    );
}

/// A list of SCALARS past its maximum is quoted as the elements the request carried.
///
/// The rows differ along how many elements the list carries past the bound and the form and
/// length of each element.
#[tokio::test]
async fn a_scalar_list_past_its_maximum_is_quoted_in_the_clause() {
    let router = emulator();

    // (case, the run ids the stop names).
    let rows: Vec<(&str, Vec<String>)> = vec![
        (
            "one id past the maximum",
            (0..=MAX_RUN_IDS).map(|n| format!("jr_{n:02}")).collect(),
        ),
        (
            "five ids past the maximum",
            (0..MAX_RUN_IDS + 5)
                .map(|n| format!("jr_{n:02}"))
                .collect(),
        ),
        (
            "ids of differing length",
            (0..=MAX_RUN_IDS)
                .map(|n| format!("jr_{}", "0".repeat(n % 7 + 1)))
                .collect(),
        ),
        (
            "ids carrying a space and non-ASCII characters",
            (0..=MAX_RUN_IDS)
                .map(|n| format!("run {n} señal"))
                .collect(),
        ),
    ];

    for (case, run_ids) in &rows {
        assert_constraint_clause(
            &router,
            case,
            "BatchStopJobRun",
            &json!({ "JobName": "quoted-clause-job", "JobRunIds": run_ids }),
            &expected_clause(&rendered_list(run_ids), "jobRunIds", MAX_RUN_IDS),
        )
        .await;
    }
}

/// A list of STRUCTURES past its maximum is quoted the same way, with each element printed
/// under its shape's name over the member it carries.
///
/// The rows differ along how many elements the list carries past the bound and how many
/// values — and how long a value — each element holds.
#[tokio::test]
async fn a_structure_list_past_its_maximum_is_quoted_in_the_clause() {
    let router = emulator();
    seed_table(&router, "quoted_clause_db", "quoted_clause_table", &["dt"]).await;

    // (case, the value lists the delete addresses).
    let rows: Vec<(&str, Vec<Vec<String>>)> = vec![
        (
            "one value list past the maximum",
            (0..=MAX_PARTITIONS_TO_DELETE)
                .map(|n| vec![format!("p{n:02}")])
                .collect(),
        ),
        (
            "ten value lists past the maximum",
            (0..MAX_PARTITIONS_TO_DELETE + 10)
                .map(|n| vec![format!("p{n:02}")])
                .collect(),
        ),
        (
            "elements holding two values each",
            (0..=MAX_PARTITIONS_TO_DELETE)
                .map(|n| vec![format!("2026-01-{n:02}"), format!("region-{n}")])
                .collect(),
        ),
        (
            "elements holding a long value",
            (0..=MAX_PARTITIONS_TO_DELETE)
                .map(|n| vec![format!("{}{n:02}", "v".repeat(40))])
                .collect(),
        ),
    ];

    for (case, to_delete) in &rows {
        let elements: Vec<String> = to_delete
            .iter()
            .map(|values| rendered_partition_value_list(values))
            .collect();
        let request = json!({
            "DatabaseName": "quoted_clause_db",
            "TableName": "quoted_clause_table",
            "PartitionsToDelete": to_delete
                .iter()
                .map(|values| json!({ "Values": values }))
                .collect::<Vec<Value>>(),
        });
        assert_constraint_clause(
            &router,
            case,
            "BatchDeletePartition",
            &request,
            &expected_clause(
                &rendered_list(&elements),
                "partitionsToDelete",
                MAX_PARTITIONS_TO_DELETE,
            ),
        )
        .await;
    }
}

/// A collection AT its maximum is served, so the clauses above are decisions at the bound
/// and not a blanket refusal of a large batch.
#[tokio::test]
async fn a_collection_at_its_maximum_is_served() {
    let router = emulator();
    seed_table(&router, "at_maximum_db", "at_maximum_table", &["dt"]).await;

    let run_ids: Vec<String> = (0..MAX_RUN_IDS).map(|n| format!("jr_{n:02}")).collect();
    let answer = ok(
        &router,
        "BatchStopJobRun",
        &json!({ "JobName": "no-such-etl-job", "JobRunIds": run_ids }),
    )
    .await;
    assert_eq!(
        answer
            .get("Errors")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default(),
        MAX_RUN_IDS,
        "a stop naming the maximum is served and answers per named run, got {answer}"
    );

    let to_delete: Vec<Value> = (0..MAX_PARTITIONS_TO_DELETE)
        .map(|n| json!({ "Values": [format!("p{n:02}")] }))
        .collect();
    let answer = ok(
        &router,
        "BatchDeletePartition",
        &json!({
            "DatabaseName": "at_maximum_db",
            "TableName": "at_maximum_table",
            "PartitionsToDelete": to_delete,
        }),
    )
    .await;
    assert_eq!(
        answer
            .get("Errors")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default(),
        MAX_PARTITIONS_TO_DELETE,
        "a delete addressing the maximum is served and answers per addressed value list, got \
         {answer}"
    );
}
