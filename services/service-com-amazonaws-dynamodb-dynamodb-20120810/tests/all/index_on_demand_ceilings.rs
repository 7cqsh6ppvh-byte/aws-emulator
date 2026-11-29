// SPDX-License-Identifier: CC0-1.0

//! The ON-DEMAND capacity ceiling a GLOBAL SECONDARY INDEX carries.
//!
//! "The maximum number of read and write units for the specified global secondary index. If
//! you use this parameter, you must specify `MaxReadRequestUnits`, `MaxWriteRequestUnits`, or
//! both" (`GlobalSecondaryIndex$OnDemandThroughput`), and an index's capacity mode is its
//! table's — "you must use either OnDemandThroughput or ProvisionedThroughput based on your
//! table's capacity mode" (`GlobalSecondaryIndex$ProvisionedThroughput`). So an index of an
//! ON-DEMAND table carries the ceiling where a provisioned table's index carries a capacity
//! pair, every reader of the table reports it, and each dimension is set, left alone or
//! cleared through the same member, exactly as the table's own ceiling is
//! (`OnDemandThroughput$MaxReadRequestUnits`: "to remove the maximum OnDemandThroughput that
//! is currently set on your table, set the value of MaxReadRequestUnits to -1").
//!
//! The rows span the three shapes a request can state — both dimensions, one of them, and
//! the removal value — and the update half moves one dimension of an index already capped,
//! leaving the other where it was.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, error_code, index_named, message, ok};

/// One row: the ceiling a create states for the index, and the block the index then reports.
struct Row {
    case: &'static str,
    table: &'static str,
    requested: Value,
    reported: Value,
}

/// `-1` is "no maximum" in both directions, so a dimension the request leaves out reads back
/// as that value and an index capped in neither dimension reports no block at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "both dimensions capped",
            table: "IndexCeilingBoth",
            requested: json!({"MaxReadRequestUnits": 20, "MaxWriteRequestUnits": 10}),
            reported: json!({"MaxReadRequestUnits": 20, "MaxWriteRequestUnits": 10}),
        },
        Row {
            case: "the read dimension alone",
            table: "IndexCeilingRead",
            requested: json!({"MaxReadRequestUnits": 4_000}),
            reported: json!({"MaxReadRequestUnits": 4_000, "MaxWriteRequestUnits": -1}),
        },
        Row {
            case: "the write dimension alone",
            table: "IndexCeilingWrite",
            requested: json!({"MaxWriteRequestUnits": 1}),
            reported: json!({"MaxReadRequestUnits": -1, "MaxWriteRequestUnits": 1}),
        },
        Row {
            case: "the removal value in both dimensions",
            table: "IndexCeilingNone",
            requested: json!({"MaxReadRequestUnits": -1, "MaxWriteRequestUnits": -1}),
            reported: Value::Null,
        },
    ]
}

#[tokio::test]
async fn an_index_reports_the_on_demand_ceiling_it_was_created_with() {
    let router = crate::emulator::emulator();
    for row in rows() {
        let case = row.case;
        let created = ok(&router, "CreateTable", on_demand_table(row.table, &row.requested)).await;
        assert_eq!(
            index_named(&created["TableDescription"], "by-sort")["OnDemandThroughput"],
            row.reported,
            "case {case:?}: the creating call reports the index's ceiling, got {created}"
        );
        let described = describe_when_active(&router, case, row.table).await;
        assert_eq!(
            index_named(&described, "by-sort")["OnDemandThroughput"],
            row.reported,
            "case {case:?}: a later read reports the same ceiling, got {described}"
        );
        // The index's ceiling is its own: the table's is unset here, so the table reports no
        // block whatever its index carries.
        assert!(
            described.get("OnDemandThroughput").is_none(),
            "case {case:?}: the table was given no ceiling of its own, got {described}"
        );
    }
}

#[tokio::test]
async fn an_update_moves_one_dimension_of_an_index_ceiling_and_clears_it() {
    let router = crate::emulator::emulator();
    let table = "IndexCeilingUpdates";
    ok(
        &router,
        "CreateTable",
        on_demand_table(
            table,
            &json!({"MaxReadRequestUnits": 20, "MaxWriteRequestUnits": 10}),
        ),
    )
    .await;
    describe_when_active(&router, "the created index", table).await;

    // One dimension moved: the other stays exactly as it was.
    let updated = ok(
        &router,
        "UpdateTable",
        json!({
            "TableName": table,
            "GlobalSecondaryIndexUpdates": [{"Update": {
                "IndexName": "by-sort",
                "OnDemandThroughput": {"MaxReadRequestUnits": 300},
            }}],
        }),
    )
    .await;
    assert_eq!(
        index_named(&updated["TableDescription"], "by-sort")["OnDemandThroughput"],
        json!({"MaxReadRequestUnits": 300, "MaxWriteRequestUnits": 10}),
        "case \"one dimension moved\": the dimension the update left out stays, got {updated}"
    );
    let described = describe_when_active(&router, "the moved index", table).await;
    assert_eq!(
        index_named(&described, "by-sort")["OnDemandThroughput"],
        json!({"MaxReadRequestUnits": 300, "MaxWriteRequestUnits": 10}),
        "case \"one dimension moved\": a later read reports the moved pair, got {described}"
    );

    // And the removal value clears each dimension, after which the index carries no setting
    // at all and reports no block.
    let cleared = ok(
        &router,
        "UpdateTable",
        json!({
            "TableName": table,
            "GlobalSecondaryIndexUpdates": [{"Update": {
                "IndexName": "by-sort",
                "OnDemandThroughput": {"MaxReadRequestUnits": -1, "MaxWriteRequestUnits": -1},
            }}],
        }),
    )
    .await;
    assert_eq!(
        index_named(&cleared["TableDescription"], "by-sort")["OnDemandThroughput"],
        Value::Null,
        "case \"the ceiling removed\": an index with no maximum reports no block, got {cleared}"
    );
}

