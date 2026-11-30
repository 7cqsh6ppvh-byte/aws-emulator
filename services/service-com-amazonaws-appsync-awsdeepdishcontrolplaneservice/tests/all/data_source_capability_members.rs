// SPDX-License-Identifier: CC0-1.0

//! The definition members a resolver or a function may only carry against the data source
//! that PROVIDES them, end to end over the restJson1 wire.
//!
//! The rule under test, one level above the three requests that filed the issue:
//!
//! > A member that configures something the BACKEND has to do is accepted only where the
//! > data source the definition resolves against is of the type that does it: `syncConfig`
//! > detects and resolves conflicts on item versions, which only an `AMAZON_DYNAMODB` data
//! > source keeps, and a non-zero `maxBatchSize` (`MaxBatchSize`, `@range` 0..2000, default
//! > 0 — `smithy_query(query="shape", shape="MaxBatchSize")`) asks for the batched
//! > invocation only an `AWS_LAMBDA` data source is called with. A write asking for either
//! > against any other data source is refused with AppSync's own `BadRequestException`
//! > (400) carrying the fixed sentence for that member, and NOTHING is written — so the
//! > reader and the listing report what the last accepted write left.
//!
//! The rows differ along what the rule generalises over: the OPERATION (`CreateFunction`
//! and `UpdateFunction`, and the `CreateResolver` / `UpdateResolver` pair that carries the
//! batching member too), the data source TYPE the definition resolves against (every value
//! `DataSourceType` declares, and a resolver naming none at all), and the SIZE the batching
//! member asks for (each size inside the range that asks for batching, the published maximum
//! included). The served rows pair each member with the data source that provides it and
//! read the stored record back, so a refusal is about the pairing rather than about the
//! member.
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

/// AppSync's fixed sentence for a function carrying a sync configuration against a data
/// source that keeps no item versions. Written out here rather than read off the service's
/// own constant, so a change of wording is caught rather than followed.
const SYNC_CONFIG_REFUSAL: &str =
    "SyncConfig can only be specified for a resolver attached to a DynamoDB data source.";

/// AppSync's fixed sentence for a definition asking for batching against a data source that
/// is not invoked in batches.
const MAX_BATCH_SIZE_REFUSAL: &str = "maxBatchSize is not supported for this data source.";

/// The sizes inside `MaxBatchSize`'s range that ASK for batching: the smallest, one between
/// the bounds, and the published maximum. Source:
/// `smithy_query(query="shape", shape="MaxBatchSize")` — `@range` 0..2000.
const BATCHED_SIZES: &[i64] = &[1, 999, 2_000];

/// `MaxBatchSize`'s own default, which asks for no batching at all.
const UNBATCHED_SIZE: i64 = 0;

/// `DataSourceType`'s whole value set, in the order the model declares it. Source:
/// `smithy_query(query="shape", shape="DataSourceType")`.
const DATA_SOURCE_TYPES: &[&str] = &[
    "AWS_LAMBDA",
    "AMAZON_DYNAMODB",
    "AMAZON_ELASTICSEARCH",
    "NONE",
    "HTTP",
    "RELATIONAL_DATABASE",
    "AMAZON_OPENSEARCH_SERVICE",
    "AMAZON_EVENTBRIDGE",
    "AMAZON_BEDROCK_RUNTIME",
];

/// The `DataSourceType` AppSync invokes in batches, and the one that keeps item versions.
const BATCHED_TYPE: &str = "AWS_LAMBDA";
const VERSIONED_TYPE: &str = "AMAZON_DYNAMODB";

/// The role AppSync assumes to reach a data source it needs credentials for
/// (`DataSource$serviceRoleArn`).
const SERVICE_ROLE: &str = "arn:aws:iam::000000000000:role/service-role/appsync-capabilities";

/// The only `functionVersion` AppSync supports: "Currently, the supported value is
/// 2018-05-29" (`CreateFunctionRequest$functionVersion`).
const FUNCTION_VERSION: &str = "2018-05-29";

/// The smallest VTL definition a function or a resolver can carry.
const REQUEST_TEMPLATE: &str = "{\"version\": \"2018-05-29\"}";

/// The type whose fields the resolvers below are attached to.
const TYPE: &str = "Query";

