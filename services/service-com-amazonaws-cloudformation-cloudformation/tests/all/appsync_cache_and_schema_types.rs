// SPDX-License-Identifier: CC0-1.0

//! The AppSync resources a stack declares for ONE GraphQL API's caching and type system, and
//! the AppSync estate an `AWS::Serverless::GraphQLApi` declaration becomes — end to end.
//!
//! RULE: a template may declare every resource type CloudFormation publishes for a service this
//! emulator mounts, and a declared resource of such a type is created in the service that OWNS
//! it through that service's own create — so an `AWS::AppSync::ApiCache` is the cache
//! `GetApiCache` reports and an `AWS::AppSync::Type` is the type `GetType` reports, deleting the
//! stack takes each of them away again, and a declaration the owning service REFUSES fails its
//! resource with that service's own sentence rather than being reported as created.
//!
//! RULE: a SAM declaration is shorthand for the resources the transform writes out, and
//! CloudFormation plans and deploys that OUTPUT — so an `AWS::Serverless::GraphQLApi` is the
//! `AWS::AppSync::GraphQLApi` the expansion produces, with the schema, keys, functions,
//! resolvers and cache it states around it, each created in AWS AppSync itself and each of the
//! stack's outputs carrying the value that service answered. A declaration missing a property
//! the SAM schema requires is a document the transform FAILS on, so the work that submitted it
//! ends in that failure: a change set in `FAILED`, which nothing can execute.
//!
//! The rows differ along what the rules generalise over: which of the types the template
//! declares, how many types one API's schema is extended with, the TTL, instance type and
//! caching behaviour a cache is created with (both published bounds of the documented TTL
//! window and a value past one of them), the language the template is written in (JSON or
//! YAML), which authorization a SAM API admits requests under, whether the declaration carries
//! a function, a resolver, a key and a cache beside its schema, and WHICH SHAPE it states each
//! in — code written inline or held in an Amazon S3 object, a data source written out or named
//! by the one value that stands for no backend at all, a resolver that runs a pipeline of
//! functions or one data source of its own.
//!
//! No expected value is read out of the answer being checked: each is either what the row's own
//! template declares, or what the OWNING service reports for the resource. Everything goes over
//! the wire each service speaks through the one router `harness.rs` builds — the CloudFormation
//! calls over its awsQuery wire, the AppSync reads over that service's own `restJson1` wire.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_event_and_merged_api_resources::appsync;
use crate::stack_resource_provisioning::s3;
use crate::harness::{
    call, create_stack, failed_resource_reason, member, quoted_and_class, router, settled_stack,
    stack_event_reasons, xml_text, xml_texts, REGION,
};

/// How long one poll waits before the next, and how many are made, for a wait on a resource the
/// owning service has been asked to remove or on a change set still being computed.
///
/// The transitions are owed on the services' own clocks, so each wait is for the STATE rather
/// than for a span, with a deadline generous enough for a loaded host running every suite of
/// the workspace beside this one.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// See [`POLL_INTERVAL`].
const POLLS: usize = 2_400;

/// The documented bounds of an API cache's TTL window: "Valid values are 1–3,600 seconds"
/// (`CreateApiCache$ttl`).
const TTL_MIN: i64 = 1;
const TTL_MAX: i64 = 3_600;

/// AppSync's own sentence for a TTL outside that window, which is what a stack whose cache
/// states one must report on the failed resource.
/// Source: the service's `invalid_cache_ttl_message`, read from the owning crate so this suite
/// cannot drift from the sentence that service answers.
fn invalid_ttl_sentence() -> String {
    service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state::invalid_cache_ttl_message()
}

/// The stack's outputs, keyed by `OutputKey`: the answer carries one `OutputValue` per key, so
/// the two parallel lists zip.
fn outputs_of(case: &str, described: &str) -> BTreeMap<String, String> {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?} in \
         {described}"
    );
    keys.into_iter().zip(values).collect()
}

/// One output's value, or a panic naming the case and what was there.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// Wait until AppSync answers `uri` with HTTP 404, asking the stack about itself in between: a
/// reporting call is what advances a deletion the stack still owes.
async fn wait_until_gone(router: &MultiServiceRouter, stack: &str, uri: &str, case: &str) {
    let mut answered = 0;
    let mut last = Value::Null;
    for _ in 0..POLLS {
        let (status, read) = appsync(router, uri).await;
        answered = status;
        last = read;
        if status == 404 {
            return;
        }
        let _ = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {case:?}: expected HTTP 404 from {uri:?} once the stack had been deleted, got \
         {answered} with body {last}"
    );
}

