// SPDX-License-Identifier: CC0-1.0

//! What becomes of a single-item write of an AppSync `AMAZON_DYNAMODB` data source whose
//! CONDITION did not hold — end to end over the real `MultiServiceRouter`, with AppSync,
//! DynamoDB, Lambda, IAM and CloudFormation mounted on one engine.
//!
//! RULE 1 — a write whose condition did not hold is not reported before the handler the request
//! object named for exactly that failure has decided it. The `condition` a request object states
//! says what becomes of such a failure in its `conditionalCheckFailedHandler`, and the strategy
//! `Custom` names the `lambdaArn` of the function that decides it. That function is INVOKED with
//! the request object the write was built from (`requestMapping`) and the item the table holds
//! now (`currentValue`), beside the field's arguments, who is making the write and which resolver
//! of which table it is of — and its verdict decides: `retry` makes the write AGAIN from the
//! mapping the handler answered with, `discard` reports the mutation a success answering the row
//! the table holds, and every other answer — the rejection among them — leaves the write the
//! refusal its own service worded. A write whose condition names no such function is reported as
//! that refusal too, and a retry whose own condition does not hold is refused as the write it is
//! rather than handed back to the handler.
//!
//! RULE 2 — the verdict a resolver's `syncConfig` conflict handler answers a VERSION conflict
//! with is weighed against the write it is a verdict on: a resolution supplies the row to write
//! in place of the row the write would have made, so answered for a conflicting DELETE — which
//! makes no row — it is no verdict on that write at all, and the field reports the handler's
//! answer as the malformed one it is rather than turning the removal into a write.
//!
//! Four services have to agree for either to hold — DynamoDB holds the rows and refuses the
//! conditional write, Lambda runs the handler, CloudFormation archives it into the deployment
//! package it is created from, and AppSync runs the resolver and decides the failure — so this is
//! the target that can pin them. Every write a case makes through the published endpoint is read
//! back through DynamoDB's OWN api, so what a field reports is what that service holds.
//!
//! The rows span what the rules generalise over: the operation the request object names
//! (`PutItem`, `UpdateItem`, `DeleteItem`), the verdict the handler answers (`retry`, `discard`,
//! `reject`, a resolution), whether the write names a handler at all, and whether the row the
//! table holds is already the row the write would have left.
//!
//! The row a `discard` answers is the row the TABLE holds rather than anything of the write it
//! replaces, so it is driven over what that row can be too: one carrying an attribute the write
//! never wrote, which the field answers, and a key holding NO row, which the field answers
//! nothing for — both with the table left exactly as the failed write found it.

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
const TABLE: &str = "appsync-claimed-cards";
const KEY_ATTRIBUTE: &str = "id";

/// The two data sources the fields resolve against: the plain one, whose writes are refused on
/// exactly the grounds each request states, and the one configured for versioned items ("set to
/// TRUE to use Conflict Detection and Resolution with this data source",
/// `DynamodbDataSourceConfig$versioned`), whose version comparison RULE 2 is about.
const DATA_SOURCE: &str = "cards";
const VERSIONED_DATA_SOURCE: &str = "versionedCards";

/// The `version` every request object of this target states, as the AppSync DynamoDB resolver
/// reference writes it.
const REQUEST_VERSION: &str = "2018-05-29";

/// The system attribute AppSync owns on an item of a versioned data source.
const VERSION_ATTRIBUTE: &str = "_version";

/// The class and the sentence DynamoDB refuses a write whose condition did not hold with, as the
/// field reports them: the service the call was made to, and the class of the exception its
/// client raised.
const CONDITION_ERROR_TYPE: &str = "DynamoDB:ConditionalCheckFailedException";
const CONDITION_MESSAGE: &str = "The conditional request failed";

/// The class and the sentence a conflict handler's answer that is no verdict on the write it was
/// invoked for is reported with.
const MALFORMED_ERROR_TYPE: &str = "ConflictError";
const MALFORMED_MESSAGE: &str = "Conflict handler returned a malformed response.";

/// The class and the sentence a conflict the handler REJECTED is reported with.
const CONFLICT_ERROR_TYPE: &str = "ConflictUnhandled";
const CONFLICT_MESSAGE: &str = "Conflict resolver rejects mutation.";

/// The version a stale write states: one no row of this target ever reaches, so the mismatch is
/// the only reason such a write is a conflict.
const STALE_VERSION: i64 = 99;

