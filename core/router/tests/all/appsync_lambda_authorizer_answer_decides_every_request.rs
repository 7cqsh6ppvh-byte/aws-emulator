// SPDX-License-Identifier: CC0-1.0

//! What the Lambda AUTHORIZER of a GraphQL API ANSWERED decides the request, reached the way a
//! client reaches it: by POSTing to the address the API published for its GraphQL endpoint.
//!
//! RULE — on an API that set up the `AWS_LAMBDA` mode (here as one of its
//! `additionalAuthenticationProviders`, beside the `AWS_IAM` mode the API itself declares),
//! EVERY request presenting a token is ANSWERED by one decision of that mode, taken before any
//! field of it resolves:
//!
//! * the function's answer ADMITS the call only where it states `isAuthorized` true, and what it
//!   published under `resolverContext` is then what a resolver reads as
//!   `$context.identity.resolverContext` — whatever that document carries — with the schema's own
//!   `@aws_*` directives deciding each selected field: HTTP 200 with the field's value for a field
//!   the mode may reach, and HTTP 200 with that field null and one `Unauthorized` error of its own
//!   path for a field left on another mode of the API;
//! * every answer that is NOT such a decision — `isAuthorized` false, an answer stating no
//!   `isAuthorized` member at all, an answer that is no decision document, and a handler that
//!   raised instead of answering — reaches no field of the API at all and is answered this mode's
//!   own refusal: HTTP 401, no `data` member, and exactly one error whose `errorType` is
//!   `UnauthorizedException` and whose message is that mode's one sentence.
//!
//! So no request on such an API is ever left without an answer, and which answer it gets is the
//! function's own.
//!
//! Two services have to agree for that to hold — Lambda runs the authorizer, and AppSync
//! publishes the endpoint, hands the token to the function and applies what came back — so this
//! is the suite that can pin it.
//!
//! The rows span what the rule generalises over: what the authorizer PUBLISHED about an admitted
//! caller (two members, a member carrying spaces and punctuation, a member whose value is empty);
//! which fields one call selects (one the mode reaches, one left on the API's own mode, and two of
//! which it reaches one); and HOW the function failed to decide (a refusal, a silent answer, an
//! answer that is not a document, and a raise).

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    appsync_ok, build_router, create_function, post_published_uri,
};
use crate::appsync_multi_provider_field_directive_authorization::{
    refused_fields, BUDGET, DATA_SOURCE, FIELD_ERROR_TYPE, FIELD_REFUSAL, LOOK_AGAIN,
    SCHEMA_CREATED, UNAUTHORIZED_ERROR_TYPE, UNAUTHORIZED_MESSAGE, UNAUTHORIZED_STATUS,
};

/// The authorizer every request below is decided by. It reads the KIND off the token presented —
/// everything up to the first `-` — and answers each kind differently, so one function covers
/// every way an answer can decide a request or fail to: it publishes the rest of the token as the
/// caller's own `resolverContext` for a token it admits, and states a zero reuse window
/// throughout, so each request is one decision of its own.
const AUTHORIZER_HANDLER: &str = r#"
def handler(event, context):
    token = event.get("authorizationToken", "")
    parts = token.split("-", 1)
    kind = parts[0]
    marker = parts[1] if len(parts) > 1 else ""
    if kind == "pass":
        return {
            "isAuthorized": True,
            "resolverContext": {"holder": marker, "scope": "full"},
            "ttlOverride": 0,
        }
    if kind == "silent":
        return {"resolverContext": {"holder": marker}, "ttlOverride": 0}
    if kind == "scalar":
        return "this answer is no decision"
    if kind == "boom":
        raise RuntimeError("this authorizer decided nothing for " + marker)
    return {"isAuthorized": False, "ttlOverride": 0}
"#;

/// The function that authorizer is.
const AUTHORIZER_FUNCTION: &str = "authorizer-answer";

/// The schema the API serves: two fields reserved for the `AWS_LAMBDA` mode, each answering one
/// member of what the authorizer published, and one field left on the API's own mode.
const SCHEMA: &str = "\
schema {\n  query: Query\n}\n\
\n\
type Query {\n  \
holder: String @aws_lambda\n  \
scope: String @aws_lambda\n  \
plain: String\n}\n";

/// The type every field below is declared on.
const QUERY_TYPE: &str = "Query";

