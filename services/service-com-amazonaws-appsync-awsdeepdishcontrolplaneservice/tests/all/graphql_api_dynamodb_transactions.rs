// SPDX-License-Identifier: CC0-1.0

//! TRANSACTIONAL calls of an `AMAZON_DYNAMODB` data source, driven over the socket an
//! `AWS_IAM` GraphQL API publishes.
//!
//! The rule these cases assert, one level above the recorded cases (a `TransactWriteItems`
//! resolver whose `ConditionCheck` was not met, and a `TransactGetItems` resolver over three
//! keys):
//!
//! > An `AMAZON_DYNAMODB` data source serves `TransactGetItems` and `TransactWriteItems`
//! > beside its single-item, selection and batch calls: every entry of the request object's
//! > `transactItems` is carried out against the table that entry names, in ONE DynamoDB
//! > transaction, so either all of them are applied or none is. A read answers one slot per
//! > entry in the request's own order — the EMPTY item where the table held none for that
//! > entry's key — and a write answers the `keys` its entries addressed; a transaction DynamoDB
//! > CANCELLED is reported as that service's own `TransactionCanceledException`, whose
//! > sentence lists one reason code per entry in that order and whose reasons carry, per entry,
//! > the code it was cancelled under and the item it was weighed against, with nothing written.
//! > An entry missing what its action takes is
//! > refused BEFORE the call in AppSync's own wording for that fault, classified as a failure
//! > of the mapping template where the request object was rendered by one and as a failure of
//! > the resolver's own code otherwise.
//!
//! The rows span what the rule generalises over: the action an entry performs (`PutItem`,
//! `UpdateItem`, `DeleteItem`, `ConditionCheck` and the read's own `Get`), how many tables one
//! transaction spans (one and two), which entry of a transaction is at fault (the first and a
//! later one), the field of an entry that is missing, and the runtime the request object was
//! produced by (APPSYNC_JS code and a Velocity mapping template). What the tables hold is read
//! back through DynamoDB's OWN api, so a write that did not reach it — and one a cancelled
//! transaction must not have made — cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_endpoint_dns_records::published_authority;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, sigv4_material, GRAPHQL_PATH, KEY_ATTRIBUTE,
    REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, try_post_answer};

/// The SECOND table a transaction of this suite spans, beside the one the data source names:
/// a transaction states the table of each entry itself, so what it reaches is not limited to
/// the configured one.
const LEDGER: &str = "appsync-transact-ledger";

/// The name of the `AMAZON_DYNAMODB` data source every resolver of this suite is bound to.
const DATA_SOURCE: &str = "Items";

/// The `runtime` the code-defined resolvers are stored under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// How long a poll loop waits for a state the clock owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host runs.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
const POLL_SPACING: std::time::Duration = std::time::Duration::from_millis(25);

/// The schema every API of this suite is created with: one field whose request half returns
/// the request object the caller handed it (so a row IS one request object), one written in a
/// mapping template instead, and one written the way AppSync documents a transactional
/// resolver — building its entries with the `util.dynamodb` helpers.
const SCHEMA: &str = "type Query {\n  \
                      read(request: String!): String\n}\n\
                      \n\
                      type Mutation {\n  \
                      settle(request: String!): String\n  \
                      settleTemplate(request: String!): String\n  \
                      store(id: String!, qty: Int!, other: String!): String\n}\n";

/// The response half every resolver of this suite carries: a call the data source refused is
/// reported as the field's own error, carrying the class the refusal is of AND the value the
/// refusal reported beside it — which is where a cancelled transaction's reasons are read —
/// and anything else is the result the call answered, as JSON text so one scalar field can
/// carry the whole document.
const RESPONSE_FUNCTION: &str = "export function response(ctx) {\n  \
                                 if (ctx.error) {\n    \
                                 util.error(ctx.error.message, ctx.error.type, ctx.result);\n  \
                                 }\n  \
                                 return JSON.stringify(ctx.result);\n}\n";

/// The request half of the two fields a row drives: the request object the caller handed the
/// field, which is what makes one field able to drive every row.
const PASS_THROUGH_REQUEST: &str = "export function request(ctx) {\n  \
                                    return JSON.parse(ctx.args.request);\n}\n";

