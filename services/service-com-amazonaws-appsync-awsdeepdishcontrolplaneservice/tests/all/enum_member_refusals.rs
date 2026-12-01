// SPDX-License-Identifier: CC0-1.0

//! WHICH VOICE this service refuses a value outside a modelled ENUMERATED type's value set
//! in, end to end over the restJson1 wire.
//!
//! The rule under test, one level above the ten requests that filed the issue:
//!
//! > A member whose refusal for a value outside its enumerated value set AppSync WORDS
//! > ITSELF is refused with the service's own modelled client-input error —
//! > `BadRequestException`, `@httpError(400)` — carrying that sentence: fixed text that
//! > names neither the member path the validating walk reports, nor the permitted value
//! > set, nor the rejected value. Which sentence a member takes is a property of the MEMBER
//! > and of the OPERATION carrying it, so one member reached by two surfaces can take one
//! > sentence on each. A member whose refusal AppSync does NOT word itself keeps the
//! > validating layer's generic constraint report, under the code that layer answers with —
//! > the model binds no error shape by that name, which is exactly why the worded members
//! > cannot keep it.
//!
//! The rows differ along what the rule generalises over: the MEMBER (every member this
//! service states a sentence for, nested and top-level, carried in the body and bound to
//! the request line), the OPERATION carrying it (each create and the update beside it, and
//! both surfaces of the members worded twice), and WHAT puts the value outside the set (an
//! unknown word, a declared value in the wrong case, the empty string, and a declared value
//! with trailing text). Each row also carries its SERVED values — the member's whole
//! declared value set — so a refusal is about the value rather than about the member, and
//! the EDGE rows hold the two voices apart.
//!
//! Every declared value set below is transcribed from the model
//! (`smithy_query(query="shape", shape="…")`, named on each catalog) rather than read off
//! the service's own tables, so a drift in either fails this suite.
//!
//! The harness (`call`, `create_api`, `router`, `Answer`) is the error-contract suite's.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, create_api, router, Answer};

/// AppSync's own modelled error for a request that is not well formed, and its status
/// (`smithy_query(query="shape", shape="BadRequestException")`, `@httpError(400)`).
const BAD_REQUEST: &str = "BadRequestException";
const REFUSED: u16 = 400;

/// The code the validating layer in front of the service names a constraint refusal with,
/// which is what a member this service words no sentence for keeps.
const FRAMEWORK_CODE: &str = "ValidationException";

/// The Region every ARN below is written in, and the one the harness signs for.
const REGION: &str = "eu-west-1";

/// A role ARN of the shape `serviceRoleArn` carries, for the rows whose data source needs
/// one so that the refusal under test is the enumerated member's.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/appsync-enum-rows";

/// The smallest VTL definition a resolver or a function can carry, and the function version
/// a VTL function needs.
const TEMPLATE: &str = "{\"version\": \"2018-05-29\"}";
const FUNCTION_VERSION: &str = "2018-05-29";

/// `DataSourceType`'s whole declared value set.
/// Source: `smithy_query(query="shape", shape="DataSourceType")`.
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

/// `RelationalDatabaseSourceType`'s whole declared value set — one value.
/// Source: `smithy_query(query="shape", shape="RelationalDatabaseSourceType")`.
const RELATIONAL_SOURCE_TYPES: &[&str] = &["RDS_HTTP_ENDPOINT"];

/// `AuthorizationType`'s whole declared value set — one value.
/// Source: `smithy_query(query="shape", shape="AuthorizationType")`.
const AUTHORIZATION_TYPES: &[&str] = &["AWS_IAM"];

/// The value set a resource's own enhanced-metrics opt-in declares, shared by
/// `DataSourceLevelMetricsConfig`, `ResolverLevelMetricsConfig` and
/// `OperationLevelMetricsConfig`. Source: `smithy_query(query="shape",
/// shape="DataSourceLevelMetricsConfig,ResolverLevelMetricsConfig,\
/// OperationLevelMetricsConfig")`.
const METRICS_CONFIGS: &[&str] = &["ENABLED", "DISABLED"];

/// `ResolverKind`'s whole declared value set.
/// Source: `smithy_query(query="shape", shape="ResolverKind")`.
const RESOLVER_KINDS: &[&str] = &["UNIT", "PIPELINE"];

/// `ConflictDetectionType`'s whole declared value set.
/// Source: `smithy_query(query="shape", shape="ConflictDetectionType")`.
const CONFLICT_DETECTIONS: &[&str] = &["VERSION", "NONE"];

