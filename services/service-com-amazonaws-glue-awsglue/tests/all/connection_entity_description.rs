// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DATA MODEL read of one entity behind a Glue connection
//! (`DescribeEntity`): the fields the data source publishes for one of its objects, and how a
//! request naming no such connection, no such entity or no such position is refused.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, on the router the
//! entity listing's suite stands up ([`crate::connection_entity_listing`]) — Glue beside
//! Amazon DynamoDB on ONE engine, because the entities of a connection of that type ARE the
//! tables that service holds: what a suite here stages with DynamoDB's own `CreateTable` is
//! the data model the read under test must report.
//!
//! The rules under test, each a table whose rows differ along what the rule generalises over
//! (the attributes the source declares, their types, the key roles they play, how many there
//! are, the connection's type, the position asked for):
//!
//! 1. The fields of an entity are the attributes its SOURCE declares for that object, read
//!    through the source's own description of it: each is reported under the name the source
//!    declares it by, typed by the attribute's own type, and carrying the part that attribute
//!    plays in reaching an item — whether it addresses one, whether a read can be partitioned
//!    or ordered by it, and which filters may be applied to it.
//! 2. The read FOLLOWS the source: an object created there becomes describable, and one
//!    deleted there is a miss.
//! 3. A `ConnectionName` the addressed Data Catalog holds no connection under is the
//!    connection read's own miss, and an `EntityName` the source holds no object under is the
//!    entity miss.
//! 4. A connection whose source is outside this emulator has no connector here, so the read
//!    reports a federation failure rather than an empty data model.
//! 5. One answer is one SEGMENT of the data model, and its `NextToken` resumes exactly where
//!    the segment stopped — a token this store did not mint for THIS entity's description
//!    naming no position at all.
//! 6. `DataStoreApiVersion` names a version of the API a SaaS connector calls, and no source
//!    served here is reached through a SaaS API, so the member selects between nothing.
//!
//! The expected sentences and member values are written out here as literals rather than read
//! from the service's own constants, so this suite pins them instead of restating them.

use std::time::{Duration, SystemTime};

use aws_sdk_dynamodb::types::{
    AttributeDefinition, BillingMode, GlobalSecondaryIndex, KeySchemaElement, KeyType,
    LocalSecondaryIndex, Projection, ProjectionType, ScalarAttributeType,
};
use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::FIELDS_PER_PAGE;

use crate::connection_entity_listing::{dynamodb, emulator_with_dynamodb, given_connection, DYNAMODB};
use crate::wire::{call, error_code, error_message, ok, ACCOUNT_ID};

/// The comparisons every field of a source served here reports as filterable by, in the order
/// the answer carries them.
///
/// Source: the modelled `FieldFilterOperator` enum
/// (`smithy_query(query="shape",shape="FieldFilterOperator")`), of which these are the
/// comparisons an attribute of the source under test admits.
const COMPARISON_OPERATORS: &[&str] = &[
    "EQUAL_TO",
    "NOT_EQUAL_TO",
    "LESS_THAN",
    "LESS_THAN_OR_EQUAL_TO",
    "GREATER_THAN",
    "GREATER_THAN_OR_EQUAL_TO",
    "BETWEEN",
];

/// The modelled filter operator a SUBSTRING test is, which a text attribute carries.
const SUBSTRING_OPERATOR: &str = "CONTAINS";

/// The modelled filter operator an ORDERED read is, which an attribute a key schema sorts by
/// carries.
const ORDERING_OPERATOR: &str = "ORDER_BY";

/// How long a poll here waits for a condition the source's own clock owes — the removal of a
/// deleted object becoming due — before the test fails. GENEROUS: far longer than the span
/// that removal is compressed into, so the wait is decided by the condition and never by how
/// fast the host runs.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How often such a poll looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What this suite expects of ONE field of a described entity.
struct ExpectedField {
    /// The name the source declares the attribute by, which is both the field's identifier
    /// and its label.
    name: &'static str,
    /// The modelled `FieldDataType` the declared attribute type holds.
    field_type: &'static str,
    /// The declared attribute type itself, as the source spells it.
    native: &'static str,
    /// Whether the attribute is part of what addresses one item of the object.
    primary_key: bool,
    /// Whether a read of the object can be partitioned by the attribute.
    partitionable: bool,
    /// Whether a read of the object can be ordered by the attribute.
    sortable: bool,
}

