// SPDX-License-Identifier: CC0-1.0

//! A metadata record's `properties` are the COLUMNS of its dataset, so a put is judged
//! against the schema the control plane holds for that dataset.
//!
//! RULE: `PutItems` / `PutUsers` / `PutActions` validate every record's `properties`
//! against the dataset's schema before storing any of the batch — a column whose declared
//! type admits no `null` and which the record leaves unset is refused
//! `Schema validation failed with <column>: missing required attribute`, and a value whose
//! JSON type the column's declared Avro type does not hold is refused
//! `Schema validation failed with <column>: type mismatch`, both `InvalidInputException`
//! (HTTP 400), with `<column>` the field's name in the one normal form its two spellings
//! fold to. A record that fits every column answers HTTP 200 with an empty body and is
//! stored. The columns a record is NOT asked for are the ones Amazon Personalize fills
//! from the record's own members (the identifier it is addressed by) or reserves on a
//! properties map, and a property the schema does not declare constrains nothing.
//!
//! The source of the correspondence is the model: `User$properties` is "a string map of
//! user-specific metadata" whose "keys use camel case names that match the fields in the
//! schema for the Users dataset" (`smithy_query(query="doc", shape="User",
//! member="properties")`), with `Item$properties` and `Action$properties` worded the same
//! for their datasets.
//!
//! This has to be driven through ONE router over ONE engine: the schema is created and
//! associated with the dataset in the CONTROL plane (`personalize`), while the put happens
//! in the DATA plane (`personalize-events`), whose API carries no dataset definition at
//! all. With the control plane absent nothing holds a schema to validate against.
//!
//! The rows span what the rule generalises over: the dataset type and its put, the
//! declared Avro type of the column (string, long, int, double, boolean, and each of them
//! inside a union with `null`), the JSON type the record sends, the form "unset" takes (an
//! omitted key, an explicit `null`, no `properties` member at all), the spelling of the
//! key, and a column the schema never declared. The two recorded cases the issue cited — a
//! Users record omitting a non-nullable column, and one sending a string for a `long`
//! column — are two of the rows.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_personalizeevents_amazonpersonalizeevents::state::{
    service_state as ingestion_state, MetadataKind,
};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the signing name the Personalize family
/// shares. The signature is never checked: the router here runs with request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIAIOSFODNN7EXAMPLE/20260101/us-east-1/personalize/aws4_request, \
     SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// How long the dataset group's create is waited for before it is called stuck. Far above
/// the control plane's own create span, so a loaded machine does not fail the suite.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(30);

/// One answer: the status and the parsed JSON body (`Null` for the empty 200 every
/// ingestion operation answers with).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code: both protocols carry it as the body's `__type`.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// The `message` an error body carries, or `""`.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

/// The control plane and the ingestion data plane, mounted on one engine as
/// `core/router/src/lib.rs` mounts them.
fn build_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_personalize_amazonpersonalize::EmulatedService::new(Arc::clone(
            engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_personalizeevents_amazonpersonalizeevents::EmulatedService::new(
            Arc::clone(engine),
        ),
    );
    router
}

/// One request through the whole router.
async fn dispatch(
    router: &MultiServiceRouter,
    path: &str,
    target: Option<&str>,
    body: &Value,
) -> Answer {
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://emulator.local{path}"))
        .header("host", "emulator.local")
        .header("authorization", AUTHORIZATION);
    builder = match target {
        Some(target) => builder
            .header("x-amz-target", format!("AmazonPersonalize.{target}"))
            .header("content-type", "application/x-amz-json-1.1"),
        None => builder.header("content-type", "application/json"),
    };
    let request = builder
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: serde_json::from_slice::<Value>(response.body()).unwrap_or(Value::Null),
    }
}

/// An awsJson1_1 control-plane call.
async fn control(router: &MultiServiceRouter, operation: &str, body: Value) -> Answer {
    dispatch(router, "/", Some(operation), &body).await
}

/// A restJson1 ingestion call.
async fn ingest(router: &MultiServiceRouter, path: &str, body: Value) -> Answer {
    dispatch(router, path, None, &body).await
}

