// SPDX-License-Identifier: CC0-1.0

//! A GraphQL API that set up THREE authorization modes — `AWS_IAM` as "the authentication type"
//! plus additional providers for `AMAZON_COGNITO_USER_POOLS` and `AWS_LAMBDA` — answering the
//! same reserved fields selected in every FORM a GraphQL document may select them in.
//!
//! RULE — on such an API the `@aws_*` directives written on a field decide which of the API's
//! modes reach it, and that decision is about the SCHEMA's field: it is the same whatever form
//! the document selects the field in. So every call is answered HTTP 200, with the fields the
//! caller's own mode is named by carrying their resolvers' values and every field reserved for
//! another mode `null` beside ONE `Unauthorized` error PER SELECTION — the error's `path`
//! naming the selection's own response key (its alias where it carries one) and its sentence
//! naming the schema's field and the type that declares it.
//!
//! What this pins beyond the sibling suites
//! ([`crate::appsync_multi_provider_field_directive_authorization`], which selects one field of
//! the `query` root per request, and
//! [`crate::appsync_multi_provider_directive_roots_and_refusals`], which selects four plainly
//! written fields of each operation root at once): the FORM the document selects a reserved
//! field in — written plainly, under an alias, through an inline fragment, through a named
//! fragment spread, aliased inside one, and the same field selected twice under two aliases —
//! and, with it, that the refusal is reported once per SELECTION under that selection's own
//! response key while its sentence keeps naming the schema's field.
//!
//! Three services have to agree for any of it to hold — Amazon Cognito user pools signs the
//! identity token one caller presents, Lambda runs the authorizer that decides another, and
//! AppSync publishes the endpoint, places the material and judges each field.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    appsync_ok, build_router, create_function, post_published_uri,
};
use crate::appsync_multi_provider_field_directive_authorization::{
    pool_with_signed_in_user, refused_fields, sigv4_material, AUTHORIZER_HANDLER, BUDGET,
    DATA_SOURCE, FIELD_ERROR_TYPE, FIELD_REFUSAL, GRANTED_NONCE, GRANTED_TOKEN, LOOK_AGAIN,
    REGION, SCHEMA_CREATED,
};

/// The type every field of this suite is declared on, which a refusal's sentence names.
const QUERY_TYPE: &str = "Query";

/// The three fields the schema reserves, one per mode of the API.
const RESERVED_FOR_IAM: &str = "reservedForIam";
const RESERVED_FOR_AUTHORIZER: &str = "reservedForAuthorizer";
const RESERVED_FOR_POOL: &str = "reservedForPool";

/// The schema the API serves: one field per mode, each reserved by the directive that names
/// that mode, so what a form changes is only how the document reaches them.
const SCHEMA: &str = "\
schema {\n  query: Query\n}\n\
\n\
type Query {\n  \
reservedForIam: String @aws_iam\n  \
reservedForAuthorizer: String @aws_lambda\n  \
reservedForPool: String @aws_cognito_user_pools\n}\n";

/// What the field reserved for `AWS_IAM` resolves to — a value of the stored resolver's own, so
/// a served field proves the resolver ran rather than echoing anything the request carried.
const IAM_VALUE: &str = "iam";

/// One FORM a document selects the three reserved fields in: what a failing assertion calls it,
/// the document POSTed, and the `(response key, schema field)` pairs it selects, in the order
/// the document writes them.
struct Form {
    case: &'static str,
    query: &'static str,
    selected: &'static [(&'static str, &'static str)],
}

/// The forms, differing along HOW the document reaches a field: plainly, under an alias, through
/// an inline fragment, through a named fragment spread, aliased inside one, and twice over.
const FORMS: [Form; 6] = [
    Form {
        case: "fields written plainly",
        query: "query { reservedForIam reservedForAuthorizer reservedForPool }",
        selected: &[
            (RESERVED_FOR_IAM, RESERVED_FOR_IAM),
            (RESERVED_FOR_AUTHORIZER, RESERVED_FOR_AUTHORIZER),
            (RESERVED_FOR_POOL, RESERVED_FOR_POOL),
        ],
    },
    Form {
        case: "fields answering under aliases of their own",
        query: "query { ledger: reservedForIam badge: reservedForAuthorizer \
                member: reservedForPool }",
        selected: &[
            ("ledger", RESERVED_FOR_IAM),
            ("badge", RESERVED_FOR_AUTHORIZER),
            ("member", RESERVED_FOR_POOL),
        ],
    },
    Form {
        case: "fields selected through an inline fragment",
        query: "query { ... on Query { reservedForIam reservedForAuthorizer reservedForPool } }",
        selected: &[
            (RESERVED_FOR_IAM, RESERVED_FOR_IAM),
            (RESERVED_FOR_AUTHORIZER, RESERVED_FOR_AUTHORIZER),
            (RESERVED_FOR_POOL, RESERVED_FOR_POOL),
        ],
    },
    Form {
        case: "fields selected through a named fragment spread",
        query: "query { ...Reserved }\n\
                fragment Reserved on Query { reservedForIam reservedForAuthorizer \
                reservedForPool }",
        selected: &[
            (RESERVED_FOR_IAM, RESERVED_FOR_IAM),
            (RESERVED_FOR_AUTHORIZER, RESERVED_FOR_AUTHORIZER),
            (RESERVED_FOR_POOL, RESERVED_FOR_POOL),
        ],
    },
    Form {
        case: "fields aliased inside a named fragment spread",
        query: "query { ...Reserved }\n\
                fragment Reserved on Query { ledger: reservedForIam \
                badge: reservedForAuthorizer member: reservedForPool }",
        selected: &[
            ("ledger", RESERVED_FOR_IAM),
            ("badge", RESERVED_FOR_AUTHORIZER),
            ("member", RESERVED_FOR_POOL),
        ],
    },
    Form {
        case: "each field selected twice under two aliases",
        query: "query { firstLedger: reservedForIam secondLedger: reservedForIam \
                firstBadge: reservedForAuthorizer secondBadge: reservedForAuthorizer \
                firstMember: reservedForPool secondMember: reservedForPool }",
        selected: &[
            ("firstLedger", RESERVED_FOR_IAM),
            ("secondLedger", RESERVED_FOR_IAM),
            ("firstBadge", RESERVED_FOR_AUTHORIZER),
            ("secondBadge", RESERVED_FOR_AUTHORIZER),
            ("firstMember", RESERVED_FOR_POOL),
            ("secondMember", RESERVED_FOR_POOL),
        ],
    },
];