impl ExpectedField {
    /// The filter operators a field with these properties reports.
    fn operators(&self) -> Vec<String> {
        let mut operators: Vec<String> = COMPARISON_OPERATORS
            .iter()
            .map(|operator| (*operator).to_string())
            .collect();
        if self.native == "S" {
            operators.push(SUBSTRING_OPERATOR.to_string());
        }
        if self.sortable {
            operators.push(ORDERING_OPERATOR.to_string());
        }
        operators
    }
}

/// One attribute declaration for [`given_table_with`].
fn attribute(name: &str, kind: ScalarAttributeType) -> (String, ScalarAttributeType) {
    (name.to_string(), kind)
}

/// One key schema element for [`given_table_with`].
fn key(name: &str, kind: KeyType) -> (String, KeyType) {
    (name.to_string(), kind)
}

/// One secondary index for [`given_table_with`].
fn index(name: &str, elements: Vec<(String, KeyType)>) -> (String, Vec<(String, KeyType)>) {
    (name.to_string(), elements)
}

/// The key schema `elements` describe.
fn key_schema(elements: &[(String, KeyType)]) -> Vec<KeySchemaElement> {
    elements
        .iter()
        .map(|(name, kind)| {
            KeySchemaElement::builder()
                .attribute_name(name)
                .key_type(kind.clone())
                .build()
                .expect("the key schema element is complete")
        })
        .collect()
}

/// Create the DynamoDB table `name` declaring `attributes`, keyed by `keys` and carrying the
/// named secondary indexes.
///
/// The create is not waited on: the data model under test is the one the store publishes for
/// the table, which it does whatever status the table is in.
async fn given_table_with(
    client: &aws_sdk_dynamodb::Client,
    name: &str,
    attributes: &[(String, ScalarAttributeType)],
    keys: &[(String, KeyType)],
    global_indexes: &[(String, Vec<(String, KeyType)>)],
    local_indexes: &[(String, Vec<(String, KeyType)>)],
) {
    let mut request = client
        .create_table()
        .table_name(name)
        .billing_mode(BillingMode::PayPerRequest)
        .set_key_schema(Some(key_schema(keys)));
    for (attribute, kind) in attributes {
        request = request.attribute_definitions(
            AttributeDefinition::builder()
                .attribute_name(attribute)
                .attribute_type(kind.clone())
                .build()
                .expect("the attribute definition is complete"),
        );
    }
    for (index, elements) in global_indexes {
        request = request.global_secondary_indexes(
            GlobalSecondaryIndex::builder()
                .index_name(index)
                .set_key_schema(Some(key_schema(elements)))
                .projection(
                    Projection::builder()
                        .projection_type(ProjectionType::All)
                        .build(),
                )
                .build()
                .expect("the global secondary index is complete"),
        );
    }
    for (index, elements) in local_indexes {
        request = request.local_secondary_indexes(
            LocalSecondaryIndex::builder()
                .index_name(index)
                .set_key_schema(Some(key_schema(elements)))
                .projection(
                    Projection::builder()
                        .projection_type(ProjectionType::All)
                        .build(),
                )
                .build()
                .expect("the local secondary index is complete"),
        );
    }
    request
        .send()
        .await
        .unwrap_or_else(|error| panic!("the table {name} must be created, got {error:?}"));
}

/// The fields of an answer, in the order the service reported them.
fn fields_of(body: &Value) -> Vec<Value> {
    body.get("Fields")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the answer must report a Fields list, got {body}"))
        .clone()
}

/// The `FieldName` of every field of an answer, in the order the service reported them.
fn field_names(body: &Value) -> Vec<String> {
    fields_of(body)
        .iter()
        .map(|field| {
            field
                .get("FieldName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every field carries a FieldName, got {field}"))
                .to_string()
        })
        .collect()
}