/// The cache a row declares, as `GetApiCache` must then report it.
struct Cache {
    ttl: i64,
    instance_type: &'static str,
    behavior: &'static str,
}

/// One row of the cache-and-type table.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: String,
    /// The cache the template declares, or `None` for a row that declares none.
    cache: Option<Cache>,
    /// Each type the template declares, by the name its definition declares.
    types: &'static [&'static str],
    /// The logical id whose create the owning service must REFUSE, for a row whose declaration
    /// it cannot carry out, with the sentence that resource's failure must then carry.
    refused: Option<(&'static str, &'static str)>,
}

/// The estate every row declares around the cache and the types it is about: a GraphQL API and
/// the schema it serves, which is what a type extends and what a cache caches responses from.
fn api_and_schema_yaml(name: &str, auth: &str) -> String {
    format!(
        "Resources:\n\
         \u{20}\u{20}Api:\n\
         \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::GraphQLApi\n\
         \u{20}\u{20}\u{20}\u{20}Properties:\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Name: {name}\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}AuthenticationType: {auth}\n\
         \u{20}\u{20}Schema:\n\
         \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::GraphQLSchema\n\
         \u{20}\u{20}\u{20}\u{20}Properties:\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiId: !GetAtt Api.ApiId\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Definition: \"type Query {{ ping: String }}\"\n"
    )
}

/// A cache declaration, under the logical id `Cache`.
fn cache_yaml(ttl: i64, instance_type: &str, behavior: &str, health: &str) -> String {
    format!(
        "\u{20}\u{20}Cache:\n\
         \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::ApiCache\n\
         \u{20}\u{20}\u{20}\u{20}Properties:\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiId: !GetAtt Api.ApiId\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiCachingBehavior: {behavior}\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Ttl: {ttl}\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Type: {instance_type}\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}HealthMetricsConfig: {health}\n"
    )
}

/// One schema-type declaration, under a logical id of its own. The type DEPENDS ON the schema:
/// it extends the type system that document installs, which AppSync will not alter while the
/// schema is still being created.
fn type_yaml(logical_id: &str, definition: &str) -> String {
    format!(
        "\u{20}\u{20}{logical_id}:\n\
         \u{20}\u{20}\u{20}\u{20}Type: AWS::AppSync::Type\n\
         \u{20}\u{20}\u{20}\u{20}DependsOn: Schema\n\
         \u{20}\u{20}\u{20}\u{20}Properties:\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}ApiId: !GetAtt Api.ApiId\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Format: SDL\n\
         \u{20}\u{20}\u{20}\u{20}\u{20}\u{20}Definition: \"{definition}\"\n"
    )
}

/// The outputs every row publishes: the API's own id, and — where the row declares them — the
/// cache's `Ref` and each type's `Ref`, name and ARN.
fn outputs_yaml(cache: bool, types: &[&str]) -> String {
    let mut out = String::from(
        "Outputs:\n\
         \u{20}\u{20}ApiIdOut:\n\
         \u{20}\u{20}\u{20}\u{20}Value: !GetAtt Api.ApiId\n",
    );
    if cache {
        out.push_str(
            "\u{20}\u{20}CacheRef:\n\
             \u{20}\u{20}\u{20}\u{20}Value: !Ref Cache\n",
        );
    }
    for (position, _) in types.iter().enumerate() {
        out.push_str(&format!(
            "\u{20}\u{20}TypeRef{position}:\n\
             \u{20}\u{20}\u{20}\u{20}Value: !Ref Type{position}\n\
             \u{20}\u{20}TypeName{position}:\n\
             \u{20}\u{20}\u{20}\u{20}Value: !GetAtt Type{position}.Name\n\
             \u{20}\u{20}TypeArn{position}:\n\
             \u{20}\u{20}\u{20}\u{20}Value: !GetAtt Type{position}.TypeArn\n"
        ));
    }
    out
}