/// How long a poll loop waits for a state another service owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host reaches a
/// transition.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The attribute the handler's own mapping writes, carrying the label the row held when the
/// handler was invoked — a value only a retry made from that mapping can leave.
const RETRIED_OVER_ATTRIBUTE: &str = "retriedOver";

/// The attribute a resolution the version handler supplied writes.
const RESOLVED_BY_ATTRIBUTE: &str = "resolvedBy";

/// The schema every API of this target is created with.
const SCHEMA: &str = "\
type Card {\n  id: String\n  label: String\n  retriedOver: String\n  resolvedBy: String\n  \
  _version: Int\n  _deleted: Boolean\n}\n\
\n\
type Query {\n  card(id: String): Card\n}\n\
\n\
type Mutation {\n  \
  seed(id: String, label: String): Card\n  \
  claim(id: String, label: String, verdict: String): Card\n  \
  claimUnhandled(id: String, label: String, verdict: String): Card\n  \
  grab(id: String, label: String, verdict: String): Card\n  \
  edit(id: String, label: String, expect: String, verdict: String): Card\n  \
  drop(id: String, expect: String, verdict: String): Card\n  \
  seedVersioned(id: String, label: String): Card\n  \
  editStale(id: String, label: String, expected: Int, verdict: String): Card\n  \
  dropStale(id: String, expected: Int, verdict: String): Card\n}\n";

/// The one handler every resolver of this target names, which answers the verdict the field's own
/// `verdict` argument asks for — so one function serves every row and the arguments it is handed
/// are what decide its answer.
///
/// The mapping it answers a RETRY with is composed from the two members the event of a failed
/// CONDITION carries: the request object the write was built from, which says which operation is
/// being retried, and the item the table holds — whose label it writes into the row, so a row
/// carrying it is proof the retry was made from the handler's mapping and that the handler was
/// shown the stored row. Every member is read with a default, so the function answers the event
/// of a VERSION conflict too, which carries the row the server holds under its own name.
const HANDLER: &str = r##"
def handler(event, context):
    arguments = event.get("arguments") or {}
    mapping = event.get("requestMapping") or {}
    current = event.get("currentValue") or {}
    existing = event.get("existingItem") or {}
    verdict = arguments.get("verdict") or "reject"
    if verdict == "discard":
        return {"action": "discard"}
    if verdict == "resolve":
        resolved = dict(existing)
        resolved["label"] = arguments.get("label") or ""
        resolved["resolvedBy"] = "handler"
        return {"action": "RESOLVE", "item": resolved}
    if verdict != "retry":
        return {"action": "reject"}
    held = (current.get("label") or {}).get("S") or ""
    label = arguments.get("label") or ""
    operation = mapping.get("operation") or ""
    if operation == "PutItem":
        return {
            "action": "retry",
            "retryMapping": {
                "condition": None,
                "attributeValues": {
                    "label": {"S": label},
                    "retriedOver": {"S": held},
                },
            },
        }
    if operation == "UpdateItem":
        return {
            "action": "retry",
            "retryMapping": {
                "condition": None,
                "update": {
                    "expression": "SET #label = :label, #over = :over",
                    "expressionNames": {"#label": "label", "#over": "retriedOver"},
                    "expressionValues": {
                        ":label": {"S": label},
                        ":over": {"S": held},
                    },
                },
            },
        }
    if operation == "DeleteItem":
        return {"action": "retry", "retryMapping": {"condition": None}}
    return {"action": "reject"}
"##;

/// The verdict of the version handler that supplies a replacement row, as the conflict-detection
/// reference writes it, beside the one that rejects the write.
const RESOLVE_VERDICT: &str = "resolve";
const REJECT_VERDICT: &str = "reject";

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

