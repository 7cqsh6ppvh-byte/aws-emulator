// SPDX-License-Identifier: CC0-1.0

//! The INTEGRATION a channel namespace's `handlerConfigs` names, driven end to end: a
//! publisher POSTs events to an Event API's own HTTP endpoint and they become rows of the
//! table the namespace's `onPublish` handler is integrated with.
//!
//! The rule these cases assert, one level above the recorded case (one Event API, one
//! DynamoDB data source, one namespace whose `onPublish` writes the batch it was given):
//!
//! > A channel namespace whose `handlerConfigs` configures a handler for an operation has
//! > that handler's INTEGRATION run on every call of that operation: the data source
//! > `integration.dataSourceName` names on the API is CALLED, and what it answers decides
//! > what the call did — so the events a publisher POSTs to such a namespace are held by the
//! > service that owns the integrated resource, and a publish whose integration could not be
//! > called reports every event it was given as one the namespace did not accept rather than
//! > as published. With `behavior: CODE` the namespace's own code forms that call — the
//! > `request` half returns the data source's request object and the `response` half reads
//! > its answer back as the events to publish — and a namespace whose code is a plain handler
//! > function forms no such call, so its own answer is what the publish carries.
//!
//! The rows span what the rule generalises over: how many events one publish carries (one,
//! two and the five one request may hold), the TYPE of the integrated data source (a DynamoDB
//! table, whose rows are read back through that service's own `GetItem`, and the local `NONE`
//! data source, which answers the request itself), the FORM the namespace's code takes (the
//! `request`/`response` pair an integrated handler is, and a plain handler function), and
//! whether the data source the configuration names is still one the API holds.
//!
//! Every row goes through the production router over real sockets: the control plane is
//! driven as an SDK drives it, the publish is a POST to the address the API published, and
//! what the table holds is read through Amazon DynamoDB's own API — so a row passes only when
//! the service that OWNS the resource reports it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::{
    appsync, create_configured_event_api, create_namespace_body, publish, EventApi,
};
use crate::graphql_api_dynamodb_conditional_and_delta_log::create_table;
use crate::graphql_api_iam_realtime_dynamodb_flow::{create_role, dynamodb};

/// The Region every call of this suite is signed for, which is also the Region the table and
/// the API live in.
const REGION: &str = "us-west-2";

/// The channel every publish of this suite addresses: its first segment is the namespace.
const NAMESPACE: &str = "orders";
const CHANNEL: &str = "/orders/created";

/// The data source name the namespace's handler integration points at.
const DATA_SOURCE: &str = "ordersTable";

/// A router with the services this topology spans, over ONE engine: DynamoDB holds the table
/// the integration writes to, IAM and STS hold the data source's service role, CloudWatch the
/// series the publish path reports, and AppSync the API whose namespace is integrated.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // What a case pins is what the endpoints ANSWER for the material a call presents, never
    // signature verification, which the emulator's front door owns.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(EmulatedService::new(engine));
    router
}

/// The `eventConfig` every API of this suite is created with: one `API_KEY` provider, and
/// `API_KEY` for each of the three calls.
fn api_key_event_config() -> Value {
    json!({
        "authProviders": [{"authType": "API_KEY"}],
        "connectionAuthModes": [{"authType": "API_KEY"}],
        "defaultPublishAuthModes": [{"authType": "API_KEY"}],
        "defaultSubscribeAuthModes": [{"authType": "API_KEY"}],
    })
}

/// The handler an INTEGRATED namespace carries, as AWS's own integrated handlers are written:
/// the `request` half returns the data source's request object — built with the request
/// builders the APPSYNC_JS runtime publishes (`@aws-appsync/utils/dynamodb`) — and the
/// `response` half reads the answer back as the events to publish.
fn dynamodb_handler(table: &str) -> String {
    format!(
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         export const onPublish = {{\n\
         \x20   request(ctx) {{\n\
         \x20       const channel = ctx.info.channel.path;\n\
         \x20       return ddb.batchPut({{\n\
         \x20           tables: {{\n\
         \x20               '{table}': ctx.events.map(({{id, payload}}) => (\n\
         \x20                   {{id, channel, name: payload.name}}\n\
         \x20               )),\n\
         \x20           }},\n\
         \x20       }});\n\
         \x20   }},\n\
         \x20   response(ctx) {{\n\
         \x20       return ctx.result.data['{table}'].map(({{id, name}}) => (\n\
         \x20           {{id, payload: {{name}}}}\n\
         \x20       ));\n\
         \x20   }},\n\
         }};\n"
    )
}

/// The handler an integrated namespace over the LOCAL data source carries: a `NONE` data
/// source "is no data source", so the request half's own `payload` is what the call answers,
/// and the response half publishes exactly what came back — an event it marked with an
/// `error` included, which is the one the namespace refuses.
const LOCAL_HANDLER: &str = "export const onPublish = {\n\
     request(ctx) {\n\
         return {payload: ctx.events.map((event) => (\n\
             event.payload.keep\n\
                 ? {id: event.id, payload: event.payload}\n\
                 : {id: event.id, error: 'not kept'}\n\
         ))};\n\
     },\n\
     response(ctx) {\n\
         return ctx.result;\n\
     },\n\
 };\n";

