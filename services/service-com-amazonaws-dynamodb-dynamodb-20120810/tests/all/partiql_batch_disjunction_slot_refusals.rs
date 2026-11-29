// SPDX-License-Identifier: CC0-1.0

//! What a `BatchExecuteStatement` slot answers for a `SELECT` whose `WHERE` clause states a
//! DISJUNCTION, and what the single-statement surface answers for the same clause.
//!
//! The rule under test: a clause whose `OR` branches ask for their own range of the source's
//! keys asks for ranges that overlap, and the surface that has to serve it decides whether
//! there is a union to serve them as. `ExecuteStatement` reports a result SET, so a
//! disjunction whose every branch pins the partition key is the union of one read per branch
//! and RUNS; a batch read "must specify an equality condition on all key attributes. This
//! enforces that each SELECT statement in a batch returns at most a single item"
//! (`BatchExecuteStatement`), so it is served by ONE read, no branch of its clause is a read
//! of its own, and a disjunction stating a condition on the range key is refused in its slot
//! with the sentence that overlap is stated in — never with the generic rule about the key
//! the clause pins, which is what a clause stating no condition on the range key earns.
//!
//! The table spans what the rule generalises over: whether the disjunction is nested inside
//! the conjunction or spans it, whether its branches pin the partition key, whether they pin
//! the SAME partition, the form the range-key condition takes in a branch (equality,
//! negation, range), and whether the source is the table or one of its indexes. Every
//! statement goes over the wire through the same `MultiServiceRouter` the emulator's front
//! doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row below reads: a partition key, a sort key, and one local secondary
/// index with a sort key of its own, so a row can differ along the SOURCE whose range key
/// counts.
const TABLE: &str = "PartiqlBatchDisjunctions";

/// The local secondary index over the same partition key, keyed by `lsk`.
const LSI: &str = "lsi1";

/// The sentence a clause whose `OR` branches overlap on the source's range key earns.
const OVERLAPPING: &str = "Overlapping conditions with range keys are not supported in where clause";

/// The sentence a batch read that does not address ONE item by the primary key earns.
const KEY_EQUALITY: &str = "Select statements within BatchExecuteStatement must specify the \
                            primary key in the where clause.";

/// Create the table and seed the three items the rows read.
async fn seeded(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "N"},
                {"AttributeName": "lsk", "AttributeType": "S"},
            ],
            "LocalSecondaryIndexes": [{
                "IndexName": LSI,
                "KeySchema": [
                    {"AttributeName": "pk", "KeyType": "HASH"},
                    {"AttributeName": "lsk", "KeyType": "RANGE"},
                ],
                "Projection": {"ProjectionType": "ALL"},
            }],
        }),
    )
    .await;
    describe_when_active(router, "the disjunction table", TABLE).await;
    for (pk, sk, lsk) in [("p1", 1, "a"), ("p1", 2, "b"), ("p2", 2, "b")] {
        ok(
            router,
            "PutItem",
            json!({
                "TableName": TABLE,
                "Item": {
                    "pk": {"S": pk},
                    "sk": {"N": sk.to_string()},
                    "lsk": {"S": lsk},
                },
            }),
        )
        .await;
    }
}

