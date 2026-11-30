// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE a sync configuration's conflict-resolution strategy is refused in, end to
//! end over the restJson1 wire.
//!
//! The rule under test, one level above the one request that filed the issue:
//!
//! > A `conflictHandler` outside the value set `ConflictHandlerType` declares
//! > (`OPTIMISTIC_CONCURRENCY | LAMBDA | AUTOMERGE | NONE`,
//! > `smithy_query(query="shape", shape="ConflictHandlerType")`) is refused by every
//! > operation that writes a sync configuration with AppSync's own `BadRequestException`
//! > (400) carrying the service's fixed sentence about the strategy — naming neither the
//! > member path, nor the permitted set, nor the rejected value — and nothing is written.
//! > Each value the set DOES declare is served.
//!
//! The rows differ along what the rule generalises over: the OPERATION carrying the member
//! (the two that write a function and the two that write a resolver), and WHAT makes the
//! value fall outside the set (an unknown word, a declared value in the wrong case, the
//! empty string, a value of the sibling detection enum, and a value with trailing text).
//! The served rows span the whole declared set, so a refusal is about the value rather than
//! about the operation.
//!
//! The harness (`call`, `router`, `create_api`, `Answer`) is the error-contract suite's.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, create_api, router, Answer};

/// AppSync's own modelled error for a request that is not well formed, and its status:
/// `BadRequestException`, `@httpError(400)`
/// (`smithy_query(query="shape", shape="BadRequestException")`).
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// The sentence AppSync states a `conflictHandler` outside its value set in. Written out
/// here rather than read off the service's own constant, so a change of wording is caught
/// rather than followed.
const CONFLICT_HANDLER_REFUSAL: &str =
    "Conflict Handler specified must be a valid Conflict Handler type.";

/// `ConflictHandlerType`'s whole declared value set, in the order the model lists it.
/// Source: `smithy_query(query="shape", shape="ConflictHandlerType")`.
const CONFLICT_HANDLERS: &[&str] = &["OPTIMISTIC_CONCURRENCY", "LAMBDA", "AUTOMERGE", "NONE"];

/// The values the set does NOT declare, each outside it for a different reason.
const UNDECLARED_HANDLERS: &[(&str, &str)] = &[
    ("an unknown word", "RESOLVE"),
    ("a declared value in lower case", "automerge"),
    ("the empty string", ""),
    ("a value of the detection enum", "VERSION"),
    ("a declared value with trailing text", "NONE_AT_ALL"),
];

/// The data source the served rows resolve against: conflict detection and resolution work
/// on the item versions only a DynamoDB data source keeps, and a RESOLVER needs that data
/// source configured for versioned items ("Set to TRUE to use Conflict Detection and
/// Resolution with this data source", `DynamodbDataSourceConfig$versioned`).
const DATA_SOURCE: &str = "ds_conflict_handler";

/// The type whose field the resolvers below are attached to.
const TYPE: &str = "Query";

/// The smallest VTL definition a function or a resolver can carry, and the function version
/// a VTL function needs.
const REQUEST_TEMPLATE: &str = "{\"version\": \"2018-05-29\"}";
const FUNCTION_VERSION: &str = "2018-05-29";

/// One API holding the versioned DynamoDB data source the rows name.
async fn api_with_versioned_data_source(router: &MultiServiceRouter, name: &str) -> String {
    let api_id = create_api(router, name).await;
    let created = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            "serviceRoleArn": "arn:aws:iam::000000000000:role/service-role/appsync-conflicts",
            "dynamodbConfig": {
                "tableName": "items",
                "awsRegion": "us-east-1",
                "versioned": true,
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case seed the versioned data source: expected 200, got {created:?}"
    );
    api_id
}

/// A sync configuration naming `handler`, with the Lambda conflict handler's own
/// configuration supplied where that is the handler named (the member rule
/// `SyncConfig$conflictHandler` states for it).
fn sync_config(handler: &str) -> Value {
    let mut config = json!({"conflictDetection": "VERSION", "conflictHandler": handler});
    if handler == "LAMBDA" {
        config["lambdaConflictHandlerConfig"] = json!({
            "lambdaConflictHandlerArn":
                "arn:aws:lambda:us-east-1:000000000000:function:resolve_conflicts",
        });
    }
    config
}

/// A `CreateFunction` / `UpdateFunction` body carrying that configuration.
fn function_body(handler: &str) -> Value {
    json!({
        "name": "fn_conflict",
        "dataSourceName": DATA_SOURCE,
        "requestMappingTemplate": REQUEST_TEMPLATE,
        "functionVersion": FUNCTION_VERSION,
        "syncConfig": sync_config(handler),
    })
}

/// A `CreateResolver` / `UpdateResolver` body carrying that configuration, on `field`.
fn resolver_body(field: &str, handler: &str) -> Value {
    json!({
        "fieldName": field,
        "dataSourceName": DATA_SOURCE,
        "requestMappingTemplate": REQUEST_TEMPLATE,
        "syncConfig": sync_config(handler),
    })
}

