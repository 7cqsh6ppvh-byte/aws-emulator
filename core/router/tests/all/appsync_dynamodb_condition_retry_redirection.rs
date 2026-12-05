// SPDX-License-Identifier: CC0-1.0

//! What becomes of the RETRY a Custom `conditionalCheckFailedHandler` asks for when the mapping
//! it answers names another item or another call — end to end over the real `MultiServiceRouter`,
//! with AppSync, DynamoDB, Lambda, IAM and CloudFormation mounted on one engine.
//!
//! RULE — a retry is the write the resolver asked for MADE AGAIN, so the mapping the handler
//! answers it with may restate what that write CARRIES (the values it writes, the change it
//! makes, the condition it is refused on) and not WHICH write it is. A mapping naming a different
//! `key`, or a different `operation`, asks for a write of an item the request never addressed, so
//! it is not performed at all: no item changes — neither the conditioned one nor the one the
//! mapping named — and the mutation reports the condition failure its own table answered, as ONE
//! field error of the class that failure has, with the field resolving to null and the sentence
//! AppSync words for a failure met while handling a failure after the clause naming the refused
//! call. A mapping that says nothing about either member, or restates the key and the operation
//! the write already has, names neither, so the retry is made and what it writes is what the
//! field answers.
//!
//! The rows span what the rule generalises over: the operation the failed write makes (`PutItem`,
//! `UpdateItem`, `DeleteItem`) and what the handler's mapping says about the two members that
//! decide WHICH write it is — nothing, the same key, the same operation, another key, another
//! operation.
//!
//! Five services have to agree for the rule to hold — DynamoDB holds the rows and refuses the
//! conditional write, Lambda runs the handler, CloudFormation archives it into the deployment
//! package it is created from, IAM holds the roles and AppSync runs the resolver and decides the
//! failure — so this is the target that can pin it. Every item a case can touch is read back
//! through DynamoDB's OWN api afterwards, so what the rule says about an item that must not
//! change is weighed against what that service holds.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    appsync_ok, build_router, create_function, post_published_uri,
};

/// The Region every request here signs for.
const REGION: &str = "us-east-1";

/// The long-term key every emulator publishes, which every setup call is signed with.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The table every resolver of this target writes, and its one key attribute.
const TABLE: &str = "appsync-routed-parcels";
const KEY_ATTRIBUTE: &str = "parcelId";

/// The data source every field resolves against.
const DATA_SOURCE: &str = "parcels";

/// The `version` every request object of this target states, as the AppSync DynamoDB resolver
/// reference writes it.
const REQUEST_VERSION: &str = "2018-05-29";

/// The class and the sentence DynamoDB refuses a write whose condition did not hold with, as the
/// field reports them.
const CONDITION_ERROR_TYPE: &str = "DynamoDB:ConditionalCheckFailedException";
const CONDITION_MESSAGE: &str = "The conditional request failed";

/// The clause naming the refused call, which the sentence the table answered is followed by, and
/// the sentence AppSync states for the failure it met handling that one.
const RELAYED_DETAIL_OPENING: &str = " (Service: DynamoDb, Status Code: 400, Request ID: ";
const HANDLING_FAILED: &str = " An additional exception was encountered handling this exception.";

/// The stage each of the two items a case is driven against is seeded under: the one the write
/// addresses, and the neighbour a redirected mapping names.
const SEEDED_STAGE: &str = "sorted";
const NEIGHBOUR_STAGE: &str = "loaded";

/// The values the handler's own mapping writes, which only a retry made from that mapping can
/// leave on an item.
const RETRIED_STAGE: &str = "rerouted";
const RETRIED_NOTE: &str = "from-handler";

/// The stage no seeded item carries, which is what makes the update's and the delete's condition
/// fail.
const EXPECTED_STAGE: &str = "nothing-held";

