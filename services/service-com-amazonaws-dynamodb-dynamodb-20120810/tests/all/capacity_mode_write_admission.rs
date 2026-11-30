// SPDX-License-Identifier: CC0-1.0

//! Which throughput ceiling a table's CAPACITY MODE holds its requests to.
//!
//! RULE: the ceilings a request is admitted from follow the table's capacity mode, because
//! the model states each limit type of a mode of its own — `ProvisionedThroughputExceeded`
//! is "the request rate is exceeding the provisioned throughput capacity (read or write
//! capacity units) configured for a table or a global secondary index (GSI) in provisioned
//! capacity mode", while an on-demand table's are `MaxOnDemandThroughputExceeded`, "the
//! request rate has exceeded the configured maximum throughput limits set for a table or
//! index in on-demand capacity mode", and `AccountLimitExceeded`, "the request rate has
//! caused a table or global secondary index (GSI) in on-demand mode to exceed the
//! per-table account-level service quotas for read/write throughput in the current Amazon
//! Web Services Region" (`ThrottlingReason$reason`,
//! `smithy_query(query="doc", shape="ThrottlingReason", member="reason")`). So a
//! `PAY_PER_REQUEST` table is held to the maximum request units in force for it — the
//! `OnDemandThroughput` maximum it carries, else the per-table account-level quota — and
//! the partition behind one of its keys carries the documented burst credit ("DynamoDB
//! currently retains up to 300 seconds (5 minutes) of unused read and write capacity"),
//! since such a table has provisioned none of its throughput away: a bulk load aimed at ONE
//! partition key, inside that maximum, lands whole with an empty `UnprocessedItems` ("if
//! there are no unprocessed items remaining, the response contains an empty
//! UnprocessedItems map"), while the same load on a PROVISIONED table is still paced by the
//! per-partition-key share of its capacity.
//!
//! The rows differ along what the rule generalises over: the capacity mode, whether the
//! on-demand table configures a maximum, the bytes of each item (and so the units one
//! write costs), how many requests the load carries and over how many calls, how its
//! writes are spread over partition keys, and the request form (`PutRequest` and
//! `DeleteRequest`). The later suites hold the same rule to a configured maximum — which
//! IS exceeded, so the residue, its refusal and its drain are the documented ones — to the
//! read direction, over both the single-item and the batched reader, and to the provisioned
//! mode, whose per-partition-key pacing is unchanged.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, error_code, message, ok, REGION};

/// One item's primary key, as the assertions compare keys.
type Key = (String, String);

/// How many requests one `BatchWriteItem` carries at most
/// (`BatchWriteItem$RequestItems` is `@length(1..25)`), which is what the loads below send
/// per call.
const MAX_BATCH_REQUESTS: usize = 25;

/// The payload of the item the recorded bulk load writes: ~50 KB, so one write of it costs
/// about fifty write request units (one unit per 1 KB of the item, DynamoDB Developer
/// Guide, "Read/write capacity mode").
const BULK_PAYLOAD_BYTES: usize = 51_200;

/// The sentence DynamoDB states where nothing was provisioned away and the service is
/// scaling to meet the offered rate — what an on-demand table past the maximum in force
/// for it answers.
const CURRENT_CAPACITY_EXCEEDED: &str =
    "Throughput exceeds the current capacity of your table or index. DynamoDB is \
     automatically scaling your table or index so please try again shortly. If exceptions \
     persist, check if you have a hot key.";

/// How long a drain loop waits between attempts at a residue, and how many attempts it
/// makes — the documented retry ("you can provide this value directly to a subsequent
/// BatchWriteItem operation"), flattened, because what is under test is that it TERMINATES.
const DRAIN_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
const DRAIN_ATTEMPTS: usize = 50;

/// The ARN a throttling reason names the table it bound on by.
fn arn_of(table: &str) -> String {
    engine::emulator_arn("dynamodb", REGION, &format!("table/{table}"))
}

