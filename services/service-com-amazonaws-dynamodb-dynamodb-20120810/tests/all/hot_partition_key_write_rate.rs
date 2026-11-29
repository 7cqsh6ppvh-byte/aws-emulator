// SPDX-License-Identifier: CC0-1.0

//! What ONE partition key value may be written at, however much capacity its table has.
//!
//! "A single partition can support a maximum of 3,000 read capacity units or 1,000 write
//! capacity units" (DynamoDB Developer Guide, "Designing partition keys to distribute your
//! workload evenly"), and every item that shares a partition key value lives in one
//! partition — so a stream of writes aimed at one key is held to that ceiling's rate plus the
//! credit behind it, while the same load spread over many keys draws on a budget per key and
//! is admitted in full.
//!
//! `expression_rules_and_write_admission.rs` covers how a batch hands back what the ceilings
//! did not admit. This suite is about the RATE the per-partition-key ceiling sustains: the
//! same load, over one key and over many, and the refusal the single-item path answers for
//! the key that is hot — which names that ceiling in `ThrottlingReasons` rather than the
//! capacity the table is provisioned for.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, error_code, ok};

const TABLE: &str = "HotKeyRate";

/// Each item is a round ~100 KB, so it costs about a hundred of the thousand write units a
/// partition serves per second: a batch of twenty-five of them asks one partition for more
/// than its credit and its one-second allowance together, and the same twenty-five spread
/// over twenty-five keys asks each of them for a hundredth of that.
const PAYLOAD_BYTES: usize = 100 * 1024;

/// How many writes each arm offers, in batches of this many.
const BATCH: usize = 25;
const BATCHES: usize = 2;

#[tokio::test]
async fn one_partition_key_is_held_to_its_ceiling_while_many_keys_are_not() {
    let router = emulator_with_table().await;
    let payload = "x".repeat(PAYLOAD_BYTES);

    // The SPREAD arm first, on a table whose own budget covers both arms: every key gets one
    // item per batch, which no partition ceiling turns down.
    let spread = offered(&router, &payload, |batch, slot| {
        (format!("spread-{slot}"), format!("b{batch}"))
    })
    .await;
    assert_eq!(
        spread.handed_back, 0,
        "case \"the load spread over many keys\": every key is written far inside its own \
         ceiling, so nothing is handed back, got {} of {} handed back",
        spread.handed_back,
        BATCH * BATCHES
    );

    // The HOT arm: the same load, every write aimed at ONE key.
    let hot = offered(&router, &payload, |batch, slot| {
        ("hot".to_string(), format!("b{batch}x{slot}"))
    })
    .await;
    assert!(
        hot.handed_back > 0,
        "case \"the same load on one key\": the key's ceiling bounds the rate, so some writes \
         must be handed back, got {} of {} handed back",
        hot.handed_back,
        BATCH * BATCHES
    );
    assert!(
        hot.landed > 0,
        "case \"the same load on one key\": the credit behind the key admits the first writes, \
         got {} landed",
        hot.landed
    );
    assert!(
        hot.handed_back > spread.handed_back,
        "case \"one key against many\": the same load is admitted spread and bounded hot, got \
         hot {} handed back against spread {}",
        hot.handed_back,
        spread.handed_back
    );

    // A single write to the hot key, after that stream, is refused for the ceiling that bound
    // — "the request rate directed at a specific partition key value has exceeded the
    // internal partition-level throughput limits", which `ThrottlingReasons` names — while a
    // write to a key nobody has touched is served from that key's own budget.
    let (status, refused) = call(
        &router,
        "PutItem",
        json!({"TableName": TABLE,
               "Item": {"pk": {"S": "hot"}, "sk": {"S": "probe"}, "p": {"S": payload}}}),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ProvisionedThroughputExceededException"),
        "case \"a write to the hot key\": expected the throughput refusal, got {status} with \
         {refused}"
    );
    assert_eq!(
        reasons(&refused),
        vec!["TableWriteKeyRangeThroughputExceeded".to_string()],
        "case \"a write to the hot key\": the refusal names the per-partition-key ceiling, got \
         {refused}"
    );
    assert_eq!(
        refused["ThrottlingReasons"][0]["resource"],
        json!(engine::emulator_arn(
            "dynamodb",
            crate::emulator::REGION,
            &format!("table/{TABLE}")
        )),
        "case \"a write to the hot key\": the reason names the table it bound on, got {refused}"
    );
    let (status, served) = call(
        &router,
        "PutItem",
        json!({"TableName": TABLE,
               "Item": {"pk": {"S": "cold"}, "sk": {"S": "probe"}, "p": {"S": payload}}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a write to an untouched key\": the same table serves it, got {status} with \
         {served}"
    );

    // What was handed back stored nothing: `UnprocessedItems` is "in the same form as
    // RequestItems", so each entry's own sort key says which write it was.
    for sort in &hot.unprocessed {
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE,
                   "Key": {"pk": {"S": "hot"}, "sk": {"S": sort}},
                   "ConsistentRead": true}),
        )
        .await;
        assert!(
            read.get("Item").is_none(),
            "case \"a handed-back write\": it stored nothing, but {sort} is there: {read}"
        );
    }
}

/// What one arm of the load did: how many writes landed, how many came back, and the sort
/// keys of those that came back.
struct Offered {
    landed: usize,
    handed_back: usize,
    unprocessed: Vec<String>,
}

/// Offer [`BATCHES`] batches of [`BATCH`] writes, with `keyed` deciding the partition and sort
/// key of the write in each slot, and report what the table did with them.
async fn offered(
    router: &smithy_server_runtime::MultiServiceRouter,
    payload: &str,
    keyed: impl Fn(usize, usize) -> (String, String),
) -> Offered {
    let mut offered = Offered {
        landed: 0,
        handed_back: 0,
        unprocessed: Vec::new(),
    };
    for batch in 0..BATCHES {
        let items: Vec<Value> = (0..BATCH)
            .map(|slot| {
                let (partition, sort) = keyed(batch, slot);
                json!({"PutRequest": {"Item": {
                    "pk": {"S": partition},
                    "sk": {"S": sort},
                    "p": {"S": payload},
                }}})
            })
            .collect();
        let answered = ok(
            router,
            "BatchWriteItem",
            json!({"RequestItems": {TABLE: items}}),
        )
        .await;
        let residue = answered["UnprocessedItems"][TABLE]
            .as_array()
            .cloned()
            .unwrap_or_default();
        offered.handed_back += residue.len();
        offered.landed += BATCH - residue.len();
        offered.unprocessed.extend(residue.iter().map(|request| {
            request["PutRequest"]["Item"]["sk"]["S"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }));
    }
    offered
}

/// The `reason` of each entry in a refusal's `ThrottlingReasons`.
fn reasons(refused: &Value) -> Vec<String> {
    refused["ThrottlingReasons"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|reason| reason["reason"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The emulator with [`TABLE`] created `PROVISIONED` for far more write capacity than either
/// arm offers, so the ceiling under test is the per-partition-key one and not the table's.
async fn emulator_with_table() -> smithy_server_runtime::MultiServiceRouter {
    let router = crate::emulator::emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"},
                          {"AttributeName": "sk", "KeyType": "RANGE"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"},
                                     {"AttributeName": "sk", "AttributeType": "S"}],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": 3_000, "WriteCapacityUnits": 10_000},
        }),
    )
    .await;
    describe_when_active(&router, "the table under test", TABLE).await;
    router
}