/// Create a dataset group and poll `DescribeDatasetGroup` until it reports `ACTIVE`: "You
/// must wait until the status of the dataset group is ACTIVE before adding a dataset to
/// the group". The wait is for the CONDITION, with a generous deadline.
async fn create_active_group(router: &MultiServiceRouter, name: &str) -> String {
    let created = control(router, "CreateDatasetGroup", json!({"name": name})).await;
    assert_eq!(
        created.status, 200,
        "setup {name:?}: expected CreateDatasetGroup to answer 200, got {} with body {}",
        created.status, created.body
    );
    let arn = created.body["datasetGroupArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("setup {name:?}: expected a datasetGroupArn, got {}", created.body)
        })
        .to_owned();
    let deadline = Instant::now() + ACTIVE_DEADLINE;
    loop {
        let described = control(
            router,
            "DescribeDatasetGroup",
            json!({"datasetGroupArn": arn}),
        )
        .await;
        assert_eq!(
            described.status, 200,
            "setup {name:?}: expected DescribeDatasetGroup to answer 200, got {} with body {}",
            described.status, described.body
        );
        let status = described.body["datasetGroup"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if status == "ACTIVE" {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "setup {name:?}: the dataset group never reported ACTIVE (last status {status:?})"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Create a schema holding `fields` and a dataset of `dataset_type` using it, and return
/// the dataset's ARN. The dataset is addressable on the data plane as soon as it exists —
/// the ingestion API models no error for a create still in progress — so this does not
/// wait for the dataset's own status.
async fn create_dataset(
    router: &MultiServiceRouter,
    group_arn: &str,
    dataset_type: &str,
    fields: Value,
) -> String {
    let name = format!("schema-{}", dataset_type.to_ascii_lowercase());
    let schema = control(
        router,
        "CreateSchema",
        json!({
            "name": name,
            "schema": json!({
                "type": "record",
                "name": dataset_type,
                "namespace": "com.amazonaws.personalize.schema",
                "fields": fields,
                "version": "1.0",
            })
            .to_string(),
        }),
    )
    .await;
    assert_eq!(
        schema.status, 200,
        "setup {dataset_type:?}: expected CreateSchema to answer 200, got {} with body {}",
        schema.status, schema.body
    );
    let schema_arn = schema.body["schemaArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup {dataset_type:?}: expected a schemaArn, got {}",
                schema.body
            )
        })
        .to_owned();

    let created = control(
        router,
        "CreateDataset",
        json!({
            "name": format!("ds-{}", dataset_type.to_ascii_lowercase()),
            "schemaArn": schema_arn,
            "datasetGroupArn": group_arn,
            "datasetType": dataset_type,
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup {dataset_type:?}: expected CreateDataset to answer 200, got {} with body {}",
        created.status, created.body
    );
    created.body["datasetArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup {dataset_type:?}: expected a datasetArn, got {}",
                created.body
            )
        })
        .to_owned()
}

/// Which metadata put a row exercises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Put {
    Items,
    Users,
    Actions,
}

impl Put {
    /// The route, the member carrying the batch and the member carrying one record's id,
    /// as the model binds them (`smithy_query(query="operation",
    /// operation="PutItems,PutUsers,PutActions")`).
    fn wire(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Put::Items => ("/items", "items", "itemId"),
            Put::Users => ("/users", "users", "userId"),
            Put::Actions => ("/actions", "actions", "actionId"),
        }
    }

    /// The dataset type this put serves, as `CreateDataset` spells it.
    fn dataset_type(self) -> &'static str {
        match self {
            Put::Items => "Items",
            Put::Users => "Users",
            Put::Actions => "Actions",
        }
    }

    /// The collection of the dataset this put writes into, for reading the store back.
    fn kind(self) -> MetadataKind {
        match self {
            Put::Items => MetadataKind::Items,
            Put::Users => MetadataKind::Users,
            Put::Actions => MetadataKind::Actions,
        }
    }
}

/// The sentence a record missing a value for a column its schema requires is refused with.
/// `column` is the field's name in the normal form both of its spellings fold to.
fn missing_required(column: &str) -> String {
    format!("Schema validation failed with {column}: missing required attribute")
}

/// The sentence a value whose JSON type its column does not hold is refused with.
fn type_mismatch(column: &str) -> String {
    format!("Schema validation failed with {column}: type mismatch")
}

/// One row: a record's `properties` and what the put must answer.
struct Row {
    case: &'static str,
    put: Put,
    /// The record's `properties` object, or `None` for a record sending no `properties`
    /// member at all.
    properties: Option<Value>,
    /// The refusal message the put must answer with, or `None` when the record fits the
    /// dataset's columns and the put must answer 200.
    refused_with: Option<String>,
}

/// The Users schema: the column a record is keyed by, two columns a record must carry, and
/// one optional column per Avro type whose values this emulator can judge.
fn users_fields() -> Value {
    json!([
        {"name": "USER_ID", "type": "string"},
        {"name": "TIER", "type": "string"},
        {"name": "MEMBER_SINCE", "type": "long"},
        {"name": "HOME_REGION", "type": ["null", "string"]},
        {"name": "AGE", "type": ["null", "int"]},
        {"name": "SCORE", "type": ["null", "double"]},
        {"name": "SUBSCRIBED", "type": ["null", "boolean"]},
    ])
}