/// Assert that `got` is the field `expected` describes, property for property.
fn assert_field(case: &str, got: &Value, expected: &ExpectedField) {
    let name = expected.name;
    assert_eq!(
        got.get("FieldName").and_then(Value::as_str),
        Some(name),
        "case {case}: the field is identified by the name its source declares, got {got}"
    );
    assert_eq!(
        got.get("Label").and_then(Value::as_str),
        Some(name),
        "case {case}: the field is labelled with that same name, got {got}"
    );
    assert_eq!(
        got.get("FieldType").and_then(Value::as_str),
        Some(expected.field_type),
        "case {case} field {name}: expected the type the declared attribute holds, got {got}"
    );
    assert_eq!(
        got.get("NativeDataType").and_then(Value::as_str),
        Some(expected.native),
        "case {case} field {name}: expected the source's own type code, got {got}"
    );
    for (member, value) in [
        ("IsPrimaryKey", expected.primary_key),
        ("IsNullable", !expected.primary_key),
        ("IsUpdateable", !expected.primary_key),
        ("IsPartitionable", expected.partitionable),
        ("IsRetrievable", true),
        ("IsFilterable", true),
        ("IsCreateable", true),
        ("IsUpsertable", true),
        ("IsDefaultOnCreate", false),
    ] {
        assert_eq!(
            got.get(member).and_then(Value::as_bool),
            Some(value),
            "case {case} field {name}: expected {member} to be {value}, got {got}"
        );
    }
    let operators: Vec<String> = got
        .get("SupportedFilterOperators")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!("case {case} field {name}: the field must report its filter operators, got {got}")
        })
        .iter()
        .map(|operator| {
            operator
                .as_str()
                .unwrap_or_else(|| panic!("a filter operator is text, got {operator}"))
                .to_string()
        })
        .collect();
    assert_eq!(
        operators,
        expected.operators(),
        "case {case} field {name}: expected the operators this attribute admits, got {got}"
    );
    for member in [
        "Description",
        "SupportedValues",
        "ParentField",
        "CustomProperties",
    ] {
        assert!(
            got.get(member).is_none(),
            "case {case} field {name}: the source publishes no {member} for an attribute, got \
             {got}"
        );
    }
}