/// How long a poll loop waits for a state another service owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host reaches a
/// transition.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The schema every API of this target is created with.
const SCHEMA: &str = "\
type Parcel {\n  parcelId: ID\n  stage: String\n  note: String\n}\n\
\n\
type Query {\n  parcel(parcelId: ID!): Parcel\n}\n\
\n\
type Mutation {\n  \
  register(parcelId: ID!, stage: String!, expect: String!, redirect: String!, other: ID!): \
Parcel\n  \
  relabel(parcelId: ID!, stage: String!, expect: String!, redirect: String!, other: ID!): \
Parcel\n  \
  remove(parcelId: ID!, stage: String!, expect: String!, redirect: String!, other: ID!): \
Parcel\n}\n";

/// The one handler every resolver of this target names: it always asks for a RETRY, and the
/// mutation's own `redirect` argument decides what its mapping says about the two members that
/// decide which write a retry is.
///
/// The mapping it composes for the write that failed is read off the event's `requestMapping`, so
/// one function serves every operation: it restates what that write carries — the values a put
/// writes, the change an update makes, and a condition the item does satisfy — and then, for a
/// redirecting case, names the neighbour's key or an operation that is not the one that failed.
const HANDLER: &str = r##"
def handler(event, context):
    arguments = event.get("arguments") or {}
    requested = event.get("requestMapping") or {}
    operation = requested.get("operation") or ""
    redirect = arguments.get("redirect") or "none"
    mapping = {"condition": {"expression": "attribute_exists(parcelId)"}}
    if operation == "PutItem":
        mapping["attributeValues"] = {
            "stage": {"S": "rerouted"},
            "note": {"S": "from-handler"},
        }
    elif operation == "UpdateItem":
        mapping["update"] = {
            "expression": "SET #stage = :stage, #note = :note",
            "expressionNames": {"#stage": "stage", "#note": "note"},
            "expressionValues": {
                ":stage": {"S": "rerouted"},
                ":note": {"S": "from-handler"},
            },
        }
    if redirect == "key":
        mapping["key"] = {"parcelId": {"S": arguments.get("other") or ""}}
    elif redirect == "sameKey":
        mapping["key"] = {"parcelId": {"S": arguments.get("parcelId") or ""}}
    elif redirect == "operation":
        mapping["operation"] = "DeleteItem" if operation != "DeleteItem" else "PutItem"
    elif redirect == "sameOperation":
        mapping["operation"] = operation
    return {"action": "retry", "retryMapping": mapping}
"##;

/// A SigV4 `Authorization` header whose credential is the ambient key. The signature is never
/// checked in this target.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Amazon DynamoDB call over its own `awsJson1_0` wire, asserting the call was served.
async fn dynamodb_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("DynamoDB_20120810.{operation}"))
        .header("authorization", authorization("dynamodb"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "setup: DynamoDB {operation} expected 200, got {status} {parsed}"
    );
    parsed
}

