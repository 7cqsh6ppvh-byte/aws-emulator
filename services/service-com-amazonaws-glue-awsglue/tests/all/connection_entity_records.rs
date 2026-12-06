// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PREVIEW DATA read of one entity behind a Glue connection
//! (`GetEntityRecords`): the records the data source holds for one of its objects, what the
//! request asks of them, and how a request naming no connection, no entity, no position or no
//! filter is refused.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, on the router the
//! entity listing's suite stands up ([`crate::connection_entity_listing`]) — Glue beside Amazon
//! DynamoDB on ONE engine, because the entities of a connection of that type ARE the tables
//! that service holds: what a suite here writes with DynamoDB's own `PutItem` is the data the
//! read under test must report.
//!
//! The rules under test, each a table whose rows differ along what the rule generalises over
//! (the values the objects hold, their types, how many records there are, the segment asked
//! for, the fields selected, the comparison made, the order asked for):
//!
//! 1. The records of an entity are the OBJECTS its source holds, each reported as the JSON
//!    document its own attributes make — one member per attribute, rendered by what that
//!    attribute holds — and the read follows the source, so an object written there appears in
//!    the next read.
//! 2. One answer is one SEGMENT, bounded by the `Limit` the request states, and its `NextToken`
//!    resumes exactly where that segment stopped: walking the segments reports every record of
//!    the entity once. A token this store did not mint for THIS entity's records names no
//!    position at all.
//! 3. A `ConnectionName` the addressed Data Catalog holds no connection under is the connection
//!    read's own miss, an `EntityName` the source holds no object under is the entity miss, and
//!    a request carrying no value for the connection at all is served from the native Data
//!    Catalog instead ([`crate::catalog_entity_records`]), so it earns that read's refusals and
//!    not a refusal for the member.
//! 4. A connection whose source is outside this emulator has no connector here, so the read
//!    reports a federation failure rather than an empty segment.
//! 5. `SelectedFields` projects each record to the fields the request asked for, and nothing
//!    else.
//! 6. `FilterPredicate` selects the records the comparison it states holds for, in the class the
//!    record's own value is of; a value that is no filter is refused.
//! 7. `OrderBy` orders the records of the answer by the field it names, in the direction it
//!    states — including by a field the answer does not report; a value that is no ordering is
//!    refused.
//!
//! The expected sentences are written out here as literals rather than read from the service's
//! own constants, so this suite pins them instead of restating them.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use aws_sdk_dynamodb::types::{
    AttributeDefinition, AttributeValue, BillingMode, KeySchemaElement, KeyType,
    ScalarAttributeType,
};
use serde_json::{json, Value};

use crate::connection_entity_listing::{
    dynamodb, emulator_with_dynamodb, given_connection, DYNAMODB,
};
use crate::wire::{call, constraint_message, error_code, error_message, ok, ACCOUNT_ID};

/// How many segments a walk over an entity's records takes before this suite gives up: far
/// more than any case here needs, so a walk that would not end fails the test instead of
/// running on.
const SEGMENT_CEILING: usize = 32;

/// How long a poll here waits for a condition the source's own clock owes — a table it was
/// asked to create becoming one it serves items for — before the test fails. GENEROUS: far
/// longer than the span that create is compressed into, so the wait is decided by the condition
/// and never by how fast the host runs.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How often such a poll looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The status a DynamoDB table its own description reports when the store serves reads and
/// writes of its items (`TableDescription$TableStatus`).
const TABLE_ACTIVE: &str = "ACTIVE";