/// The `CreateTable` body of a table keyed `pk` (HASH, string) / `sk` (RANGE, string) with
/// the given billing members.
fn create_of(name: &str, billing: Value) -> Value {
    let mut body = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"},
                      {"AttributeName": "sk", "KeyType": "RANGE"}],
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"},
                                 {"AttributeName": "sk", "AttributeType": "S"}],
    });
    for (member, value) in billing.as_object().expect("the billing members are a map") {
        body[member] = value.clone();
    }
    body
}

/// The `PutRequest` of an item of `payload` bytes at `key`.
fn put_of(key: &Key, payload: usize) -> Value {
    json!({"PutRequest": {"Item": {
        "pk": {"S": key.0}, "sk": {"S": key.1},
        "payload": {"S": "x".repeat(payload)}}}})
}

/// The `DeleteRequest` of the item at `key`.
fn delete_of(key: &Key) -> Value {
    json!({"DeleteRequest": {"Key": {"pk": {"S": key.0}, "sk": {"S": key.1}}}})
}

/// The primary key one write request addresses, whichever form it carries.
fn key_of_request(request: &Value) -> Key {
    let addressed = request
        .get("PutRequest")
        .map(|put| &put["Item"])
        .unwrap_or(&request["DeleteRequest"]["Key"]);
    (
        addressed["pk"]["S"].as_str().unwrap_or_default().to_string(),
        addressed["sk"]["S"].as_str().unwrap_or_default().to_string(),
    )
}

/// Send one `BatchWriteItem` of `requests` against `table`, answering its status and body.
async fn batch_write(
    router: &smithy_server_runtime::MultiServiceRouter,
    table: &str,
    requests: Vec<Value>,
) -> (u16, Value) {
    call(
        router,
        "BatchWriteItem",
        json!({"RequestItems": {table: requests}}),
    )
    .await
}