/// A PLAIN handler function, the form a namespace with no integration is written in: it forms
/// no request for a data source, so its own answer is what the publish carries.
const PLAIN_HANDLER: &str = "export function onPublish(ctx) {\n\
         return ctx.events.map((event) => (\n\
             event.payload.keep\n\
                 ? {id: event.id, payload: event.payload}\n\
                 : {id: event.id, error: 'not kept'}\n\
         ));\n\
     }\n";

/// The `code` a publish reports an event the namespace's own handler answered with an error
/// under. Source: the service's own `service::event_api::publish::HANDLER_ERROR_CODE`.
const HANDLER_ERROR_CODE: &str = "CustomError";

/// Create one Event API with an API key.
async fn created_api(router: &MultiServiceRouter, name: &str) -> EventApi {
    create_configured_event_api(router, name, api_key_event_config()).await
}

/// Create the namespace every case publishes to: it carries `code` and a handler
/// configuration pointing `onPublish` at the suite's data source with `behavior`.
///
/// Called AFTER the data source is created, because a configuration naming a data source the
/// API does not hold is refused by the create itself
/// (`crate::state::handler_configs_refusal`).
async fn create_integrated_namespace(
    router: &MultiServiceRouter,
    api_id: &str,
    code: &str,
    behavior: &str,
) {
    create_namespace_body(
        router,
        api_id,
        json!({
            "name": NAMESPACE,
            "codeHandlers": code,
            "handlerConfigs": {
                "onPublish": {
                    "behavior": behavior,
                    "integration": {"dataSourceName": DATA_SOURCE},
                },
            },
        }),
    )
    .await;
}

/// Create the `AMAZON_DYNAMODB` data source the namespace's integration names, reached under
/// its own service role.
async fn create_dynamodb_data_source(
    router: &MultiServiceRouter,
    api_id: &str,
    table: &str,
    role_arn: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            "serviceRoleArn": role_arn,
            "dynamodbConfig": {"tableName": table, "awsRegion": REGION},
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {created}");
}

/// The ARN Amazon DynamoDB holds `table` under, read from that service's own description of
/// it: the resource the data source's role is granted over.
async fn table_arn(router: &MultiServiceRouter, table: &str) -> String {
    let described = dynamodb(router, "DescribeTable", json!({"TableName": table})).await;
    described["Table"]["TableArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: DescribeTable({table}) must report an ARN: {described}"))
        .to_string()
}

/// The row `table` holds under `id`, as Amazon DynamoDB's own `GetItem` reports it, or
/// `Value::Null` when it holds none.
async fn stored_row(router: &MultiServiceRouter, table: &str, id: &str) -> Value {
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": table, "Key": {"id": {"S": id}}}),
    )
    .await;
    read.get("Item").cloned().unwrap_or(Value::Null)
}

/// The identifiers a publish reported under `successful`, in the order it reported them.
fn accepted_identifiers(case: &str, answered: &Value) -> Vec<String> {
    answered["successful"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a successful list, got {answered}"))
        .iter()
        .map(|entry| {
            entry["identifier"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected an identifier per entry, got {answered}")
                })
                .to_string()
        })
        .collect()
}

/// RULE: a publish to a namespace whose `onPublish` is integrated with a DynamoDB data source
/// becomes rows of that table — one per event, carrying what the handler wrote — and the
/// publish answers the events the integration accepted.
///
/// The rows differ along how many events one publish carries: one, two, and the five one
/// request may hold.
#[tokio::test]
async fn a_publish_through_a_dynamodb_integration_lands_in_the_table() {
    let router = emulator();
    let table = "handler-integration-orders";
    create_table(&router, table, &[("id", "HASH")]).await;
    let arn = table_arn(&router, table).await;
    let role = create_role(&router, "handler-integration-role", &arn).await;
    let api = created_api(&router, "Events_integrated").await;
    create_dynamodb_data_source(&router, &api.api_id, table, &role).await;
    create_integrated_namespace(&router, &api.api_id, &dynamodb_handler(table), "CODE").await;

    // One row per batch size the rule spans. Each event carries a name of its own, so the row
    // the table holds can be told from every other row this case wrote.
    for size in [1_usize, 2, 5] {
        let case = format!("a batch of {size} event(s) through the integration");
        let events: Vec<Value> = (0..size)
            .map(|index| json!({"name": format!("order-{size}-{index}")}))
            .collect();
        let (status, answered) =
            publish(&case, &api, CHANNEL, &events, Some(&api.api_key)).await;
        assert_eq!(
            (status, answered["failed"].as_array().map(Vec::len)),
            (200, Some(0)),
            "case {case:?}: expected 200 with no failed event, got {status} and {answered}"
        );
        let identifiers = accepted_identifiers(&case, &answered);
        assert_eq!(
            identifiers.len(),
            size,
            "case {case:?}: expected one accepted event per published event, got {answered}"
        );

        // The events are what the service that OWNS the table reports: one row per event,
        // keyed by the identifier the publish minted, carrying the channel the publish
        // addressed and the name the event payload held.
        for (index, identifier) in identifiers.iter().enumerate() {
            let row = stored_row(&router, table, identifier).await;
            assert_eq!(
                row,
                json!({
                    "id": {"S": identifier},
                    "channel": {"S": CHANNEL},
                    "name": {"S": format!("order-{size}-{index}")},
                }),
                "case {case:?}: expected the table to hold the event the handler wrote under \
                 {identifier:?}, got {row}"
            );
        }
    }
}