/// Create the DynamoDB table `name`, keyed by the one text attribute the items below carry,
/// and wait until the store serves writes of its items.
///
/// The wait is on the CONDITION the create owes — the table reaching the status its own
/// description reports it under — looked for again until it holds or a generous deadline
/// passes, because the items a case stages have to be written before the read under test is
/// made.
async fn given_table(client: &aws_sdk_dynamodb::Client, name: &str) {
    client
        .create_table()
        .table_name(name)
        .billing_mode(BillingMode::PayPerRequest)
        .key_schema(
            KeySchemaElement::builder()
                .attribute_name("id")
                .key_type(KeyType::Hash)
                .build()
                .expect("the key schema element is complete"),
        )
        .attribute_definitions(
            AttributeDefinition::builder()
                .attribute_name("id")
                .attribute_type(ScalarAttributeType::S)
                .build()
                .expect("the attribute definition is complete"),
        )
        .send()
        .await
        .unwrap_or_else(|error| panic!("the table {name} must be created, got {error:?}"));

    let deadline = SystemTime::now() + CONDITION_DEADLINE;
    loop {
        let described = client
            .describe_table()
            .table_name(name)
            .send()
            .await
            .unwrap_or_else(|error| panic!("the table {name} must be described, got {error:?}"));
        let status = described
            .table()
            .and_then(|table| table.table_status())
            .map(|status| status.as_str().to_string())
            .unwrap_or_default();
        if status == TABLE_ACTIVE {
            return;
        }
        assert!(
            SystemTime::now() < deadline,
            "the table {name} must reach {TABLE_ACTIVE}, last reported {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Write one item into `table`.
async fn given_item(
    client: &aws_sdk_dynamodb::Client,
    table: &str,
    item: HashMap<String, AttributeValue>,
) {
    client
        .put_item()
        .table_name(table)
        .set_item(Some(item))
        .send()
        .await
        .unwrap_or_else(|error| panic!("the item must be written to {table}, got {error:?}"));
}

/// An item carrying its key and the attributes `attributes` names.
fn item(id: &str, attributes: Vec<(&str, AttributeValue)>) -> HashMap<String, AttributeValue> {
    let mut written: HashMap<String, AttributeValue> =
        [("id".to_string(), AttributeValue::S(id.to_string()))]
            .into_iter()
            .collect();
    for (name, value) in attributes {
        written.insert(name.to_string(), value);
    }
    written
}

/// A numeric attribute value, as the store carries one.
fn number(digits: &str) -> AttributeValue {
    AttributeValue::N(digits.to_string())
}

/// The records of an answer, in the order the service reported them.
fn records_of(body: &Value) -> Vec<Value> {
    body.get("Records")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the answer must report a Records list, got {body}"))
        .clone()
}

/// The `id` member of every record of an answer, in the order the service reported them.
fn ids_of(body: &Value) -> Vec<String> {
    records_of(body)
        .iter()
        .map(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every record of these cases carries an id, got {record}"))
                .to_string()
        })
        .collect()
}

/// The same, sorted — for a rule the source's own order is not part of.
fn sorted_ids_of(body: &Value) -> Vec<String> {
    let mut ids = ids_of(body);
    ids.sort();
    ids
}

/// Read every segment of one entity's records, following the `NextToken` of each, and answer
/// the ids reported across them in the order they were reported.
///
/// Asserts along the way that no segment carries more records than the `Limit` asked for.
async fn walk_records(
    router: &smithy_server_runtime::MultiServiceRouter,
    entity: &str,
    limit: usize,
) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for segment in 1..=SEGMENT_CEILING {
        let mut request = json!({
            "ConnectionName": "store",
            "EntityName": entity,
            "Limit": limit,
        });
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let answered = ok(router, "GetEntityRecords", &request).await;
        let ids = ids_of(&answered);
        assert!(
            ids.len() <= limit,
            "case limit {limit}: segment {segment} must carry at most {limit} records, got \
             {answered}"
        );
        reported.extend(ids);
        match answered.get("NextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => return reported,
        }
    }
    panic!("case limit {limit}: the walk over the records must end inside {SEGMENT_CEILING} segments")
}

/// Rule 1: the records of an entity are the objects its source holds, each the JSON document
/// its own attributes make — and the read follows the source.
///
/// The rows are the kinds of value an attribute of this source holds: text, a whole number, a
/// negative one, one that is not whole, a boolean, the store's own null, bytes, a set, a list
/// and a nested object — beside an object carrying nothing but its key, which a schemaless
/// source holds beside one carrying every attribute.
#[tokio::test]
async fn the_records_of_an_entity_are_the_objects_its_source_holds() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    given_item(
        &client,
        "orders",
        item(
            "a-1",
            vec![
                ("city", AttributeValue::S("Rome".to_string())),
                ("total", number("120")),
                ("owed", number("-7")),
                ("rate", number("1.5")),
                ("open", AttributeValue::Bool(true)),
                ("note", AttributeValue::Null(true)),
                (
                    "payload",
                    AttributeValue::B(aws_smithy_types::Blob::new(vec![1_u8, 2, 3])),
                ),
                ("tags", AttributeValue::Ss(vec!["priority".to_string()])),
                (
                    "history",
                    AttributeValue::L(vec![number("1"), number("2")]),
                ),
                (
                    "address",
                    AttributeValue::M(
                        [("city".to_string(), AttributeValue::S("Rome".to_string()))]
                            .into_iter()
                            .collect(),
                    ),
                ),
            ],
        ),
    )
    .await;
    given_item(&client, "orders", item("a-2", vec![])).await;
    given_connection(&router, "store", DYNAMODB).await;

    let answered = ok(
        &router,
        "GetEntityRecords",
        &json!({ "ConnectionName": "store", "EntityName": "orders", "Limit": 10 }),
    )
    .await;
    let mut reported = records_of(&answered);
    reported.sort_by_key(|record| {
        record
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    });
    assert_eq!(
        reported,
        vec![
            json!({
                "id": "a-1",
                "city": "Rome",
                "total": 120,
                "owed": -7,
                "rate": 1.5,
                "open": true,
                "note": null,
                "payload": "AQID",
                "tags": ["priority"],
                "history": [1, 2],
                "address": { "city": "Rome" },
            }),
            json!({ "id": "a-2" }),
        ],
        "the records must be the objects the source holds, got {answered}"
    );
    assert!(
        answered.get("NextToken").is_none(),
        "a segment that reached the end of the source carries no NextToken, got {answered}"
    );

    // The read FOLLOWS the source: an object written there is reported by the next read.
    given_item(
        &client,
        "orders",
        item("a-3", vec![("city", AttributeValue::S("Oslo".to_string()))]),
    )
    .await;
    let after_write = ok(
        &router,
        "GetEntityRecords",
        &json!({ "ConnectionName": "store", "EntityName": "orders", "Limit": 10 }),
    )
    .await;
    assert_eq!(
        sorted_ids_of(&after_write),
        vec![
            "a-1".to_string(),
            "a-2".to_string(),
            "a-3".to_string()
        ],
        "an object written at the source must be reported, got {after_write}"
    );
}