/// The requests a response handed back for `table`, "in the same form as RequestItems".
fn residue_of(body: &Value, table: &str) -> Vec<Value> {
    body["UnprocessedItems"][table]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Every key `table` holds, read back through a paginated strongly consistent `Scan`.
async fn stored_keys(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    table: &str,
) -> BTreeSet<Key> {
    let mut keys: BTreeSet<Key> = BTreeSet::new();
    let mut start_key = Value::Null;
    for _ in 0..1000 {
        let mut body = json!({"TableName": table, "ConsistentRead": true,
                              "ProjectionExpression": "pk, sk"});
        if !start_key.is_null() {
            body["ExclusiveStartKey"] = start_key.clone();
        }
        let page = ok(router, "Scan", body).await;
        for item in page["Items"].as_array().cloned().unwrap_or_default() {
            keys.insert((
                item["pk"]["S"].as_str().unwrap_or_default().to_string(),
                item["sk"]["S"].as_str().unwrap_or_default().to_string(),
            ));
        }
        match page.get("LastEvaluatedKey") {
            Some(key) if !key.is_null() => start_key = key.clone(),
            _ => return keys,
        }
    }
    panic!("case {case:?}: the scan of {table} never reached its last page");
}

// ===========================================================================
// 1. An on-demand table admits a bulk load inside its maximum throughput whole
// ===========================================================================

/// One row of the bulk load: the keys it writes, the bytes of each item, and the request
/// form it sends them in.
struct Load {
    case: &'static str,
    /// The partition key value of every write of this row, or one key per write when the
    /// row spreads them.
    one_key: bool,
    /// The bytes of the one non-key attribute of each item.
    payload: usize,
    /// How many write requests the row sends, over as many calls of at most
    /// [`MAX_BATCH_REQUESTS`] as that takes.
    requests: usize,
    /// Whether the row DELETES the items it first wrote, so the rule is held to the other
    /// request form a batch carries.
    deletes: bool,
}

/// The rows: the item size, the number of requests, how they are spread over partition
/// keys, and the request form.
///
/// A write costs one unit per 1 KB of the item, so the recorded load — 45 ~50 KB items at
/// one partition key, over two calls — asks about 2,300 write request units of ONE
/// partition key, and the 399 KB row asks about 4,000 of it. An on-demand table with no
/// configured maximum is held to the per-table account-level quota (40,000 write request
/// units) with the documented burst credit behind it, so every row here is well inside what
/// its table admits however its writes are spread.
fn loads() -> Vec<Load> {
    vec![
        Load {
            case: "45 ~50 KB puts at one partition key",
            one_key: true,
            payload: BULK_PAYLOAD_BYTES,
            requests: 45,
            deletes: false,
        },
        Load {
            case: "25 ~50 KB puts at one partition key",
            one_key: true,
            payload: BULK_PAYLOAD_BYTES,
            requests: MAX_BATCH_REQUESTS,
            deletes: false,
        },
        Load {
            case: "10 ~399 KB puts at one partition key",
            one_key: true,
            payload: 399 * 1024,
            requests: 10,
            deletes: false,
        },
        Load {
            case: "60 ~1 KB puts at one partition key",
            one_key: true,
            payload: 900,
            requests: 60,
            deletes: false,
        },
        Load {
            case: "45 ~50 KB puts spread over 45 partition keys",
            one_key: false,
            payload: BULK_PAYLOAD_BYTES,
            requests: 45,
            deletes: false,
        },
        Load {
            case: "25 ~50 KB puts at one partition key, then deleted",
            one_key: true,
            payload: BULK_PAYLOAD_BYTES,
            requests: MAX_BATCH_REQUESTS,
            deletes: true,
        },
    ]
}

#[tokio::test]
async fn an_on_demand_table_admits_a_bulk_load_at_one_partition_key_whole() {
    let router = crate::emulator::emulator();
    ok(
        &router,
        "CreateTable",
        create_of("OnDemandBulk", json!({"BillingMode": "PAY_PER_REQUEST"})),
    )
    .await;
    describe_when_active(&router, "the on-demand table", "OnDemandBulk").await;

    for (index, load) in loads().into_iter().enumerate() {
        let case = load.case;
        // Each row writes keys of its own, so what a row observes is its own load.
        let requested: Vec<Key> = (0..load.requests)
            .map(|slot| {
                if load.one_key {
                    (format!("row{index}"), format!("{slot:03}"))
                } else {
                    (format!("row{index}-{slot}"), "0".to_string())
                }
            })
            .collect();

        for chunk in requested.chunks(MAX_BATCH_REQUESTS) {
            let requests: Vec<Value> = chunk.iter().map(|key| put_of(key, load.payload)).collect();
            let (status, body) = batch_write(&router, "OnDemandBulk", requests).await;
            assert_eq!(
                (status, residue_of(&body, "OnDemandBulk").len()),
                (200, 0),
                "case {case:?}: an on-demand table admits this load whole, so the call \
                 answers 200 with an empty UnprocessedItems, got {status} with {body}"
            );
        }

        let stored = stored_keys(&router, case, "OnDemandBulk").await;
        for key in &requested {
            assert!(
                stored.contains(key),
                "case {case:?}, key {key:?}: every admitted put is stored, the table holds \
                 {} keys",
                stored.len()
            );
        }

        if !load.deletes {
            continue;
        }
        for chunk in requested.chunks(MAX_BATCH_REQUESTS) {
            let requests: Vec<Value> = chunk.iter().map(delete_of).collect();
            let (status, body) = batch_write(&router, "OnDemandBulk", requests).await;
            assert_eq!(
                (status, residue_of(&body, "OnDemandBulk").len()),
                (200, 0),
                "case {case:?}: a batch of deletes is admitted from the same ceiling, got \
                 {status} with {body}"
            );
        }
        let left = stored_keys(&router, case, "OnDemandBulk").await;
        for key in &requested {
            assert!(
                !left.contains(key),
                "case {case:?}, key {key:?}: every admitted delete removed its item"
            );
        }
    }
}

// ===========================================================================
// 2. The maximum an on-demand table CONFIGURES is the ceiling it is held to
// ===========================================================================

#[tokio::test]
async fn a_configured_on_demand_maximum_bounds_the_load_and_its_residue_drains() {
    let router = crate::emulator::emulator();
    let case = "an on-demand table whose maximum is one write request unit";
    // One write request unit, so the burst credit behind the table is 300 units
    // ("DynamoDB currently retains up to 300 seconds (5 minutes) of unused read and write
    // capacity") and a batch of ~50 KB writes asks for several times that.
    ok(
        &router,
        "CreateTable",
        create_of(
            "OnDemandMaximum",
            json!({"BillingMode": "PAY_PER_REQUEST",
                   "OnDemandThroughput": {"MaxWriteRequestUnits": 1}}),
        ),
    )
    .await;
    describe_when_active(&router, case, "OnDemandMaximum").await;

    let requested: Vec<Key> = (0..MAX_BATCH_REQUESTS)
        .map(|slot| ("capped".to_string(), format!("{slot:03}")))
        .collect();
    let requests: Vec<Value> = requested
        .iter()
        .map(|key| put_of(key, BULK_PAYLOAD_BYTES))
        .collect();
    let (status, body) = batch_write(&router, "OnDemandMaximum", requests.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a batch whose residue a retry can drain is served, got {status} with \
         {body}"
    );
    let residue = residue_of(&body, "OnDemandMaximum");
    assert!(
        (1..requested.len()).contains(&residue.len()),
        "case {case:?}: the maximum in force bounds how many of the {} requests land, so \
         some are handed back and some are not, got {} handed back",
        requested.len(),
        residue.len()
    );
    // A handed-back request keeps the form it was sent in, so it can be resent as it
    // stands, and it stored nothing.
    let reported: BTreeSet<Key> = residue.iter().map(key_of_request).collect();
    for request in &residue {
        assert!(
            requests.contains(request),
            "case {case:?}: a handed-back request keeps the form it was sent in, got {request}"
        );
    }
    let stored = stored_keys(&router, case, "OnDemandMaximum").await;
    assert!(
        stored.is_disjoint(&reported),
        "case {case:?}: a handed-back request stores nothing, {} keys are both stored and \
         handed back",
        stored.intersection(&reported).count()
    );
    let accounted: BTreeSet<Key> = stored.union(&reported).cloned().collect();
    assert_eq!(
        accounted,
        requested.iter().cloned().collect::<BTreeSet<Key>>(),
        "case {case:?}: the landed keys and the handed-back keys partition the requested \
         keys, got {} stored and {} handed back",
        stored.len(),
        reported.len()
    );

    // A SINGLE write, with the maximum spent, is refused outright — and the refusal names
    // the limit type the model states for a configured on-demand maximum, with the ARN of
    // the table it bound on.
    let (status, refused) = call(
        &router,
        "PutItem",
        json!({"TableName": "OnDemandMaximum",
               "Item": {"pk": {"S": "capped"}, "sk": {"S": "probe"},
                        "payload": {"S": "x".repeat(BULK_PAYLOAD_BYTES)}}}),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused), message(&refused)),
        (
            400,
            "ProvisionedThroughputExceededException".to_string(),
            CURRENT_CAPACITY_EXCEEDED.to_string()
        ),
        "case {case:?}: a write past the maximum in force is refused with the scaling \
         sentence, got {status} with {refused}"
    );
    assert_eq!(
        refused["ThrottlingReasons"],
        json!([{"reason": "TableWriteMaxOnDemandThroughputExceeded",
                "resource": arn_of("OnDemandMaximum")}]),
        "case {case:?}: the refusal names the configured on-demand maximum and the table it \
         bound on, got {refused}"
    );

    // The maximum is REMOVED ("to remove the maximum OnDemandThroughput that is currently
    // set on your table, set the value of MaxWriteRequestUnits to -1"), and the residue is
    // then resent exactly as it was handed back.
    ok(
        &router,
        "UpdateTable",
        json!({"TableName": "OnDemandMaximum",
               "OnDemandThroughput": {"MaxWriteRequestUnits": -1}}),
    )
    .await;
    describe_when_active(&router, case, "OnDemandMaximum").await;
    let mut pending = residue;
    for attempt in 0..DRAIN_ATTEMPTS {
        if pending.is_empty() {
            break;
        }
        let (status, body) = batch_write(&router, "OnDemandMaximum", pending.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}, drain attempt {attempt}: the residue is served against a \
             maximum that covers it, got {status} with {body}"
        );
        pending = residue_of(&body, "OnDemandMaximum");
        if !pending.is_empty() {
            tokio::time::sleep(DRAIN_PAUSE).await;
        }
    }
    assert!(
        pending.is_empty(),
        "case {case:?}: the documented retry drains the residue, {} requests are still held \
         back",
        pending.len()
    );
    let stored = stored_keys(&router, case, "OnDemandMaximum").await;
    for key in &requested {
        assert!(
            stored.contains(key),
            "case {case:?}, key {key:?}: every requested key is stored once the residue has \
             drained"
        );
    }
}

