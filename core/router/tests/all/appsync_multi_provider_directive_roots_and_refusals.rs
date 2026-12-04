// SPDX-License-Identifier: CC0-1.0

//! A GraphQL API that set up three authorization modes — `AWS_IAM` as "the authentication type"
//! plus additional providers for `AMAZON_COGNITO_USER_POOLS` and `AWS_LAMBDA` — answering every
//! call a client makes to the address it published for its GraphQL endpoint.
//!
//! RULE — such an API ANSWERS every request it is sent, and what it answers is decided by the
//! material the call presented and by the schema's own `@aws_*` directives, never by withholding
//! a response:
//!
//! * material one of the API's modes admits is placed in that mode, and the directives written on
//!   each field selected say whether a call of that mode reaches it — the field's own directives
//!   where it writes any, else the API's own `authenticationType`. The call is answered HTTP 200:
//!   every field its mode reaches carries the resolver's value, and every field reserved for
//!   another mode is `null` beside one `Unauthorized` error of that field's own path, whose
//!   sentence names the field and the type that declares it. That holds for a field of ANY type
//!   the schema declares, so it holds alike on the `query` root and on the `mutation` root;
//! * material no mode of the API admits reaches no field at all and is answered HTTP 401 with no
//!   `data` and one `UnauthorizedException`;
//! * judging a call consumes nothing, so the same call made again is answered the same.
//!
//! What this pins beyond the sibling suite
//! ([`crate::appsync_multi_provider_field_directive_authorization`], which reads one field of the
//! `query` root per request): the OPERATION ROOT the refused field is declared on (`Query` and
//! `Mutation`), the NUMBER of fields one selection carries across the modes (four at once, of
//! which each caller reaches one or two), that the answer is REPEATABLE, and the material a call
//! no mode admits presents (none at all, an API key on an API that set no `API_KEY` provider up,
//! and a token the API's own authorizer refuses).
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
    REFUSED_TOKEN, REGION, SCHEMA_CREATED, UNAUTHORIZED_ERROR_TYPE, UNAUTHORIZED_MESSAGE,
    UNAUTHORIZED_STATUS,
};

/// The schema the API serves: the same four directive arrangements on each of the two operation
/// roots, so what a row changes is the ROOT the refused field is declared on.
const SCHEMA: &str = "\
schema {\n  query: Query\n  mutation: Mutation\n}\n\
\n\
type Query {\n  \
readByIam: String @aws_iam\n  \
readByAuthorizer: String @aws_lambda\n  \
readByPool: String @aws_cognito_user_pools\n  \
readUnmarked: String\n}\n\
\n\
type Mutation {\n  \
writeByIam: String @aws_iam\n  \
writeByAuthorizer: String @aws_lambda\n  \
writeByPool: String @aws_cognito_user_pools\n  \
writeUnmarked: String\n}\n";

/// The value the fields no identity is read for resolve to, which is what proves the answer came
/// from the stored resolver rather than from anything the request carried.
const IAM_VALUE: &str = "iam";
const UNMARKED_VALUE: &str = "unmarked";

/// The stand-in for an API key presented to an API that set up no `API_KEY` provider: no key of
/// this API exists to present, and none is minted here — what the row is about is the PROVIDER
/// the material belongs to, which this API did not set up.
const UNMINTED_KEY: &str = "<a key no provider of this API minted>";

/// One column of the table: the directive arrangement, and the field carrying it on each root.
///
/// `(what a failing assertion calls it, the field on Query, the field on Mutation)`.
const COLUMNS: [(&str, &str, &str); 4] = [
    ("the field reserved for AWS_IAM", "readByIam", "writeByIam"),
    (
        "the field reserved for AWS_LAMBDA",
        "readByAuthorizer",
        "writeByAuthorizer",
    ),
    (
        "the field reserved for the user pool mode",
        "readByPool",
        "writeByPool",
    ),
    (
        "the field under no directive, which the API's own authenticationType reaches",
        "readUnmarked",
        "writeUnmarked",
    ),
];

/// One operation root: the type the fields are declared on, the keyword a document selects them
/// with, and which member of [`COLUMNS`] names its fields.
struct Root {
    type_name: &'static str,
    keyword: &'static str,
    /// Whether the fields of this root are the second member of a column rather than the first.
    mutation: bool,
}

const ROOTS: [Root; 2] = [
    Root {
        type_name: "Query",
        keyword: "query",
        mutation: false,
    },
    Root {
        type_name: "Mutation",
        keyword: "mutation",
        mutation: true,
    },
];

/// One caller of the data plane: what it presents, and the value each column of [`COLUMNS`]
/// answers it — `None` for a column reserved for another mode.
struct Caller {
    case: &'static str,
    material: String,
    reaches: [Option<String>; 4],
}