/// Rule 2: one answer is one SEGMENT bounded by `Limit`, and its `NextToken` resumes where that
/// segment stopped — so walking the segments reports every record of the entity exactly once.
///
/// The rows differ along the `Limit` asked for: one record at a time, a segment that divides
/// the records, one that does not, exactly as many as the source holds, and more.
#[tokio::test]
async fn a_limit_bounds_the_segment_and_its_token_resumes_where_it_stopped() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    let held: Vec<String> = (1..=5).map(|index| format!("a-{index}")).collect();
    for id in &held {
        given_item(&client, "orders", item(id, vec![])).await;
    }
    given_connection(&router, "store", DYNAMODB).await;

    for limit in [1_usize, 2, 3, 5, 7] {
        let mut reported = walk_records(&router, "orders", limit).await;
        reported.sort();
        assert_eq!(
            reported, held,
            "case limit {limit}: the segments together must report every record once"
        );
    }

    // A value this store did not mint for THIS entity's records names no position: a token
    // minted for another entity, one a caller assembled, and one minted for the listing of the
    // same connection are each refused rather than resolved against a position.
    given_table(&client, "shipments").await;
    given_item(&client, "shipments", item("s-1", vec![])).await;
    given_item(&client, "shipments", item("s-2", vec![])).await;
    let other_entity = ok(
        &router,
        "GetEntityRecords",
        &json!({ "ConnectionName": "store", "EntityName": "shipments", "Limit": 1 }),
    )
    .await;
    let other_token = other_entity
        .get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the first segment of two records carries a token, got {other_entity}"))
        .to_string();
    let listing = ok(
        &router,
        "ListEntities",
        &json!({ "ConnectionName": "store" }),
    )
    .await;
    let mut forged = vec![
        ("a token minted for another entity", other_token),
        ("a position a caller spelled", "a-2".to_string()),
        (
            "a value this store minted nothing for",
            "AAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        ),
    ];
    if let Some(token) = listing.get("NextToken").and_then(Value::as_str) {
        forged.push(("a token minted for the entity listing", token.to_string()));
    }
    for (case, token) in forged {
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 2,
                "NextToken": token,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            "Invalid pagination token.",
            "case {case}: expected the token refusal, got {refused}"
        );
    }
}