/// The name a data source of `type` is created under: one per type, so one API holds a data
/// source of every type at once. `ResourceName` admits letters, digits and the underscore.
fn data_source_name(r#type: &str) -> String {
    format!("ds_{}", r#type.to_lowercase())
}

/// The per-type configuration member a `DataSourceType` is set up through, and the value for
/// it — `None` for the two types configured through no member at all. Source: the
/// configuration members of `CreateDataSourceRequest`
/// (`smithy_query(query="operation", operation="CreateDataSource")`) and the members each
/// configuration shape requires.
fn data_source_config(r#type: &str) -> Option<(&'static str, Value)> {
    match r#type {
        "AMAZON_DYNAMODB" => Some((
            "dynamodbConfig",
            json!({"tableName": "items", "awsRegion": "us-east-1", "versioned": true}),
        )),
        "AWS_LAMBDA" => Some((
            "lambdaConfig",
            json!({
                "lambdaFunctionArn":
                    "arn:aws:lambda:us-east-1:000000000000:function:resolve_orders",
            }),
        )),
        "AMAZON_ELASTICSEARCH" => Some((
            "elasticsearchConfig",
            json!({"endpoint": "https://search.example.com", "awsRegion": "us-east-1"}),
        )),
        "AMAZON_OPENSEARCH_SERVICE" => Some((
            "openSearchServiceConfig",
            json!({"endpoint": "https://opensearch.example.com", "awsRegion": "us-east-1"}),
        )),
        "HTTP" => Some(("httpConfig", json!({"endpoint": "https://orders.example.com"}))),
        "RELATIONAL_DATABASE" => Some((
            "relationalDatabaseConfig",
            json!({
                "relationalDatabaseSourceType": "RDS_HTTP_ENDPOINT",
                "rdsHttpEndpointConfig": {
                    "awsRegion": "us-east-1",
                    "dbClusterIdentifier": "cluster",
                    "databaseName": "orders",
                    "schema": "public",
                    "awsSecretStoreArn":
                        "arn:aws:secretsmanager:us-east-1:000000000000:secret:db",
                },
            }),
        )),
        "AMAZON_EVENTBRIDGE" => Some((
            "eventBridgeConfig",
            json!({"eventBusArn": "arn:aws:events:us-east-1:000000000000:event-bus/bus"}),
        )),
        _ => None,
    }
}

/// Create, under `api_id`, one data source of every `DataSourceType` the model declares, and
/// answer each type's data-source name.
///
/// Every type but `NONE` and the Bedrock runtime is reached by assuming the data source's
/// service role, and each is configured through exactly one member, so each create carries
/// what its own type needs.
async fn data_sources_of_every_type(
    router: &MultiServiceRouter,
    api_id: &str,
) -> Vec<(&'static str, String)> {
    let mut created = Vec::new();
    for r#type in DATA_SOURCE_TYPES {
        let name = data_source_name(r#type);
        let mut body = json!({"name": name, "type": r#type, "serviceRoleArn": SERVICE_ROLE});
        if let Some((member, config)) = data_source_config(r#type) {
            body[member] = config;
        }
        let answer = call(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(body),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case seed a {type} data source: expected 200, got {answer:?}"
        );
        created.push((*r#type, name));
    }
    created
}

/// A `CreateFunction` / `UpdateFunction` body resolving against `data_source`, carrying the
/// sync configuration and the batch size asked for.
fn function_body(
    name: &str,
    data_source: &str,
    sync_config: Option<Value>,
    max_batch_size: Option<i64>,
) -> Value {
    let mut body = json!({
        "name": name,
        "dataSourceName": data_source,
        "requestMappingTemplate": REQUEST_TEMPLATE,
        "functionVersion": FUNCTION_VERSION,
    });
    if let Some(sync_config) = sync_config {
        body["syncConfig"] = sync_config;
    }
    if let Some(max_batch_size) = max_batch_size {
        body["maxBatchSize"] = json!(max_batch_size);
    }
    body
}

/// A sync configuration naming a strategy configured by nothing beside it, so the only thing
/// a row can get wrong is the data source it is asked for.
fn sync_config() -> Value {
    json!({"conflictDetection": "NONE", "conflictHandler": "NONE"})
}

/// A `CreateResolver` / `UpdateResolver` body on `field`, naming `data_source` where the row
/// names one.
fn resolver_body(field: &str, data_source: Option<&str>, max_batch_size: Option<i64>) -> Value {
    let mut body = json!({"fieldName": field, "requestMappingTemplate": REQUEST_TEMPLATE});
    if let Some(data_source) = data_source {
        body["dataSourceName"] = json!(data_source);
    }
    if let Some(max_batch_size) = max_batch_size {
        body["maxBatchSize"] = json!(max_batch_size);
    }
    body
}

/// Send one `CreateFunction` under `api_id`.
async fn create_function(router: &MultiServiceRouter, api_id: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(body),
    )
    .await
}

/// Send one `UpdateFunction` for `function_id` under `api_id`.
async fn update_function(
    router: &MultiServiceRouter,
    api_id: &str,
    function_id: &str,
    body: Value,
) -> Answer {
    call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions/{function_id}"),
        Some(body),
    )
    .await
}

/// Read one function back by its id.
async fn get_function(router: &MultiServiceRouter, api_id: &str, function_id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/v1/apis/{api_id}/functions/{function_id}"),
        None,
    )
    .await
}

/// The functions `ListFunctions` reports for `api_id`.
async fn list_functions(router: &MultiServiceRouter, api_id: &str) -> Vec<Value> {
    let listed = call(
        router,
        "GET",
        &format!("/v1/apis/{api_id}/functions"),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case ListFunctions: expected 200, got {listed:?}"
    );
    listed.body["functions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Send one `CreateResolver` on `TYPE` under `api_id`.
async fn create_resolver(router: &MultiServiceRouter, api_id: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{TYPE}/resolvers"),
        Some(body),
    )
    .await
}

/// Send one `UpdateResolver` on the field `field` under `api_id`.
async fn update_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    field: &str,
    body: Value,
) -> Answer {
    call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{TYPE}/resolvers/{field}"),
        Some(body),
    )
    .await
}

