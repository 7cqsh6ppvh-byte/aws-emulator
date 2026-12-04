// SPDX-License-Identifier: CC0-1.0

//! A GraphQL API that set up more than one authorization mode, reached the way a client reaches
//! it — by POSTing to the address the API published for its GraphQL endpoint — WHEREVER the user
//! pool mode is written in its configuration.
//!
//! RULE: a call on such an API is ALWAYS answered, and the modes the API set up are its own
//! `authenticationType` together with every entry of `additionalAuthenticationProviders`,
//! whatever order and however many are written: an identity token any user pool the API
//! configured signed places the call in the user pool mode, whichever provider named that pool,
//! and the schema's `@aws_*` directives then decide field by field — the field's own directives
//! where it writes any, else the API's own `authenticationType` — so a field that mode reaches
//! is answered 200 with the value its resolver computes from the token's own claims, a field it
//! does not is answered 200 with the field null and one `Unauthorized` error of its path, and a
//! token no configured pool signed and no other mode admits reaches no field at all and is
//! answered that mode's `UnauthorizedException`.
//!
//! Three services have to agree for that to hold — Amazon Cognito user pools mints and signs the
//! identity tokens, Lambda runs the authorizer that decides the API's other token mode, and
//! AppSync publishes the endpoint, places the material and judges each field — so this is the
//! suite that can pin it.
//!
//! The rows span what the rule generalises over: WHERE the user pool mode is written (the API's
//! own `authenticationType`, the first of two additional providers, the last of two, and one of
//! two providers that both name a pool), HOW MANY modes the API set up beside it (one, two,
//! three), WHICH configured pool minted the token a call presents (each of two), the MATERIAL a
//! call presents (an identity token of a configured pool, one of a pool the API does not
//! configure, a token the API's authorizer grants, and a SigV4 signature), and the directives a
//! field is written under (one naming the user pool mode, one naming the Lambda mode, and none
//! at all).
//!
//! The sibling suite [`crate::appsync_multi_provider_field_directive_authorization`] pins the
//! same rule over ONE arrangement, the recorded one; what is varied here is the arrangement
//! itself.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    appsync_ok, build_router, create_function, post_published_uri,
};
use crate::appsync_multi_provider_field_directive_authorization::{
    pool_with_signed_in_user, refused_fields, sigv4_material, Pool, AUTHORIZER_HANDLER, BUDGET,
    DATA_SOURCE, FIELD_ERROR_TYPE, FIELD_REFUSAL, GRANTED_TOKEN, LOOK_AGAIN, REGION,
    SCHEMA_CREATED, UNAUTHORIZED_ERROR_TYPE, UNAUTHORIZED_MESSAGE, UNAUTHORIZED_STATUS,
};

/// The two modes an arrangement writes beside `AWS_IAM`, as `AuthenticationType` names them
/// (`smithy_query` query="shape" shape="AuthenticationType").
const USER_POOL_MODE: &str = "AMAZON_COGNITO_USER_POOLS";
const LAMBDA_MODE: &str = "AWS_LAMBDA";
const IAM_MODE: &str = "AWS_IAM";

/// The action the API's own `userPoolConfig` states where an arrangement sets the user pool mode
/// up as the API's `authenticationType`: `defaultAction` is a required member of `UserPoolConfig`
/// (`smithy_query` query="shape" shape="UserPoolConfig"), and `ALLOW` is "the action that you
/// want your GraphQL API to take when a request … doesn't match the … configuration" that leaves
/// the schema's own directives the only thing deciding a field.
const ALLOW: &str = "ALLOW";

/// The function the API's Lambda mode is decided by, shared by every arrangement that sets that
/// mode up: one handler, so what differs between arrangements is only the configuration.
const AUTHORIZER_FUNCTION: &str = "arrangement-authorizer";

/// The type every field below is declared on.
const QUERY_TYPE: &str = "Query";

/// The schema every arrangement serves: one field reserved for the user pool mode, one reserved
/// for the Lambda mode, and one under no directive at all — the field whose reachable modes are
/// the API's own `authenticationType`, which is what varies between arrangements.
const SCHEMA: &str = "\
schema {\n  query: Query\n}\n\
\n\
type Query {\n  \
pooled: String @aws_cognito_user_pools\n  \
lambdaMarked: String @aws_lambda\n  \
unmarked: String\n}\n";

