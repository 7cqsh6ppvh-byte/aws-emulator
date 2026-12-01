// SPDX-License-Identifier: CC0-1.0

//! The TWO deletes a vector index that is still having its resources allocated stands in the
//! way of, driven over the wire (`POST /` with `X-Amz-Target: DynamoDB_20120810.<Operation>`).
//!
//! RULE: an index's build allocates its resources before it reads anything, so while that
//! allocation is running the index is not a resource a caller can take away and the table is
//! not one a caller can delete: both asks are refused the modelled `ResourceInUseException`
//! ("the operation conflicts with the resource's availability ... you tried to delete a table
//! currently in the CREATING state ... you tried to update a resource that was already being
//! updated"), each worded by the operation that answers it — `DeleteTable` names the index
//! lifecycle the table is waiting on, and `UpdateTable`'s `VectorIndexUpdates` `Delete` names
//! the phase to retry in followed by the table and index names the REQUEST stated — and
//! neither refusal writes anything: the index keeps building, still listed and still
//! `CREATING`. Once the build has settled the index reports no `Backfilling` member at all
//! ("after all items have been processed the backfilling operation is complete") and the very
//! `DeleteTable` that was refused is served.
//!
//! The rows span what the rule generalises over: whether the table already holds items for the
//! index to read — which decides whether a backfilling phase follows the allocation at all and
//! how long the build runs — and the index's own name form and distance function, which the
//! refusal's sentence reproduces from the request.
//!
//! Sources: `DeleteTable`'s and `UpdateTable`'s `ResourceInUseException`, and
//! `VectorIndexDescription$IndexStatus`/`$Backfilling`
//! (`smithy_query(query="shape",shape="VectorIndexDescription")`); the two sentences are the
//! recorded refusals' own.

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

/// The builds the rows are driven over: one over items the table already holds, so a backfill
/// follows the allocation, and one over a table holding none, so the build is the allocation
/// alone. Their index names take different forms, because the refusal's sentence carries the
/// name the request stated.
const BUILDS: &[Build] = &[
    Build {
        case: "an index over items the table already holds",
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

/// AWS's sentence for a delete asked of an index still allocating its resources: fixed text up
/// to `Table:`, then the two names the request stated.
fn still_allocating(table: &str, index: &str) -> String {
    format!(
        "Attempt to change a resource which is still in use: Index creation is in resource \
         allocation phase. Retry deletion during backfilling phase or when the index is \
         active. Table: {table} Index: {index}"
    )
}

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

/// RULE: while the index's resources are being allocated the table's delete and the index's own
/// delete are both refused, each with the sentence its operation words the conflict with, and
/// neither writes anything.
#[tokio::test]
async fn both_deletes_are_refused_while_the_index_allocates_its_resources() {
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

        // The INDEX's own delete, which names the phase to retry in and both names the request
        // stated.
        let sentence = still_allocating(build.table, build.index);
        let (status, body) = call(&router, "UpdateTable", remove(build.table, build.index)).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ResourceInUseException", sentence.as_str()),
            "case {:?}: expected the index's delete refused while its resources are allocated, \
             got {status} with {body}",
            build.case
        );

        // Neither refusal landed: the table is still there and still carries exactly that one
        // index, still being built.
        let described = ok(&router, "DescribeTable", json!({"TableName": build.table})).await;
        let reported = vector_indexes(&described["Table"]);
        assert_eq!(
            reported.len(),
            1,
            "case {:?}: the refused deletes must leave exactly the one index the table was \
             given, got {described}",
            build.case
        );
        assert_eq!(
            (
                reported[0]["IndexName"].clone(),
                reported[0]["IndexStatus"].clone()
            ),
            (json!(build.index), json!("CREATING")),
            "case {:?}: the refused deletes must leave the index building, got {described}",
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

        // Wait for the CONDITION the refusal told the caller to wait for — the index reaching
        // `ACTIVE` — through the harness's own bounded poll.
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