/// One caller of the data plane: the material it presents, the one schema field its mode is
/// named by, and what that field answers it.
struct Caller {
    case: &'static str,
    material: String,
    reaches: &'static str,
    value: String,
}

/// RULE: the directive on a field decides the modes that reach it, whatever form the document
/// selects that field in — so each caller is answered 200 with its own mode's field resolved
/// under every response key it was selected by, and with one `Unauthorized` error per selection
/// of a field reserved for another mode, pathed at that selection's response key and worded
/// about the schema's field.
#[tokio::test]
async fn a_mode_directive_decides_its_field_in_every_form_a_document_selects_it() {
    let router = build_router();
    let authorizer = create_function(&router, "selection-form-authorizer", AUTHORIZER_HANDLER)
        .await;
    let pool = pool_with_signed_in_user(&router, "selection-form-pool").await;
    let graphql_uri = create_api(&router, "selection-forms", &pool.pool_id, &authorizer).await;

    let callers: [Caller; 3] = [
        Caller {
            case: "a SigV4-signed call, which is the AWS_IAM mode's material",
            material: sigv4_material(),
            reaches: RESERVED_FOR_IAM,
            value: IAM_VALUE.to_string(),
        },
        Caller {
            case: "a token this API's authorizer grants",
            material: GRANTED_TOKEN.to_string(),
            reaches: RESERVED_FOR_AUTHORIZER,
            value: GRANTED_NONCE.to_string(),
        },
        Caller {
            case: "an identity token the configured user pool signed",
            material: pool.id_token.clone(),
            reaches: RESERVED_FOR_POOL,
            value: pool.username.clone(),
        },
    ];

    for form in &FORMS {
        for caller in &callers {
            let case = format!("{} / {}", caller.case, form.case);
            let (status, answered) = post_published_uri(
                &case,
                &graphql_uri,
                &json!({"query": form.query}),
                &[("authorization", caller.material.clone())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the endpoint to answer the request 200, got {status} \
                 and {answered}"
            );
            let members = answered["data"].as_object().map(serde_json::Map::len);
            assert_eq!(
                members,
                Some(form.selected.len()),
                "case {case:?}: expected data to carry one member per selection ({}), got \
                 {answered}",
                form.selected.len()
            );
            let mut expected: Vec<(String, String, Vec<String>)> = Vec::new();
            for (key, field) in form.selected {
                let served = *field == caller.reaches;
                let wanted = match served {
                    true => json!(caller.value),
                    false => Value::Null,
                };
                assert_eq!(
                    answered["data"][key], wanted,
                    "case {case:?}: expected data.{key} (the schema's {field}) to be {wanted}, \
                     got {answered}"
                );
                if !served {
                    expected.push((
                        FIELD_ERROR_TYPE.to_string(),
                        format!("{FIELD_REFUSAL} {field} on type {QUERY_TYPE}"),
                        vec![(*key).to_string()],
                    ));
                }
            }
            let reported = refused_fields(&answered);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected one refusal per selection of a field reserved for \
                 another mode, as {expected:?}, got {answered}"
            );
        }
    }
}

/// Create the API with `AWS_IAM` as its own authentication type and additional providers for the
/// user pool and for the Lambda authorizer, install [`SCHEMA`] and attach one resolver per
/// field. Answers the URL the API published for its GraphQL endpoint.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    user_pool_id: &str,
    authorizer_arn: &str,
) -> String {
    let created = appsync_ok(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": name,
            "authenticationType": "AWS_IAM",
            "additionalAuthenticationProviders": [
                {
                    "authenticationType": "AMAZON_COGNITO_USER_POOLS",
                    "userPoolConfig": {"userPoolId": user_pool_id, "awsRegion": REGION},
                },
                {
                    "authenticationType": "AWS_LAMBDA",
                    "lambdaAuthorizerConfig": {
                        "authorizerUri": authorizer_arn,
                        // No reuse window at all, so every request is decided by its own
                        // invocation of the authorizer.
                        "authorizerResultTtlInSeconds": 0,
                    },
                },
            ],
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
    appsync_ok(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/schemacreation"),
        Some(json!({"definition": ::aws_smithy_types::base64::encode(SCHEMA)})),
    )
    .await;
    // The creation is owed by the clock, so this looks until it has settled rather than sleeping
    // a span on the service's behalf.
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
    // One resolver per field: each answers from its own template alone, so what a served field
    // reports is the caller the API placed and nothing else.
    for (field, payload) in [
        (RESERVED_FOR_IAM, format!("\"{IAM_VALUE}\"")),
        (
            RESERVED_FOR_AUTHORIZER,
            "$util.toJson($ctx.identity.resolverContext.nonce)".to_string(),
        ),
        (
            RESERVED_FOR_POOL,
            "$util.toJson($ctx.identity.username)".to_string(),
        ),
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