// ===========================================================================
// 3. The same rule in the READ direction, over both readers
// ===========================================================================

/// How many reads of the ~50 KB item each arm offers. One read capacity unit covers 4 KB,
/// so a strongly consistent read of that item costs about thirteen units, and the credit
/// behind a maximum of one read request unit is 300 units — so an arm of this many reads
/// meets that maximum partway through and nothing like it on a table with no maximum.
const READS: usize = 40;

/// The readers the rule is held over: the single-item one and the batched one, which report
/// a throttle differently — `GetItem` refuses the call, while a batch that got no read done
/// at all "returns a ProvisionedThroughputExceededException" for the whole request.
const READERS: [&str; 2] = ["GetItem", "BatchGetItem"];

/// Read the one seeded item of `table` through `reader`, strongly consistently, answering
/// the status, the body, and whether the item came back.
async fn read_one(
    router: &smithy_server_runtime::MultiServiceRouter,
    reader: &str,
    table: &str,
) -> (u16, Value, bool) {
    let key = json!({"pk": {"S": "read"}, "sk": {"S": "0"}});
    let request = match reader {
        "BatchGetItem" => json!({"RequestItems": {table: {"Keys": [key], "ConsistentRead": true}}}),
        _ => json!({"TableName": table, "Key": key, "ConsistentRead": true}),
    };
    let (status, body) = call(router, reader, request).await;
    let found = match reader {
        "BatchGetItem" => body["Responses"][table]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        _ => body.get("Item").is_some(),
    };
    (status, body, found)
}