/// Read one resolver back by the field it is attached to.
async fn get_resolver(router: &MultiServiceRouter, api_id: &str, field: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/v1/apis/{api_id}/types/{TYPE}/resolvers/{field}"),
        None,
    )
    .await
}

/// Assert `answer` is the refusal `expected` states, under the operation's own modelled
/// client error.
fn assert_refused(case: &str, expected: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (BAD_REQUEST_STATUS, BAD_REQUEST),
        "case {case:?}: expected {BAD_REQUEST_STATUS} {BAD_REQUEST}, got {answer:?}"
    );
    assert_eq!(
        answer.message, expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        answer.message
    );
}

/// RULE: `CreateFunction` refuses a sync configuration against every data-source type but
/// the one that keeps item versions, and creates nothing — so the listing reports no such
/// function.
#[tokio::test]
async fn create_function_refuses_a_sync_configuration_off_dynamodb() {
    let router = router();
    let api_id = create_api(&router, "Api_capability_fn_sync").await;
    let data_sources = data_sources_of_every_type(&router, &api_id).await;

    for (r#type, data_source) in &data_sources {
        let case = format!("CreateFunction with a syncConfig on a {type} data source");
        let answer = create_function(
            &router,
            &api_id,
            function_body("fn_sync", data_source, Some(sync_config()), None),
        )
        .await;
        if *r#type == VERSIONED_TYPE {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the create to be served, got {answer:?}"
            );
            assert_eq!(
                answer.body["functionConfiguration"]["syncConfig"],
                sync_config(),
                "case {case:?}: expected the configuration back, got {answer:?}"
            );
            continue;
        }
        assert_refused(&case, SYNC_CONFIG_REFUSAL, &answer);
    }

    // Only the one served create left a function behind: the refused ones committed nothing.
    let listed = list_functions(&router, &api_id).await;
    assert_eq!(
        listed.len(),
        1,
        "case \"the functions left behind\": expected only the served create's function, got \
         {listed:?}"
    );
    assert_eq!(
        listed[0]["dataSourceName"],
        json!(data_source_name(VERSIONED_TYPE)),
        "case \"the functions left behind\": expected the DynamoDB-backed function, got \
         {listed:?}"
    );
}