/// Create the API with an API key, install [`SCHEMA`], attach both data sources and one resolver
/// per mutation.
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
        "arn:aws:iam::{}:role/appsync-condition-handler",
        engine::EMULATOR_ACCOUNT_ID
    );
    for (source, versioned) in [(DATA_SOURCE, false), (VERSIONED_DATA_SOURCE, true)] {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                // The role "the system assumes when accessing the data source", as a deployed
                // app names one. IAM holds no policy for it here, which says nothing against
                // the call.
                "serviceRoleArn": role,
                "dynamodbConfig": {
                    "tableName": TABLE,
                    "awsRegion": REGION,
                    "versioned": versioned,
                },
            })),
        )
        .await;
    }
    for resolver in resolvers(handler_arn) {
        let mut body = json!({
            "fieldName": resolver.field,
            "kind": "UNIT",
            "dataSourceName": resolver.data_source,
            "requestMappingTemplate": resolver.request,
            "responseMappingTemplate": RESPONSE_TEMPLATE,
        });
        if let Some(sync) = resolver.sync_config {
            body["syncConfig"] = sync;
        }
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(body),
        )
        .await;
    }
    Api {
        graphql_uri,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// One resolver of this target: the field it is attached to, the data source it resolves against,
/// the request mapping template that defines it and the `syncConfig` it carries.
struct Resolver {
    field: &'static str,
    data_source: &'static str,
    request: String,
    sync_config: Option<Value>,
}

/// The response half every resolver shares: a step whose data source did not answer is re-raised
/// as the error of the field — its sentence, its class and the value it carried — and every other
/// step answers what the call came to.
const RESPONSE_TEMPLATE: &str = "#if($ctx.error)\n  \
                                 $util.error($ctx.error.message, $ctx.error.type, $ctx.result)\n\
                                 #end\n$util.toJson($ctx.result)";

/// Every resolver the API carries: the three writes a condition can fail on, each naming the
/// handler that decides that failure, one that names none, and the two writes a stale VERSION
/// makes a conflict of.
fn resolvers(handler_arn: &str) -> Vec<Resolver> {
    // "The Conflict Resolution strategy to perform in the event of a conflict" that resolves one
    // "with an Lambda function supplied in the `LambdaConflictHandlerConfig`", over the detection
    // that compares versions (`smithy_query(query="shape",
    // shape="SyncConfig,ConflictHandlerType,ConflictDetectionType")`).
    let version_handler = || {
        Some(json!({
            "conflictDetection": "VERSION",
            "conflictHandler": "LAMBDA",
            "lambdaConflictHandlerConfig": {"lambdaConflictHandlerArn": handler_arn},
        }))
    };
    vec![
        Resolver {
            field: "seed",
            data_source: DATA_SOURCE,
            request: put_template(None),
            sync_config: None,
        },
        Resolver {
            field: "claim",
            data_source: DATA_SOURCE,
            request: put_template(Some(handler_arn)),
            sync_config: None,
        },
        Resolver {
            field: "claimUnhandled",
            data_source: DATA_SOURCE,
            request: put_template(None),
            sync_config: None,
        },
        Resolver {
            field: "grab",
            data_source: DATA_SOURCE,
            request: grab_template(handler_arn),
            sync_config: None,
        },
        Resolver {
            field: "edit",
            data_source: DATA_SOURCE,
            request: update_template(handler_arn),
            sync_config: None,
        },
        Resolver {
            field: "drop",
            data_source: DATA_SOURCE,
            request: delete_template(handler_arn),
            sync_config: None,
        },
        Resolver {
            field: "seedVersioned",
            data_source: VERSIONED_DATA_SOURCE,
            request: put_template(None),
            sync_config: None,
        },
        Resolver {
            field: "editStale",
            data_source: VERSIONED_DATA_SOURCE,
            request: stale_update_template(),
            sync_config: version_handler(),
        },
        Resolver {
            field: "dropStale",
            data_source: VERSIONED_DATA_SOURCE,
            request: stale_delete_template(),
            sync_config: version_handler(),
        },
    ]
}

/// The `conditionalCheckFailedHandler` a request object states to have its failed condition
/// decided by `handler_arn`: the strategy that decides it with a function the caller supplies,
/// and that function.
fn custom_handler(handler_arn: &str) -> String {
    format!(
        ",\n    \"conditionalCheckFailedHandler\": {{\n      \"strategy\": \"Custom\",\n      \
         \"lambdaArn\": \"{handler_arn}\"\n    }}"
    )
}

/// The `PutItem` request object a claim renders: the row's key, the label the call carries, and
/// the condition the write is to be refused on — the key must not be taken — whose failure
/// `handler_arn` decides where the case names one.
fn put_template(handler_arn: Option<&str>) -> String {
    put_conditioned_on(&format!("attribute_not_exists({KEY_ATTRIBUTE})"), handler_arn)
}

/// The `PutItem` request object a grab renders: the same row a claim writes, under the OPPOSITE
/// condition — the key must already hold a row — so the write a free key refuses is one the
/// handler is shown no stored row for.
fn grab_template(handler_arn: &str) -> String {
    put_conditioned_on(
        &format!("attribute_exists({KEY_ATTRIBUTE})"),
        Some(handler_arn),
    )
}

/// The `PutItem` request object a write conditioned on `expression` renders: the row's key, the
/// label the call carries, and that condition, whose failure `handler_arn` decides where the case
/// names one.
fn put_conditioned_on(expression: &str, handler_arn: Option<&str>) -> String {
    let decided = handler_arn.map_or_else(String::new, custom_handler);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"PutItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"attributeValues\": {{\n    \
         \"label\": $util.dynamodb.toDynamoDBJson($ctx.args.label)\n  }},\n  \
         \"condition\": {{\n    \
         \"expression\": \"{expression}\"{decided}\n  }}\n}}"
    )
}