/// The Items schema: the key column, one required column, one optional numeric column.
fn items_fields() -> Value {
    json!([
        {"name": "ITEM_ID", "type": "string"},
        {"name": "GENRE", "type": "string"},
        {"name": "PRICE", "type": ["null", "double"]},
    ])
}

/// The Actions schema, with a required column of a different type again.
fn actions_fields() -> Value {
    json!([
        {"name": "ACTION_ID", "type": "string"},
        {"name": "ACTION_VALUE", "type": "long"},
        {"name": "NOTES", "type": ["null", "string"]},
    ])
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a user carrying every column it must",
            put: Put::Users,
            properties: Some(json!({"tier": "gold", "memberSince": 1_700_000_000_i64})),
            refused_with: None,
        },
        Row {
            case: "a user carrying every column the schema declares",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "homeRegion": "north",
                "age": 41,
                "score": 0.75,
                "subscribed": true,
            })),
            refused_with: None,
        },
        Row {
            case: "the keys written the way the schema spells its fields",
            put: Put::Users,
            properties: Some(json!({"TIER": "silver", "MEMBER_SINCE": 1_600_000_000_i64})),
            refused_with: None,
        },
        Row {
            case: "a property the schema does not declare constrains nothing",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "nickname": "reader",
            })),
            refused_with: None,
        },
        Row {
            case: "an optional column sent as JSON null",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "homeRegion": Value::Null,
            })),
            refused_with: None,
        },
        Row {
            case: "a whole number for a double column",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "score": 3,
            })),
            refused_with: None,
        },
        Row {
            // The recorded case: the Users record omits a non-nullable column.
            case: "a user omitting a non-nullable column",
            put: Put::Users,
            properties: Some(json!({"homeRegion": "north", "memberSince": 1_700_000_000_i64})),
            refused_with: Some(missing_required("tier")),
        },
        Row {
            case: "a user omitting the non-nullable long column",
            put: Put::Users,
            properties: Some(json!({"tier": "gold"})),
            refused_with: Some(missing_required("membersince")),
        },
        Row {
            case: "a user sending no properties at all",
            put: Put::Users,
            properties: None,
            refused_with: Some(missing_required("tier")),
        },
        Row {
            case: "a required column sent as JSON null",
            put: Put::Users,
            properties: Some(json!({"tier": Value::Null, "memberSince": 1_700_000_000_i64})),
            refused_with: Some(missing_required("tier")),
        },
        Row {
            // The second recorded case: a JSON string for a `long` column.
            case: "a string for a long column",
            put: Put::Users,
            properties: Some(json!({"tier": "gold", "memberSince": "last spring"})),
            refused_with: Some(type_mismatch("membersince")),
        },
        Row {
            case: "a fractional number for a long column",
            put: Put::Users,
            properties: Some(json!({"tier": "gold", "memberSince": 1.5})),
            refused_with: Some(type_mismatch("membersince")),
        },
        Row {
            case: "a number for a string column",
            put: Put::Users,
            properties: Some(json!({"tier": 7, "memberSince": 1_700_000_000_i64})),
            refused_with: Some(type_mismatch("tier")),
        },
        Row {
            case: "a list for a string column",
            put: Put::Users,
            properties: Some(json!({"tier": ["gold"], "memberSince": 1_700_000_000_i64})),
            refused_with: Some(type_mismatch("tier")),
        },
        Row {
            case: "a boolean for an int column inside a union",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "age": true,
            })),
            refused_with: Some(type_mismatch("age")),
        },
        Row {
            case: "a number past the 32-bit range of an int column",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "age": 3_000_000_000_i64,
            })),
            refused_with: Some(type_mismatch("age")),
        },
        Row {
            case: "a string for a double column inside a union",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "score": "high",
            })),
            refused_with: Some(type_mismatch("score")),
        },
        Row {
            case: "a string for a boolean column inside a union",
            put: Put::Users,
            properties: Some(json!({
                "tier": "gold",
                "memberSince": 1_700_000_000_i64,
                "subscribed": "yes",
            })),
            refused_with: Some(type_mismatch("subscribed")),
        },
        Row {
            case: "an item carrying its required column",
            put: Put::Items,
            properties: Some(json!({"genre": "drama", "price": 9.99})),
            refused_with: None,
        },
        Row {
            case: "an item omitting its required column",
            put: Put::Items,
            properties: Some(json!({"price": 9.99})),
            refused_with: Some(missing_required("genre")),
        },
        Row {
            case: "an item sending a string for its double column",
            put: Put::Items,
            properties: Some(json!({"genre": "drama", "price": "9.99"})),
            refused_with: Some(type_mismatch("price")),
        },
        Row {
            case: "an action carrying its required column",
            put: Put::Actions,
            properties: Some(json!({"actionValue": 12, "notes": "watched"})),
            refused_with: None,
        },
        Row {
            case: "an action omitting its required column",
            put: Put::Actions,
            properties: Some(json!({"notes": "watched"})),
            refused_with: Some(missing_required("actionvalue")),
        },
        Row {
            case: "an action sending a boolean for its long column",
            put: Put::Actions,
            properties: Some(json!({"actionValue": false})),
            refused_with: Some(type_mismatch("actionvalue")),
        },
    ]
}