/// What the fields under no directive and under the Lambda directive resolve to: a constant, so
/// that a served answer says the field was reached and nothing else.
const UNMARKED_VALUE: &str = "unmarked";
const LAMBDA_VALUE: &str = "lambda";

/// What one graded call must be ANSWERED — the three answers the rule allows, and the only ones.
#[derive(Debug, Clone)]
enum Answer {
    /// 200, the field resolving this value, and no error at all.
    Served(String),
    /// 200, the field null, and one `Unauthorized` error of the field's own path.
    Denied,
    /// 401 and the one refusal a call no mode of the API authorizes earns, with no data.
    Refused,
}

/// One graded call: the material it presents, the field it selects, and what it must be answered.
struct Row {
    case: &'static str,
    material: String,
    field: &'static str,
    answer: Answer,
}

/// One API arrangement: how its modes are configured, and the calls graded against it.
struct Arrangement {
    case: &'static str,
    /// The `CreateGraphqlApi` request body, less the name.
    configuration: Value,
    rows: Vec<Row>,
}

/// RULE: wherever the user pool mode is written among the modes an API set up, an identity token
/// a pool that provider names signed places the call in that mode, the schema's directives then
/// decide each field, and every call is answered — served, denied field by field, or refused.
#[tokio::test]
async fn every_arrangement_of_a_multi_provider_api_answers_the_fields_of_the_mode_that_placed_it() {
    let router = build_router();
    let authorizer = create_function(&router, AUTHORIZER_FUNCTION, AUTHORIZER_HANDLER).await;
    let first = pool_with_signed_in_user(&router, "arrangement-pool-one").await;
    let second = pool_with_signed_in_user(&router, "arrangement-pool-two").await;

    let pool_provider = |pool: &Pool| {
        json!({
            "authenticationType": USER_POOL_MODE,
            "userPoolConfig": {"userPoolId": pool.pool_id, "awsRegion": REGION},
        })
    };
    let lambda_provider = json!({
        "authenticationType": LAMBDA_MODE,
        "lambdaAuthorizerConfig": {
            "authorizerUri": authorizer,
            // No reuse window at all, so every call is decided by its own invocation.
            "authorizerResultTtlInSeconds": 0,
        },
    });
    let identity = |pool: &Pool| format!("{}|{}", pool.username, pool.subject);

    let arrangements = vec![
        Arrangement {
            case: "the user pool mode as the API's ONLY additional provider",
            configuration: json!({
                "authenticationType": IAM_MODE,
                "additionalAuthenticationProviders": [pool_provider(&first)],
            }),
            rows: vec![
                Row {
                    case: "an identity token the configured pool signed, on the field reserved \
                           for that mode",
                    material: first.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&first)),
                },
                Row {
                    case: "the same token on the field under no directive, which this API \
                           reserves for its own mode",
                    material: first.id_token.clone(),
                    field: "unmarked",
                    answer: Answer::Denied,
                },
                Row {
                    case: "the same token on the field reserved for a mode this API did not set \
                           up",
                    material: first.id_token.clone(),
                    field: "lambdaMarked",
                    answer: Answer::Denied,
                },
                Row {
                    case: "a SigV4-signed call on the field under no directive",
                    material: sigv4_material(),
                    field: "unmarked",
                    answer: Answer::Served(UNMARKED_VALUE.to_string()),
                },
                Row {
                    case: "a SigV4-signed call on the field reserved for the user pool mode",
                    material: sigv4_material(),
                    field: "pooled",
                    answer: Answer::Denied,
                },
                Row {
                    case: "an identity token of a pool this API does not configure, which no \
                           other mode of it reads",
                    material: second.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Refused,
                },
            ],
        },
        Arrangement {
            case: "the user pool mode FIRST of two additional providers",
            configuration: json!({
                "authenticationType": IAM_MODE,
                "additionalAuthenticationProviders": [
                    pool_provider(&first),
                    lambda_provider.clone(),
                ],
            }),
            rows: vec![
                Row {
                    case: "an identity token the configured pool signed, on the field reserved \
                           for that mode",
                    material: first.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&first)),
                },
                Row {
                    case: "the same token on the field under no directive",
                    material: first.id_token.clone(),
                    field: "unmarked",
                    answer: Answer::Denied,
                },
                Row {
                    case: "a token this API's authorizer grants, on the field reserved for that \
                           mode",
                    material: GRANTED_TOKEN.to_string(),
                    field: "lambdaMarked",
                    answer: Answer::Served(LAMBDA_VALUE.to_string()),
                },
                Row {
                    case: "the same granted token on the field reserved for the user pool mode",
                    material: GRANTED_TOKEN.to_string(),
                    field: "pooled",
                    answer: Answer::Denied,
                },
                Row {
                    case: "an identity token of a pool this API does not configure, which its \
                           authorizer is handed and refuses",
                    material: second.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Refused,
                },
            ],
        },
        Arrangement {
            case: "the user pool mode LAST of two additional providers",
            configuration: json!({
                "authenticationType": IAM_MODE,
                "additionalAuthenticationProviders": [
                    lambda_provider.clone(),
                    pool_provider(&first),
                ],
            }),
            rows: vec![
                Row {
                    case: "an identity token the configured pool signed, on the field reserved \
                           for that mode",
                    material: first.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&first)),
                },
                Row {
                    case: "a token this API's authorizer grants, on the field reserved for that \
                           mode",
                    material: GRANTED_TOKEN.to_string(),
                    field: "lambdaMarked",
                    answer: Answer::Served(LAMBDA_VALUE.to_string()),
                },
                Row {
                    case: "the pool's token on the field reserved for the Lambda mode",
                    material: first.id_token.clone(),
                    field: "lambdaMarked",
                    answer: Answer::Denied,
                },
            ],
        },
        Arrangement {
            case: "the user pool mode as the API's OWN authentication type, with a Lambda \
                   provider added",
            configuration: json!({
                "authenticationType": USER_POOL_MODE,
                "userPoolConfig": {
                    "userPoolId": first.pool_id,
                    "awsRegion": REGION,
                    "defaultAction": ALLOW,
                },
                "additionalAuthenticationProviders": [lambda_provider.clone()],
            }),
            rows: vec![
                Row {
                    case: "the pool's token on the field under no directive, which this API \
                           reserves for its own mode",
                    material: first.id_token.clone(),
                    field: "unmarked",
                    answer: Answer::Served(UNMARKED_VALUE.to_string()),
                },
                Row {
                    case: "the pool's token on the field reserved for that same mode",
                    material: first.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&first)),
                },
                Row {
                    case: "a token this API's authorizer grants, on the field under no directive",
                    material: GRANTED_TOKEN.to_string(),
                    field: "unmarked",
                    answer: Answer::Denied,
                },
                Row {
                    case: "the same granted token on the field reserved for the Lambda mode",
                    material: GRANTED_TOKEN.to_string(),
                    field: "lambdaMarked",
                    answer: Answer::Served(LAMBDA_VALUE.to_string()),
                },
            ],
        },
        Arrangement {
            case: "two additional providers that each name a pool of their own",
            configuration: json!({
                "authenticationType": IAM_MODE,
                "additionalAuthenticationProviders": [
                    pool_provider(&first),
                    pool_provider(&second),
                ],
            }),
            rows: vec![
                Row {
                    case: "an identity token the FIRST configured pool signed",
                    material: first.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&first)),
                },
                Row {
                    case: "an identity token the SECOND configured pool signed",
                    material: second.id_token.clone(),
                    field: "pooled",
                    answer: Answer::Served(identity(&second)),
                },
            ],
        },
    ];

    // Every API is created and its schema creation started before any is waited on: the creation
    // is a transition the clock owes, so the arrangements settle together rather than one span
    // each.
    let mut created: Vec<(String, String)> = Vec::new();
    for (index, arrangement) in arrangements.iter().enumerate() {
        created.push(
            start_api(
                &router,
                &format!("arrangement-{index}"),
                &arrangement.configuration,
            )
            .await,
        );
    }
    for ((api_id, _), arrangement) in created.iter().zip(&arrangements) {
        settled_schema(&router, arrangement.case, api_id).await;
        attach_resolvers(&router, api_id).await;
    }

    for ((_, graphql_uri), arrangement) in created.iter().zip(&arrangements) {
        for row in &arrangement.rows {
            let case = format!("{} / {}", arrangement.case, row.case);
            let (status, answered) = post_published_uri(
                &case,
                graphql_uri,
                &json!({"query": format!("query {{ {} }}", row.field)}),
                &[("authorization", row.material.clone())],
            )
            .await;
            match &row.answer {
                Answer::Served(value) => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: expected 200, got {status} and {answered}"
                    );
                    assert_eq!(
                        answered["data"][row.field],
                        json!(value),
                        "case {case:?}: expected data.{} to be {value:?}, got {answered}",
                        row.field
                    );
                    assert!(
                        answered.get("errors").is_none(),
                        "case {case:?}: expected no errors member, got {answered}"
                    );
                }
                Answer::Denied => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: expected 200, got {status} and {answered}"
                    );
                    assert_eq!(
                        answered["data"][row.field],
                        Value::Null,
                        "case {case:?}: expected data.{} to resolve to nothing, got {answered}",
                        row.field
                    );
                    assert_eq!(
                        refused_fields(&answered),
                        vec![(
                            FIELD_ERROR_TYPE.to_string(),
                            format!("{FIELD_REFUSAL} {} on type {QUERY_TYPE}", row.field),
                            vec![row.field.to_string()],
                        )],
                        "case {case:?}: expected exactly one refusal of that field, got \
                         {answered}"
                    );
                }
                Answer::Refused => {
                    assert_eq!(
                        status, UNAUTHORIZED_STATUS,
                        "case {case:?}: expected {UNAUTHORIZED_STATUS}, got {status} and \
                         {answered}"
                    );
                    assert!(
                        answered.get("data").is_none(),
                        "case {case:?}: expected no data member in the refusal, got {answered}"
                    );
                    assert_eq!(
                        refused_fields(&answered),
                        vec![(
                            UNAUTHORIZED_ERROR_TYPE.to_string(),
                            UNAUTHORIZED_MESSAGE.to_string(),
                            Vec::new(),
                        )],
                        "case {case:?}: expected exactly the one refusal this plane words, got \
                         {answered}"
                    );
                }
            }
        }
    }
}