/// The `UpdateItem` request object an edit renders: the change it makes, and the condition it is
/// refused on — the label the caller believes the row carries — whose failure `handler_arn`
/// decides.
fn update_template(handler_arn: &str) -> String {
    let decided = custom_handler(handler_arn);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"UpdateItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"update\": {{\n    \"expression\": \"SET #label = :label\",\n    \
         \"expressionNames\": {{\"#label\": \"label\"}},\n    \
         \"expressionValues\": {{\":label\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.label)}}\n  }},\n  \
         \"condition\": {{\n    \"expression\": \"#label = :expect\",\n    \
         \"expressionNames\": {{\"#label\": \"label\"}},\n    \
         \"expressionValues\": {{\":expect\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.expect)}}{decided}\n  }}\n}}"
    )
}

/// The `DeleteItem` request object a drop renders, under the same condition an edit states.
fn delete_template(handler_arn: &str) -> String {
    let decided = custom_handler(handler_arn);
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"DeleteItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"condition\": {{\n    \"expression\": \"#label = :expect\",\n    \
         \"expressionNames\": {{\"#label\": \"label\"}},\n    \
         \"expressionValues\": {{\":expect\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.expect)}}{decided}\n  }}\n}}"
    )
}

/// The `UpdateItem` request object a stale edit renders: the change it makes, and the version the
/// caller believes is current — which is what makes the write a conflict.
fn stale_update_template() -> String {
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"UpdateItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"update\": {{\n    \"expression\": \"SET #label = :label\",\n    \
         \"expressionNames\": {{\"#label\": \"label\"}},\n    \
         \"expressionValues\": {{\":label\": \
         $util.dynamodb.toDynamoDBJson($ctx.args.label)}}\n  }},\n  \
         \"{VERSION_ATTRIBUTE}\": $ctx.args.expected\n}}"
    )
}

/// The `DeleteItem` request object a stale drop renders: the row it addresses and the version the
/// caller states.
fn stale_delete_template() -> String {
    format!(
        "{{\n  \"version\": \"{REQUEST_VERSION}\",\n  \"operation\": \"DeleteItem\",\n  \
         \"key\": {{\"{KEY_ATTRIBUTE}\": $util.dynamodb.toDynamoDBJson($ctx.args.id)}},\n  \
         \"{VERSION_ATTRIBUTE}\": $ctx.args.expected\n}}"
    )
}

/// POST one mutation to the address the API published and answer what it answered.
async fn mutate(case: &str, api: &Api, field: &str, arguments: &Value) -> Value {
    let document = document(field, arguments);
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

/// The document a client POSTs to drive `field`, with one variable per argument the case states.
fn document(field: &str, arguments: &Value) -> Value {
    let declared: Vec<String> = arguments
        .as_object()
        .map(|given| {
            given
                .iter()
                .map(|(name, value)| format!("${name}: {}", variable_type(value)))
                .collect()
        })
        .unwrap_or_default();
    let passed: Vec<String> = arguments
        .as_object()
        .map(|given| given.keys().map(|name| format!("{name}: ${name}")).collect())
        .unwrap_or_default();
    json!({
        "query": format!(
            "mutation Drive({}) {{ {field}({}) {{ id label {RETRIED_OVER_ATTRIBUTE} \
             {RESOLVED_BY_ATTRIBUTE} {VERSION_ATTRIBUTE} }} }}",
            declared.join(", "),
            passed.join(", "),
        ),
        "variables": arguments.clone(),
    })
}

/// The GraphQL type the variable carrying `value` is declared as, which the schema's own argument
/// types decide.
fn variable_type(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "Int",
        _ => "String",
    }
}