/// RULE: `CreateFunction` refuses a non-zero `maxBatchSize` against every data-source type
/// but the one invoked in batches, at every size inside the range, and creates nothing.
#[tokio::test]
async fn create_function_refuses_batching_off_lambda() {
    let router = router();
    let api_id = create_api(&router, "Api_capability_fn_batch").await;
    let data_sources = data_sources_of_every_type(&router, &api_id).await;

    let mut served = 0;
    for (r#type, data_source) in &data_sources {
        for size in BATCHED_SIZES {
            let case = format!("CreateFunction with maxBatchSize {size} on a {type} data source");
            let answer = create_function(
                &router,
                &api_id,
                function_body("fn_batch", data_source, None, Some(*size)),
            )
            .await;
            if *r#type == BATCHED_TYPE {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected the create to be served, got {answer:?}"
                );
                assert_eq!(
                    answer.body["functionConfiguration"]["maxBatchSize"],
                    json!(size),
                    "case {case:?}: expected the size back, got {answer:?}"
                );
                served += 1;
                continue;
            }
            assert_refused(&case, MAX_BATCH_SIZE_REFUSAL, &answer);
        }
        // The member's own default asks for no batching, so it is served against every type.
        let case = format!("CreateFunction with maxBatchSize {UNBATCHED_SIZE} on a {type} data source");
        let answer = create_function(
            &router,
            &api_id,
            function_body("fn_unbatched", data_source, None, Some(UNBATCHED_SIZE)),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the create to be served, got {answer:?}"
        );
        served += 1;
    }

    let listed = list_functions(&router, &api_id).await;
    assert_eq!(
        listed.len(),
        served,
        "case \"the functions left behind\": expected only the served creates' functions, got \
         {listed:?}"
    );
}

/// RULE: `UpdateFunction` refuses the same two members against the same types, and the
/// refused update leaves the STORED function — its `dataSourceName` and its `maxBatchSize`
/// included — exactly as the last accepted write left it.
#[tokio::test]
async fn a_refused_update_leaves_the_stored_function_as_it_was() {
    let router = router();
    let api_id = create_api(&router, "Api_capability_fn_update").await;
    let data_sources = data_sources_of_every_type(&router, &api_id).await;
    let batched = data_source_name(BATCHED_TYPE);

    // The function the updates below address: batched, against the data source that is
    // invoked in batches.
    let created = create_function(
        &router,
        &api_id,
        function_body("fn_updated", &batched, None, Some(BATCHED_SIZES[2])),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"fixture\": expected CreateFunction 200, got {created:?}"
    );
    let stored = created.body["functionConfiguration"].clone();
    let function_id = stored["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    for (r#type, data_source) in &data_sources {
        if r#type == &BATCHED_TYPE {
            continue;
        }
        for size in BATCHED_SIZES {
            let case =
                format!("UpdateFunction with maxBatchSize {size} on a {type} data source");
            let answer = update_function(
                &router,
                &api_id,
                &function_id,
                function_body("fn_updated", data_source, None, Some(*size)),
            )
            .await;
            assert_refused(&case, MAX_BATCH_SIZE_REFUSAL, &answer);
        }
        if r#type != &VERSIONED_TYPE {
            let case = format!("UpdateFunction with a syncConfig on a {type} data source");
            let answer = update_function(
                &router,
                &api_id,
                &function_id,
                function_body("fn_updated", data_source, Some(sync_config()), None),
            )
            .await;
            assert_refused(&case, SYNC_CONFIG_REFUSAL, &answer);
        }
    }

    // Every refused update left the record the create stored: the reader answers it member
    // for member, and the listing reports that one function.
    let read = get_function(&router, &api_id, &function_id).await;
    assert_eq!(
        read.status, 200,
        "case \"the function after the refused updates\": expected 200, got {read:?}"
    );
    assert_eq!(
        read.body["functionConfiguration"], stored,
        "case \"the function after the refused updates\": expected the stored record, got \
         {read:?}"
    );
    let listed = list_functions(&router, &api_id).await;
    assert_eq!(
        listed,
        vec![stored],
        "case \"the functions after the refused updates\": expected the one stored function, \
         got {listed:?}"
    );
}

/// One accepted move of a function between the two capabilities: what it exercises, the body
/// the update carries, and the members the stored function must report afterwards.
type Move = (&'static str, Value, Vec<(&'static str, Value)>);