/// One request the authorizer ADMITS: the token presented, the selection, the `(field, value)`
/// pairs `data` must carry (`None` for a field that resolves to nothing) and the fields reported
/// as ones this caller may not access.
struct Served {
    case: String,
    token: String,
    selection: &'static str,
    data: Vec<(&'static str, Option<String>)>,
    refused: Vec<&'static str>,
}

/// One request the authorizer returns NO decision for: the token presented, and what the function
/// did with it.
struct Undecided {
    case: &'static str,
    token: &'static str,
}

/// RULE: the authorizer's own answer decides the request — an admitted call is served under what
/// it published, with the schema's directives deciding each field, and every answer that is not a
/// decision is answered this mode's refusal. Either way the endpoint ANSWERS.
#[tokio::test]
async fn the_authorizers_answer_decides_every_request_of_a_lambda_provider_api() {
    let router = build_router();
    let authorizer = create_function(&router, AUTHORIZER_FUNCTION, AUTHORIZER_HANDLER).await;
    let graphql_uri = create_api(&router, "authorizer-answer", &authorizer).await;

    // The rows differ along what the authorizer published about the caller and along which fields
    // the call selects.
    let served: Vec<Served> = vec![
        Served {
            case: "a token the authorizer admits, publishing two members".to_string(),
            token: "pass-n1".to_string(),
            selection: "{ holder scope }",
            data: vec![
                ("holder", Some("n1".to_string())),
                ("scope", Some("full".to_string())),
            ],
            refused: Vec::new(),
        },
        Served {
            case: "a published member carrying spaces and punctuation".to_string(),
            token: "pass-held by me|2".to_string(),
            selection: "{ holder scope }",
            data: vec![
                ("holder", Some("held by me|2".to_string())),
                ("scope", Some("full".to_string())),
            ],
            refused: Vec::new(),
        },
        Served {
            case: "a published member whose value is the empty string".to_string(),
            token: "pass-".to_string(),
            selection: "{ holder scope }",
            data: vec![
                ("holder", Some(String::new())),
                ("scope", Some("full".to_string())),
            ],
            refused: Vec::new(),
        },
        Served {
            case: "the field left on the API's own mode, read by the admitted caller".to_string(),
            token: "pass-n4".to_string(),
            selection: "{ plain }",
            data: vec![("plain", None)],
            refused: vec!["plain"],
        },
        Served {
            case: "two fields of which this mode reaches one".to_string(),
            token: "pass-n5".to_string(),
            selection: "{ holder plain }",
            data: vec![
                ("holder", Some("n5".to_string())),
                ("plain", None),
            ],
            refused: vec!["plain"],
        },
    ];
    for row in &served {
        let case = &row.case;
        let (status, answered) = post_published_uri(
            case,
            &graphql_uri,
            &json!({"query": format!("query {}", row.selection)}),
            &[("authorization", row.token.clone())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the endpoint to serve the request, got {status} and \
             {answered}"
        );
        for (field, expected) in &row.data {
            let actual = answered["data"][field].clone();
            let expected = expected
                .as_ref()
                .map_or(Value::Null, |value| json!(value));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected data.{field} to be {expected}, got {answered}"
            );
        }
        let reported = refused_fields(&answered);
        let expected: Vec<(String, String, Vec<String>)> = row
            .refused
            .iter()
            .map(|field| {
                (
                    FIELD_ERROR_TYPE.to_string(),
                    format!("{FIELD_REFUSAL} {field} on type {QUERY_TYPE}"),
                    vec![(*field).to_string()],
                )
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the fields this caller may not access to be reported as \
             {expected:?}, got {answered}"
        );
    }

    // And every answer that is NOT a decision: the call reaches no field of the API, and what it
    // is answered is this mode's own refusal rather than a result.
    let undecided: Vec<Undecided> = vec![
        Undecided {
            case: "an answer refusing the token",
            token: "deny-n1",
        },
        Undecided {
            case: "an answer stating no isAuthorized member at all",
            token: "silent-n1",
        },
        Undecided {
            case: "an answer that is no decision document",
            token: "scalar-n1",
        },
        Undecided {
            case: "a handler that raised instead of answering",
            token: "boom-n1",
        },
    ];
    for row in &undecided {
        let case = row.case;
        let (status, answered) = post_published_uri(
            case,
            &graphql_uri,
            &json!({"query": "query { holder }"}),
            &[("authorization", row.token.to_string())],
        )
        .await;
        assert_eq!(
            status, UNAUTHORIZED_STATUS,
            "case {case:?}: expected {UNAUTHORIZED_STATUS}, got {status} and {answered}"
        );
        assert!(
            answered.get("data").is_none(),
            "case {case:?}: expected no data member in the refusal, got {answered}"
        );
        let reported: Vec<(String, String)> = answered["errors"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["errorType"].as_str().unwrap_or_default().to_string(),
                            entry["message"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            reported,
            vec![(
                UNAUTHORIZED_ERROR_TYPE.to_string(),
                UNAUTHORIZED_MESSAGE.to_string()
            )],
            "case {case:?}: expected exactly the one refusal this mode words, got {answered}"
        );
    }
}

/// Create the API — `AWS_IAM` as its own authentication type, the authorizer as an additional
/// provider — install [`SCHEMA`] on it and attach one resolver per field. Answers the URL the API
/// published for its GraphQL endpoint, which is the address every request above is made to.
async fn create_api(router: &MultiServiceRouter, name: &str, authorizer_arn: &str) -> String {
    let created = appsync_ok(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": name,
            "authenticationType": "AWS_IAM",
            "additionalAuthenticationProviders": [{
                "authenticationType": "AWS_LAMBDA",
                "lambdaAuthorizerConfig": {
                    "authorizerUri": authorizer_arn,
                    // No window at all, so every request is decided by its own invocation.
                    "authorizerResultTtlInSeconds": 0,
                },
            }],
        })),
    )
    .await;
    let api = &created["graphqlApi"];
    let api_id = api["apiId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateGraphqlApi reports no apiId, got {created}"))
        .to_string();
    let graphql_uri = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the API must publish a GRAPHQL endpoint, got {created}"))
        .to_string();
    assert!(
        graphql_uri.starts_with("https://") && graphql_uri.ends_with("/graphql"),
        "setup: the published endpoint must be a URL this emulator serves, got {graphql_uri:?}"
    );
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(SCHEMA)})),
    )
    .await;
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
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the schema creation must be performed, last read {settled}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    // One resolver per field, each answering from its own template alone: the two fields of the
    // `AWS_LAMBDA` mode read one member of what the authorizer published, and the field left on
    // the API's own mode answers a value of its own.
    for (field, payload) in [
        ("holder", "$util.toJson($ctx.identity.resolverContext.holder)"),
        ("scope", "$util.toJson($ctx.identity.resolverContext.scope)"),
        ("plain", "\"plain\""),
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
    graphql_uri
}