/// The `errors` a result reports, as the `(errorType, sentence)` pairs its entries state.
///
/// A refusal the CALLED service answered is relayed with that service's own sentence followed by
/// the envelope naming the call it came from — `(Service: …, Status Code: …, Request ID: …)
/// (SDK Attempt Count: …)` — whose request id belongs to that one call and so is a value of the
/// run. A row therefore states the SENTENCE, and the envelope is asserted on its own
/// ([`relayed_envelopes`]).
fn reported(answered: &Value) -> Vec<(String, String)> {
    answered["errors"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    (
                        entry["errorType"].as_str().unwrap_or_default().to_string(),
                        sentence(entry["message"].as_str().unwrap_or_default()),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The sentence one error states, without the envelope a relayed refusal carries after it.
fn sentence(message: &str) -> String {
    message
        .split_once(RELAYED_ENVELOPE_OPENING)
        .map_or(message, |(stated, _)| stated)
        .to_string()
}

/// Whether every error the CALLED service answered carries the envelope naming the call it came
/// from: which service answered, with what status, under which request id and after how many
/// attempts — the detail a client recovers the HTTP status and the upstream service from.
fn relayed_envelopes(answered: &Value) -> bool {
    answered["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| {
            entry["errorType"]
                .as_str()
                .is_some_and(|class| class.starts_with(ANSWERED_ERROR_TYPE_PREFIX))
        })
        .all(|entry| {
            let message = entry["message"].as_str().unwrap_or_default();
            message.contains(RELAYED_ENVELOPE_OPENING)
                && message.ends_with(") (SDK Attempt Count: 1)")
        })
}

/// The clause the relayed envelope opens with, which is where the called service's own sentence
/// ends.
const RELAYED_ENVELOPE_OPENING: &str = " (Service: DynamoDb, Status Code: 400, Request ID: ";

/// The prefix the `errorType` of a refusal the CALLED service answered carries.
const ANSWERED_ERROR_TYPE_PREFIX: &str = "DynamoDB:";

/// One attribute of a row the TABLE holds, as the plain value it carries — so an expectation is
/// written as a client reads it rather than in the attribute values DynamoDB holds it in.
fn plain(item: Option<&Value>, name: &str) -> Value {
    let Some(held) = item.and_then(|item| item.get(name)) else {
        return Value::Null;
    };
    if let Some(text) = held.get("S") {
        return text.clone();
    }
    if let Some(count) = held.get("N").and_then(Value::as_str) {
        return count.parse::<i64>().map_or(Value::Null, |count| json!(count));
    }
    if let Some(flag) = held.get("BOOL") {
        return flag.clone();
    }
    held.clone()
}

/// The members of the row the table holds that a case states an expectation about.
fn stored_members(item: Option<&Value>, expected: &Value) -> Value {
    let named = expected.as_object().cloned().unwrap_or_default();
    Value::Object(
        named
            .keys()
            .map(|name| (name.clone(), plain(item, name)))
            .collect(),
    )
}

/// The members of the field's own answer a case states an expectation about.
fn answered_members(answered: &Value, field: &str, expected: &Value) -> Value {
    let named = expected.as_object().cloned().unwrap_or_default();
    Value::Object(
        named
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    answered["data"][field]
                        .get(name)
                        .cloned()
                        .unwrap_or(Value::Null),
                )
            })
            .collect(),
    )
}