/// Create the table every row reads or writes and wait until DynamoDB first reports it `ACTIVE` —
/// a table that is not is one no call lands on.
async fn create_table(router: &MultiServiceRouter) {
    dynamodb_ok(
        router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = dynamodb_ok(router, "DescribeTable", json!({"TableName": TABLE})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the table must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Seed one item under `id`, carrying `stage`, through DynamoDB's own api.
async fn seed(router: &MultiServiceRouter, id: &str, stage: &str) {
    dynamodb_ok(
        router,
        "PutItem",
        json!({
            "TableName": TABLE,
            "Item": {KEY_ATTRIBUTE: {"S": id}, "stage": {"S": stage}},
        }),
    )
    .await;
}

/// What the table holds for `id`, read through DynamoDB's OWN api — so it says what that service
/// holds rather than what the endpoint answered. `None` for a key holding no row.
async fn held(router: &MultiServiceRouter, id: &str) -> Option<Value> {
    let read = dynamodb_ok(
        router,
        "GetItem",
        json!({
            "TableName": TABLE,
            "Key": {KEY_ATTRIBUTE: {"S": id}},
            "ConsistentRead": true,
        }),
    )
    .await;
    read.get("Item").filter(|item| !item.is_null()).cloned()
}

/// One created GraphQL API: where it is served, and the key a client presents.
struct Api {
    graphql_uri: String,
    api_key: String,
}

/// The response half every resolver shares: the field answers what the call came to, and a step
/// whose data source did not answer is reported by the endpoint itself.
const RESPONSE_TEMPLATE: &str = "$util.toJson($ctx.result)";

/// Create the API with an API key, install [`SCHEMA`], attach the data source and one resolver per
/// mutation.
async fn create_api(router: &MultiServiceRouter, name: &str, handler_arn: &str) -> Api {
    let created = appsync_ok(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": name, "authenticationType": "API_KEY"})),
    )
    .await;
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql_uri = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        graphql_uri.contains("127.0.0.1:"),
        "setup: uris.GRAPHQL must be a URL this emulator serves, got {graphql_uri:?}"
    );
    let key = appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the target's key"})),
    )
    .await;
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(SCHEMA)})),
    )
    .await;
    let deadline = Instant::now() + BUDGET;
    loop {
        let settled =
            appsync_ok(router, "GET", &format!("/v1/apis/{api_id}/schemacreation"), None).await;
        if settled["status"].as_str() == Some("SUCCESS") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the schema creation must be performed, last read {settled}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    let role = format!(
        "arn:aws:iam::{}:role/appsync-retry-redirection",
        engine::EMULATOR_ACCOUNT_ID
    );
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            // The role "the system assumes when accessing the data source", as a deployed app
            // names one. IAM holds no policy for it here, which says nothing against the call.
            "serviceRoleArn": role,
            "dynamodbConfig": {"tableName": TABLE, "awsRegion": REGION},
        })),
    )
    .await;
    for (field, request) in [
        ("register", put_template(handler_arn)),
        ("relabel", update_template(handler_arn)),
        ("remove", delete_template(handler_arn)),
    ] {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": request,
                "responseMappingTemplate": RESPONSE_TEMPLATE,
            })),
        )
        .await;
    }
    Api {
        graphql_uri,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The `conditionalCheckFailedHandler` a request object states to have its failed condition
/// decided by `handler_arn`: the strategy that decides it with a function the caller supplies, and
/// that function.
fn custom_handler(handler_arn: &str) -> String {
    format!(
        ",\n    \"conditionalCheckFailedHandler\": {{\n      \"strategy\": \"Custom\",\n      \
         \"lambdaArn\": \"{handler_arn}\"\n    }}"
    )
}

/// The `PutItem` request object a registration renders: the row's key, the stage the call carries,
/// and the condition the write is refused on — the key must not be taken.
fn put_template(handler_arn: &str) -> String {
    let decided = custom_handler(handler_arn);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"PutItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.parcelId)}},\n  \
         \"attributeValues\": {{\"stage\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.stage)}},\n  \
         \"condition\": {{\n    \"expression\": \"attribute_not_exists({KEY_ATTRIBUTE})\"\
         {decided}\n  }}\n}}"
    )
}

/// The `UpdateItem` request object a relabel renders: the change it makes, and the condition it is
/// refused on — the stage the caller believes the item carries.
fn update_template(handler_arn: &str) -> String {
    let decided = custom_handler(handler_arn);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"UpdateItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.parcelId)}},\n  \
         \"update\": {{\n    \"expression\": \"SET #stage = :stage\",\n    \
         \"expressionNames\": {{\"#stage\": \"stage\"}},\n    \
         \"expressionValues\": {{\":stage\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.stage)}}\n  }},\n  \
         \"condition\": {{\n    \"expression\": \"#stage = :expect\",\n    \
         \"expressionNames\": {{\"#stage\": \"stage\"}},\n    \
         \"expressionValues\": {{\":expect\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.expect)}}{decided}\n  }}\n}}"
    )
}

/// The `DeleteItem` request object a removal renders, under the same condition a relabel states.
fn delete_template(handler_arn: &str) -> String {
    let decided = custom_handler(handler_arn);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"DeleteItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.parcelId)}},\n  \
         \"condition\": {{\n    \"expression\": \"#stage = :expect\",\n    \
         \"expressionNames\": {{\"#stage\": \"stage\"}},\n    \
         \"expressionValues\": {{\":expect\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.expect)}}{decided}\n  }}\n}}"
    )
}