#[tokio::test]
async fn a_transactional_resolver_applies_every_entry_or_cancels_the_whole_transaction() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    create_ledger(&router).await;
    let role = create_role(&router, "appsync-transact-role", &every_table(&table_arn)).await;
    let api = create_api(&router, &role).await;

    // The documented pattern first: a resolver that BUILDS its entries with the helpers
    // AppSync publishes writes one item into each of the two tables, in one transaction.
    let stored = answered(
        "a write transaction across two tables",
        &api,
        &json!({
            "query": "mutation Store($id: String!, $qty: Int!, $other: String!) { \
                      store(id: $id, qty: $qty, other: $other) }",
            "variables": {"id": "T-1", "qty": 4, "other": "blue"},
        }),
        "store",
    )
    .await;
    assert_eq!(
        stored,
        json!({"keys": [{KEY_ATTRIBUTE: "T-1"}, {KEY_ATTRIBUTE: "T-1"}], "cancellationReasons": Value::Null}),
        "case \"a write transaction across two tables\": expected the keys its entries \
         addressed, got {stored}"
    );
    assert_eq!(
        held(&router, TABLE, "T-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "T-1"}, "qty": {"N": "4"}})),
        "case \"a write transaction across two tables\": the first table must hold the item \
         the transaction wrote"
    );
    assert_eq!(
        held(&router, LEDGER, "T-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "T-1"}, "other": {"S": "blue"}})),
        "case \"a write transaction across two tables\": the second table must hold the item \
         the same transaction wrote"
    );

    // A read transaction answers one slot per entry, in the request's own order, with the
    // slot of a key the table holds no item for left EMPTY — so a hole keeps its position.
    let read = answered(
        "a read transaction whose middle key holds no item",
        &api,
        &json!({
            "query": "query Read($request: String!) { read(request: $request) }",
            "variables": {"request": json!({
                "operation": "TransactGetItems",
                "transactItems": [
                    {"table": TABLE, "key": {KEY_ATTRIBUTE: {"S": "T-1"}}},
                    {"table": TABLE, "key": {KEY_ATTRIBUTE: {"S": "never-written"}}},
                    {"table": LEDGER, "key": {KEY_ATTRIBUTE: {"S": "T-1"}}},
                ],
            }).to_string()},
        }),
        "read",
    )
    .await;
    assert_eq!(
        read["items"],
        json!([
            {KEY_ATTRIBUTE: "T-1", "qty": 4},
            {},
            {KEY_ATTRIBUTE: "T-1", "other": "blue"},
        ]),
        "case \"a read transaction whose middle key holds no item\": expected one slot per \
         entry in request order, got {read}"
    );

    // A transaction one entry of which is held to a condition that does NOT hold is
    // CANCELLED: the reasons name the entry that stopped it and carry the row it was weighed
    // against, and the entry that would have written is not applied.
    let cancelled = refused(
        "a write transaction whose condition check was not met",
        &api,
        &json!({
            "query": "mutation Settle($request: String!) { settle(request: $request) }",
            "variables": {"request": json!({
                "operation": "TransactWriteItems",
                "transactItems": [
                    {
                        "table": TABLE,
                        "operation": "PutItem",
                        "key": {KEY_ATTRIBUTE: {"S": "T-2"}},
                        "attributeValues": {"qty": {"N": 1}},
                    },
                    {
                        "table": TABLE,
                        "operation": "ConditionCheck",
                        "key": {KEY_ATTRIBUTE: {"S": "T-1"}},
                        "condition": {"expression": "attribute_not_exists(#k)",
                                      "expressionNames": {"#k": KEY_ATTRIBUTE}},
                    },
                ],
            }).to_string()},
        }),
        "settle",
    )
    .await;
    assert_eq!(
        cancelled.0, "DynamoDB:TransactionCanceledException",
        "case \"a write transaction whose condition check was not met\": expected the class \
         DynamoDB cancels a transaction under, got {cancelled:?}"
    );
    assert!(
        cancelled.1.starts_with(
            "Transaction cancelled, please refer cancellation reasons for specific reasons \
             [None, ConditionalCheckFailed]"
        ),
        "case \"a write transaction whose condition check was not met\": expected one reason \
         code per entry in request order, got {:?}",
        cancelled.1
    );
    assert!(
        cancelled.1.contains(" (Service: DynamoDb, Status Code: 400, Request ID: ")
            && cancelled.1.ends_with(") (SDK Attempt Count: 1)"),
        "case \"a write transaction whose condition check was not met\": expected the relayed \
         call's own envelope, got {:?}",
        cancelled.1
    );
    assert_eq!(
        cancelled.2["cancellationReasons"],
        json!([
            {"type": "None", "message": "None", "item": Value::Null},
            {
                "type": "ConditionalCheckFailed",
                "message": "The conditional request failed",
                "item": {KEY_ATTRIBUTE: "T-1", "qty": 4},
            },
        ]),
        "case \"a write transaction whose condition check was not met\": expected one reason \
         per entry, carrying the row the condition was weighed against, got {:?}",
        cancelled.2
    );
    assert_eq!(
        cancelled.2["keys"],
        Value::Null,
        "case \"a write transaction whose condition check was not met\": a cancelled \
         transaction addressed nothing, got {:?}",
        cancelled.2
    );
    assert_eq!(
        held(&router, TABLE, "T-2").await,
        None,
        "case \"a write transaction whose condition check was not met\": the put of the same \
         transaction must not have been applied"
    );

    // And an unconditioned transaction applies EVERY action it carries: the update, the delete
    // and the put of one transaction all take effect.
    let applied = answered(
        "a write transaction of an update, a delete and a put",
        &api,
        &json!({
            "query": "mutation Settle($request: String!) { settle(request: $request) }",
            "variables": {"request": json!({
                "operation": "TransactWriteItems",
                "transactItems": [
                    {
                        "table": LEDGER,
                        "operation": "UpdateItem",
                        "key": {KEY_ATTRIBUTE: {"S": "T-1"}},
                        "update": {
                            "expression": "SET #o = :o",
                            "expressionNames": {"#o": "other"},
                            "expressionValues": {":o": {"S": "green"}},
                        },
                    },
                    {
                        "table": TABLE,
                        "operation": "DeleteItem",
                        "key": {KEY_ATTRIBUTE: {"S": "T-1"}},
                    },
                    {
                        "table": TABLE,
                        "operation": "PutItem",
                        "key": {KEY_ATTRIBUTE: {"S": "T-3"}},
                    },
                ],
            }).to_string()},
        }),
        "settle",
    )
    .await;
    assert_eq!(
        applied["keys"],
        json!([
            {KEY_ATTRIBUTE: "T-1"},
            {KEY_ATTRIBUTE: "T-1"},
            {KEY_ATTRIBUTE: "T-3"},
        ]),
        "case \"a write transaction of an update, a delete and a put\": expected the keys its \
         entries addressed, got {applied}"
    );
    assert_eq!(
        held(&router, LEDGER, "T-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "T-1"}, "other": {"S": "green"}})),
        "case \"a write transaction of an update, a delete and a put\": the update must have \
         been applied"
    );
    assert_eq!(
        held(&router, TABLE, "T-1").await,
        None,
        "case \"a write transaction of an update, a delete and a put\": the delete must have \
         been applied"
    );
    // A put stating only the key it addresses writes the item that key IS, with nothing beside
    // it.
    assert_eq!(
        held(&router, TABLE, "T-3").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "T-3"}})),
        "case \"a write transaction of an update, a delete and a put\": the put of a key alone \
         must have written that item"
    );
}