/// RULE: on an API that set up more than one mode, the schema's directives decide field by field
/// which modes reach what — on every operation root alike — and the endpoint answers 200 with the
/// granted fields resolved and one `Unauthorized` error per field reserved for another mode.
/// Judging a call consumes nothing, so the same call is answered the same the second time.
#[tokio::test]
async fn every_operation_root_reserves_its_fields_for_the_modes_its_directives_name() {
    let router = build_router();
    let authorizer = create_function(&router, "root-directive-authorizer", AUTHORIZER_HANDLER).await;
    let pool = pool_with_signed_in_user(&router, "root-directive-pool").await;
    let graphql_uri = create_api(&router, "directive-roots", &pool.pool_id, &authorizer).await;

    let callers: [Caller; 3] = [
        Caller {
            case: "a SigV4-signed call, which is the AWS_IAM mode's material",
            material: sigv4_material(),
            // The API's own authenticationType is AWS_IAM, so the undirected field is this
            // caller's too.
            reaches: [
                Some(IAM_VALUE.to_string()),
                None,
                None,
                Some(UNMARKED_VALUE.to_string()),
            ],
        },
        Caller {
            case: "a token this API's authorizer grants",
            material: GRANTED_TOKEN.to_string(),
            reaches: [None, Some(GRANTED_NONCE.to_string()), None, None],
        },
        Caller {
            case: "an identity token the configured user pool signed",
            material: pool.id_token.clone(),
            reaches: [None, None, Some(pool.username.clone()), None],
        },
    ];

    for root in &ROOTS {
        // One document per root selecting all four columns at once, so what each caller reaches
        // and what it does not are reported side by side in one answer.
        let selection = COLUMNS
            .iter()
            .map(|column| field_of(column, root))
            .collect::<Vec<&str>>()
            .join(" ");
        let document = json!({"query": format!("{} {{ {selection} }}", root.keyword)});
        for caller in &callers {
            let case = format!("{} / the {} root", caller.case, root.keyword);
            let (status, answered) = post_published_uri(
                &case,
                &graphql_uri,
                &document,
                &[("authorization", caller.material.clone())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the endpoint to answer the request 200, got {status} \
                 and {answered}"
            );
            let mut refused: Vec<(String, String, Vec<String>)> = Vec::new();
            for (column, expected) in COLUMNS.iter().zip(caller.reaches.iter()) {
                let field = field_of(column, root);
                let actual = answered["data"][field].clone();
                let wanted = expected
                    .as_ref()
                    .map_or(Value::Null, |value| json!(value));
                assert_eq!(
                    actual, wanted,
                    "case {case:?}: {}: expected data.{field} to be {wanted}, got {answered}",
                    column.0
                );
                if expected.is_none() {
                    refused.push((
                        FIELD_ERROR_TYPE.to_string(),
                        format!("{FIELD_REFUSAL} {field} on type {}", root.type_name),
                        vec![field.to_string()],
                    ));
                }
            }
            let reported = refused_fields(&answered);
            assert_eq!(
                reported, refused,
                "case {case:?}: expected exactly the fields this mode does not reach to be \
                 reported as {refused:?}, got {answered}"
            );
            // The same call again: nothing of the API was consumed by judging it, so the answer
            // is the answer it already gave.
            let (again_status, again) = post_published_uri(
                &case,
                &graphql_uri,
                &document,
                &[("authorization", caller.material.clone())],
            )
            .await;
            assert_eq!(
                (again_status, &again),
                (status, &answered),
                "case {case:?}: expected the same call to be answered the same, got \
                 {again_status} and {again}"
            );
        }
    }
}

/// RULE: material no mode of the API admits reaches no field of the schema at all — whatever that
/// material is — and is answered 401 with no `data` and the one refusal that mode words.
#[tokio::test]
async fn material_no_mode_of_the_api_admits_reaches_no_field_of_it() {
    let router = build_router();
    let authorizer = create_function(&router, "refused-material-authorizer", AUTHORIZER_HANDLER)
        .await;
    let pool = pool_with_signed_in_user(&router, "refused-material-pool").await;
    let graphql_uri = create_api(&router, "refused-material", &pool.pool_id, &authorizer).await;

    // The rows differ along the MATERIAL presented: none at all, a key of a provider this API did
    // not set up, and a token the API's own authorizer refuses.
    let rows: Vec<(&str, Vec<(&str, String)>)> = vec![
        ("a call presenting no material at all", Vec::new()),
        (
            "an API key, on an API that set up no API_KEY provider",
            vec![("x-api-key", UNMINTED_KEY.to_string())],
        ),
        (
            "a token this API's authorizer refuses",
            vec![("authorization", REFUSED_TOKEN.to_string())],
        ),
    ];
    for (case, fields) in rows {
        let (status, answered) = post_published_uri(
            case,
            &graphql_uri,
            &json!({"query": "query { readUnmarked }"}),
            &fields,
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
                UNAUTHORIZED_MESSAGE.to_string(),
            )],
            "case {case:?}: expected exactly the one refusal this plane words, got {answered}"
        );
    }
}

/// The field one column of [`COLUMNS`] names on `root`.
fn field_of(column: &(&'static str, &'static str, &'static str), root: &Root) -> &'static str {
    match root.mutation {
        false => column.1,
        true => column.2,
    }
}

/// Create the API with `AWS_IAM` as its own authentication type and additional providers for the
/// user pool and for the Lambda authorizer, install [`SCHEMA`] and attach one resolver per field.
/// Answers the URL the API published for its GraphQL endpoint.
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
    // One resolver per field of each root: each answers from its own template alone, so what a
    // served field reports is the caller the API placed and nothing else.
    for root in &ROOTS {
        for (index, column) in COLUMNS.iter().enumerate() {
            let payload = match index {
                0 => format!("\"{IAM_VALUE}\""),
                1 => "$util.toJson($ctx.identity.resolverContext.nonce)".to_string(),
                2 => "$util.toJson($ctx.identity.username)".to_string(),
                _ => format!("\"{UNMARKED_VALUE}\""),
            };
            appsync_ok(
                router,
                "POST",
                &format!("/v1/apis/{api_id}/types/{}/resolvers", root.type_name),
                Some(json!({
                    "fieldName": field_of(column, root),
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
    graphql_uri
}