/// Rule 1: the fields of an entity are the attributes its source declares for that object,
/// each typed by the attribute's own type and carrying the part it plays in reaching an item.
///
/// The rows differ along the number of attributes declared, the types they are declared with
/// and the key roles they play: the two parts of a composite primary key, the keys of a
/// global secondary index, the sort key of a local one, and an object whose whole data model
/// is one attribute.
#[tokio::test]
async fn the_fields_of_an_entity_are_the_attributes_its_source_declares() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    // An object whose data model spans the declared types and every key role an attribute of
    // this source can play.
    given_table_with(
        &client,
        "orders",
        &[
            attribute("id", ScalarAttributeType::S),
            attribute("placed_at", ScalarAttributeType::N),
            attribute("customer_id", ScalarAttributeType::S),
            attribute("total", ScalarAttributeType::N),
            attribute("payload", ScalarAttributeType::B),
        ],
        &[key("id", KeyType::Hash), key("placed_at", KeyType::Range)],
        &[index(
            "by-customer",
            vec![key("customer_id", KeyType::Hash), key("total", KeyType::Range)],
        )],
        &[index(
            "by-payload",
            vec![key("id", KeyType::Hash), key("payload", KeyType::Range)],
        )],
    )
    .await;
    // The smallest data model this source admits: one attribute, which is the whole key.
    given_table_with(
        &client,
        "sessions",
        &[attribute("session_id", ScalarAttributeType::S)],
        &[key("session_id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    let rows: Vec<(&str, Vec<ExpectedField>)> = vec![
        (
            "orders",
            vec![
                ExpectedField {
                    name: "customer_id",
                    field_type: "STRING",
                    native: "S",
                    primary_key: false,
                    partitionable: true,
                    sortable: false,
                },
                ExpectedField {
                    name: "id",
                    field_type: "STRING",
                    native: "S",
                    primary_key: true,
                    partitionable: true,
                    sortable: false,
                },
                ExpectedField {
                    name: "payload",
                    field_type: "BINARY",
                    native: "B",
                    primary_key: false,
                    partitionable: false,
                    sortable: true,
                },
                ExpectedField {
                    name: "placed_at",
                    field_type: "DECIMAL",
                    native: "N",
                    primary_key: true,
                    partitionable: false,
                    sortable: true,
                },
                ExpectedField {
                    name: "total",
                    field_type: "DECIMAL",
                    native: "N",
                    primary_key: false,
                    partitionable: false,
                    sortable: true,
                },
            ],
        ),
        (
            "sessions",
            vec![ExpectedField {
                name: "session_id",
                field_type: "STRING",
                native: "S",
                primary_key: true,
                partitionable: true,
                sortable: false,
            }],
        ),
    ];

    for (entity, expected) in rows {
        let described = ok(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": "store", "EntityName": entity }),
        )
        .await;
        assert_eq!(
            field_names(&described),
            expected
                .iter()
                .map(|field| field.name.to_string())
                .collect::<Vec<String>>(),
            "case {entity}: the fields must be the attributes the source declares, got \
             {described}"
        );
        for (got, expected) in fields_of(&described).iter().zip(expected.iter()) {
            assert_field(entity, got, expected);
        }
        assert!(
            described.get("NextToken").is_none(),
            "case {entity}: a data model reported whole carries no NextToken, got {described}"
        );
    }
}

/// Rule 2: the read follows the source — an object created there becomes describable, and one
/// deleted there is a miss, so what is reported is read from the source on each call rather
/// than kept here.
#[tokio::test]
async fn the_description_of_an_entity_follows_its_source() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table_with(
        &client,
        "ledger",
        &[attribute("entry_id", ScalarAttributeType::S)],
        &[key("entry_id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    let described = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "ledger" }),
    )
    .await;
    assert_eq!(
        field_names(&described),
        vec!["entry_id".to_string()],
        "the staged object's data model must be reported, got {described}"
    );

    // An object created in the source AFTER the first read is describable on the next one.
    given_table_with(
        &client,
        "invoices",
        &[
            attribute("invoice_id", ScalarAttributeType::S),
            attribute("issued_at", ScalarAttributeType::N),
        ],
        &[
            key("invoice_id", KeyType::Hash),
            key("issued_at", KeyType::Range),
        ],
        &[],
        &[],
    )
    .await;
    let added = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "invoices" }),
    )
    .await;
    assert_eq!(
        field_names(&added),
        vec!["invoice_id".to_string(), "issued_at".to_string()],
        "an object created in the source must be describable, got {added}"
    );

    // And one deleted there is gone, so the read is of the source and not of a copy. The
    // delete is answered before the source's own clock has made the removal due, so the
    // condition is polled for rather than waited out.
    client
        .delete_table()
        .table_name("ledger")
        .send()
        .await
        .expect("the staged object must be deletable");
    let deadline = SystemTime::now() + CONDITION_DEADLINE;
    let refusal = loop {
        let (status, answer) = call(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": "store", "EntityName": "ledger" }),
        )
        .await;
        if status == 400 {
            break answer;
        }
        assert!(
            SystemTime::now() < deadline,
            "an object deleted in the source must stop being describable, last answer \
             {status} with {answer}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert!(
        error_code(&refusal).ends_with("EntityNotFoundException"),
        "expected EntityNotFoundException, got {}",
        error_code(&refusal)
    );
    assert_eq!(
        error_message(&refusal),
        "Entity ledger not found.",
        "expected the entity miss, got {refusal}"
    );
}