/// `GraphQLApiType`'s and `Ownership`'s whole declared value sets.
/// Source: `smithy_query(query="shape", shape="GraphQLApiType,Ownership")`.
const GRAPHQL_API_TYPES: &[&str] = &["GRAPHQL", "MERGED"];
const OWNERSHIPS: &[&str] = &["CURRENT_ACCOUNT", "OTHER_ACCOUNTS"];

/// The two enhanced-metrics BEHAVIOUR value sets. Source:
/// `smithy_query(query="shape", shape="ResolverLevelMetricsBehavior,\
/// DataSourceLevelMetricsBehavior")`.
const RESOLVER_BEHAVIORS: &[&str] = &["FULL_REQUEST_RESOLVER_METRICS", "PER_RESOLVER_METRICS"];
const DATA_SOURCE_BEHAVIORS: &[&str] =
    &["FULL_REQUEST_DATA_SOURCE_METRICS", "PER_DATA_SOURCE_METRICS"];

/// `MergeType`'s whole declared value set.
/// Source: `smithy_query(query="shape", shape="MergeType")`.
const MERGE_TYPES: &[&str] = &["MANUAL_MERGE", "AUTO_MERGE"];

/// Where a row carries the value under test: at a path of members inside the request body,
/// or as a parameter of the request line (the members the model binds with `@httpQuery`).
#[derive(Clone, Copy, Debug)]
enum Carried {
    Body(&'static [&'static str]),
    Query(&'static str),
}

/// One member of one operation: the request that is well formed apart from that member, the
/// member's whole declared value set, and the sentence AppSync states a value outside it in.
struct Row {
    label: String,
    method: &'static str,
    path: String,
    body: Value,
    carried: Carried,
    declared: &'static [&'static str],
    sentence: &'static str,
}

/// Write `value` into `target` at `path`, creating the structures it sits in.
fn set_at(target: &mut Value, path: &[&str], value: &str) {
    match path {
        [member] => target[*member] = json!(value),
        [member, rest @ ..] => {
            if !target[*member].is_object() {
                target[*member] = json!({});
            }
            set_at(&mut target[*member], rest, value);
        }
        [] => unreachable!("every row names the member it carries"),
    }
}

/// The request `row` makes for `value`: the path (with the parameter appended for a member
/// bound to the request line) and the body.
fn request_for(row: &Row, value: &str) -> (String, Option<Value>) {
    match row.carried {
        Carried::Query(parameter) => (format!("{}?{parameter}={value}", row.path), None),
        Carried::Body(path) => {
            let mut body = row.body.clone();
            set_at(&mut body, path, value);
            (row.path.clone(), Some(body))
        }
    }
}

/// The values outside `declared`, each outside it for a different reason: an unknown word, a
/// declared value in the wrong case, the empty string, and a declared value with trailing
/// text.
fn rejected(declared: &[&str]) -> Vec<(String, String)> {
    let first = declared[0];
    vec![
        ("an unknown word".to_string(), "NOT_A_VALUE".to_string()),
        (
            format!("{first} in lower case"),
            first.to_ascii_lowercase(),
        ),
        ("the empty string".to_string(), String::new()),
        (
            format!("{first} with trailing text"),
            format!("{first}_AND_MORE"),
        ),
    ]
}

/// The resources the rows address: one API with a data source, a function and a resolver,
/// plus the pair and the association the merge-configuration rows need.
struct Fixture {
    api_id: String,
    function_id: String,
    merged_api_id: String,
    source_api_id: String,
    other_source_api_id: String,
    association_id: String,
}

/// The data source, the resolver's type and field, and the names the rows that WRITE a new
/// resource mint.
const DATA_SOURCE: &str = "ds_enum";
const TYPE_NAME: &str = "Query";
const FIELD: &str = "enum_field";