/// The table: the class the first rule covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cache at the window's lower bound and one added type, in YAML",
            stack: "appsync-cache-and-type-lower",
            template: format!(
                "{}{}{}{}",
                api_and_schema_yaml("orders-api", "API_KEY"),
                cache_yaml(TTL_MIN, "SMALL", "FULL_REQUEST_CACHING", "ENABLED"),
                type_yaml("Type0", "enum Status { OPEN CLOSED }"),
                outputs_yaml(true, &["Status"]),
            ),
            cache: Some(Cache {
                ttl: TTL_MIN,
                instance_type: "SMALL",
                behavior: "FULL_REQUEST_CACHING",
            }),
            types: &["Status"],
            refused: None,
        },
        Row {
            case: "a cache at the window's upper bound and two added types, in YAML",
            stack: "appsync-cache-and-types-upper",
            template: format!(
                "{}{}{}{}{}",
                api_and_schema_yaml("audit-api", "AWS_IAM"),
                cache_yaml(TTL_MAX, "LARGE_2X", "PER_RESOLVER_CACHING", "DISABLED"),
                type_yaml("Type0", "type Audit { id: ID! }"),
                type_yaml("Type1", "input AuditFilter { id: ID }"),
                outputs_yaml(true, &["Audit", "AuditFilter"]),
            ),
            cache: Some(Cache {
                ttl: TTL_MAX,
                instance_type: "LARGE_2X",
                behavior: "PER_RESOLVER_CACHING",
            }),
            types: &["Audit", "AuditFilter"],
            refused: None,
        },
        Row {
            case: "one added type and no cache, in JSON",
            stack: "appsync-type-only",
            template: concat!(
                r#"{"Resources":{"#,
                r#""Api":{"Type":"AWS::AppSync::GraphQLApi","Properties":{"#,
                r#""Name":"shipping-api","AuthenticationType":"API_KEY"}},"#,
                r#""Schema":{"Type":"AWS::AppSync::GraphQLSchema","Properties":{"#,
                r#""ApiId":{"Fn::GetAtt":["Api","ApiId"]},"#,
                r#""Definition":"type Query { ping: String }"}},"#,
                r#""Type0":{"Type":"AWS::AppSync::Type","DependsOn":["Schema"],"Properties":{"#,
                r#""ApiId":{"Fn::GetAtt":["Api","ApiId"]},"Format":"SDL","#,
                r#""Definition":"type Shipment { id: ID! }"}}},"#,
                r#""Outputs":{"#,
                r#""ApiIdOut":{"Value":{"Fn::GetAtt":["Api","ApiId"]}},"#,
                r#""TypeRef0":{"Value":{"Ref":"Type0"}},"#,
                r#""TypeName0":{"Value":{"Fn::GetAtt":["Type0","Name"]}},"#,
                r#""TypeArn0":{"Value":{"Fn::GetAtt":["Type0","TypeArn"]}}}}"#,
            )
            .to_string(),
            cache: None,
            types: &["Shipment"],
            refused: None,
        },
        Row {
            case: "a cache whose TTL is one second past the window's upper bound",
            stack: "appsync-cache-ttl-past-the-bound",
            template: format!(
                "{}{}{}",
                api_and_schema_yaml("refused-api", "API_KEY"),
                cache_yaml(TTL_MAX + 1, "SMALL", "FULL_REQUEST_CACHING", "ENABLED"),
                outputs_yaml(false, &[]),
            ),
            cache: None,
            types: &[],
            refused: Some(("Cache", "the TTL window")),
        },
    ]
}

