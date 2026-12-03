// SPDX-License-Identifier: CC0-1.0

//! What a PartiQL `SELECT` may be ORDERED BY: the key schema of the SOURCE its `FROM` clause
//! names, and nothing else.
//!
//! RULE: a statement is served in an order only over an attribute the source it reads is KEYED
//! by — the named index's own key schema where the `FROM` clause qualifies the table with an
//! index, the table's own where it does not — because the entries of one partition stand in
//! the order of that source's key and any other order would have to be computed over the whole
//! source. An `ORDER BY` naming any other attribute, a key attribute of the TABLE the index
//! does not declare included, is refused `ValidationException` (HTTP 400) with
//! `Attribute <name> in ORDER BY clause must be part of the primary key`, whose only variable
//! part is the attribute the statement wrote.
//!
//! The rows are a TABLE spanning what the rule generalises over: the SOURCE read (the table,
//! a global secondary index, a local secondary index), WHICH key of that source the order
//! names (its partition key, its sort key) and WHOSE key the refused attribute is (the table's
//! partition or sort key read through an index, another index's sort key read through the
//! table or through the other index, and an attribute no schema keys on). Every statement goes
//! over the wire (`POST /` with `X-Amz-Target: DynamoDB_20120810.ExecuteStatement`) through the
//! same `MultiServiceRouter` the emulator's front doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row reads, keyed by a partition and a sort key so an index's key schema is
/// not the table's.
const TABLE: &str = "PartiqlOrderBySource";

/// The global secondary index, keyed by two attributes of its own.
const GSI: &str = "by-g";

/// The local secondary index: the table's partition key and a sort key of its own.
const LSI: &str = "by-l";

/// The sentence a read ordered by an attribute the source it reads is not keyed by earns.
fn not_a_key(attribute: &str) -> String {
    format!("Attribute {attribute} in ORDER BY clause must be part of the primary key")
}

/// The emulator holding that table, with three items in one partition that reach every index.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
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
                {"AttributeName": "sk", "AttributeType": "S"},
                {"AttributeName": "gpk", "AttributeType": "S"},
                {"AttributeName": "gsk", "AttributeType": "S"},
                {"AttributeName": "lsk", "AttributeType": "S"},
            ],
            "GlobalSecondaryIndexes": [{
                "IndexName": GSI,
                "KeySchema": [
                    {"AttributeName": "gpk", "KeyType": "HASH"},
                    {"AttributeName": "gsk", "KeyType": "RANGE"},
                ],
                "Projection": {"ProjectionType": "ALL"},
            }],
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
    describe_when_active(&router, "the ordering table", TABLE).await;
    for sk in ["1", "2", "3"] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {
                "pk": {"S": "p"},
                "sk": {"S": sk},
                "gpk": {"S": "g1"},
                "gsk": {"S": format!("g{sk}")},
                "lsk": {"S": format!("l{sk}")},
                "note": {"S": format!("n{sk}")},
            }}),
        )
        .await;
    }
    router
}

/// The values the items a served statement reported carry under `attribute`, in the order
/// they were reported.
async fn served_values(
    router: &MultiServiceRouter,
    case: &str,
    statement: &str,
    attribute: &str,
) -> Vec<String> {
    let (status, body) = call(router, "ExecuteStatement", json!({"Statement": statement})).await;
    assert_eq!(
        status, 200,
        "case {case:?} ({statement}): expected the statement served, got {status} with {body}"
    );
    body["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item[attribute]["S"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The 400 `ValidationException` message a refused statement carries.
async fn refused(router: &MultiServiceRouter, case: &str, statement: &str) -> String {
    let (status, body) = call(router, "ExecuteStatement", json!({"Statement": statement})).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({statement}): expected a 400 ValidationException, got {status} with \
         {body}"
    );
    message(&body)
}

#[tokio::test]
async fn an_order_over_a_key_of_the_source_the_from_clause_names_is_served() {
    let router = seeded().await;

    // The rows differ along the source read and WHICH of its own key attributes the order
    // names, in both directions the stored order can be reported in.
    for (case, statement, attribute, expected) in [
        (
            "the table's own sort key",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY sk DESC"),
            "sk",
            vec!["3", "2", "1"],
        ),
        (
            "the table's own partition key",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY pk ASC"),
            "pk",
            vec!["p", "p", "p"],
        ),
        (
            "the global index's own sort key",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY gsk ASC"),
            "gsk",
            vec!["g1", "g2", "g3"],
        ),
        (
            "the global index's own partition key",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY gpk ASC"),
            "gpk",
            vec!["g1", "g1", "g1"],
        ),
        (
            "the local index's own sort key",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY lsk DESC"),
            "lsk",
            vec!["l3", "l2", "l1"],
        ),
        (
            "the local index's own partition key, which is the table's",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY pk ASC"),
            "pk",
            vec!["p", "p", "p"],
        ),
    ] {
        let reported = served_values(&router, case, &statement, attribute).await;
        assert_eq!(
            reported, expected,
            "case {case:?} ({statement}): expected {expected:?} in that order, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn an_order_over_an_attribute_the_source_is_not_keyed_by_is_refused() {
    let router = seeded().await;

    // The rows differ along the source read and WHOSE key the ordered attribute is: a key
    // attribute of the table read through an index that does not declare it, one index's key
    // read through the table or through the other index, and an attribute no schema keys on.
    for (case, statement, attribute) in [
        (
            "the table's sort key, reading the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY sk"),
            "sk",
        ),
        (
            "the table's partition key, reading the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY pk DESC"),
            "pk",
        ),
        (
            "the local index's sort key, reading the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY lsk"),
            "lsk",
        ),
        (
            "the table's sort key, reading the local index",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY sk"),
            "sk",
        ),
        (
            "the global index's sort key, reading the local index",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY gsk ASC"),
            "gsk",
        ),
        (
            "the global index's sort key, reading the table",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY gsk"),
            "gsk",
        ),
        (
            "the local index's sort key, reading the table",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY lsk DESC"),
            "lsk",
        ),
        (
            "an attribute no schema keys on, reading the table",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY note"),
            "note",
        ),
        (
            "an attribute no schema keys on, reading the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY note"),
            "note",
        ),
    ] {
        let stated = refused(&router, case, &statement).await;
        let expected = not_a_key(attribute);
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement}): expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_order_reads_nothing_and_leaves_the_items_where_they_were() {
    let router = seeded().await;

    // A refusal about the statement's own text is not a read: the items the statement would
    // have reported are still all there, in the order the table holds them.
    refused(
        &router,
        "the refusal reads nothing",
        &format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY sk"),
    )
    .await;
    let reported = served_values(
        &router,
        "the items after the refusal",
        &format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY sk ASC"),
        "sk",
    )
    .await;
    assert_eq!(
        reported,
        vec!["1", "2", "3"],
        "case the items after the refusal: expected the three stored items in key order, got \
         {reported:?}"
    );
    let scanned: Value = ok(&router, "Scan", json!({"TableName": TABLE})).await;
    assert_eq!(
        scanned["Count"],
        json!(3),
        "case the items after the refusal: expected the table to still hold three items, got \
         {scanned}"
    );
}