/// Create one GraphQL API of `api_type` and return its id.
async fn create_typed_api(router: &MultiServiceRouter, name: &str, api_type: &str) -> String {
    let answer = call(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": name,
            "apiType": api_type,
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case seed the {api_type} API {name:?}: expected 200, got {answer:?}"
    );
    answer.body["graphqlApi"]["apiId"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Everything the rows address, created through the service's own operations.
async fn fixture(router: &MultiServiceRouter) -> Fixture {
    let api_id = create_api(router, "Api_enum_refusals").await;

    let data_source = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(
        data_source.status, 200,
        "case seed the data source: expected 200, got {data_source:?}"
    );

    let function = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(json!({
            "name": "fn_enum",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate": TEMPLATE,
            "functionVersion": FUNCTION_VERSION,
        })),
    )
    .await;
    assert_eq!(
        function.status, 200,
        "case seed the function: expected 200, got {function:?}"
    );
    let function_id = function.body["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let resolver = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{TYPE_NAME}/resolvers"),
        Some(json!({
            "fieldName": FIELD,
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate": TEMPLATE,
        })),
    )
    .await;
    assert_eq!(
        resolver.status, 200,
        "case seed the resolver: expected 200, got {resolver:?}"
    );

    let merged_api_id = create_typed_api(router, "Api_enum_merged", "MERGED").await;
    let source_api_id = create_typed_api(router, "Api_enum_source", "GRAPHQL").await;
    let other_source_api_id = create_typed_api(router, "Api_enum_source_two", "GRAPHQL").await;

    let associated = call(
        router,
        "POST",
        &format!("/v1/mergedApis/{merged_api_id}/sourceApiAssociations"),
        Some(json!({
            "sourceApiIdentifier": source_api_id,
            "sourceApiAssociationConfig": {"mergeType": MERGE_TYPES[0]},
        })),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "case seed the association: expected 200, got {associated:?}"
    );
    let association_id = associated.body["sourceApiAssociation"]["associationId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    Fixture {
        api_id,
        function_id,
        merged_api_id,
        source_api_id,
        other_source_api_id,
        association_id,
    }
}

/// An `enhancedMetricsConfig` with all three of its required members set, which a row then
/// replaces ONE member of — so the only thing wrong with the request is that member.
fn complete_metrics_config() -> Value {
    json!({
        "resolverLevelMetricsBehavior": RESOLVER_BEHAVIORS[0],
        "dataSourceLevelMetricsBehavior": DATA_SOURCE_BEHAVIORS[0],
        "operationLevelMetricsConfig": METRICS_CONFIGS[0],
    })
}