/// Rules 3 and 4: what the read is refused for — a connection the catalog holds none of, an
/// entity the source holds no object under, a request naming no connection, and a connection
/// whose source is outside this emulator.
///
/// The rows span how a name can miss (a name nothing created, one in another casing, one close
/// to a name the source holds) and the connectivity kinds whose sources are external.
#[tokio::test]
async fn a_preview_read_that_names_no_source_no_connection_or_no_entity_is_refused() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    given_item(&client, "orders", item("a-1", vec![])).await;
    given_connection(&router, "store", DYNAMODB).await;

    for (case, connection) in [
        ("a name nothing created", "never-created"),
        ("the stored connection in another casing", "STORE"),
        ("a name close to the stored one", "store-2"),
    ] {
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({ "ConnectionName": connection, "EntityName": "orders", "Limit": 5 }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("EntityNotFoundException"),
            "case {case}: expected EntityNotFoundException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            format!("Connection with name {connection} in account {ACCOUNT_ID} is not found"),
            "case {case}: expected the connection miss, got {refused}"
        );
    }

    for (case, entity) in [
        ("a name nothing created", "never-created"),
        ("an object of the source in another casing", "ORDERS"),
        ("a name close to one the source holds", "orders.items"),
    ] {
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({ "ConnectionName": "store", "EntityName": entity, "Limit": 5 }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("EntityNotFoundException"),
            "case {case}: expected EntityNotFoundException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            format!("Entity {entity} not found."),
            "case {case}: expected the entity miss, got {refused}"
        );
    }

    // A request that names no connection is NOT refused for the member: it names no source
    // outside the catalog, which is what asks the native Data Catalog itself
    // (`crate::catalog_entity_records` is that read's own suite), so what it earns here is that
    // read's refusal of a name that is no qualified table of the catalog — never the front-end
    // layer's report over the connection's own member.
    let (status, refused) = call(
        &router,
        "GetEntityRecords",
        &json!({ "EntityName": "orders", "Limit": 5 }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a request naming no connection asks the catalog, got {refused}"
    );
    assert!(
        error_code(&refused).ends_with("InvalidInputException"),
        "expected the catalog read's own refusal, got {} in {refused}",
        error_code(&refused)
    );
    assert_eq!(
        error_message(&refused),
        "Invalid entityName, please provide \"DatabaseName\".\"TableName\" as entityName.",
        "expected the sentence that states the qualified form, got {refused}"
    );
    assert_ne!(
        constraint_message(&refused),
        "1 validation error detected: Value null at 'name' failed to satisfy constraint: \
         Member must not be null",
        "the connection is not a member this read requires, got {refused}"
    );

    // A connection whose source is outside this emulator has no connector here, so the read
    // reports that federation failure rather than an empty segment.
    for connection_type in ["SALESFORCE", "MYSQL", "JDBC", "KAFKA", "BIGQUERY"] {
        let name = format!("conn-{connection_type}");
        given_connection(&router, &name, connection_type).await;
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({ "ConnectionName": name, "EntityName": "orders", "Limit": 5 }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {connection_type}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("FederationSourceException"),
            "case {connection_type}: expected FederationSourceException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            format!("Unable to connect to the {connection_type} data source."),
            "case {connection_type}: expected the unreached-source report, got {refused}"
        );
        assert_eq!(
            refused
                .get("FederationSourceErrorCode")
                .and_then(Value::as_str),
            Some("OperationNotSupportedException"),
            "case {connection_type}: the federation failure states that there is no such read \
             to make, got {refused}"
        );
    }

    // And the connection and entity that ARE there are still served, so the refusals above are
    // misses and not a broken lookup.
    let served = ok(
        &router,
        "GetEntityRecords",
        &json!({ "ConnectionName": "store", "EntityName": "orders", "Limit": 5 }),
    )
    .await;
    assert_eq!(
        ids_of(&served),
        vec!["a-1".to_string()],
        "the object the source holds must still be read, got {served}"
    );
}