/// Every row: the stack reaches `CREATE_COMPLETE`, the cache and the types it declared are the
/// ones AppSync reports, the values it publishes are the ones that service answered, and
/// deleting the stack takes the API and its cache away again — while a declaration AppSync
/// refuses fails its own resource with that service's sentence and rolls the stack back.
#[tokio::test]
async fn a_stack_provisions_the_appsync_cache_and_schema_types_it_declares() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let (status, body) = create_stack(&router, row.stack, &row.template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();

        if let Some((logical_id, what)) = row.refused {
            assert_eq!(
                settled, "ROLLBACK_COMPLETE",
                "case {case:?}: expected the stack to roll back on {what}, got {described}"
            );
            let reason = failed_resource_reason(
                case,
                &router,
                REGION,
                row.stack,
                logical_id,
                "CREATE_FAILED",
            )
            .await;
            let (quoted, class) = quoted_and_class(case, &reason);
            assert!(
                quoted.starts_with(&invalid_ttl_sentence()),
                "case {case:?}: expected the resource to carry AppSync's own refusal of {what}, \
                 got {reason:?}"
            );
            assert_eq!(
                class, "InvalidRequest",
                "case {case:?}: expected the refusal to be classified as the client's, got \
                 {reason:?}"
            );
            continue;
        }

        assert_eq!(
            settled, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to be created, got {described}"
        );
        let outputs = outputs_of(case, &described);
        let api_id = output(&outputs, "ApiIdOut", case);

        if let Some(cache) = &row.cache {
            let (status, read) = appsync(&router, &format!("/v1/apis/{api_id}/ApiCaches")).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetApiCache on the id the stack published \
                 ({api_id:?}), got {status} with body {read}"
            );
            let reported = read.get("apiCache").cloned().unwrap_or(Value::Null);
            assert_eq!(
                reported.get("ttl").and_then(Value::as_i64),
                Some(cache.ttl),
                "case {case:?}: expected the declared TTL, got {reported}"
            );
            assert_eq!(
                reported.get("type").and_then(Value::as_str),
                Some(cache.instance_type),
                "case {case:?}: expected the declared instance type, got {reported}"
            );
            assert_eq!(
                reported.get("apiCachingBehavior").and_then(Value::as_str),
                Some(cache.behavior),
                "case {case:?}: expected the declared caching behaviour, got {reported}"
            );
            // "Ref returns the ApiCache ApiId": the API that holds the cache is all that
            // identifies one.
            assert_eq!(
                output(&outputs, "CacheRef", case),
                api_id,
                "case {case:?}: expected the cache's Ref to be the API's id, got {outputs:?}"
            );
        }

        for (position, name) in row.types.iter().enumerate() {
            let (status, read) = appsync(
                &router,
                &format!("/v1/apis/{api_id}/types/{name}?format=SDL"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetType {name:?}, got {status} with body \
                 {read}"
            );
            let reported = read.get("type").cloned().unwrap_or(Value::Null);
            let arn = reported
                .get("arn")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                output(&outputs, &format!("TypeName{position}"), case),
                *name,
                "case {case:?}: expected the type's published name to be the one its definition \
                 declares, got {outputs:?}"
            );
            assert_eq!(
                output(&outputs, &format!("TypeArn{position}"), case),
                arn,
                "case {case:?}: expected the type's published ARN to be the one AppSync built \
                 ({arn:?}), got {outputs:?}"
            );
            assert_eq!(
                output(&outputs, &format!("TypeRef{position}"), case),
                arn,
                "case {case:?}: expected the type's Ref to be that same ARN, got {outputs:?}"
            );
        }

        // ...and deleting the stack takes every one of them away again.
        let (status, body) = call(
            &router,
            "DeleteStack",
            &[member("StackName", row.stack)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        wait_until_gone(&router, row.stack, &format!("/v1/apis/{api_id}"), case).await;
    }
}

/// The capability a client acknowledges to deploy a template that invokes a MACRO: "if your
/// stack template contains macros… you must acknowledge this capability" — the SAM transform is
/// one, so every row below states it.
const AUTO_EXPAND: &str = "CAPABILITY_AUTO_EXPAND";

/// One row of the SAM table: a declaration, and what the rule says the AppSync estate it stands
/// for must then be.
struct SamRow {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    /// The name the expanded API must carry, which is the declaration's own where it states one
    /// and its logical id otherwise.
    api_name: &'static str,
    /// The authorization the expanded API must admit requests under.
    auth: &'static str,
    /// The TTL of the cache the declaration states, or `None` for a row that states none.
    cache_ttl: Option<i64>,
    /// The name of the pipeline function the declaration states, or `None` for a row that
    /// states none.
    function: Option<&'static str>,
    /// The `(type, field)` of the resolver the declaration states, or `None` for a row that
    /// states none.
    resolver: Option<(&'static str, &'static str)>,
}

