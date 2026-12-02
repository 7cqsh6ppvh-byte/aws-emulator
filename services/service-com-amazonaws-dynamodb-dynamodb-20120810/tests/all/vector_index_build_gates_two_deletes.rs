// SPDX-License-Identifier: CC0-1.0

//! What a vector index that is still being BUILT does to the two deletes aimed at it, driven
//! over the wire (`POST /` with `X-Amz-Target: DynamoDB_20120810.<Operation>`).
//!
//! RULE: a table carrying an index that is being created, updated or deleted is not a table a
//! caller can delete — `DeleteTable` is refused the modelled `ResourceInUseException` ("the
//! operation conflicts with the resource's availability. For example: ... you tried to delete
//! a table currently in the CREATING state"), worded `Attempt to change a resource which is
//! still in use: Cannot delete table while indexes are being created, updated, or deleted.`,
//! fixed text naming no resource at all — and the refusal writes nothing: the index keeps
//! building, still listed and still `CREATING`. The INDEX's own delete is the other half: it
//! CANCELS that build, so it is served whatever the build still had to do, and the index moves
//! to `DELETING` from there. Once the build has settled the index reports no `Backfilling`
//! member at all ("after all items have been processed the backfilling operation is complete")
//! and the very `DeleteTable` that was refused is served.
//!
//! The rows span what the rule generalises over: how many items the table already holds for
//! the index to read — which decides how long the build runs — and the index's own name form
//! and distance function.
//!
//! Sources: `DeleteTable`'s and `UpdateTable`'s `ResourceInUseException`, and
//! `VectorIndexDescription$IndexStatus`/`$Backfilling`
//! (`smithy_query(query="shape",shape="VectorIndexDescription")`); the sentence is the
//! recorded refusal's own.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, emulator, error_code, message, ok, table_when, REGION,
};

/// AWS's sentence for a table whose delete has to wait for an index lifecycle: fixed text,
/// naming no resource at all.
const TABLE_WAITS_FOR_ITS_INDEXES: &str = "Attempt to change a resource which is still in use: \
                                           Cannot delete table while indexes are being created, \
                                           updated, or deleted.";

/// One build the two deletes are asked of: the table that carries it, the index it is given,
/// that index's distance function, and how many items the table already holds for it to read.
struct Build {
    case: &'static str,
    table: &'static str,
    index: &'static str,
    distance: &'static str,
    items: usize,
}

/// The builds the rows are driven over: over items the table already holds, so the build has a
/// backfill ahead of it, and over a table holding none, so it has nothing to read. Their index
/// names take different forms, because what a description reports is the name the request
/// stated.
const BUILDS: &[Build] = &[
    Build {
        case: "an index over two items the table already holds",
        table: "VecGateFilled",
        index: "emb-euclidean-index",
        distance: "EUCLIDEAN",
        items: 2,
    },
    Build {
        case: "an index over a table holding nothing",
        table: "VecGateEmpty",
        index: "e_1",
        distance: "COSINE",
        items: 0,
    },
];

/// One vector index declaration over the `emb` attribute, with four dimensions.
fn vector_index(index: &str, distance: &str) -> Value {
    json!({
        "IndexName": index,
        "VectorAttribute": {"AttributeName": "emb"},
        "Dimensions": 4,
        "DistanceFunction": distance,
        "Projection": {"ProjectionType": "ALL"},
    })
}

/// The `UpdateTable` body that gives `table` the vector index `index`.
fn add(table: &str, index: &str, distance: &str) -> Value {
    json!({"TableName": table, "VectorIndexUpdates": [{"Create": vector_index(index, distance)}]})
}

/// The `UpdateTable` body that asks for the vector index `index` of `table` to be deleted.
fn remove(table: &str, index: &str) -> Value {
    json!({"TableName": table, "VectorIndexUpdates": [{"Delete": {"IndexName": index}}]})
}

/// Create an on-demand table keyed on `pk`, wait out the documented `CREATING` -> `ACTIVE`
/// transition through the harness's bounded poll, and write `items` items carrying the vector
/// attribute — the items an index added afterwards has to read.
async fn on_demand_table(router: &MultiServiceRouter, build: &Build) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": build.table,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        }),
    )
    .await;
    describe_when_active(router, build.case, build.table).await;
    for item in 0..build.items {
        ok(
            router,
            "PutItem",
            json!({
                "TableName": build.table,
                "Item": {
                    "pk": {"S": format!("k{item}")},
                    "emb": {"L": [{"N": "1"}, {"N": "0"}, {"N": "0"}, {"N": "0"}]},
                },
            }),
        )
        .await;
    }
}