/// Rule 5: `SelectedFields` projects each record to the fields the request asked for.
///
/// The rows differ along how many fields are selected, whether a selected field is one the
/// record carries, and whether the record carries fields the request did not select.
#[tokio::test]
async fn selected_fields_project_the_records_to_the_fields_asked_for() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    given_item(
        &client,
        "orders",
        item(
            "a-1",
            vec![
                ("city", AttributeValue::S("Rome".to_string())),
                ("total", number("120")),
            ],
        ),
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    for (case, selected, expected) in [
        ("one field", vec!["id"], json!({ "id": "a-1" })),
        (
            "two fields",
            vec!["total", "id"],
            json!({ "id": "a-1", "total": 120 }),
        ),
        (
            "a field the record carries no value for",
            vec!["id", "never-written"],
            json!({ "id": "a-1" }),
        ),
    ] {
        let answered = ok(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 5,
                "SelectedFields": selected,
            }),
        )
        .await;
        assert_eq!(
            records_of(&answered),
            vec![expected],
            "case {case}: the record must carry exactly the fields selected, got {answered}"
        );
    }

    // A request that selects nothing reports every field the record carries.
    let whole = ok(
        &router,
        "GetEntityRecords",
        &json!({ "ConnectionName": "store", "EntityName": "orders", "Limit": 5 }),
    )
    .await;
    assert_eq!(
        records_of(&whole),
        vec![json!({ "id": "a-1", "city": "Rome", "total": 120 })],
        "a read that selects nothing must report every field, got {whole}"
    );
}

/// Rule 6: `FilterPredicate` selects the records the comparison it states holds for, in the
/// class the record's own value is of.
///
/// The rows span the comparisons a connector publishes for a field (equality either way, the
/// four orderings, a range, a membership, a substring test), the classes a record's value is of
/// (text, number, truth, null), and the connectives a predicate is built from.
#[tokio::test]
async fn a_filter_predicate_selects_the_records_it_states() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    given_item(
        &client,
        "orders",
        item(
            "a-1",
            vec![
                ("city", AttributeValue::S("Rome".to_string())),
                ("total", number("120")),
                ("open", AttributeValue::Bool(true)),
            ],
        ),
    )
    .await;
    given_item(
        &client,
        "orders",
        item(
            "a-2",
            vec![
                ("city", AttributeValue::S("Rotterdam".to_string())),
                ("total", number("40")),
                ("open", AttributeValue::Bool(false)),
            ],
        ),
    )
    .await;
    given_item(
        &client,
        "orders",
        item(
            "a-3",
            vec![
                ("city", AttributeValue::S("Oslo".to_string())),
                ("total", number("900")),
                ("note", AttributeValue::S("late".to_string())),
            ],
        ),
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    for (predicate, expected) in [
        ("city = 'Rome'", vec!["a-1"]),
        ("'Rome' = city", vec!["a-1"]),
        ("city <> 'Rome'", vec!["a-2", "a-3"]),
        ("city LIKE 'Ro%'", vec!["a-1", "a-2"]),
        ("total > 100", vec!["a-1", "a-3"]),
        ("total >= 120", vec!["a-1", "a-3"]),
        ("total < 120", vec!["a-2"]),
        ("total <= 40", vec!["a-2"]),
        ("total BETWEEN 100 AND 200", vec!["a-1"]),
        ("total IN (40, 900)", vec!["a-2", "a-3"]),
        ("open = TRUE", vec!["a-1"]),
        ("note IS NOT NULL", vec!["a-3"]),
        ("open IS NULL", vec!["a-3"]),
        ("city = 'Rome' AND total > 100", vec!["a-1"]),
        ("city = 'Oslo' OR total < 100", vec!["a-2", "a-3"]),
        ("NOT city LIKE 'Ro%'", vec!["a-3"]),
        // A literal of another class than the record's value compares with nothing.
        ("total = '120'", vec![]),
        ("city = 120", vec![]),
    ] {
        let answered = ok(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 10,
                "FilterPredicate": predicate,
            }),
        )
        .await;
        assert_eq!(
            sorted_ids_of(&answered),
            expected
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<String>>(),
            "case {predicate}: expected the records the predicate selects, got {answered}"
        );
    }

    for (case, predicate) in [
        ("text that is no expression", "this is not a filter"),
        ("an expression with text past it", "total > 100 extra"),
        ("an operator a filter is not made of", "total + 1"),
        ("a comparison against nothing", "total >"),
    ] {
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 10,
                "FilterPredicate": predicate,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            "FilterPredicate is not a filter over the fields of the entity; a filter predicate \
             is a SQL WHERE-clause expression comparing a field against a literal.",
            "case {case}: expected the filter refusal, got {refused}"
        );
    }
}