/// Rule 3: a `ConnectionName` the addressed Data Catalog holds no connection under earns the
/// connection read's own miss — the account-scoped sentence, with the name as the request
/// spelled it — and an `EntityName` the source holds no object under earns the entity miss.
///
/// The rows differ along how the name misses (nothing created, another casing, created then
/// deleted) and how it is spelled, plus a `CatalogId` this account holds no catalog under,
/// which is resolved before any connection is looked up.
#[tokio::test]
async fn a_connection_or_entity_nothing_holds_is_refused_as_a_missing_entity() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table_with(
        &client,
        "orders",
        &[attribute("id", ScalarAttributeType::S)],
        &[key("id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;
    given_connection(&router, "deleted-store", DYNAMODB).await;
    ok(
        &router,
        "DeleteConnection",
        &json!({ "ConnectionName": "deleted-store" }),
    )
    .await;

    for (case, name) in [
        ("a name nothing created", "never-created".to_string()),
        ("a stored connection in another casing", "STORE".to_string()),
        ("created then deleted", "deleted-store".to_string()),
        ("at the 255 ceiling", "n".repeat(255)),
    ] {
        let (status, refused) = call(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": name, "EntityName": "orders" }),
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
            format!("Connection with name {name} in account {ACCOUNT_ID} is not found"),
            "case {case}: expected the connection miss, got {refused}"
        );
    }

    // The catalog is resolved first, so an id this account holds no catalog under is the
    // catalog's own miss and never the connection's.
    let (status, refused) = call(
        &router,
        "DescribeEntity",
        &json!({
            "ConnectionName": "store",
            "EntityName": "orders",
            "CatalogId": format!("{ACCOUNT_ID}:never-created"),
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a catalog nothing created must be refused, got {refused}"
    );
    assert_eq!(
        error_message(&refused),
        "Catalog not found.",
        "expected the catalog miss, got {refused}"
    );

    // An entity the source holds no object under is the entity's own miss, naming it.
    for (case, entity) in [
        ("a name nothing created", "never-created"),
        ("an object of the source in another casing", "ORDERS"),
        ("a name close to one the source holds", "orders.items"),
    ] {
        let (status, refused) = call(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": "store", "EntityName": entity }),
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

    // And the object that IS staged is still described, so the refusals above are misses and
    // not a broken lookup.
    let described = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "orders" }),
    )
    .await;
    assert_eq!(
        field_names(&described),
        vec!["id".to_string()],
        "the staged object must still be described, got {described}"
    );
}

/// Rule 4: a connection whose data source is outside this emulator has no connector here, so
/// the read reports the federation failure it is rather than an empty data model.
///
/// The rows span the connectivity kinds the modelled `ConnectionType` enum carries whose
/// sources are external: a SaaS source read over its own API, relational engines reached by
/// host, a generic JDBC endpoint, a file transfer endpoint, a record stream and a VPC path
/// that carries no data source at all.
#[tokio::test]
async fn a_connection_whose_source_is_outside_this_emulator_reports_a_federation_failure() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    // An object the source this emulator DOES serve holds, so what the rows below report is
    // about their own sources and not about an empty store.
    given_table_with(
        &client,
        "orders",
        &[attribute("id", ScalarAttributeType::S)],
        &[key("id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;

    for connection_type in [
        "SALESFORCE",
        "MYSQL",
        "POSTGRESQL",
        "JDBC",
        "SFTP",
        "KAFKA",
        "NETWORK",
        "BIGQUERY",
    ] {
        let name = format!("conn-{connection_type}");
        given_connection(&router, &name, connection_type).await;
        let (status, refused) = call(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": name, "EntityName": "orders" }),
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
}

/// Rule 5: one answer is one segment of the entity's data model, and its `NextToken` resumes
/// exactly where that segment stopped — while a token this store did not mint for THIS
/// entity's description names no position.
///
/// The source is staged with an object declaring two attributes more than one segment carries,
/// so the walk takes more than one segment whatever the segment size is.
#[tokio::test]
async fn a_field_segment_resumes_where_the_previous_segment_stopped() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    // One attribute as the object's key, and a pair per secondary index until the data model
    // is wider than one segment.
    let mut attributes = vec![attribute("id", ScalarAttributeType::S)];
    let mut indexes: Vec<(String, Vec<(String, KeyType)>)> = Vec::new();
    let mut expected = vec!["id".to_string()];
    while attributes.len() < FIELDS_PER_PAGE + 2 {
        let ordinal = indexes.len();
        let partition = format!("idx{ordinal:02}_partition");
        let sort = format!("idx{ordinal:02}_sort");
        attributes.push(attribute(&partition, ScalarAttributeType::S));
        attributes.push(attribute(&sort, ScalarAttributeType::N));
        indexes.push(index(
            &format!("by-{ordinal:02}"),
            vec![key(&partition, KeyType::Hash), key(&sort, KeyType::Range)],
        ));
        expected.push(partition);
        expected.push(sort);
    }
    expected.sort();
    given_table_with(
        &client,
        "wide",
        &attributes,
        &[key("id", KeyType::Hash)],
        &indexes,
        &[],
    )
    .await;
    given_table_with(
        &client,
        "narrow",
        &[attribute("id", ScalarAttributeType::S)],
        &[key("id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    let first = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "wide" }),
    )
    .await;
    assert_eq!(
        field_names(&first).len(),
        FIELDS_PER_PAGE,
        "the first segment carries one segment of the data model, got {first}"
    );
    let token = first
        .get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a segment that is not the last carries a NextToken, got {first}"))
        .to_string();

    // A token minted for ONE entity's description names no position in another's, even behind
    // the same connection.
    let (status, refused) = call(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "narrow", "NextToken": token }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a token minted for another entity's description must be refused, got {refused}"
    );
    assert_eq!(
        error_message(&refused),
        "Invalid pagination token.",
        "expected the pagination refusal, got {refused}"
    );

    let second = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "wide", "NextToken": token }),
    )
    .await;
    assert!(
        second.get("NextToken").is_none(),
        "the last segment carries no NextToken, got {second}"
    );

    let mut walked = field_names(&first);
    walked.extend(field_names(&second));
    assert_eq!(
        walked, expected,
        "the segments must walk the data model's fields once each, in the order it is reported \
         in"
    );
}

/// Rule 5's refusal, on its own: a `NextToken` this store did not mint names no position and
/// is refused rather than resolved against a name that happens to sort somewhere.
///
/// The rows differ along the FORM a caller-assembled token takes, each inside the member's own
/// pattern (`NextToken`, `^[-a-zA-Z0-9+=/:_]*$`).
#[tokio::test]
async fn a_continuation_token_this_store_did_not_mint_names_no_field() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table_with(
        &client,
        "orders",
        &[attribute("id", ScalarAttributeType::S)],
        &[key("id", KeyType::Hash)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    for (case, token) in [
        ("a plain field name", "id"),
        ("not the hexadecimal of a token", "zzzz"),
        ("a token-shaped run of zeroes", "00000000000000000000000000000000"),
        ("a base64-looking value", "b3JkZXJzOm5leHQ="),
    ] {
        let (status, refused) = call(
            &router,
            "DescribeEntity",
            &json!({ "ConnectionName": "store", "EntityName": "orders", "NextToken": token }),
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
            "case {case}: expected the pagination refusal, got {refused}"
        );
    }
}

/// Rule 6: `DataStoreApiVersion` names a version of the API a SaaS connector calls, and no
/// source served here is reached through a SaaS API — so the member selects between nothing
/// and the data model reported is the same whatever it carries, rather than being refused for
/// a version nothing publishes.
///
/// The rows span the forms the member admits (`ApiVersion`, length 1..256, pattern
/// `^[a-zA-Z0-9.-]*$`): a dated version, a dotted release number, a single digit and a value
/// at the member's documented ceiling.
#[tokio::test]
async fn a_data_store_api_version_selects_nothing_for_a_source_with_no_saas_api() {
    let router = emulator_with_dynamodb();
    let client = dynamodb(&router);
    given_table_with(
        &client,
        "orders",
        &[
            attribute("id", ScalarAttributeType::S),
            attribute("placed_at", ScalarAttributeType::N),
        ],
        &[key("id", KeyType::Hash), key("placed_at", KeyType::Range)],
        &[],
        &[],
    )
    .await;
    given_connection(&router, "store", DYNAMODB).await;

    let without = ok(
        &router,
        "DescribeEntity",
        &json!({ "ConnectionName": "store", "EntityName": "orders" }),
    )
    .await;
    assert_eq!(
        field_names(&without),
        vec!["id".to_string(), "placed_at".to_string()],
        "the object's declared attributes must be reported, got {without}"
    );

    for (case, version) in [
        ("a dated version", "2012-08-10".to_string()),
        ("another dated version", "2011-12-05".to_string()),
        ("a dotted release number", "1.0".to_string()),
        ("a single digit", "2".to_string()),
        ("at the 256 ceiling", "v".repeat(256)),
    ] {
        let served = ok(
            &router,
            "DescribeEntity",
            &json!({
                "ConnectionName": "store",
                "EntityName": "orders",
                "DataStoreApiVersion": version,
            }),
        )
        .await;
        assert_eq!(
            fields_of(&served),
            fields_of(&without),
            "case {case}: the member selects nothing for this source, got {served}"
        );
    }
}
