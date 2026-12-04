// SPDX-License-Identifier: CC0-1.0

//! What a `BatchWriteItem` asks for is read off its `RequestItems` MAP: the parameter it
//! requires of its own accord, and the TABLE each of its keys resolves to.
//!
//! Two rules are pinned here, each over a table of inputs rather than one request:
//!
//! 1. `BatchWriteItem` requires `RequestItems` ITSELF, so a call that asks for no write at
//!    all — the member absent, or a map carrying no entry — is refused 400
//!    `ValidationException` with that operation's required-parameter sentence, `The
//!    requestItems parameter is required for BatchWriteItem`: the parameter as the request
//!    validator spells it and the operation that requires it, with no counting envelope, no
//!    constraint and nothing of the request echoed. The batched READ's map of the same name
//!    under the same `@length` minimum keeps the validating walk's own clause, naming the
//!    member by its wire spelling, which is the contrast the rows read back side by side.
//! 2. `RequestItems` is keyed by TABLE, and a key takes a table's NAME or its ARN
//!    (`BatchWriteItem$RequestItems` is keyed by `TableArn`, and "You can also provide the
//!    Amazon Resource Name (ARN) of the table in this parameter"), so two keys can resolve
//!    to one table: the request is SERVED, exactly one of the two entries is applied in
//!    full — never a mix of the two — the residue is empty, and the capacity reported is the
//!    applied entry's alone. Both entries still count toward the ceiling of 25 operations
//!    one call may carry ("up to 25 item put or delete operations", the operation's doc), so
//!    a pair summing past it is refused `Too many items requested for the BatchWriteItem
//!    call` with nothing written.
//!
//! The rows vary what each rule generalises over: for the first, the form the absence takes
//! and the operation that reads the member; for the second, which spelling carries which
//! side of the map, how many operations each side carries, the kind of operation they are
//! (puts and a delete), and where the pair sits relative to the 25-operation ceiling. Every
//! call is driven over the wire, and the status a caller must wait for is POLLED.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The sentence `BatchWriteItem` states for the parameter it requires of its own accord.
const REQUEST_ITEMS_REQUIRED: &str = "The requestItems parameter is required for BatchWriteItem";

/// The sentence the batched READ's map of the same name earns for the same absence: the
/// validating walk's own clause, counted in the envelope, naming the member by its wire
/// spelling.
const BATCH_GET_EMPTY_MAP: &str = "1 validation error detected: Value at 'RequestItems' failed \
                                   to satisfy constraint: Member must have length greater than \
                                   or equal to 1";

/// The fixed sentence a batch asking for more operations than one call may carry earns.
const TOO_MANY_ITEMS: &str = "Too many items requested for the BatchWriteItem call";

/// A table with one string partition key, polled until the create has settled, answering
/// the ARN the description reports for it — the second spelling its key accepts.
async fn table_with_arn(router: &smithy_server_runtime::MultiServiceRouter, name: &str) -> String {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let described = describe_when_active(router, name, name).await;
    described["TableArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name}: the description names the table's ARN"))
        .to_string()
}

/// One put of the item keyed `key`.
fn put(key: &str) -> Value {
    json!({"PutRequest": {"Item": {"pk": {"S": key}}}})
}

/// `count` puts, each of a distinct item keyed with `prefix`.
fn puts(prefix: &str, count: usize) -> Vec<Value> {
    (0..count).map(|at| put(&format!("{prefix}-{at:02}"))).collect()
}

/// The keys those puts store, sorted.
fn keys_of(prefix: &str, count: usize) -> Vec<String> {
    let mut keys: Vec<String> = (0..count).map(|at| format!("{prefix}-{at:02}")).collect();
    keys.sort();
    keys
}

/// The keys `table` holds, sorted — read with a consistent walk, so nothing of the write is
/// read out of a stale view.
async fn held(router: &smithy_server_runtime::MultiServiceRouter, table: &str) -> Vec<String> {
    let walked = ok(
        router,
        "Scan",
        json!({"TableName": table, "ConsistentRead": true, "ProjectionExpression": "pk"}),
    )
    .await;
    let mut keys: Vec<String> = walked["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["pk"]["S"].as_str().map(str::to_string))
        .collect();
    keys.sort();
    keys
}

#[tokio::test]
async fn a_batched_write_that_asks_for_no_write_states_its_required_parameter_sentence() {
    let router = emulator();
    table_with_arn(&router, "AskedForNothing").await;

    // Each row: the case, the operation, the request, and the WHOLE message it must earn.
    // The two forms the absence takes are both this one requirement broken, and the batched
    // READ states the walk's clause for the same map — one member name, one declared
    // minimum, two sentences.
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a batched write whose request map carries no entry",
            "BatchWriteItem",
            json!({"RequestItems": {}}),
            REQUEST_ITEMS_REQUIRED,
        ),
        (
            "a batched write carrying no request map at all",
            "BatchWriteItem",
            json!({}),
            REQUEST_ITEMS_REQUIRED,
        ),
        (
            "a batched read whose request map carries no entry",
            "BatchGetItem",
            json!({"RequestItems": {}}),
            BATCH_GET_EMPTY_MAP,
        ),
    ];

    for (case, operation, request, expected) in rows {
        let (status, body) = call(&router, operation, request).await;
        let stated = message(&body);
        assert_eq!(
            (status, error_code(&body).as_str(), stated.as_str()),
            (400, "ValidationException", expected),
            "case {case:?}: expected 400 ValidationException {expected:?}, got {status} with \
             {body}"
        );
    }

    // The other side of the rule: a map that DOES carry a write asks for something, so the
    // requirement is not what such a call breaks.
    let answered = ok(
        &router,
        "BatchWriteItem",
        json!({"RequestItems": {"AskedForNothing": [put("asked")]}}),
    )
    .await;
    assert_eq!(
        answered["UnprocessedItems"],
        json!({}),
        "case a map carrying one write: it lands whole, got {answered}"
    );
}