/// Every member of this service this suite asserts the rule on, as the request that carries
/// it.
fn rows(fixture: &Fixture) -> Vec<Row> {
    let Fixture {
        api_id,
        function_id,
        merged_api_id,
        source_api_id,
        other_source_api_id,
        association_id,
    } = fixture;
    let data_sources = format!("/v1/apis/{api_id}/datasources");
    let data_source = format!("{data_sources}/{DATA_SOURCE}");
    let resolvers = format!("/v1/apis/{api_id}/types/{TYPE_NAME}/resolvers");
    let resolver = format!("{resolvers}/{FIELD}");
    let functions = format!("/v1/apis/{api_id}/functions");
    let function = format!("{functions}/{function_id}");
    let relational = json!({
        "rdsHttpEndpointConfig": {
            "awsRegion": REGION,
            "dbClusterIdentifier": "orders-cluster",
            "databaseName": "orders",
        },
    });

    vec![
        Row {
            label: "CreateDataSource type".to_string(),
            method: "POST",
            path: data_sources.clone(),
            body: json!({"name": "ds_type"}),
            carried: Carried::Body(&["type"]),
            declared: DATA_SOURCE_TYPES,
            sentence: "Invalid data source type",
        },
        Row {
            label: "UpdateDataSource type".to_string(),
            method: "POST",
            path: data_source.clone(),
            body: json!({"name": DATA_SOURCE}),
            carried: Carried::Body(&["type"]),
            declared: DATA_SOURCE_TYPES,
            sentence: "Invalid data source type",
        },
        Row {
            label: "CreateDataSource relationalDatabaseSourceType".to_string(),
            method: "POST",
            path: data_sources.clone(),
            body: json!({
                "name": "ds_relational",
                "type": "RELATIONAL_DATABASE",
                "serviceRoleArn": ROLE_ARN,
                "relationalDatabaseConfig": relational.clone(),
            }),
            carried: Carried::Body(&["relationalDatabaseConfig", "relationalDatabaseSourceType"]),
            declared: RELATIONAL_SOURCE_TYPES,
            sentence: "Invalid relational database source type",
        },
        Row {
            label: "UpdateDataSource relationalDatabaseSourceType".to_string(),
            method: "POST",
            path: data_source.clone(),
            body: json!({
                "name": DATA_SOURCE,
                "type": "RELATIONAL_DATABASE",
                "serviceRoleArn": ROLE_ARN,
                "relationalDatabaseConfig": relational,
            }),
            carried: Carried::Body(&["relationalDatabaseConfig", "relationalDatabaseSourceType"]),
            declared: RELATIONAL_SOURCE_TYPES,
            sentence: "Invalid relational database source type",
        },
        Row {
            label: "CreateDataSource authorizationType".to_string(),
            method: "POST",
            path: data_sources.clone(),
            body: json!({
                "name": "ds_http",
                "type": "HTTP",
                "serviceRoleArn": ROLE_ARN,
                "httpConfig": {"endpoint": "https://orders.example.com"},
            }),
            carried: Carried::Body(&["httpConfig", "authorizationConfig", "authorizationType"]),
            declared: AUTHORIZATION_TYPES,
            sentence: "The AuthorizationType is invalid. Please refer to the documentation for \
                       more details.",
        },
        Row {
            label: "CreateDataSource metricsConfig".to_string(),
            method: "POST",
            path: data_sources,
            body: json!({"name": "ds_metrics", "type": "NONE"}),
            carried: Carried::Body(&["metricsConfig"]),
            declared: METRICS_CONFIGS,
            sentence: "Invalid metricsConfig for data source given.",
        },
        Row {
            label: "UpdateDataSource metricsConfig".to_string(),
            method: "POST",
            path: data_source,
            body: json!({"name": DATA_SOURCE, "type": "NONE"}),
            carried: Carried::Body(&["metricsConfig"]),
            declared: METRICS_CONFIGS,
            sentence: "Invalid metricsConfig for data source given.",
        },
        Row {
            label: "CreateResolver kind".to_string(),
            method: "POST",
            path: resolvers.clone(),
            body: json!({
                "fieldName": "kind_row",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
            }),
            carried: Carried::Body(&["kind"]),
            declared: RESOLVER_KINDS,
            sentence: "Invalid Resolver kind.",
        },
        Row {
            label: "UpdateResolver kind".to_string(),
            method: "POST",
            path: resolver.clone(),
            body: json!({
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
            }),
            carried: Carried::Body(&["kind"]),
            declared: RESOLVER_KINDS,
            sentence: "Invalid Resolver kind.",
        },
        Row {
            label: "CreateResolver metricsConfig".to_string(),
            method: "POST",
            path: resolvers,
            body: json!({
                "fieldName": "metrics_row",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
            }),
            carried: Carried::Body(&["metricsConfig"]),
            declared: METRICS_CONFIGS,
            sentence: "Invalid metricsConfig for resolver given.",
        },
        Row {
            label: "UpdateResolver metricsConfig".to_string(),
            method: "POST",
            path: resolver,
            body: json!({
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
            }),
            carried: Carried::Body(&["metricsConfig"]),
            declared: METRICS_CONFIGS,
            sentence: "Invalid metricsConfig for resolver given.",
        },
        Row {
            label: "CreateFunction conflictDetection".to_string(),
            method: "POST",
            path: functions,
            body: json!({
                "name": "fn_detection",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
                "functionVersion": FUNCTION_VERSION,
            }),
            carried: Carried::Body(&["syncConfig", "conflictDetection"]),
            declared: CONFLICT_DETECTIONS,
            sentence: "Conflict Detection specified must be a valid Conflict Detection type.",
        },
        Row {
            label: "UpdateFunction conflictDetection".to_string(),
            method: "POST",
            path: function,
            body: json!({
                "name": "fn_enum",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate": TEMPLATE,
                "functionVersion": FUNCTION_VERSION,
            }),
            carried: Carried::Body(&["syncConfig", "conflictDetection"]),
            declared: CONFLICT_DETECTIONS,
            sentence: "Conflict Detection specified must be a valid Conflict Detection type.",
        },
        Row {
            label: "ListGraphqlApis apiType".to_string(),
            method: "GET",
            path: "/v1/apis".to_string(),
            body: Value::Null,
            carried: Carried::Query("apiType"),
            declared: GRAPHQL_API_TYPES,
            sentence: "Invalid api type filter input.",
        },
        Row {
            label: "ListGraphqlApis owner".to_string(),
            method: "GET",
            path: "/v1/apis".to_string(),
            body: Value::Null,
            carried: Carried::Query("owner"),
            declared: OWNERSHIPS,
            sentence: "Invalid owner input.",
        },
        Row {
            label: "CreateGraphqlApi apiType".to_string(),
            method: "POST",
            path: "/v1/apis".to_string(),
            body: json!({"name": "Api_enum_api_type", "authenticationType": "API_KEY"}),
            carried: Carried::Body(&["apiType"]),
            declared: GRAPHQL_API_TYPES,
            sentence: "Invalid API type specified.",
        },
        Row {
            label: "CreateGraphqlApi dataSourceLevelMetricsBehavior".to_string(),
            method: "POST",
            path: "/v1/apis".to_string(),
            body: json!({
                "name": "Api_enum_ds_behavior",
                "authenticationType": "API_KEY",
                "enhancedMetricsConfig": complete_metrics_config(),
            }),
            carried: Carried::Body(&["enhancedMetricsConfig", "dataSourceLevelMetricsBehavior"]),
            declared: DATA_SOURCE_BEHAVIORS,
            sentence: "Invalid dataSourceLevelMetricsBehavior given.",
        },
        Row {
            label: "CreateGraphqlApi resolverLevelMetricsBehavior".to_string(),
            method: "POST",
            path: "/v1/apis".to_string(),
            body: json!({
                "name": "Api_enum_resolver_behavior",
                "authenticationType": "API_KEY",
                "enhancedMetricsConfig": complete_metrics_config(),
            }),
            carried: Carried::Body(&["enhancedMetricsConfig", "resolverLevelMetricsBehavior"]),
            declared: RESOLVER_BEHAVIORS,
            sentence: "Invalid resolverLevelMetricBehavior given.",
        },
        Row {
            label: "CreateGraphqlApi operationLevelMetricsConfig".to_string(),
            method: "POST",
            path: "/v1/apis".to_string(),
            body: json!({
                "name": "Api_enum_operation_metrics",
                "authenticationType": "API_KEY",
                "enhancedMetricsConfig": complete_metrics_config(),
            }),
            carried: Carried::Body(&["enhancedMetricsConfig", "operationLevelMetricsConfig"]),
            declared: METRICS_CONFIGS,
            sentence: "Invalid operationLevelMetricConfig given.",
        },
        Row {
            label: "UpdateGraphqlApi dataSourceLevelMetricsBehavior".to_string(),
            method: "POST",
            path: format!("/v1/apis/{api_id}"),
            body: json!({
                "name": "Api_enum_refusals",
                "authenticationType": "API_KEY",
                "enhancedMetricsConfig": complete_metrics_config(),
            }),
            carried: Carried::Body(&["enhancedMetricsConfig", "dataSourceLevelMetricsBehavior"]),
            declared: DATA_SOURCE_BEHAVIORS,
            sentence: "Invalid dataSourceLevelMetricsBehavior given.",
        },
        Row {
            label: "UpdateGraphqlApi resolverLevelMetricsBehavior".to_string(),
            method: "POST",
            path: format!("/v1/apis/{api_id}"),
            body: json!({
                "name": "Api_enum_refusals",
                "authenticationType": "API_KEY",
                "enhancedMetricsConfig": complete_metrics_config(),
            }),
            carried: Carried::Body(&["enhancedMetricsConfig", "resolverLevelMetricsBehavior"]),
            declared: RESOLVER_BEHAVIORS,
            sentence: "Invalid resolverLevelMetricBehavior given.",
        },
        Row {
            label: "AssociateSourceGraphqlApi mergeType".to_string(),
            method: "POST",
            path: format!("/v1/mergedApis/{merged_api_id}/sourceApiAssociations"),
            body: json!({"sourceApiIdentifier": other_source_api_id}),
            carried: Carried::Body(&["sourceApiAssociationConfig", "mergeType"]),
            declared: MERGE_TYPES,
            sentence: "Invalid MergeType value",
        },
        Row {
            label: "UpdateSourceApiAssociation mergeType".to_string(),
            method: "POST",
            path: format!("/v1/mergedApis/{merged_api_id}/sourceApiAssociations/{association_id}"),
            body: json!({}),
            carried: Carried::Body(&["sourceApiAssociationConfig", "mergeType"]),
            declared: MERGE_TYPES,
            sentence: "Invalid MergeType value",
        },
        Row {
            label: "AssociateMergedGraphqlApi mergeType".to_string(),
            method: "POST",
            path: format!("/v1/sourceApis/{source_api_id}/mergedApiAssociations"),
            body: json!({"mergedApiIdentifier": merged_api_id}),
            carried: Carried::Body(&["sourceApiAssociationConfig", "mergeType"]),
            declared: MERGE_TYPES,
            sentence: "Invalid MergeType value",
        },
    ]
}