/// RULE, the other half: a publish whose integration could not be called reports every event
/// it was given as one the namespace did not accept, and writes nothing — a success is never
/// reported for work nothing performed.
#[tokio::test]
async fn a_publish_whose_integration_has_no_data_source_accepts_nothing() {
    let router = emulator();
    let table = "handler-integration-withdrawn";
    create_table(&router, table, &[("id", "HASH")]).await;
    let arn = table_arn(&router, table).await;
    let role = create_role(&router, "handler-integration-withdrawn-role", &arn).await;
    let api = created_api(&router, "Events_withdrawn").await;
    create_dynamodb_data_source(&router, &api.api_id, table, &role).await;
    create_integrated_namespace(&router, &api.api_id, &dynamodb_handler(table), "CODE").await;

    // The data source the configuration names is withdrawn from the API, so the namespace's
    // integration resolves to nothing the publish could call.
    let (status, deleted) = appsync(
        &router,
        "DELETE",
        &format!("/v1/apis/{}/datasources/{DATA_SOURCE}", api.api_id),
        None,
    )
    .await;
    assert_eq!(status, 200, "DeleteDataSource must answer 200, got {deleted}");

    let case = "a publish whose integration names a data source the API no longer holds";
    let events = [json!({"name": "unwritten"})];
    let (status, answered) = publish(case, &api, CHANNEL, &events, Some(&api.api_key)).await;
    assert_eq!(
        (
            status,
            answered["successful"].as_array().map(Vec::len),
            answered["failed"].as_array().map(Vec::len),
        ),
        (200, Some(0), Some(1)),
        "case {case:?}: expected 200 accepting no event and reporting the one it was given \
         as failed, got {status} and {answered}"
    );

    // And nothing of that publish reached the table: the scan the service answers holds no
    // row at all.
    let scanned = dynamodb(&router, "Scan", json!({"TableName": table})).await;
    assert_eq!(
        scanned["Count"],
        json!(0),
        "case {case:?}: expected the table to hold nothing, got {scanned}"
    );
}

/// RULE, over the other dimensions: the data source TYPE the integration names and the FORM
/// the namespace's code takes.
///
/// A `NONE` data source "is no data source", so the request half's own payload is what the
/// call answers and the response half reads it back — a chain that only produces the
/// handler's own error for an event if the request half ran, the data source was called and
/// its answer reached the response half. A namespace whose code is a plain handler function
/// forms no request for any data source, so what that function returns is what the publish
/// carries. Either way the handler's answer decides the publish: the event it marked is
/// refused under its own sentence, and the other is accepted.
#[tokio::test]
async fn the_integration_follows_the_data_source_type_and_the_handlers_form() {
    // One row per code form: the pair an integrated handler is, and the plain handler
    // function.
    let rows: [(&str, &str); 2] = [
        (
            "the request/response pair over a local data source",
            LOCAL_HANDLER,
        ),
        (
            "a plain handler function beside a configured integration",
            PLAIN_HANDLER,
        ),
    ];
    for (case, code) in rows {
        let router = emulator();
        let api = created_api(&router, "Events_local").await;
        let (status, created) = appsync(
            &router,
            "POST",
            &format!("/v1/apis/{}/datasources", api.api_id),
            Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateDataSource must answer 200, got {created}"
        );
        create_integrated_namespace(&router, &api.api_id, code, "CODE").await;

        let events = [
            json!({"name": "kept", "keep": true}),
            json!({"name": "dropped", "keep": false}),
        ];
        let (status, answered) = publish(case, &api, CHANNEL, &events, Some(&api.api_key)).await;
        assert_eq!(
            (
                status,
                answered["successful"].as_array().map(Vec::len),
                answered["failed"].as_array().map(Vec::len),
            ),
            (200, Some(1), Some(1)),
            "case {case:?}: expected 200 accepting the event the handler kept and refusing the \
             one it marked, got {status} and {answered}"
        );
        assert_eq!(
            (
                answered["successful"][0]["index"].as_u64(),
                answered["failed"][0]["index"].as_u64(),
                answered["failed"][0]["code"].as_str(),
                answered["failed"][0]["message"].as_str(),
            ),
            (Some(0), Some(1), Some(HANDLER_ERROR_CODE), Some("not kept")),
            "case {case:?}: expected the handler's own sentence for the event it marked, got \
             {answered}"
        );
    }
}
