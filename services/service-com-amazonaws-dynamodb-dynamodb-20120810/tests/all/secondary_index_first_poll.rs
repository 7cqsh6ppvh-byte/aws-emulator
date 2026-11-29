// SPDX-License-Identifier: CC0-1.0

//! What a client that creates a table WITH A SECONDARY INDEX observes on its first poll.
//!
//! The rule: `CreateTable` answers the table `CREATING` with every index it declares
//! `CREATING` beside it, and the FIRST `DescribeTable` sent after that call — with no wait
//! before it, which is what a client's waiter's first probe is — reports the table `ACTIVE`
//! with each `GlobalSecondaryIndexes[].IndexStatus` `ACTIVE`, in no more than one transition
//! span ([`STATUS_TRANSITION`]). So the loop a client runs to wait for a new table and its
//! index — poll `DescribeTable` until both are `ACTIVE` — ends on its first probe, and the
//! table it then writes to serves the write.
//!
//! Asserted over the shapes a table with a secondary index comes in rather than one example:
//! the index on its own and beside a local one, over a hash-only and a composite key, over
//! both capacity modes and over each `ProjectionType`, and an index whose own key is one the
//! table is keyed by. `tests/all/new_table_polling.rs` pins the same first-probe rule for the
//! TABLE's status (and for the two restores that also create one); what is added here is the
//! INDEX's own status beside it, which is what a client waiting for an index reads.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, ok};

use service_com_amazonaws_dynamodb_dynamodb_20120810::state::STATUS_TRANSITION;

/// One row: the shape of the table created, and the item it is written with afterwards.
struct Row {
    case: &'static str,
    create: Value,
    item: Value,
    key: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a hash-only on-demand table with a KEYS_ONLY index",
            create: json!({
                "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
                "AttributeDefinitions": [
                    {"AttributeName": "pk", "AttributeType": "S"},
                    {"AttributeName": "gpk", "AttributeType": "S"},
                ],
                "BillingMode": "PAY_PER_REQUEST",
                "GlobalSecondaryIndexes": [{
                    "IndexName": "gsi1",
                    "KeySchema": [{"AttributeName": "gpk", "KeyType": "HASH"}],
                    "Projection": {"ProjectionType": "KEYS_ONLY"},
                }],
            }),
            item: json!({"pk": {"S": "one"}, "gpk": {"S": "g-one"}}),
            key: json!({"pk": {"S": "one"}}),
        },
        Row {
            case: "a composite-key on-demand table with an ALL-projected index",
            create: json!({
                "KeySchema": [
                    {"AttributeName": "pk", "KeyType": "HASH"},
                    {"AttributeName": "sk", "KeyType": "RANGE"},
                ],
                "AttributeDefinitions": [
                    {"AttributeName": "pk", "AttributeType": "S"},
                    {"AttributeName": "sk", "AttributeType": "S"},
                    {"AttributeName": "gpk", "AttributeType": "S"},
                ],
                "BillingMode": "PAY_PER_REQUEST",
                "GlobalSecondaryIndexes": [{
                    "IndexName": "gsi1",
                    "KeySchema": [{"AttributeName": "gpk", "KeyType": "HASH"}],
                    "Projection": {"ProjectionType": "ALL"},
                }],
            }),
            item: json!({"pk": {"S": "two"}, "sk": {"S": "s"}, "gpk": {"S": "g-two"}}),
            key: json!({"pk": {"S": "two"}, "sk": {"S": "s"}}),
        },
        Row {
            case: "a table carrying a global and a local secondary index",
            create: json!({
                "KeySchema": [
                    {"AttributeName": "pk", "KeyType": "HASH"},
                    {"AttributeName": "sk", "KeyType": "RANGE"},
                ],
                "AttributeDefinitions": [
                    {"AttributeName": "pk", "AttributeType": "S"},
                    {"AttributeName": "sk", "AttributeType": "S"},
                    {"AttributeName": "gpk", "AttributeType": "S"},
                    {"AttributeName": "lsk", "AttributeType": "N"},
                ],
                "BillingMode": "PAY_PER_REQUEST",
                "GlobalSecondaryIndexes": [{
                    "IndexName": "gsi1",
                    "KeySchema": [{"AttributeName": "gpk", "KeyType": "HASH"}],
                    "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["payload"]},
                }],
                "LocalSecondaryIndexes": [{
                    "IndexName": "lsi1",
                    "KeySchema": [
                        {"AttributeName": "pk", "KeyType": "HASH"},
                        {"AttributeName": "lsk", "KeyType": "RANGE"},
                    ],
                    "Projection": {"ProjectionType": "ALL"},
                }],
            }),
            item: json!({
                "pk": {"S": "three"},
                "sk": {"S": "s"},
                "gpk": {"S": "g-three"},
                "lsk": {"N": "7"},
                "payload": {"S": "projected"},
            }),
            key: json!({"pk": {"S": "three"}, "sk": {"S": "s"}}),
        },
        Row {
            case: "a provisioned table with two indexes, one keyed by the table's sort key",
            create: json!({
                "KeySchema": [
                    {"AttributeName": "pk", "KeyType": "HASH"},
                    {"AttributeName": "sk", "KeyType": "RANGE"},
                ],
                "AttributeDefinitions": [
                    {"AttributeName": "pk", "AttributeType": "S"},
                    {"AttributeName": "sk", "AttributeType": "S"},
                    {"AttributeName": "gpk", "AttributeType": "S"},
                ],
                "BillingMode": "PROVISIONED",
                "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 5},
                "GlobalSecondaryIndexes": [
                    {
                        "IndexName": "gsi1",
                        "KeySchema": [{"AttributeName": "gpk", "KeyType": "HASH"}],
                        "Projection": {"ProjectionType": "KEYS_ONLY"},
                        "ProvisionedThroughput": {
                            "ReadCapacityUnits": 5,
                            "WriteCapacityUnits": 5,
                        },
                    },
                    {
                        "IndexName": "gsi2",
                        "KeySchema": [
                            {"AttributeName": "sk", "KeyType": "HASH"},
                            {"AttributeName": "pk", "KeyType": "RANGE"},
                        ],
                        "Projection": {"ProjectionType": "ALL"},
                        "ProvisionedThroughput": {
                            "ReadCapacityUnits": 5,
                            "WriteCapacityUnits": 5,
                        },
                    },
                ],
            }),
            item: json!({"pk": {"S": "four"}, "sk": {"S": "s"}, "gpk": {"S": "g-four"}}),
            key: json!({"pk": {"S": "four"}, "sk": {"S": "s"}}),
        },
    ]
}