/// RULE: a value outside the member's declared value set is the service's own
/// `BadRequestException` carrying that member's sentence — on every member it states one
/// for, whichever operation carries it and whatever puts the value outside the set.
#[tokio::test]
async fn a_value_outside_the_set_states_the_members_own_sentence() {
    let router = router();
    let fixture = fixture(&router).await;

    for row in rows(&fixture) {
        for (why, value) in rejected(row.declared) {
            let case = format!("{} with {why}", row.label);
            let (path, body) = request_for(&row, &value);
            let answer: Answer = call(&router, row.method, &path, body).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (REFUSED, BAD_REQUEST),
                "case {case:?}: expected {REFUSED} {BAD_REQUEST}, got {answer:?}"
            );
            assert_eq!(
                answer.message, row.sentence,
                "case {case:?}: expected {:?}, got {:?}",
                row.sentence, answer.message
            );
            // The sentence is the service's fixed text: nothing of the request, and
            // nothing of the model's value set, reaches it.
            assert!(
                value.is_empty() || !answer.message.contains(&value),
                "case {case:?}: expected the rejected value withheld, got {answer:?}"
            );
            for declared in row.declared {
                assert!(
                    !answer.message.contains(declared),
                    "case {case:?}: expected the permitted set withheld, got {answer:?}"
                );
            }
            assert!(
                !answer.message.contains("validation error"),
                "case {case:?}: expected the member's sentence rather than the constraint \
                 report, got {answer:?}"
            );
        }
    }
}