/// Every operation that writes a sync configuration, as the request that carries one: the
/// label, the method, the path (given the ids of the resources an update addresses) and the
/// body for a handler value.
struct Carrier {
    operation: &'static str,
    path: String,
    body: fn(&str) -> Value,
}

/// A `CreateResolver` / `UpdateResolver` body on the one field the carriers use.
fn carrier_resolver_body(handler: &str) -> Value {
    resolver_body("conflicts", handler)
}

/// The carriers, given the function the updates address and the field the resolvers are
/// attached to.
fn carriers(api_id: &str, function_id: &str) -> Vec<Carrier> {
    vec![
        Carrier {
            operation: "CreateFunction",
            path: format!("/v1/apis/{api_id}/functions"),
            body: function_body,
        },
        Carrier {
            operation: "UpdateFunction",
            path: format!("/v1/apis/{api_id}/functions/{function_id}"),
            body: function_body,
        },
        Carrier {
            operation: "CreateResolver",
            path: format!("/v1/apis/{api_id}/types/{TYPE}/resolvers"),
            body: carrier_resolver_body,
        },
        Carrier {
            operation: "UpdateResolver",
            path: format!("/v1/apis/{api_id}/types/{TYPE}/resolvers/conflicts"),
            body: carrier_resolver_body,
        },
    ]
}

/// RULE: a handler outside the declared set is refused with AppSync's own sentence, by every
/// operation that writes a sync configuration.
#[tokio::test]
async fn an_undeclared_conflict_handler_states_the_services_sentence() {
    let router = router();
    let api_id = api_with_versioned_data_source(&router, "Api_conflict_handler").await;
    // The resources the two updates address, written with a handler the set declares.
    let created = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(function_body(CONFLICT_HANDLERS[0])),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"fixture\": expected CreateFunction 200, got {created:?}"
    );
    let function_id = created.body["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let attached = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{TYPE}/resolvers"),
        Some(carrier_resolver_body(CONFLICT_HANDLERS[0])),
    )
    .await;
    assert_eq!(
        attached.status, 200,
        "case \"fixture\": expected CreateResolver 200, got {attached:?}"
    );

    for carrier in carriers(&api_id, &function_id) {
        for (why, handler) in UNDECLARED_HANDLERS {
            let case = format!("{} with {why} as the conflict handler", carrier.operation);
            let answer: Answer = call(
                &router,
                "POST",
                &carrier.path,
                Some((carrier.body)(handler)),
            )
            .await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (BAD_REQUEST_STATUS, BAD_REQUEST),
                "case {case:?}: expected {BAD_REQUEST_STATUS} {BAD_REQUEST}, got {answer:?}"
            );
            assert_eq!(
                answer.message, CONFLICT_HANDLER_REFUSAL,
                "case {case:?}: expected {CONFLICT_HANDLER_REFUSAL:?}, got {:?}",
                answer.message
            );
            assert!(
                !answer.message.contains("conflictHandler")
                    && !(!handler.is_empty() && answer.message.contains(handler)),
                "case {case:?}: expected the sentence to name neither the member nor the \
                 rejected value, got {answer:?}"
            );
        }
    }

    // The refused writes changed nothing: the function and the resolver still report the
    // handler the fixture wrote.
    for (case, path, member) in [
        (
            "the function after the refused writes",
            format!("/v1/apis/{api_id}/functions/{function_id}"),
            "functionConfiguration",
        ),
        (
            "the resolver after the refused writes",
            format!("/v1/apis/{api_id}/types/{TYPE}/resolvers/conflicts"),
            "resolver",
        ),
    ] {
        let read = call(&router, "GET", &path, None).await;
        assert_eq!(
            read.body[member]["syncConfig"]["conflictHandler"],
            json!(CONFLICT_HANDLERS[0]),
            "case {case:?}: expected the stored handler, got {read:?}"
        );
    }
}

/// RULE's other half: every value the set DOES declare is served, so the rows above are
/// refused for the value rather than for the member.
#[tokio::test]
async fn every_declared_conflict_handler_is_served() {
    let router = router();
    let api_id = api_with_versioned_data_source(&router, "Api_conflict_handler_set").await;

    for handler in CONFLICT_HANDLERS {
        let created = call(
            &router,
            "POST",
            &format!("/v1/apis/{api_id}/functions"),
            Some(function_body(handler)),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case a function with the {handler} conflict handler: expected 200, got {created:?}"
        );
        assert_eq!(
            created.body["functionConfiguration"]["syncConfig"]["conflictHandler"],
            json!(handler),
            "case a function with the {handler} conflict handler: expected the value back, \
             got {created:?}"
        );

        let field = format!("conflicts_{}", handler.to_lowercase());
        let attached = call(
            &router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{TYPE}/resolvers"),
            Some(resolver_body(&field, handler)),
        )
        .await;
        assert_eq!(
            attached.status, 200,
            "case a resolver with the {handler} conflict handler: expected 200, got {attached:?}"
        );
        assert_eq!(
            attached.body["resolver"]["syncConfig"]["conflictHandler"],
            json!(handler),
            "case a resolver with the {handler} conflict handler: expected the value back, \
             got {attached:?}"
        );
    }
}