/// The `Error` of the one slot a single-statement batch answers.
async fn slot_error(router: &MultiServiceRouter, case: &str, statement: &str) -> Value {
    let (status, answered) = call(
        router,
        "BatchExecuteStatement",
        json!({"Statements": [{"Statement": statement}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?} ({statement}): a batch answers 200 whatever its slots report, got \
         {status} with {answered}"
    );
    answered["Responses"][0].clone()
}

#[tokio::test]
async fn a_batch_slot_refuses_a_disjunction_over_the_range_key_for_the_overlap_it_states() {
    let router = emulator();
    seeded(&router).await;

    // Each row: the case, the statement, and the sentence its slot states. Every row but the
    // last two states a condition on the range key of the source it reads, so the ranges its
    // branches ask for overlap; the last two state none, which is the generic rule about the
    // key the clause pins.
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a disjunction nested in the conjunction, naming the sort key twice",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND (sk = 1 OR sk = 2)"),
            OVERLAPPING,
        ),
        (
            "branches that each pin the same partition and a sort key of their own",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND sk = 1 OR pk = 'p1' AND sk = 2"),
            OVERLAPPING,
        ),
        (
            "branches that pin two partitions",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND sk = 1 OR pk = 'p2' AND sk = 2"),
            OVERLAPPING,
        ),
        (
            "a negated sort-key branch beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND NOT sk = 1 OR pk = 'p1' AND sk = 2"
            ),
            OVERLAPPING,
        ),
        (
            "a sort-key range in one branch",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND (sk BETWEEN 1 AND 3 OR sk = 9)"
            ),
            OVERLAPPING,
        ),
        (
            "the INDEX's own range key in the branches",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p1' AND lsk = 'a' OR pk = 'p1' \
                 AND lsk = 'b'"
            ),
            OVERLAPPING,
        ),
        (
            "a disjunction over no key attribute at all",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' AND sk = 1 AND (note = 'n' OR note = \
                 'x')"
            ),
            KEY_EQUALITY,
        ),
        (
            "a disjunction over the partition key alone",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p1' OR pk = 'p2'"),
            KEY_EQUALITY,
        ),
    ];

    for (case, statement, expected) in rows {
        let slot = slot_error(&router, case, &statement).await;
        assert_eq!(
            (
                slot["Error"]["Code"].as_str(),
                slot["Error"]["Message"].as_str()
            ),
            (Some("ValidationError"), Some(expected)),
            "case {case:?} ({statement}): expected the slot to state that rule, got {slot}"
        );
        assert!(
            slot.get("TableName").is_none(),
            "case {case:?}: a statement refused before it ran reached no table, got {slot}"
        );
    }
}

#[tokio::test]
async fn the_single_statement_surface_still_serves_the_disjunctions_it_reads_as_a_union() {
    let router = emulator();
    seeded(&router).await;

    // The same clauses, where each branch pins the partition key: `ExecuteStatement` reports
    // a result set, so the statement is the union of one read per branch and runs. The rows
    // differ along the form the sort-key condition takes and whether the branches pin one
    // partition or two.
    for (case, statement, items) in [
        (
            "branches that each pin the same partition",
            format!("SELECT sk FROM \"{TABLE}\" WHERE pk = 'p1' AND sk = 1 OR pk = 'p1' AND sk = 2"),
            json!([{"sk": {"N": "1"}}, {"sk": {"N": "2"}}]),
        ),
        (
            "branches that pin two partitions",
            format!("SELECT sk FROM \"{TABLE}\" WHERE pk = 'p1' AND sk = 1 OR pk = 'p2' AND sk = 2"),
            json!([{"sk": {"N": "1"}}, {"sk": {"N": "2"}}]),
        ),
        (
            "a negated sort-key branch beside an equality",
            format!(
                "SELECT sk FROM \"{TABLE}\" WHERE pk = 'p1' AND NOT sk = 1 OR pk = 'p1' AND sk = 2"
            ),
            json!([{"sk": {"N": "2"}}]),
        ),
    ] {
        let (status, answered) = call(
            &router,
            "ExecuteStatement",
            json!({"Statement": statement.clone()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?} ({statement}): expected the union to be served, got {status} with \
             {answered}"
        );
        assert_eq!(
            answered["Items"], items,
            "case {case:?} ({statement}): expected {items}, got {answered}"
        );
    }

    // And the clause whose branches pin NO partition of their own is refused on this surface
    // too: there is no union of per-partition reads for it to be served as.
    let statement = format!("SELECT sk FROM \"{TABLE}\" WHERE pk = 'p1' AND (sk = 1 OR sk = 2)");
    let (status, answered) = call(
        &router,
        "ExecuteStatement",
        json!({"Statement": statement.clone()}),
    )
    .await;
    assert_eq!(
        (status, error_code(&answered).as_str(), message(&answered)),
        (400, "ValidationException", OVERLAPPING.to_string()),
        "case the nested disjunction ({statement}): expected the overlap refusal, got {status} \
         with {answered}"
    );
}