/// One record of `put`, with `properties` serialised as the modelled JSON string.
fn record(put: Put, id: &str, properties: Option<&Value>) -> Value {
    let (_, _, id_member) = put.wire();
    let mut value = json!({ id_member: id });
    if let (Some(object), Some(properties)) = (value.as_object_mut(), properties) {
        object.insert("properties".to_string(), json!(properties.to_string()));
    }
    value
}

/// The ids the dataset's collection holds.
fn stored_ids(engine: &Arc<engine::InMemoryEngine>, dataset_arn: &str, kind: MetadataKind) -> Vec<String> {
    ingestion_state(&**engine)
        .expect("the ingestion store")
        .lock()
        .dataset_mut(dataset_arn)
        .map(|dataset| dataset.records(kind).keys().cloned().collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_metadata_put_is_validated_against_the_columns_of_its_datasets_schema() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = build_router(&engine);
    let group = create_active_group(&router, "schema-validation-dsg").await;

    let items = create_dataset(&router, &group, Put::Items.dataset_type(), items_fields()).await;
    let users = create_dataset(&router, &group, Put::Users.dataset_type(), users_fields()).await;
    let actions =
        create_dataset(&router, &group, Put::Actions.dataset_type(), actions_fields()).await;
    let dataset_of = |put: Put| match put {
        Put::Items => items.clone(),
        Put::Users => users.clone(),
        Put::Actions => actions.clone(),
    };

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let (route, list_member, _) = row.put.wire();
        let dataset_arn = dataset_of(row.put);
        let id = format!("record-{index}");
        let answer = ingest(
            &router,
            route,
            json!({
                "datasetArn": dataset_arn,
                list_member: [record(row.put, &id, row.properties.as_ref())],
            }),
        )
        .await;

        let stored = stored_ids(&engine, &dataset_arn, row.put.kind());
        match &row.refused_with {
            None => {
                assert_eq!(
                    (answer.status, answer.error_code().as_str()),
                    (200, ""),
                    "case {case:?}: expected the record to be accepted with HTTP 200, got {} \
                     {:?} with body {}",
                    answer.status,
                    answer.error_code(),
                    answer.body
                );
                assert!(
                    stored.contains(&id),
                    "case {case:?}: expected {id:?} stored in {dataset_arn}, got {stored:?}"
                );
            }
            Some(message) => {
                assert_eq!(
                    (answer.status, answer.error_code().as_str(), answer.message()),
                    (400, "InvalidInputException", message.clone()),
                    "case {case:?}: expected HTTP 400 InvalidInputException {message:?}, got {} \
                     {:?} with body {}",
                    answer.status,
                    answer.error_code(),
                    answer.body
                );
                assert!(
                    !stored.contains(&id),
                    "case {case:?}: a refused record must not be stored, got {stored:?}"
                );
            }
        }
    }

    // One unusable record refuses the WHOLE batch: the batch is validated before any of it
    // is stored, so the record ahead of the offending one is not stored either.
    let good = json!({"tier": "gold", "memberSince": 1_700_000_000_i64});
    let batch = ingest(
        &router,
        "/users",
        json!({
            "datasetArn": users,
            "users": [
                record(Put::Users, "batch-head", Some(&good)),
                record(Put::Users, "batch-tail", Some(&json!({"tier": "gold"}))),
            ],
        }),
    )
    .await;
    assert_eq!(
        (batch.status, batch.error_code().as_str(), batch.message()),
        (
            400,
            "InvalidInputException",
            missing_required("membersince")
        ),
        "case \"a batch whose second record does not fit\": expected the batch refused for \
         that record, got {} {:?} with body {}",
        batch.status,
        batch.error_code(),
        batch.body
    );
    let stored = stored_ids(&engine, &users, MetadataKind::Users);
    for id in ["batch-head", "batch-tail"] {
        assert!(
            !stored.iter().any(|stored| stored == id),
            "case \"a batch whose second record does not fit\": expected {id:?} NOT stored, got \
             {stored:?}"
        );
    }
}