/// RULE 1: a write whose condition did not hold is decided by the handler its own request object
/// named, and by nothing else.
#[tokio::test]
async fn a_failed_condition_is_decided_by_the_handler_the_request_object_named() {
    let router = build_router();
    create_table(&router).await;
    let handler = create_function(&router, "condition-failure-handler", HANDLER).await;
    let api = create_api(&router, "appsync-condition-failures", &handler).await;

    /// One case: the write it makes against a row seeded under the label `seeded`, the errors the
    /// field reports, the members its answer carries and the members the row the table holds
    /// carries afterwards.
    struct Row {
        case: &'static str,
        field: &'static str,
        arguments: Value,
        errors: Vec<(&'static str, &'static str)>,
        answered: Value,
        stored: Value,
    }
    let refused = || vec![(CONDITION_ERROR_TYPE, CONDITION_MESSAGE)];
    // The rows differ along the operation the request object names, the verdict the handler
    // answers, whether the write names a handler at all, and whether the row the table holds is
    // already the row the write would have left.
    let rows = vec![
        Row {
            case: "a put whose key is taken, retried from the handler's mapping",
            field: "claim",
            arguments: json!({"label": "owner", "verdict": "retry"}),
            errors: vec![],
            answered: json!({"label": "owner", RETRIED_OVER_ATTRIBUTE: "seeded"}),
            stored: json!({"label": "owner", RETRIED_OVER_ATTRIBUTE: "seeded"}),
        },
        Row {
            case: "a put whose key is taken, discarded",
            field: "claim",
            arguments: json!({"label": "intruder", "verdict": "discard"}),
            errors: vec![],
            answered: json!({"label": "seeded", RETRIED_OVER_ATTRIBUTE: Value::Null}),
            stored: json!({"label": "seeded", RETRIED_OVER_ATTRIBUTE: Value::Null}),
        },
        Row {
            case: "a put whose key is taken, rejected",
            field: "claim",
            arguments: json!({"label": "intruder", "verdict": "reject"}),
            errors: refused(),
            answered: json!({"label": Value::Null}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "a put whose key is taken, naming no handler at all",
            field: "claimUnhandled",
            arguments: json!({"label": "intruder", "verdict": "retry"}),
            errors: refused(),
            answered: json!({"label": Value::Null}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "a put repeating the row the table already holds",
            field: "claim",
            // The handler would REJECT this one, so a success is proof it was never consulted:
            // the work the caller asked for is already done.
            arguments: json!({"label": "seeded", "verdict": "reject"}),
            errors: vec![],
            answered: json!({"label": "seeded"}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "an update whose condition does not hold, retried from the handler's mapping",
            field: "edit",
            arguments: json!({"label": "edited", "expect": "stale", "verdict": "retry"}),
            errors: vec![],
            answered: json!({"label": "edited", RETRIED_OVER_ATTRIBUTE: "seeded"}),
            stored: json!({"label": "edited", RETRIED_OVER_ATTRIBUTE: "seeded"}),
        },
        Row {
            case: "an update whose condition does not hold, discarded",
            field: "edit",
            arguments: json!({"label": "edited", "expect": "stale", "verdict": "discard"}),
            errors: vec![],
            answered: json!({"label": "seeded"}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "an update whose condition does not hold, rejected",
            field: "edit",
            arguments: json!({"label": "edited", "expect": "stale", "verdict": "reject"}),
            errors: refused(),
            answered: json!({"label": Value::Null}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "an update whose condition holds, which no handler is consulted for",
            field: "edit",
            arguments: json!({"label": "edited", "expect": "seeded", "verdict": "reject"}),
            errors: vec![],
            answered: json!({"label": "edited"}),
            stored: json!({"label": "edited"}),
        },
        Row {
            case: "a delete whose condition does not hold, retried from the handler's mapping",
            field: "drop",
            arguments: json!({"expect": "stale", "verdict": "retry"}),
            // A delete answers the row it removed, and the row is gone from the table.
            errors: vec![],
            answered: json!({"label": "seeded"}),
            stored: json!({"label": Value::Null}),
        },
        Row {
            case: "a delete whose condition does not hold, discarded",
            field: "drop",
            arguments: json!({"expect": "stale", "verdict": "discard"}),
            errors: vec![],
            answered: json!({"label": "seeded"}),
            stored: json!({"label": "seeded"}),
        },
        Row {
            case: "a delete whose condition does not hold, rejected",
            field: "drop",
            arguments: json!({"expect": "stale", "verdict": "reject"}),
            errors: refused(),
            answered: json!({"label": Value::Null}),
            stored: json!({"label": "seeded"}),
        },
    ];
    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let id = format!("card-{at}");
        let seeded = mutate(
            case,
            &api,
            "seed",
            &json!({"id": id.clone(), "label": "seeded"}),
        )
        .await;
        assert_eq!(
            reported(&seeded),
            Vec::<(String, String)>::new(),
            "case {case:?}: the row the case is driven against must be seeded, got {seeded}"
        );

        let mut arguments = row.arguments.clone();
        arguments["id"] = json!(id.clone());
        let answered = mutate(case, &api, row.field, &arguments).await;
        let expected: Vec<(String, String)> = row
            .errors
            .iter()
            .map(|(class, message)| ((*class).to_string(), (*message).to_string()))
            .collect();
        assert_eq!(
            reported(&answered),
            expected,
            "case {case:?}: expected the field to report {expected:?}, got {answered}"
        );
        assert!(
            relayed_envelopes(&answered),
            "case {case:?}: a refusal the table answered states the envelope naming the call it \
             came from, got {answered}"
        );
        let carried = answered_members(&answered, row.field, &row.answered);
        assert_eq!(
            carried, row.answered,
            "case {case:?}: expected the field to answer {}, got {answered}",
            row.answered
        );
        let item = held(&router, &id).await;
        let kept = stored_members(item.as_ref(), &row.stored);
        assert_eq!(
            kept, row.stored,
            "case {case:?}: expected the table to hold {}, got {item:?}",
            row.stored
        );
    }
}

/// RULE 1, for the DISCARD verdict in particular: the row such a verdict answers is the row the
/// TABLE holds, whatever that row is — the attributes the attempted write never carried among
/// them, and no row at all where the key holds none.
#[tokio::test]
async fn a_discarded_condition_failure_answers_the_row_the_table_holds() {
    let router = build_router();
    create_table(&router).await;
    let handler = create_function(&router, "discard-verdict-handler", HANDLER).await;
    let api = create_api(&router, "appsync-discarded-failures", &handler).await;

    /// One case: whether the row the write addresses is seeded at all, the attribute written
    /// OUTSIDE the resolver before the write is made, the write itself, the errors the field
    /// reports, the answer it carries — `null` for a field answering no row — and the row the
    /// table holds afterwards, `null` for a key holding none.
    struct Row {
        case: &'static str,
        field: &'static str,
        seeded: bool,
        outside: Option<&'static str>,
        arguments: Value,
        errors: Vec<(&'static str, &'static str)>,
        answered: Value,
        stored: Value,
    }
    let refused = || vec![(CONDITION_ERROR_TYPE, CONDITION_MESSAGE)];
    // The rows differ along whether the key holds a row at all, which attributes that row carries
    // beyond the ones the write would have left, and the verdict the handler answers.
    let rows = [
        Row {
            case: "a taken key discarded over a row carrying an attribute the write never wrote",
            field: "claim",
            seeded: true,
            outside: Some("outside"),
            arguments: json!({"label": "intruder", "verdict": "discard"}),
            errors: vec![],
            answered: json!({"label": "seeded", RETRIED_OVER_ATTRIBUTE: "outside"}),
            stored: json!({"label": "seeded", RETRIED_OVER_ATTRIBUTE: "outside"}),
        },
        Row {
            case: "that same failure rejected",
            field: "claim",
            seeded: true,
            outside: Some("outside"),
            arguments: json!({"label": "intruder", "verdict": "reject"}),
            errors: refused(),
            answered: Value::Null,
            stored: json!({"label": "seeded", RETRIED_OVER_ATTRIBUTE: "outside"}),
        },
        Row {
            case: "a write requiring a key the table holds nothing for, discarded",
            field: "grab",
            seeded: false,
            outside: None,
            arguments: json!({"label": "claimant", "verdict": "discard"}),
            errors: vec![],
            answered: Value::Null,
            stored: Value::Null,
        },
        Row {
            case: "that same failure rejected",
            field: "grab",
            seeded: false,
            outside: None,
            arguments: json!({"label": "claimant", "verdict": "reject"}),
            errors: refused(),
            answered: Value::Null,
            stored: Value::Null,
        },
        Row {
            case: "a write requiring a key the table does hold, which no handler is consulted for",
            field: "grab",
            seeded: true,
            outside: Some("outside"),
            // The handler would discard this one, so the row the write leaves is proof it was
            // never consulted: the condition held and the write was made.
            arguments: json!({"label": "claimant", "verdict": "discard"}),
            errors: vec![],
            answered: json!({"label": "claimant", RETRIED_OVER_ATTRIBUTE: Value::Null}),
            stored: json!({"label": "claimant", RETRIED_OVER_ATTRIBUTE: Value::Null}),
        },
    ];

    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let id = format!("discarded-card-{at}");
        if row.seeded {
            let seeded = mutate(
                case,
                &api,
                "seed",
                &json!({"id": id.clone(), "label": "seeded"}),
            )
            .await;
            assert_eq!(
                reported(&seeded),
                Vec::<(String, String)>::new(),
                "case {case:?}: the row the case is driven against must be seeded, got {seeded}"
            );
        }
        // An attribute no resolver of this target writes, put on the row through DynamoDB's own
        // api: the write the case makes does not carry it, so a field answering it answers the
        // row the TABLE holds rather than the row the write would have left.
        if let Some(written) = row.outside {
            dynamodb_ok(
                &router,
                "UpdateItem",
                json!({
                    "TableName": TABLE,
                    "Key": {KEY_ATTRIBUTE: {"S": id.clone()}},
                    "UpdateExpression": "SET #over = :over",
                    "ExpressionAttributeNames": {"#over": RETRIED_OVER_ATTRIBUTE},
                    "ExpressionAttributeValues": {":over": {"S": written}},
                }),
            )
            .await;
        }

        let mut arguments = row.arguments.clone();
        arguments["id"] = json!(id.clone());
        let answered = mutate(case, &api, row.field, &arguments).await;
        let expected: Vec<(String, String)> = row
            .errors
            .iter()
            .map(|(class, message)| ((*class).to_string(), (*message).to_string()))
            .collect();
        assert_eq!(
            reported(&answered),
            expected,
            "case {case:?}: expected the field to report {expected:?}, got {answered}"
        );
        assert!(
            relayed_envelopes(&answered),
            "case {case:?}: a refusal the table answered states the envelope naming the call it \
             came from, got {answered}"
        );
        if row.answered.is_null() {
            assert!(
                answered["data"][row.field].is_null(),
                "case {case:?}: expected the field to answer no row, got {answered}"
            );
        } else {
            let carried = answered_members(&answered, row.field, &row.answered);
            assert_eq!(
                carried, row.answered,
                "case {case:?}: expected the field to answer {}, got {answered}",
                row.answered
            );
        }
        let item = held(&router, &id).await;
        if row.stored.is_null() {
            assert!(
                item.is_none(),
                "case {case:?}: expected the key to hold nothing, got {item:?}"
            );
        } else {
            let kept = stored_members(item.as_ref(), &row.stored);
            assert_eq!(
                kept, row.stored,
                "case {case:?}: expected the table to hold {}, got {item:?}",
                row.stored
            );
        }
    }
}

/// RULE 2: the row a resolution supplies is a verdict only a write that MAKES a row can take.
#[tokio::test]
async fn a_resolution_answered_for_a_delete_is_a_malformed_handler_answer() {
    let router = build_router();
    create_table(&router).await;
    let handler = create_function(&router, "version-conflict-handler", HANDLER).await;
    let api = create_api(&router, "appsync-version-conflicts", &handler).await;

    /// One case: the write it makes against a row the versioned data source seeded at version 1,
    /// the errors the field reports and the label the row carries afterwards.
    struct Row {
        case: &'static str,
        field: &'static str,
        verdict: &'static str,
        errors: Vec<(&'static str, &'static str)>,
        stored: Value,
    }
    // The rows differ along the write the conflict is of — one that makes a row and one that
    // removes it — and the verdict the handler answers.
    let rows = [
        Row {
            case: "a stale update the handler resolves, which supplies the row to write",
            field: "editStale",
            verdict: RESOLVE_VERDICT,
            errors: vec![],
            stored: json!({
                "label": "resolved",
                RESOLVED_BY_ATTRIBUTE: "handler",
                VERSION_ATTRIBUTE: 2,
            }),
        },
        Row {
            case: "a stale delete the handler resolves, which has no row to replace",
            field: "dropStale",
            verdict: RESOLVE_VERDICT,
            errors: vec![(MALFORMED_ERROR_TYPE, MALFORMED_MESSAGE)],
            stored: json!({
                "label": "seeded",
                RESOLVED_BY_ATTRIBUTE: Value::Null,
                VERSION_ATTRIBUTE: 1,
            }),
        },
        Row {
            case: "a stale delete the handler rejects",
            field: "dropStale",
            verdict: REJECT_VERDICT,
            errors: vec![(CONFLICT_ERROR_TYPE, CONFLICT_MESSAGE)],
            stored: json!({
                "label": "seeded",
                RESOLVED_BY_ATTRIBUTE: Value::Null,
                VERSION_ATTRIBUTE: 1,
            }),
        },
    ];
    for (at, row) in rows.iter().enumerate() {
        let case = row.case;
        let id = format!("versioned-card-{at}");
        let seeded = mutate(
            case,
            &api,
            "seedVersioned",
            &json!({"id": id.clone(), "label": "seeded"}),
        )
        .await;
        assert_eq!(
            reported(&seeded),
            Vec::<(String, String)>::new(),
            "case {case:?}: the row the case is driven against must be seeded, got {seeded}"
        );

        let mut arguments = json!({"id": id.clone(), "expected": STALE_VERSION});
        arguments["verdict"] = json!(row.verdict);
        if row.field == "editStale" {
            arguments["label"] = json!("resolved");
        }
        let answered = mutate(case, &api, row.field, &arguments).await;
        let expected: Vec<(String, String)> = row
            .errors
            .iter()
            .map(|(class, message)| ((*class).to_string(), (*message).to_string()))
            .collect();
        assert_eq!(
            reported(&answered),
            expected,
            "case {case:?}: expected the field to report {expected:?}, got {answered}"
        );
        assert!(
            relayed_envelopes(&answered),
            "case {case:?}: a refusal the table answered states the envelope naming the call it \
             came from, got {answered}"
        );
        let item = held(&router, &id).await;
        let kept = stored_members(item.as_ref(), &row.stored);
        assert_eq!(
            kept, row.stored,
            "case {case:?}: expected the table to hold {}, got {item:?}",
            row.stored
        );
    }
}