const SAM_ROWS: &[SamRow] = &[
    SamRow {
        case: "a GraphQL API with an inline schema and IAM authorization",
        stack: "sam-graphqlapi-minimal",
        template: concat!(
            "Transform: AWS::Serverless-2016-10-31\n",
            "Resources:\n",
            "  Api:\n",
            "    Type: AWS::Serverless::GraphQLApi\n",
            "    Properties:\n",
            "      Name: sam-orders-api\n",
            "      SchemaInline: \"type Query { ping: String }\"\n",
            "      Auth:\n",
            "        Type: AWS_IAM\n",
            "Outputs:\n",
            "  ApiIdOut:\n",
            "    Value: !GetAtt Api.ApiId\n",
            "  ApiArnOut:\n",
            "    Value: !GetAtt Api.Arn\n",
            "  GraphQLUrlOut:\n",
            "    Value: !GetAtt Api.GraphQLUrl\n",
            "  ApiRef:\n",
            "    Value: !Ref Api\n",
        ),
        api_name: "sam-orders-api",
        auth: "AWS_IAM",
        cache_ttl: None,
        function: None,
        resolver: None,
    },
    SamRow {
        case: "a GraphQL API with a key, a cache, a pipeline function and a resolver",
        stack: "sam-graphqlapi-estate",
        template: concat!(
            "Transform: AWS::Serverless-2016-10-31\n",
            "Resources:\n",
            "  Api:\n",
            "    Type: AWS::Serverless::GraphQLApi\n",
            "    Properties:\n",
            "      SchemaInline: \"type Query { ping: String }\"\n",
            "      Auth:\n",
            "        Type: API_KEY\n",
            "      ApiKeys:\n",
            "        keyOne:\n",
            "          Description: the suite's key\n",
            "      Cache:\n",
            "        ApiCachingBehavior: FULL_REQUEST_CACHING\n",
            "        Ttl: 60\n",
            "        Type: SMALL\n",
            "      Functions:\n",
            "        pingFn:\n",
            "          DataSource: NONE\n",
            "          Runtime:\n",
            "            Name: APPSYNC_JS\n",
            "            Version: \"1.0.0\"\n",
            "          InlineCode: \"export function request() { return {} }\"\n",
            "      Resolvers:\n",
            "        Query:\n",
            "          ping:\n",
            "            Runtime:\n",
            "              Name: APPSYNC_JS\n",
            "              Version: \"1.0.0\"\n",
            "            Pipeline:\n",
            "              - pingFn\n",
            "            InlineCode: \"export function request() { return {} }\"\n",
            "Outputs:\n",
            "  ApiIdOut:\n",
            "    Value: !GetAtt Api.ApiId\n",
            "  ApiArnOut:\n",
            "    Value: !GetAtt Api.Arn\n",
            "  GraphQLUrlOut:\n",
            "    Value: !GetAtt Api.GraphQLUrl\n",
            "  ApiRef:\n",
            "    Value: !Ref Api\n",
        ),
        api_name: "Api",
        auth: "API_KEY",
        cache_ttl: Some(60),
        function: Some("pingFn"),
        resolver: Some(("Query", "ping")),
    },
];