#[tokio::test]
async fn two_keys_that_resolve_to_one_table_apply_exactly_one_entry() {
    let router = emulator();

    // Each row: the case, the table, how many puts sit under the NAME, how many under the
    // ARN, and the capacity report the call asks for. The pairs differ in which side is the
    // larger, in how many operations each carries, and in whether the pair fills the
    // 25-operation ceiling exactly.
    let rows: Vec<(&str, &str, usize, usize)> = vec![
        ("twelve under the name, thirteen under the ARN", "KeyFormsA", 12, 13),
        ("thirteen under the name, twelve under the ARN", "KeyFormsB", 13, 12),
        ("one under each spelling", "KeyFormsC", 1, 1),
    ];

    for (case, table, named, arned) in rows {
        let arn = table_with_arn(&router, table).await;
        let answered = ok(
            &router,
            "BatchWriteItem",
            json!({
                "RequestItems": {
                    table: puts("name", named),
                    arn.clone(): puts("arn", arned),
                },
                "ReturnConsumedCapacity": "TOTAL",
            }),
        )
        .await;
        assert_eq!(
            answered["UnprocessedItems"],
            json!({}),
            "case {case:?}: the applied entry lands whole, got {answered}"
        );

        // Exactly ONE entry's keys, never a mix: the table holds the name-keyed set or the
        // ARN-keyed set and nothing else.
        let stored = held(&router, table).await;
        let (under_name, under_arn) = (keys_of("name", named), keys_of("arn", arned));
        assert!(
            stored == under_name || stored == under_arn,
            "case {case:?}: expected exactly one entry's keys, {under_name:?} or \
             {under_arn:?}, got {stored:?}"
        );

        // And the capacity reported is that entry's alone: one entry, keyed by the form the
        // applied entry was addressed under, charging its own writes and not the other's.
        let reported = answered["ConsumedCapacity"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: one table was written, so one capacity entry is reported, got \
             {answered}"
        );
        let applied = stored.len();
        assert_eq!(
            (
                reported[0]["TableName"].as_str(),
                reported[0]["CapacityUnits"].as_f64(),
            ),
            (Some(table), Some(applied as f64)),
            "case {case:?}: expected the applied entry's own capacity over {applied} writes, \
             got {answered}"
        );
    }
}

#[tokio::test]
async fn a_delete_under_one_spelling_and_a_put_under_the_other_apply_as_one_entry() {
    let router = emulator();
    let table = "KeyFormsMixedOperations";
    let arn = table_with_arn(&router, table).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": table, "Item": {"pk": {"S": "seeded"}}}),
    )
    .await;

    // The two entries ask for opposite things about the table: one takes the seeded item
    // away, the other adds one. Exactly one of them is applied, so the table holds either
    // the put's key alone (the delete applied too) or the seeded key beside it — never the
    // result of both.
    let answered = ok(
        &router,
        "BatchWriteItem",
        json!({
            "RequestItems": {
                table: [{"DeleteRequest": {"Key": {"pk": {"S": "seeded"}}}}],
                arn.clone(): [put("added")],
            },
        }),
    )
    .await;
    assert_eq!(
        answered["UnprocessedItems"],
        json!({}),
        "case a delete beside a put: the applied entry lands whole, got {answered}"
    );
    let stored = held(&router, table).await;
    let deleted: Vec<String> = Vec::new();
    let added = vec!["added".to_string(), "seeded".to_string()];
    assert!(
        stored == deleted || stored == added,
        "case a delete beside a put: expected one entry's effect, {deleted:?} or {added:?}, \
         got {stored:?}"
    );
}

#[tokio::test]
async fn the_twenty_five_operation_ceiling_counts_every_entry_of_the_map() {
    let router = emulator();

    // Each row: the case, the table, the puts under each spelling, and whether the pair is
    // inside the ceiling. The sum is what the ceiling is on, so a pair spread over the two
    // spellings of ONE table is counted exactly as a pair over two different tables is.
    let rows: Vec<(&str, &str, usize, usize, bool)> = vec![
        ("the ceiling filled exactly", "CeilingAtTwentyFive", 12, 13, true),
        ("one operation past the ceiling", "CeilingPastByOne", 13, 13, false),
        ("the whole ceiling under one spelling, one past it", "CeilingPastByAll", 25, 1, false),
    ];

    for (case, table, named, arned, served) in rows {
        let arn = table_with_arn(&router, table).await;
        let (status, body) = call(
            &router,
            "BatchWriteItem",
            json!({"RequestItems": {
                table: puts("name", named),
                arn.clone(): puts("arn", arned),
            }}),
        )
        .await;
        if served {
            assert_eq!(
                (status, body["UnprocessedItems"].clone()),
                (200, json!({})),
                "case {case:?}: a call inside the ceiling is served whole, got {status} with \
                 {body}"
            );
            let stored = held(&router, table).await;
            assert!(
                stored == keys_of("name", named) || stored == keys_of("arn", arned),
                "case {case:?}: exactly one entry's keys are held, got {stored:?}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", TOO_MANY_ITEMS),
            "case {case:?}: expected the ceiling's own sentence, got {status} with {body}"
        );
        let stored = held(&router, table).await;
        assert!(
            stored.is_empty(),
            "case {case:?}: a refused batch writes nothing, got {stored:?}"
        );
    }
}