#[tokio::test]
async fn an_index_added_by_an_update_carries_its_own_ceiling() {
    let router = crate::emulator::emulator();
    let table = "IndexCeilingAdded";
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": table,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(&router, "the table the index is added to", table).await;
    let added = ok(
        &router,
        "UpdateTable",
        json!({
            "TableName": table,
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "S"},
            ],
            "GlobalSecondaryIndexUpdates": [{"Create": {
                "IndexName": "by-sort",
                "KeySchema": [{"AttributeName": "sk", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "KEYS_ONLY"},
                "OnDemandThroughput": {"MaxReadRequestUnits": 7, "MaxWriteRequestUnits": 9},
            }}],
        }),
    )
    .await;
    assert_eq!(
        index_named(&added["TableDescription"], "by-sort")["OnDemandThroughput"],
        json!({"MaxReadRequestUnits": 7, "MaxWriteRequestUnits": 9}),
        "case \"an index added by an update\": it carries the ceiling the create stated, got \
         {added}"
    );
}

#[tokio::test]
async fn a_provisioned_table_admits_no_index_ceiling() {
    let router = crate::emulator::emulator();
    let (status, refused) = call(
        &router,
        "CreateTable",
        json!({
            "TableName": "IndexCeilingProvisioned",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"},
                                     {"AttributeName": "sk", "AttributeType": "S"}],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": 1, "WriteCapacityUnits": 1},
            "GlobalSecondaryIndexes": [{
                "IndexName": "by-sort",
                "KeySchema": [{"AttributeName": "sk", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "KEYS_ONLY"},
                "ProvisionedThroughput": {"ReadCapacityUnits": 1, "WriteCapacityUnits": 1},
                "OnDemandThroughput": {"MaxReadRequestUnits": 20},
            }],
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ValidationException"),
        "case \"a ceiling on a provisioned table's index\": the two capacity models have no \
         setting in common, got {status} with {refused}"
    );
    assert_eq!(
        message(&refused),
        "One or more parameter values were invalid: MaxReadRequestUnits for OnDemandThroughput \
         cannot be specified when the table BillingMode is PROVISIONED",
        "case \"a ceiling on a provisioned table's index\": the refusal names the member it \
         rejects and the mode in force, got {refused}"
    );
}

#[tokio::test]
async fn a_ceiling_value_the_member_does_not_take_is_refused_for_an_index_too() {
    let router = crate::emulator::emulator();
    // A table that already carries the index, so the update rows below address one.
    ok(
        &router,
        "CreateTable",
        on_demand_table("IndexCeilingUpdateRange", &json!({"MaxReadRequestUnits": 20})),
    )
    .await;
    describe_when_active(&router, "the table the updates address", "IndexCeilingUpdateRange").await;
    // 1 or more SETS a maximum and -1 REMOVES one, so a zero and any other negative ask for
    // a maximum the capacity model has no meaning for — whichever member states them, and
    // whichever resource of the request they were named for.
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "zero read units",
            json!({"MaxReadRequestUnits": 0}),
            "MaxReadRequestUnits",
        ),
        (
            "a negative that is not the removal value",
            json!({"MaxReadRequestUnits": -5}),
            "MaxReadRequestUnits",
        ),
        (
            "zero write units",
            json!({"MaxWriteRequestUnits": 0}),
            "MaxWriteRequestUnits",
        ),
        (
            "a read ceiling that is set beside a write ceiling that is not",
            json!({"MaxReadRequestUnits": 10, "MaxWriteRequestUnits": -2}),
            "MaxWriteRequestUnits",
        ),
    ];
    for (case, ceiling, member) in rows {
        let expected = format!(
            "One or more parameter values were invalid: Requested {member} for \
             OnDemandThroughput for table is outside of valid range"
        );
        let (status, refused) = call(
            &router,
            "CreateTable",
            on_demand_table("IndexCeilingRange", &ceiling),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str(), message(&refused)),
            (400, "ValidationException", expected.clone()),
            "case {case:?}: a create naming it for an index is refused for the range, got \
             {status} with {refused}"
        );

        // The same value asked for through an UpdateTable entry, on a table that already
        // carries the index: the rule is the member's, not the operation's.
        let (status, refused) = call(
            &router,
            "UpdateTable",
            json!({
                "TableName": "IndexCeilingUpdateRange",
                "GlobalSecondaryIndexUpdates": [{"Update": {
                    "IndexName": "by-sort",
                    "OnDemandThroughput": ceiling,
                }}],
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str(), message(&refused)),
            (400, "ValidationException", expected),
            "case {case:?}: an update naming it for an index is refused the same way, got \
             {status} with {refused}"
        );
    }
    // And nothing of either refused call was stored: the table the creates named is not
    // there at all.
    let (status, missing) = call(
        &router,
        "DescribeTable",
        json!({"TableName": "IndexCeilingRange"}),
    )
    .await;
    assert_eq!(
        (status, error_code(&missing).as_str()),
        (400, "ResourceNotFoundException"),
        "case \"a refused create\": it stored no table, got {status} with {missing}"
    );
}

/// An on-demand table with one global secondary index carrying `ceiling`.
fn on_demand_table(name: &str, ceiling: &Value) -> Value {
    json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"},
                                 {"AttributeName": "sk", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
        "GlobalSecondaryIndexes": [{
            "IndexName": "by-sort",
            "KeySchema": [{"AttributeName": "sk", "KeyType": "HASH"}],
            "Projection": {"ProjectionType": "KEYS_ONLY"},
            "OnDemandThroughput": ceiling,
        }],
    })
}