/// Every vector index a table description reports, in the order it lists them.
fn vector_indexes(description: &Value) -> Vec<Value> {
    description["VectorIndexes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The description a table reports for the vector index `index`, or `Value::Null` where it
/// carries no index by that name.
fn vector_index_entry(description: &Value, index: &str) -> Value {
    vector_indexes(description)
        .into_iter()
        .find(|reported| reported["IndexName"] == json!(index))
        .unwrap_or(Value::Null)
}

/// RULE: while the index is being built the TABLE's delete is refused, with the sentence its
/// operation words the conflict with, and writes nothing — while the INDEX's own delete is
/// served and cancels that build.
#[tokio::test]
async fn the_tables_delete_waits_for_a_build_the_indexs_own_delete_cancels() {
    let router = emulator();

    for build in BUILDS {
        on_demand_table(&router, build).await;
        let created = ok(
            &router,
            "UpdateTable",
            add(build.table, build.index, build.distance),
        )
        .await;
        assert_eq!(
            vector_index_entry(&created["TableDescription"], build.index)["IndexStatus"],
            json!("CREATING"),
            "case {:?}: the added index must report CREATING for this row to be about that \
             phase, got {created}",
            build.case
        );

        // The TABLE's delete, which waits for the index lifecycle and says so without naming
        // any resource.
        let (status, body) = call(&router, "DeleteTable", json!({"TableName": build.table})).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ResourceInUseException", TABLE_WAITS_FOR_ITS_INDEXES),
            "case {:?}: expected the table's delete refused for the index being built, got \
             {status} with {body}",
            build.case
        );

        // Nothing of that refusal landed: the table is still there and still carries exactly
        // that one index, still being built.
        let described = ok(&router, "DescribeTable", json!({"TableName": build.table})).await;
        let reported = vector_indexes(&described["Table"]);
        assert_eq!(
            reported.len(),
            1,
            "case {:?}: the refused delete must leave exactly the one index the table was \
             given, got {described}",
            build.case
        );
        assert_eq!(
            (
                reported[0]["IndexName"].clone(),
                reported[0]["IndexStatus"].clone()
            ),
            (json!(build.index), json!("CREATING")),
            "case {:?}: the refused delete must leave the index building, got {described}",
            build.case
        );

        // The INDEX's own delete is the build's cancellation, so it is served.
        let answered = ok(&router, "UpdateTable", remove(build.table, build.index)).await;
        assert_eq!(
            vector_index_entry(&answered["TableDescription"], build.index)["IndexStatus"],
            json!("DELETING"),
            "case {:?}: expected the index's own delete to cancel the build, got {answered}",
            build.case
        );
    }
}

/// RULE, the other side of the build: once it has settled the index reports no `Backfilling`
/// member at all and the very `DeleteTable` that was refused is served.
#[tokio::test]
async fn once_the_build_has_settled_the_table_is_deletable() {
    let router = emulator();

    for build in BUILDS {
        on_demand_table(&router, build).await;
        ok(
            &router,
            "UpdateTable",
            add(build.table, build.index, build.distance),
        )
        .await;

        // Wait for the CONDITION — the index reaching `ACTIVE` — through the harness's own
        // bounded poll.
        let settled = table_when(&router, build.case, REGION, build.table, |table| {
            vector_index_entry(table, build.index)["IndexStatus"] == json!("ACTIVE")
        })
        .await;
        let entry = vector_index_entry(&settled, build.index);
        assert!(
            entry.get("Backfilling").is_none(),
            "case {:?}: a settled index reports no Backfilling, got {settled}",
            build.case
        );

        let answered = ok(&router, "DeleteTable", json!({"TableName": build.table})).await;
        assert_eq!(
            answered["TableDescription"]["TableStatus"],
            json!("DELETING"),
            "case {:?}: expected the table's delete served once its index settled, got \
             {answered}",
            build.case
        );
    }
}