/// Every row: the stack reaches `CREATE_COMPLETE`, the API the declaration stands for is one
/// `GetGraphqlApi` reports under the declared name and authorization, every output carries the
/// value AppSync answered, each resource the declaration states around the API is one that
/// service holds, and deleting the stack takes the API away again.
#[tokio::test]
async fn a_sam_graphql_api_becomes_the_appsync_estate_it_declares() {
    let router = router();

    for row in SAM_ROWS {
        let case = row.case;
        let (status, body) = create_stack(
            &router,
            row.stack,
            row.template,
            &[member("Capabilities.member.1", AUTO_EXPAND)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to be created, got {described} after {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        let outputs = outputs_of(case, &described);
        let api_id = output(&outputs, "ApiIdOut", case);

        let (status, read) = appsync(&router, &format!("/v1/apis/{api_id}")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetGraphqlApi on the id the stack published \
             ({api_id:?}), got {status} with body {read}"
        );
        let api = read.get("graphqlApi").cloned().unwrap_or(Value::Null);
        assert_eq!(
            api.get("name").and_then(Value::as_str),
            Some(row.api_name),
            "case {case:?}: expected the API to report the declared name, got {api}"
        );
        assert_eq!(
            api.get("authenticationType").and_then(Value::as_str),
            Some(row.auth),
            "case {case:?}: expected the API to admit the declared authorization, got {api}"
        );
        // Every published value is the one AppSync answered with — never one CloudFormation
        // invented, and never an output with no value at all.
        let arn = api.get("arn").and_then(Value::as_str).unwrap_or_default();
        let url = api
            .get("uris")
            .and_then(|uris| uris.get("GRAPHQL"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            output(&outputs, "ApiArnOut", case),
            arn,
            "case {case:?}: expected the ARN output to be the one AppSync built, got {api}"
        );
        assert_eq!(
            output(&outputs, "ApiRef", case),
            arn,
            "case {case:?}: expected the Ref output to be that same ARN, got {api}"
        );
        assert_eq!(
            output(&outputs, "GraphQLUrlOut", case),
            url,
            "case {case:?}: expected the endpoint output to be the URL AppSync serves the API \
             at, got {api}"
        );
        assert!(
            !url.is_empty(),
            "case {case:?}: expected an endpoint a client can dial, got {api}"
        );
        // ...and the schema the declaration stated inline is the one the API serves.
        let (status, schema) = appsync(
            &router,
            &format!("/v1/apis/{api_id}/types/Query?format=SDL"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the declared schema to be installed, got {status} with body \
             {schema}"
        );

        if let Some(ttl) = row.cache_ttl {
            let (status, read) = appsync(&router, &format!("/v1/apis/{api_id}/ApiCaches")).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetApiCache, got {status} with body {read}"
            );
            assert_eq!(
                read.get("apiCache")
                    .and_then(|cache| cache.get("ttl"))
                    .and_then(Value::as_i64),
                Some(ttl),
                "case {case:?}: expected the declared TTL on the API's cache, got {read}"
            );
        }

        if let Some(name) = row.function {
            let (status, read) = appsync(&router, &format!("/v1/apis/{api_id}/functions")).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from ListFunctions, got {status} with body \
                 {read}"
            );
            let named: Vec<String> = read
                .get("functions")
                .and_then(Value::as_array)
                .map(|functions| {
                    functions
                        .iter()
                        .filter_map(|function| function.get("name").and_then(Value::as_str))
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                named.iter().any(|held| held == name),
                "case {case:?}: expected AppSync to hold the declared function {name:?}, got \
                 {named:?}"
            );
        }

        if let Some((type_name, field)) = row.resolver {
            let (status, read) = appsync(
                &router,
                &format!("/v1/apis/{api_id}/types/{type_name}/resolvers/{field}"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetResolver on {type_name}.{field}, got \
                 {status} with body {read}"
            );
            let resolver = read.get("resolver").cloned().unwrap_or(Value::Null);
            assert_eq!(
                resolver.get("kind").and_then(Value::as_str),
                Some("PIPELINE"),
                "case {case:?}: expected the declared pipeline resolver, got {resolver}"
            );
        }

        let (status, body) = call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        wait_until_gone(&router, row.stack, &format!("/v1/apis/{api_id}"), case).await;
    }
}

/// The sentence the SAM validator reports a declaration missing a required property in, as the
/// transform's aggregate diagnostic words it.
const MISSING_AUTH: &str = "Resource with id [Api] is invalid. Missing required property 'Auth'.";

/// A declaration the transform FAILS on cannot be deployed: the change set that submitted it
/// settles in `FAILED` carrying the macro's own diagnostic, and an execution of it is refused on
/// that status rather than driving the stack anywhere.
#[tokio::test]
async fn a_sam_graphql_api_with_no_auth_leaves_a_change_set_nothing_can_execute() {
    let router = router();
    const STACK: &str = "sam-graphqlapi-no-auth";
    const CHANGE_SET: &str = "sam-graphqlapi-no-auth-cs";
    const TEMPLATE: &str = concat!(
        "Transform: AWS::Serverless-2016-10-31\n",
        "Resources:\n",
        "  Api:\n",
        "    Type: AWS::Serverless::GraphQLApi\n",
        "    Properties:\n",
        "      SchemaInline: \"type Query { ping: String }\"\n",
    );
    let case = "a SAM GraphQL API that states no Auth";

    let (status, body) = call(
        &router,
        "CreateChangeSet",
        &[
            member("StackName", STACK),
            member("ChangeSetName", CHANGE_SET),
            member("ChangeSetType", "CREATE"),
            member("Capabilities.member.1", AUTO_EXPAND),
            member("TemplateBody", TEMPLATE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the submission to be accepted, got {status} with body {body}"
    );

    // The creation is computed on the service's own clock, so the wait is for its terminal
    // status rather than for a span.
    let mut described = String::new();
    let mut settled = String::new();
    for _ in 0..POLLS {
        let (status, body) = call(
            &router,
            "DescribeChangeSet",
            &[
                member("ChangeSetName", CHANGE_SET),
                member("StackName", STACK),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeChangeSet to answer, got {status} with body {body}"
        );
        settled = xml_text(&body, "Status").unwrap_or_default();
        described = body;
        if settled != "CREATE_PENDING" && settled != "CREATE_IN_PROGRESS" {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    assert_eq!(
        settled, "FAILED",
        "case {case:?}: expected the change set to fail on the transform, got {described}"
    );
    let reason = xml_text(&described, "StatusReason").unwrap_or_default();
    assert!(
        reason.contains(MISSING_AUTH),
        "case {case:?}: expected the reason to carry {MISSING_AUTH:?}, got {reason:?}"
    );

    // ...and nothing can execute it: the stack it would have created stays in review, so it
    // never reaches a created status at all.
    let (status, body) = call(
        &router,
        "ExecuteChangeSet",
        &[
            member("ChangeSetName", CHANGE_SET),
            member("StackName", STACK),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the execution to be refused, got {status} with body {body}"
    );
    assert!(
        body.contains("InvalidChangeSetStatus"),
        "case {case:?}: expected the refusal to name the change set's status, got {body}"
    );
    let (status, body) = call(&router, "DescribeStacks", &[member("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeStacks to answer, got {status} with body {body}"
    );
    assert_eq!(
        xml_text(&body, "StackStatus").as_deref(),
        Some("REVIEW_IN_PROGRESS"),
        "case {case:?}: expected the stack to stay in review, got {body}"
    );
}

/// The bucket a declaration's code objects are staged in, as a client's own `PutObject` stores
/// them before it deploys.
const CODE_BUCKET: &str = "appsync-sam-code";

/// The key one row's function code is staged under, and the code that object holds.
const CODE_KEY: &str = "handlers/ping.js";
const STAGED_CODE: &str = "export function request(ctx) { return { payload: null } }";

/// One row of the shapes table: a declaration, and the function and resolver AppSync must then
/// hold for it.
struct ShapeRow {
    case: &'static str,
    stack: &'static str,
    /// The `Properties` of the one `AWS::Serverless::GraphQLApi` the row declares, below its
    /// `Auth` and its inline schema.
    properties: &'static str,
    /// The name of the function AppSync must hold, or `None` for a row that declares none.
    function: Option<&'static str>,
    /// The `(type, field)` of the resolver AppSync must hold, and the `ResolverKind` it must
    /// report, or `None` for a row that declares none.
    resolver: Option<(&'static str, &'static str, &'static str)>,
}

/// The rows: every SHAPE a declaration may state the code its functions run, the data sources
/// they read and the resolvers that run them in.
const SHAPE_ROWS: &[ShapeRow] = &[
    ShapeRow {
        case: "a function whose code is staged in Amazon S3, read by a pipeline resolver",
        stack: "sam-graphqlapi-staged-code",
        properties: concat!(
            "      Functions:\n",
            "        pingFn:\n",
            "          DataSource: NONE\n",
            "          Runtime:\n",
            "            Name: APPSYNC_JS\n",
            "            Version: \"1.0.0\"\n",
            "          CodeUri: s3://appsync-sam-code/handlers/ping.js\n",
            "      Resolvers:\n",
            "        Query:\n",
            "          ping:\n",
            "            Runtime:\n",
            "              Name: APPSYNC_JS\n",
            "              Version: \"1.0.0\"\n",
            "            Pipeline:\n",
            "              - pingFn\n",
            "            InlineCode: \"export function request() { return {} }\"\n",
        ),
        function: Some("pingFn"),
        resolver: Some(("Query", "ping", "PIPELINE")),
    },
    ShapeRow {
        case: "a Lambda data source written out, named by a batched function and by a caching \
               resolver",
        stack: "sam-graphqlapi-declared-source",
        properties: concat!(
            "      DataSources:\n",
            "        Lambda:\n",
            "          pingSource:\n",
            "            FunctionArn: arn:aws:lambda:us-east-1:000000000000:function:ping\n",
            "            ServiceRoleArn: arn:aws:iam::000000000000:role/service-role/appsync\n",
            "      Functions:\n",
            "        pingFn:\n",
            "          DataSource: pingSource\n",
            "          Description: the suite's function\n",
            // A non-zero batch size asks for the batched invocation only a Lambda data
            // source is called with, which is the data source this row declares.
            "          MaxBatchSize: 5\n",
            "          Runtime:\n",
            "            Name: APPSYNC_JS\n",
            "            Version: \"1.0.0\"\n",
            "          InlineCode: \"export function request() { return {} }\"\n",
            "      Resolvers:\n",
            "        Query:\n",
            "          ping:\n",
            "            DataSource: pingSource\n",
            "            Caching:\n",
            "              Ttl: 60\n",
            "              CachingKeys:\n",
            "                - $context.arguments.id\n",
            "            Runtime:\n",
            "              Name: APPSYNC_JS\n",
            "              Version: \"1.0.0\"\n",
            "            InlineCode: \"export function request() { return {} }\"\n",
        ),
        function: Some("pingFn"),
        resolver: Some(("Query", "ping", "UNIT")),
    },
    ShapeRow {
        case: "a function that runs its mapping templates rather than code",
        stack: "sam-graphqlapi-template-function",
        properties: concat!(
            "      Functions:\n",
            "        pingFn:\n",
            "          DataSource: NONE\n",
        ),
        function: Some("pingFn"),
        resolver: None,
    },
];

/// Every row: the declaration is expanded whichever shape it states its code, its data sources
/// and its resolvers in, the stack reaches `CREATE_COMPLETE`, and AppSync holds the function and
/// the resolver the declaration asked for — the resolver in the kind the shape it was declared
/// in makes it.
#[tokio::test]
async fn a_sam_graphql_api_is_expanded_whichever_shape_it_states() {
    let router = router();
    // The code one row holds in Amazon S3, staged as a client's own calls store it — so the
    // function that names it is created with the document that object carries.
    let created = s3(&router, "PUT", &format!("/{CODE_BUCKET}"), b"").await;
    assert_eq!(
        created.status, 200,
        "the staging bucket must be created first, got {} {}",
        created.status, created.body
    );
    let stored = s3(
        &router,
        "PUT",
        &format!("/{CODE_BUCKET}/{CODE_KEY}"),
        STAGED_CODE.as_bytes(),
    )
    .await;
    assert_eq!(
        stored.status, 200,
        "the code object must be staged first, got {} {}",
        stored.status, stored.body
    );

    for row in SHAPE_ROWS {
        let case = row.case;
        let template = format!(
            "Transform: AWS::Serverless-2016-10-31\n\
             Resources:\n\
             \u{20} Api:\n\
             \u{20}   Type: AWS::Serverless::GraphQLApi\n\
             \u{20}   Properties:\n\
             \u{20}     SchemaInline: \"type Query {{ ping: String }}\"\n\
             \u{20}     Auth:\n\
             \u{20}       Type: AWS_IAM\n\
             {}Outputs:\n\
             \u{20} ApiIdOut:\n\
             \u{20}   Value: !GetAtt Api.ApiId\n",
            row.properties
        );
        let (status, body) = create_stack(
            &router,
            row.stack,
            &template,
            &[member("Capabilities.member.1", AUTO_EXPAND)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to be created, got {described} after {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        let outputs = outputs_of(case, &described);
        let api_id = output(&outputs, "ApiIdOut", case);

        if let Some(name) = row.function {
            let (status, read) = appsync(&router, &format!("/v1/apis/{api_id}/functions")).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from ListFunctions, got {status} with body \
                 {read}"
            );
            let held = read
                .get("functions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                held.iter()
                    .any(|function| function.get("name").and_then(Value::as_str) == Some(name)),
                "case {case:?}: expected AppSync to hold the declared function {name:?}, got \
                 {held:?}"
            );
        }

        if let Some((type_name, field, kind)) = row.resolver {
            let (status, read) = appsync(
                &router,
                &format!("/v1/apis/{api_id}/types/{type_name}/resolvers/{field}"),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetResolver on {type_name}.{field}, got \
                 {status} with body {read}"
            );
            let resolver = read.get("resolver").cloned().unwrap_or(Value::Null);
            assert_eq!(
                resolver.get("kind").and_then(Value::as_str),
                Some(kind),
                "case {case:?}: expected the resolver to be of the declared kind, got {resolver}"
            );
        }

        let (status, body) = call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        wait_until_gone(&router, row.stack, &format!("/v1/apis/{api_id}"), case).await;
    }
}