#[tokio::test]
async fn a_configured_on_demand_read_maximum_bounds_every_reader_while_no_maximum_serves_them() {
    let router = crate::emulator::emulator();
    let case = "an on-demand table whose maximum is one read request unit";
    // One bounded and one unbounded table PER READER, so each arm meets a read budget of
    // its own rather than what the arm before it spent.
    let tables: Vec<(&str, String, bool)> = READERS
        .iter()
        .flat_map(|reader| {
            [
                (*reader, format!("ReadMax{reader}"), true),
                (*reader, format!("ReadOpen{reader}"), false),
            ]
        })
        .collect();
    for (_, name, bounded) in &tables {
        let mut billing = json!({"BillingMode": "PAY_PER_REQUEST"});
        if *bounded {
            billing["OnDemandThroughput"] = json!({"MaxReadRequestUnits": 1});
        }
        ok(&router, "CreateTable", create_of(name, billing)).await;
    }
    for (_, name, _) in &tables {
        describe_when_active(&router, case, name).await;
    }

    for (reader, name, bounded) in &tables {
        ok(
            &router,
            "PutItem",
            json!({"TableName": name,
                   "Item": {"pk": {"S": "read"}, "sk": {"S": "0"},
                            "payload": {"S": "x".repeat(BULK_PAYLOAD_BYTES)}}}),
        )
        .await;
        let mut served = 0usize;
        let mut refused: Vec<(usize, Value)> = Vec::new();
        for attempt in 0..READS {
            let (status, body, found) = read_one(&router, reader, name).await;
            if status == 200 {
                served += 1;
                assert!(
                    found,
                    "case {case:?} on {name} through {reader}, read {attempt}: a served read \
                     answers the item, got {body}"
                );
            } else {
                refused.push((attempt, body));
            }
        }

        if !bounded {
            assert_eq!(
                (served, refused.len()),
                (READS, 0),
                "case {case:?} on {name} through {reader}: a table with no configured maximum \
                 serves every one of the {READS} reads, got {served} served"
            );
            continue;
        }
        assert!(
            served > 0 && !refused.is_empty(),
            "case {case:?} on {name} through {reader}: the maximum in force bounds the read \
             rate, so some of the {READS} reads are served and some refused, got {served} \
             served and {} refused",
            refused.len()
        );
        for (attempt, body) in &refused {
            assert_eq!(
                (
                    error_code(body),
                    message(body),
                    body["ThrottlingReasons"].clone()
                ),
                (
                    "ProvisionedThroughputExceededException".to_string(),
                    CURRENT_CAPACITY_EXCEEDED.to_string(),
                    json!([{"reason": "TableReadMaxOnDemandThroughputExceeded",
                            "resource": arn_of(name)}])
                ),
                "case {case:?} on {name} through {reader}, read {attempt}: a read past the \
                 configured maximum is refused naming that maximum and the table it bound \
                 on, got {body}"
            );
        }
    }
}