/// RULE's other half: every value the set DOES declare is past this refusal, so the rows
/// above are refused for the value rather than for the member.
#[tokio::test]
async fn every_declared_value_is_past_the_refusal() {
    let router = router();
    let fixture = fixture(&router).await;

    for row in rows(&fixture) {
        for declared in row.declared {
            let case = format!("{} with the declared {declared}", row.label);
            let (path, body) = request_for(&row, declared);
            let answer = call(&router, row.method, &path, body).await;
            assert_ne!(
                answer.message, row.sentence,
                "case {case:?}: expected a declared value not to take that refusal, \
                 got {answer:?}"
            );
            assert!(
                !answer.message.contains("validation error"),
                "case {case:?}: expected a declared value not to break the member's \
                 constraint, got {answer:?}"
            );
        }
    }
}

/// RULE's edge: a member this service states NO sentence for keeps the validating layer's
/// own constraint report, under that layer's code — the voice is a property of the member,
/// not of the constraint class.
///
/// The rows span both surfaces this service publishes: an enumerated member of the v1
/// control plane and one reached through a list of structures on the `/v2/apis…` surface.
#[tokio::test]
async fn a_member_with_no_sentence_keeps_the_constraint_report() {
    let router = router();

    // (label, method, path, body, the member path the report must name).
    let rows: Vec<(&str, &str, &str, Value, &str)> = vec![
        (
            "CreateGraphqlApi authenticationType",
            "POST",
            "/v1/apis",
            json!({"name": "Api_enum_edge", "authenticationType": "NOT_AN_AUTH_TYPE"}),
            "authenticationType",
        ),
        (
            "CreateApi an authorization mode's authType",
            "POST",
            "/v2/apis",
            json!({
                "name": "EventApi_enum_edge",
                "eventConfig": {
                    "authProviders": [{"authType": "API_KEY"}],
                    "connectionAuthModes": [{"authType": "NOT_AN_AUTH_TYPE"}],
                    "defaultPublishAuthModes": [{"authType": "API_KEY"}],
                    "defaultSubscribeAuthModes": [{"authType": "API_KEY"}],
                },
            }),
            "eventConfig.connectionAuthModes.1.member.authType",
        ),
    ];

    for (label, method, path, body, member) in rows {
        let answer = call(&router, method, path, Some(body)).await;
        assert_eq!(
            (answer.status, answer.error_type.as_str()),
            (REFUSED, FRAMEWORK_CODE),
            "case {label:?}: expected {REFUSED} {FRAMEWORK_CODE}, got {answer:?}"
        );
        assert!(
            answer.message.starts_with("1 validation error detected: ")
                && answer
                    .message
                    .contains(&format!("Value at '{member}' failed to satisfy constraint: ")),
            "case {label:?}: expected the constraint report naming {member:?}, got {answer:?}"
        );
    }
}