/// Create the API `name` under `configuration` and start its schema creation, answering its id
/// and the URL it published for its GraphQL endpoint.
async fn start_api(
    router: &MultiServiceRouter,
    name: &str,
    configuration: &Value,
) -> (String, String) {
    let mut body = configuration.clone();
    body["name"] = json!(name);
    let created = appsync_ok(router, "POST", "/v1/apis", Some(body)).await;
    let api = &created["graphqlApi"];
    let api_id = api["apiId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateGraphqlApi reports no apiId, got {created}"))
        .to_string();
    let graphql_uri = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the API must publish a GRAPHQL endpoint, got {created}"))
        .to_string();
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(SCHEMA)})),
    )
    .await;
    (api_id, graphql_uri)
}

/// Look until the schema creation this API owes has been performed: the transition is one the
/// clock owes, so this polls for the condition rather than sleeping a span on the service's
/// behalf.
async fn settled_schema(router: &MultiServiceRouter, case: &str, api_id: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let settled = appsync_ok(
            router,
            "GET",
            &format!("/v1/apis/{api_id}/schemacreation"),
            None,
        )
        .await;
        if settled["status"].as_str() == Some(SCHEMA_CREATED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the schema creation must be performed, last read {settled}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The data source and the one resolver per field of [`SCHEMA`]: `NONE` is "there is no data
/// source", so each field answers from its own request template alone — and the field reserved
/// for the user pool mode answers the claims of the token the call presented.
async fn attach_resolvers(router: &MultiServiceRouter, api_id: &str) {
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    for (field, payload) in [
        (
            "pooled",
            "$util.toJson(\"${ctx.identity.username}|${ctx.identity.sub}\")".to_string(),
        ),
        ("lambdaMarked", format!("\"{LAMBDA_VALUE}\"")),
        ("unmarked", format!("\"{UNMARKED_VALUE}\"")),
    ] {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{QUERY_TYPE}/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "requestMappingTemplate":
                    format!("{{\"version\": \"2018-05-29\", \"payload\": {payload}}}"),
                "responseMappingTemplate": "$util.toJson($ctx.result)",
            })),
        )
        .await;
    }
}