/// Rule 7: `OrderBy` orders the records of the answer by the field it names, in the direction
/// it states.
///
/// The rows differ along the direction asked for, how it is spelled, the class the ordered
/// field holds, and whether the ordered field is one the answer reports at all.
#[tokio::test]
async fn an_order_by_orders_the_records_of_the_answer() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table(&client, "orders").await;
    for (id, city, total) in [
        ("a-1", "Rome", "120"),
        ("a-2", "Rotterdam", "40"),
        ("a-3", "Oslo", "900"),
    ] {
        given_item(
            &client,
            "orders",
            item(
                id,
                vec![
                    ("city", AttributeValue::S(city.to_string())),
                    ("total", number(total)),
                ],
            ),
        )
        .await;
    }
    given_connection(&router, "store", DYNAMODB).await;

    for (case, order_by, expected) in [
        ("a number ascending", "total", vec!["a-2", "a-1", "a-3"]),
        (
            "a number ascending, stated",
            "total ASC",
            vec!["a-2", "a-1", "a-3"],
        ),
        ("a number descending", "total DESC", vec!["a-3", "a-1", "a-2"]),
        (
            "a direction in lower case",
            "total desc",
            vec!["a-3", "a-1", "a-2"],
        ),
        ("text ascending", "city", vec!["a-3", "a-1", "a-2"]),
        ("a quoted field", "\"total\" DESC", vec!["a-3", "a-1", "a-2"]),
    ] {
        let answered = ok(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 10,
                "OrderBy": order_by,
            }),
        )
        .await;
        assert_eq!(
            ids_of(&answered),
            expected
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<String>>(),
            "case {case}: expected the records ordered by {order_by}, got {answered}"
        );
    }

    // A record can be ordered by a field the answer does not report, as a select can be
    // ordered by a column it does not select.
    let projected = ok(
        &router,
        "GetEntityRecords",
        &json!({
            "ConnectionName": "store",
            "EntityName": "orders",
            "Limit": 10,
            "OrderBy": "total DESC",
            "SelectedFields": ["id"],
        }),
    )
    .await;
    assert_eq!(
        records_of(&projected),
        vec![
            json!({ "id": "a-3" }),
            json!({ "id": "a-1" }),
            json!({ "id": "a-2" }),
        ],
        "the answer must be ordered by a field it does not report, got {projected}"
    );

    for (case, order_by) in [
        ("a key that names no field", "1 + 1"),
        ("a key carrying more than a direction", "total DESC NULLS LAST"),
        ("a key naming nothing", "total,"),
    ] {
        let (status, refused) = call(
            &router,
            "GetEntityRecords",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "Limit": 10,
                "OrderBy": order_by,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: expected 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {case}: expected InvalidInputException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            "OrderBy is not an ordering of the preview data; an ordering names the fields to \
             order the records by, separated by commas, each optionally followed by ASC or \
             DESC.",
            "case {case}: expected the ordering refusal, got {refused}"
        );
    }
}