/// RULE: an ACCEPTED update moves the function to the data source and the members that data
/// source provides, so the refusals above are about the pairing rather than about updating.
#[tokio::test]
async fn an_accepted_update_moves_the_function_between_the_two_capabilities() {
    let router = router();
    let api_id = create_api(&router, "Api_capability_fn_moves").await;
    data_sources_of_every_type(&router, &api_id).await;
    let batched = data_source_name(BATCHED_TYPE);
    let versioned = data_source_name(VERSIONED_TYPE);

    let created = create_function(
        &router,
        &api_id,
        function_body("fn_moving", &batched, None, Some(BATCHED_SIZES[0])),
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

    // (case, the body the update carries, the members the stored function must report)
    let moves: Vec<Move> = vec![
        (
            "to conflict resolution on the versioned data source",
            function_body("fn_moving", &versioned, Some(sync_config()), None),
            vec![
                ("dataSourceName", json!(versioned)),
                ("syncConfig", sync_config()),
                ("maxBatchSize", json!(UNBATCHED_SIZE)),
            ],
        ),
        (
            "back to batching on the batched data source",
            function_body("fn_moving", &batched, None, Some(BATCHED_SIZES[2])),
            vec![
                ("dataSourceName", json!(batched)),
                ("maxBatchSize", json!(BATCHED_SIZES[2])),
            ],
        ),
    ];
    for (case, body, expected) in moves {
        let answer = update_function(&router, &api_id, &function_id, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the update to be served, got {answer:?}"
        );
        let read = get_function(&router, &api_id, &function_id).await;
        for (member, value) in expected {
            assert_eq!(
                read.body["functionConfiguration"][member], value,
                "case {case:?}: expected {member} to be {value:?}, got {read:?}"
            );
        }
    }
}

/// RULE: the batching member is judged the same way on a RESOLVER — refused against every
/// data source but the batched one, and against a definition that names none at all — and a
/// refused write attaches nothing.
#[tokio::test]
async fn a_resolver_asks_for_batching_only_on_the_batched_data_source() {
    let router = router();
    let api_id = create_api(&router, "Api_capability_resolver").await;
    let data_sources = data_sources_of_every_type(&router, &api_id).await;

    for (r#type, data_source) in &data_sources {
        if r#type == &BATCHED_TYPE {
            continue;
        }
        for size in BATCHED_SIZES {
            let case = format!("CreateResolver with maxBatchSize {size} on a {type} data source");
            let answer = create_resolver(
                &router,
                &api_id,
                resolver_body("batched", Some(data_source), Some(*size)),
            )
            .await;
            assert_refused(&case, MAX_BATCH_SIZE_REFUSAL, &answer);
            let read = get_resolver(&router, &api_id, "batched").await;
            assert_eq!(
                read.status, 404,
                "case {case:?}: expected no resolver attached, got {read:?}"
            );
        }
    }

    // A resolver that names NO data source names none that could be batched: a PIPELINE
    // resolver resolves through its functions, so it is the definition form that carries no
    // `dataSourceName` of its own.
    let batched = data_source_name(BATCHED_TYPE);
    let seeded = create_function(
        &router,
        &api_id,
        function_body("fn_step", &batched, None, None),
    )
    .await;
    assert_eq!(
        seeded.status, 200,
        "case \"the pipeline's function\": expected CreateFunction 200, got {seeded:?}"
    );
    let function_id = seeded.body["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut pipeline = resolver_body("batched", None, Some(BATCHED_SIZES[2]));
    pipeline["kind"] = json!("PIPELINE");
    pipeline["pipelineConfig"] = json!({"functions": [function_id]});
    let nameless = create_resolver(&router, &api_id, pipeline).await;
    assert_refused(
        "CreateResolver with maxBatchSize and no data source at all",
        MAX_BATCH_SIZE_REFUSAL,
        &nameless,
    );

    // The same size against the batched data source is served and round-trips.
    let served = create_resolver(
        &router,
        &api_id,
        resolver_body("batched", Some(&batched), Some(BATCHED_SIZES[2])),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case \"CreateResolver with maxBatchSize on the batched data source\": expected the \
         create to be served, got {served:?}"
    );
    let read = get_resolver(&router, &api_id, "batched").await;
    assert_eq!(
        read.body["resolver"]["maxBatchSize"],
        json!(BATCHED_SIZES[2]),
        "case \"the attached resolver\": expected the size back, got {read:?}"
    );

    // And an update asking for batching elsewhere leaves that resolver as it was.
    let stored = read.body["resolver"].clone();
    let refused = update_resolver(
        &router,
        &api_id,
        "batched",
        resolver_body(
            "batched",
            Some(&data_source_name(VERSIONED_TYPE)),
            Some(BATCHED_SIZES[1]),
        ),
    )
    .await;
    assert_refused(
        "UpdateResolver with maxBatchSize on the versioned data source",
        MAX_BATCH_SIZE_REFUSAL,
        &refused,
    );
    let again = get_resolver(&router, &api_id, "batched").await;
    assert_eq!(
        again.body["resolver"], stored,
        "case \"the resolver after the refused update\": expected the stored record, got \
         {again:?}"
    );
}