// ===========================================================================
// 4. A PROVISIONED table's per-partition-key pacing is unchanged
// ===========================================================================

#[tokio::test]
async fn a_provisioned_table_still_paces_one_partition_key_where_on_demand_absorbs_it() {
    let router = crate::emulator::emulator();
    let case = "the same bulk load on a provisioned table and on an on-demand one";
    // Provisioned far above what the load offers, so what paces it is the per-partition-key
    // ceiling beneath the table's own capacity and not that capacity.
    ok(
        &router,
        "CreateTable",
        create_of(
            "ProvisionedPaced",
            json!({"BillingMode": "PROVISIONED",
                   "ProvisionedThroughput": {"ReadCapacityUnits": 2_000,
                                             "WriteCapacityUnits": 4_000}}),
        ),
    )
    .await;
    ok(
        &router,
        "CreateTable",
        create_of("OnDemandUnpaced", json!({"BillingMode": "PAY_PER_REQUEST"})),
    )
    .await;
    for name in ["ProvisionedPaced", "OnDemandUnpaced"] {
        describe_when_active(&router, case, name).await;
    }

    // The recorded load: 45 ~50 KB writes at ONE partition key, over two calls.
    let requested: Vec<Key> = (0..45)
        .map(|slot| ("hot".to_string(), format!("{slot:03}")))
        .collect();
    let mut handed_back: Vec<(&str, usize)> = Vec::new();
    for name in ["ProvisionedPaced", "OnDemandUnpaced"] {
        let mut reported = 0usize;
        for chunk in requested.chunks(MAX_BATCH_REQUESTS) {
            let requests: Vec<Value> = chunk
                .iter()
                .map(|key| put_of(key, BULK_PAYLOAD_BYTES))
                .collect();
            let (status, body) = batch_write(&router, name, requests).await;
            assert_eq!(
                status, 200,
                "case {case:?} on {name}: a batch whose residue a retry can drain is served, \
                 got {status} with {body}"
            );
            reported += residue_of(&body, name).len();
        }
        handed_back.push((name, reported));
    }

    let paced = handed_back
        .iter()
        .find(|(name, _)| *name == "ProvisionedPaced")
        .map_or(0, |(_, reported)| *reported);
    let on_demand = handed_back
        .iter()
        .find(|(name, _)| *name == "OnDemandUnpaced")
        .map_or(0, |(_, reported)| *reported);
    assert!(
        (1..requested.len()).contains(&paced) && on_demand == 0,
        "case {case:?}: the per-partition-key share of a provisioned table's capacity paces \
         the load, while the documented burst credit behind an on-demand table's partition \
         absorbs it whole, got {handed_back:?} of {} requests",
        requested.len()
    );

    // The pacing a provisioned table applies is the per-partition-key one, which its
    // single-item path names on a write to that same key.
    let (status, refused) = call(
        &router,
        "PutItem",
        json!({"TableName": "ProvisionedPaced",
               "Item": {"pk": {"S": "hot"}, "sk": {"S": "probe"},
                        "payload": {"S": "x".repeat(BULK_PAYLOAD_BYTES)}}}),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused), refused["ThrottlingReasons"].clone()),
        (
            400,
            "ProvisionedThroughputExceededException".to_string(),
            json!([{"reason": "TableWriteKeyRangeThroughputExceeded",
                    "resource": arn_of("ProvisionedPaced")}])
        ),
        "case {case:?}: the provisioned table names the per-partition-key ceiling it paced \
         on, got {status} with {refused}"
    );
}