/// The index statuses a description reports, in the order it reports them.
fn index_statuses(table: &Value) -> Vec<String> {
    table["GlobalSecondaryIndexes"]
        .as_array()
        .map(|indexes| {
            indexes
                .iter()
                .map(|index| {
                    format!(
                        "{}={}",
                        index["IndexName"].as_str().unwrap_or_default(),
                        index["IndexStatus"].as_str().unwrap_or_default()
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The names of the indexes a create declared, as the status strings above spell them when
/// every one of them is settled.
fn settled(create: &Value, member: &str) -> Vec<String> {
    create[member]
        .as_array()
        .map(|indexes| {
            indexes
                .iter()
                .map(|index| {
                    format!("{}=ACTIVE", index["IndexName"].as_str().unwrap_or_default())
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn the_first_poll_after_a_create_reports_the_table_and_its_indexes_settled() {
    for (position, row) in rows().into_iter().enumerate() {
        let router: MultiServiceRouter = emulator();
        let case = row.case;
        let name = format!("Indexed{position}");
        let mut body = row.create.clone();
        body["TableName"] = json!(&name);

        // The create answers the transient statuses: "DynamoDB immediately returns a
        // response with a TableStatus of CREATING", and an index created with the table is
        // reported CREATING beside it.
        let created = ok(&router, "CreateTable", body).await["TableDescription"].clone();
        let creating: Vec<String> = settled(&row.create, "GlobalSecondaryIndexes")
            .into_iter()
            .map(|entry| entry.replace("ACTIVE", "CREATING"))
            .collect();
        assert_eq!(
            (
                created["TableStatus"].as_str().unwrap_or_default().to_string(),
                index_statuses(&created)
            ),
            ("CREATING".to_string(), creating),
            "case {case:?}: the create must report the table and its indexes CREATING, got \
             {created}"
        );

        // The first probe a waiter sends, with no wait before it, reports both settled.
        let started = Instant::now();
        let (status, described) =
            call(&router, "DescribeTable", json!({"TableName": &name})).await;
        let elapsed = started.elapsed();
        let table = described["Table"].clone();
        assert_eq!(
            (
                status,
                table["TableStatus"].as_str().unwrap_or_default().to_string(),
                index_statuses(&table),
            ),
            (
                200,
                "ACTIVE".to_string(),
                settled(&row.create, "GlobalSecondaryIndexes"),
            ),
            "case {case:?}: the first poll must report the table ACTIVE with every index \
             ACTIVE, got {status} with {described}"
        );
        assert!(
            elapsed <= STATUS_TRANSITION * 3,
            "case {case:?}: the first poll must be answered within the transition span, took \
             {elapsed:?}"
        );
        // The local indexes the create declared are reported beside them; a local index
        // carries no status of its own, so what a client reads is its presence.
        let local: Vec<String> = table["LocalSecondaryIndexes"]
            .as_array()
            .map(|indexes| {
                indexes
                    .iter()
                    .map(|index| index["IndexName"].as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let declared_local: Vec<String> = row.create["LocalSecondaryIndexes"]
            .as_array()
            .map(|indexes| {
                indexes
                    .iter()
                    .map(|index| index["IndexName"].as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            local, declared_local,
            "case {case:?}: every local index the create declared must be reported, got {table}"
        );

        // ...and the table that first poll reported settled serves the write a client sends
        // next, index entries and all.
        ok(
            &router,
            "PutItem",
            json!({"TableName": &name, "Item": row.item.clone()}),
        )
        .await;
        let fetched = ok(
            &router,
            "GetItem",
            json!({
                "TableName": &name,
                "Key": row.key.clone(),
                "ConsistentRead": true,
            }),
        )
        .await;
        assert_eq!(
            fetched["Item"], row.item,
            "case {case:?}: the settled table must serve the item written into it, got {fetched}"
        );

        // A query addressed to each index the create declared is served from it, which is
        // what the ACTIVE status the poll reported promises.
        for index in row.create["GlobalSecondaryIndexes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let index_name = index["IndexName"].as_str().unwrap_or_default();
            let hash = index["KeySchema"][0]["AttributeName"]
                .as_str()
                .unwrap_or_default();
            let value = row.item[hash].clone();
            let answered = ok(
                &router,
                "Query",
                json!({
                    "TableName": &name,
                    "IndexName": index_name,
                    "KeyConditionExpression": "#h = :h",
                    "ExpressionAttributeNames": {"#h": hash},
                    "ExpressionAttributeValues": {":h": value},
                }),
            )
            .await;
            assert_eq!(
                answered["Count"],
                json!(1),
                "case {case:?}: the index {index_name} must serve a query for the item just \
                 written, got {answered}"
            );
        }
    }
}

/// The waiter loop itself, with no sleeping between probes: the poll that lands inside the
/// span the emulator compresses the creation into is answered once it has fallen due, so a
/// client that polls as fast as it can still converges — and in one probe.
#[tokio::test]
async fn a_waiter_that_never_sleeps_still_converges_on_its_first_probe() {
    let router = emulator();
    let name = "PolledIndexed";
    let mut body = rows()
        .into_iter()
        .next()
        .expect("the table above carries rows")
        .create;
    body["TableName"] = json!(name);
    ok(&router, "CreateTable", body).await;

    let mut probes = 0usize;
    let mut last = Value::Null;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        probes += 1;
        last = ok(&router, "DescribeTable", json!({"TableName": name})).await["Table"].clone();
        if last["TableStatus"] == json!("ACTIVE")
            && index_statuses(&last)
                .iter()
                .all(|entry| entry.ends_with("=ACTIVE"))
        {
            break;
        }
    }
    assert_eq!(
        (
            probes,
            last["TableStatus"].clone(),
            index_statuses(&last).join(",")
        ),
        (1, json!("ACTIVE"), "gsi1=ACTIVE".to_string()),
        "case \"a waiter with no interval\": the table and its index must be settled on the \
         first probe, took {probes} with {last}"
    );
}