/// POST one mutation to the address the API published and answer what it answered.
async fn mutate(
    case: &str,
    api: &Api,
    field: &str,
    id: &str,
    other: &str,
    redirect: &str,
) -> Value {
    let document = json!({
        "query": format!(
            "mutation Drive($parcelId: ID!, $stage: String!, $expect: String!, \
             $redirect: String!, $other: ID!) {{ \
             {field}(parcelId: $parcelId, stage: $stage, expect: $expect, redirect: $redirect, \
             other: $other) {{ parcelId stage note }} }}"
        ),
        "variables": {
            "parcelId": id,
            "stage": "intake",
            "expect": EXPECTED_STAGE,
            "redirect": redirect,
            "other": other,
        },
    });
    let (status, answered) = post_published_uri(
        case,
        &api.graphql_uri,
        &document,
        &[("x-api-key", api.api_key.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the endpoint answers a mutation 200, got {status} and {answered}"
    );
    answered
}

/// One attribute of a row the TABLE holds, as the plain value it carries — so an expectation is
/// written as a client reads it rather than in the attribute values DynamoDB holds it in.
fn plain(item: Option<&Value>, name: &str) -> Value {
    item.and_then(|item| item.get(name))
        .and_then(|held| held.get("S").cloned())
        .unwrap_or(Value::Null)
}

/// The stage and the note a row carries, as a case states them.
fn members(item: Option<&Value>) -> Value {
    json!({"stage": plain(item, "stage"), "note": plain(item, "note")})
}

/// RULE: a retry the handler asks for is performed only where its mapping keeps the write the
/// resolver asked for — the same item, the same operation — and a mapping that moves it is
/// refused with the condition failure, leaving every item as it was.
#[tokio::test]
async fn a_retry_mapping_that_moves_the_write_is_not_performed() {
    let router = build_router();
    create_table(&router).await;
    let handler = create_function(&router, "retry-redirection-handler", HANDLER).await;
    let api = create_api(&router, "appsync-retry-redirections", &handler).await;

    /// One case: the write it makes against a seeded item, what the handler's mapping says about
    /// the members deciding which write a retry is, whether that retry is performed, the members
    /// the item the write addressed holds afterwards — `null` for a key holding no row — and the
    /// members the neighbour holds, which no case may change.
    struct Row {
        case: &'static str,
        field: &'static str,
        redirect: &'static str,
        performed: bool,
        stored: Value,
    }
    let seeded = || json!({"stage": SEEDED_STAGE, "note": Value::Null});
    let retried = || json!({"stage": RETRIED_STAGE, "note": RETRIED_NOTE});
    // The rows differ along the operation the failed write makes and what the mapping says about
    // the key and the operation: nothing, the same value, or another one.
    let rows = [
        Row {
            case: "a put retried from a mapping naming neither the key nor the operation",
            field: "register",
            redirect: "none",
            performed: true,
            stored: retried(),
        },
        Row {
            case: "a put retried from a mapping restating the key it addressed",
            field: "register",
            redirect: "sameKey",
            performed: true,
            stored: retried(),
        },
        Row {
            case: "a put retried from a mapping restating the operation it made",
            field: "register",
            redirect: "sameOperation",
            performed: true,
            stored: retried(),
        },
        Row {
            case: "a put whose mapping names the neighbour's key",
            field: "register",
            redirect: "key",
            performed: false,
            stored: seeded(),
        },
        Row {
            case: "a put whose mapping names another operation",
            field: "register",
            redirect: "operation",
            performed: false,
            stored: seeded(),
        },
        Row {
            case: "an update retried from a mapping naming neither member",
            field: "relabel",
            redirect: "none",
            performed: true,
            stored: retried(),
        },
        Row {
            case: "an update whose mapping names the neighbour's key",
            field: "relabel",
            redirect: "key",
            performed: false,
            stored: seeded(),
        },
        Row {
            case: "an update whose mapping names another operation",
            field: "relabel",
            redirect: "operation",
            performed: false,
            stored: seeded(),
        },
        Row {
            case: "a delete retried from a mapping naming neither member",
            field: "remove",
            redirect: "none",
            performed: true,
            // A performed delete leaves the key holding nothing.
            stored: Value::Null,
        },
        Row {
            case: "a delete whose mapping names the neighbour's key",
            field: "remove",
            redirect: "key",
            performed: false,
            stored: seeded(),
        },
        Row {
            case: "a delete whose mapping names another operation",
            field: "remove",
            redirect: "operation",
            performed: false,
            stored: seeded(),
        },
    ];
    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let addressed = format!("p-{at}");
        let neighbour = format!("q-{at}");
        seed(&router, &addressed, SEEDED_STAGE).await;
        seed(&router, &neighbour, NEIGHBOUR_STAGE).await;

        let answered = mutate(case, &api, row.field, &addressed, &neighbour, row.redirect).await;
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        if row.performed {
            assert!(
                answered.get("errors").is_none(),
                "case {case:?}: expected the field to report no error, got {answered}"
            );
        } else {
            assert_eq!(
                errors.len(),
                1,
                "case {case:?}: expected exactly one field error, got {answered}"
            );
            let error = &errors[0];
            assert_eq!(
                error["errorType"].as_str(),
                Some(CONDITION_ERROR_TYPE),
                "case {case:?}: expected the class of the condition failure, got {answered}"
            );
            assert_eq!(
                error["path"],
                json!([row.field]),
                "case {case:?}: expected the error at the field's own path, got {answered}"
            );
            let message = error["message"].as_str().unwrap_or_default();
            let opening = format!("{CONDITION_MESSAGE}{RELAYED_DETAIL_OPENING}");
            assert!(
                message.starts_with(&opening),
                "case {case:?}: expected the message to open {opening:?}, got {message:?}"
            );
            assert!(
                message.ends_with(HANDLING_FAILED),
                "case {case:?}: expected the message to end {HANDLING_FAILED:?}, got {message:?}"
            );
            // Everything between the two is the request id of the refused call, and nothing else:
            // one identifier, with no further clause around it.
            let request_id = message
                .strip_prefix(&opening)
                .and_then(|rest| rest.strip_suffix(HANDLING_FAILED))
                .and_then(|rest| rest.strip_suffix(')'))
                .unwrap_or_default();
            assert!(
                !request_id.is_empty() && !request_id.contains(' '),
                "case {case:?}: expected one request id between the clause and the sentence, got \
                 {request_id:?} in {message:?}"
            );
            assert!(
                answered["data"][row.field].is_null(),
                "case {case:?}: expected the field to resolve to null, got {answered}"
            );
        }
        // What the field ANSWERED, where it answered a row at all, is what the write left.
        if row.performed && !row.stored.is_null() {
            let carried = json!({
                "stage": answered["data"][row.field]["stage"].clone(),
                "note": answered["data"][row.field]["note"].clone(),
            });
            assert_eq!(
                carried, row.stored,
                "case {case:?}: expected the field to answer {}, got {answered}",
                row.stored
            );
        }
        let item = held(&router, &addressed).await;
        if row.stored.is_null() {
            assert!(
                item.is_none(),
                "case {case:?}: expected the key to hold nothing, got {item:?}"
            );
        } else {
            let kept = members(item.as_ref());
            assert_eq!(
                kept, row.stored,
                "case {case:?}: expected the table to hold {} for the item the write addressed, \
                 got {item:?}",
                row.stored
            );
        }
        // The neighbour is the item a redirected mapping named, and no case writes it: a retry is
        // the write the resolver asked for, which never addressed it.
        let kept = members(held(&router, &neighbour).await.as_ref());
        let untouched = json!({"stage": NEIGHBOUR_STAGE, "note": Value::Null});
        assert_eq!(
            kept, untouched,
            "case {case:?}: expected the neighbour to keep {untouched}, got {kept}"
        );
    }
}