#[tokio::test]
async fn an_entry_missing_what_its_action_takes_is_refused_before_the_transaction() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    create_ledger(&router).await;
    let role = create_role(&router, "appsync-transact-refusal-role", &every_table(&table_arn))
        .await;
    let api = create_api(&router, &role).await;

    /// One row: the request object a field is handed, and the sentence AppSync refuses it
    /// with. The entry at fault sits at a stated position, so the refusal names the entry a
    /// resolver's author has to correct.
    struct Row {
        case: &'static str,
        request: Value,
        message: &'static str,
    }
    let sound = || {
        json!({
            "table": TABLE,
            "operation": "PutItem",
            "key": {KEY_ATTRIBUTE: {"S": "kept"}},
        })
    };
    let rows = vec![
        Row {
            case: "a transaction stating no entry at all",
            request: json!({"operation": "TransactWriteItems", "transactItems": []}),
            message: "TransactWriteItems requires at least one transact write item to be \
                      provided.",
        },
        Row {
            case: "a put naming no table",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                {"operation": "PutItem", "key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "TransactPutItem requires a DynamoDB table to be provided.",
        },
        Row {
            case: "a later entry addressing no item",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                sound(),
                {"table": TABLE, "operation": "DeleteItem"},
            ]}),
            message: "TransactDeleteItem requires a key to be provided",
        },
        Row {
            case: "an entry naming no operation",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                {"table": TABLE, "key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "TransactWriteItem requires a DynamoDB table to be provided.",
        },
        Row {
            case: "a later entry naming an operation no transaction performs",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                sound(),
                {"table": TABLE, "operation": "Update",
                 "key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "Unsupported element '$[transactItems][1][operation]'.",
        },
        Row {
            case: "an update stating no expression",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                {"table": TABLE, "operation": "UpdateItem",
                 "key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "TransactUpdateItem requires an update expression to be provided.",
        },
        Row {
            case: "a check stating no condition",
            request: json!({"operation": "TransactWriteItems", "transactItems": [
                {"table": TABLE, "operation": "ConditionCheck",
                 "key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "TransactConditionCheck requires a condition to be provided.",
        },
        Row {
            case: "a read whose entry names no table",
            request: json!({"operation": "TransactGetItems", "transactItems": [
                {"key": {KEY_ATTRIBUTE: {"S": "nowhere"}}},
            ]}),
            message: "TransactGetItem requires a DynamoDB table to be provided.",
        },
        Row {
            case: "a read stating no entry at all",
            request: json!({"operation": "TransactGetItems", "transactItems": []}),
            message: "TransactGetItems requires at least one transact get item to be provided.",
        },
    ];
    for row in &rows {
        // The SAME request object through both halves a resolver can be written as: the
        // sentence is one, and the class says which half produced the object.
        for (field, error_type) in [("settle", "Code"), ("settleTemplate", "MappingTemplate")] {
            let case = format!("{} through {field}", row.case);
            let (kind, message, _) = refused(
                &case,
                &api,
                &json!({
                    "query": format!(
                        "mutation Settle($request: String!) {{ {field}(request: $request) }}"
                    ),
                    "variables": {"request": row.request.to_string()},
                }),
                field,
            )
            .await;
            assert_eq!(
                (kind.as_str(), message.as_str()),
                (error_type, row.message),
                "case {case:?}: expected ({error_type:?}, {:?}), got ({kind:?}, {message:?})",
                row.message
            );
        }
    }
    // Nothing of a refused transaction reached either table: the sound entry of a row whose
    // later entry was at fault was not applied either.
    assert_eq!(
        held(&router, TABLE, "kept").await,
        None,
        "a refused transaction must write nothing at all"
    );
    // And a transaction carrying more actions than one such call takes is refused as the
    // CALLED service refuses that bound — its own class and its own constraint sentence,
    // inside the envelope a relayed refusal carries — before any entry is built.
    let entries: Vec<Value> = (0..101)
        .map(|at| {
            json!({
                "table": TABLE,
                "operation": "PutItem",
                "key": {KEY_ATTRIBUTE: {"S": format!("over-{at}")}},
            })
        })
        .collect();
    let (kind, message, _) = refused(
        "a transaction past the actions one call carries",
        &api,
        &json!({
            "query": "mutation Settle($request: String!) { settle(request: $request) }",
            "variables": {"request": json!({
                "operation": "TransactWriteItems",
                "transactItems": entries,
            }).to_string()},
        }),
        "settle",
    )
    .await;
    assert_eq!(
        kind, "DynamoDB:DynamoDbException",
        "case \"a transaction past the actions one call carries\": expected the called \
         service's own class, got {kind:?} and {message:?}"
    );
    assert!(
        message.starts_with(
            "1 validation error detected: Value at 'TransactItems' failed to satisfy \
             constraint: Member must have length less than or equal to 100"
        ) && message.contains(" (Service: DynamoDb, Status Code: 400, Request ID: "),
        "case \"a transaction past the actions one call carries\": expected the constraint \
         sentence and the relayed envelope, got {message:?}"
    );
    assert_eq!(
        held(&router, TABLE, "over-0").await,
        None,
        "a transaction past that bound must write nothing at all"
    );
}

/// The `data` one field of a served request answered, parsed back out of the JSON text the
/// response half rendered it as — asserting the request was answered 200 and carried no
/// errors.
async fn answered(case: &str, api: &str, body: &Value, field: &str) -> Value {
    let (status, _, document) = try_post_answer(
        case,
        api,
        GRAPHQL_PATH,
        "POST",
        body,
        &[("authorization", &sigv4_material())],
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published endpoint {api:?} must answer"));
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {document}"
    );
    assert_eq!(
        document.get("errors"),
        None,
        "case {case:?}: expected no errors, got {document}"
    );
    let text = document["data"][field]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the result as text, got {document}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: {text:?} must be JSON: {error}"))
}

/// The ONE error a refused request reported: its class, its sentence and the value it carried
/// beside them — and the assertion that the field itself resolved to nothing.
async fn refused(case: &str, api: &str, body: &Value, field: &str) -> (String, String, Value) {
    let (status, _, document) = try_post_answer(
        case,
        api,
        GRAPHQL_PATH,
        "POST",
        body,
        &[("authorization", &sigv4_material())],
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published endpoint {api:?} must answer"));
    assert_eq!(
        status, 200,
        "case {case:?}: a refused GraphQL request is answered 200, got {status} and {document}"
    );
    let errors = document["errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {case:?}: expected one error, got {document}"
    );
    assert_eq!(
        document["data"][field],
        Value::Null,
        "case {case:?}: a refused field resolves to nothing, got {document}"
    );
    let error = &errors[0];
    (
        error["errorType"].as_str().unwrap_or_default().to_string(),
        error["message"].as_str().unwrap_or_default().to_string(),
        error.get("data").cloned().unwrap_or(Value::Null),
    )
}

/// What `table` holds for `id`, read through DynamoDB's OWN api — so it says what that service
/// holds rather than what the endpoint answered. `None` for a key holding no item.
async fn held(router: &MultiServiceRouter, table: &str, id: &str) -> Option<Value> {
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": table, "Key": {KEY_ATTRIBUTE: {"S": id}}}),
    )
    .await;
    read.get("Item").filter(|item| !item.is_null()).cloned()
}

/// Create the SECOND table a transaction of this suite spans, and wait until DynamoDB first
/// reports it `ACTIVE` — a table that is not is one no call lands on. The wait is on the
/// CONDITION that service reports, so nothing here depends on how fast the host runs.
async fn create_ledger(router: &MultiServiceRouter) {
    dynamodb(
        router,
        "CreateTable",
        json!({
            "TableName": LEDGER,
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = dynamodb(router, "DescribeTable", json!({"TableName": LEDGER})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "setup: the second table must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(POLL_SPACING).await;
    }
}

/// EVERY table of the account the role's policy admits the call on: a transaction states the
/// table of each entry itself, so the permissions weighed cover more than the one table the
/// data source names.
fn every_table(table_arn: &str) -> String {
    let (prefix, _) = table_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("setup: {table_arn:?} must name a table"));
    format!("{prefix}/*")
}

/// Create the `AWS_IAM` API with [`SCHEMA`], the `AMAZON_DYNAMODB` data source reached under
/// `role_arn`, and one resolver per field — two written in APPSYNC_JS code and one in mapping
/// templates — and answer the authority its GraphQL endpoint is published on.
async fn create_api(router: &MultiServiceRouter, role_arn: &str) -> String {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "transactional-items", "authenticationType": "AWS_IAM"})),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = published_authority(api, "GRAPHQL");
    install_schema(router, &api_id, SCHEMA).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            "serviceRoleArn": role_arn,
            "dynamodbConfig": {"tableName": TABLE, "awsRegion": REGION},
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    // The field that BUILDS its entries the way AppSync documents a transactional resolver:
    // the plain values of each entry are marshalled by the helpers the runtime publishes.
    let store = format!(
        "import {{ util }} from '@aws-appsync/utils';\n\
         export function request(ctx) {{\n  \
         return {{operation: 'TransactWriteItems', transactItems: [\n    \
         {{table: '{TABLE}', operation: 'PutItem', \
         key: util.dynamodb.toMapValues({{{KEY_ATTRIBUTE}: ctx.args.id}}), \
         attributeValues: util.dynamodb.toMapValues({{qty: ctx.args.qty}})}},\n    \
         {{table: '{LEDGER}', operation: 'PutItem', \
         key: util.dynamodb.toMapValues({{{KEY_ATTRIBUTE}: ctx.args.id}}), \
         attributeValues: util.dynamodb.toMapValues({{other: ctx.args.other}})}}\n  \
         ]}};\n}}\n{RESPONSE_FUNCTION}"
    );
    let pass_through =
        format!("import {{ util }} from '@aws-appsync/utils';\n{PASS_THROUGH_REQUEST}\n{RESPONSE_FUNCTION}");
    for (type_name, field, code) in [
        ("Query", "read", pass_through.clone()),
        ("Mutation", "settle", pass_through),
        ("Mutation", "store", store),
    ] {
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "code": code,
                "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for {type_name}.{field} must answer 200, got {resolver}"
        );
    }
    // And the same request object rendered by a MAPPING TEMPLATE instead, which is the other
    // half a resolver can be written as: the template renders the very text the caller handed
    // the field, so the only difference from the field above is which half produced it.
    let (status, resolver) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
        Some(json!({
            "fieldName": "settleTemplate",
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate": "$ctx.args.request",
            "responseMappingTemplate":
                "#if($ctx.error)$util.error($ctx.error.message, $ctx.error.type, $ctx.result)\
                 #end$util.toJson($util.toJson($ctx.result))",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for Mutation.settleTemplate must answer 200, got {resolver}"
    );
    graphql
}
