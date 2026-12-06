// SPDX-License-Identifier: CC0-1.0

//! What a field a GraphQL API's schema reserves for the `AMAZON_COGNITO_USER_POOLS` mode
//! ANSWERS on an API that also set up other providers, and who it answers it about.
//!
//! RULE — a call on a multi-provider GraphQL API that one of its Cognito user-pool providers
//! admitted is served, promptly and in band, and WHO it speaks for is the token it presented:
//! `$context.identity` reports that token's own claims — its `sub`, and the user's name — so a
//! field the schema marks `@aws_cognito_user_pools` answers HTTP 200 with the value its
//! resolver computes from the AUTHENTICATED user's identity, which is a different value for a
//! different user and for a user of a different pool the API configured. A caller of any other
//! mode of the same API reaches that field not at all: the field resolves to `null` and the
//! answer is HTTP 200 carrying exactly one error of that field's own path, `errorType`
//! `Unauthorized`, whose sentence names the field and the type that declares it — never a
//! transport failure and never a request that does not settle. The same reading decides a field
//! the schema marks with NO directive: it belongs to the API's own `authenticationType`, so a
//! user-pool caller is refused it while the mode that owns it reads it.
//!
//! The rows span what the rule generalises over: WHICH user of a pool signed in (two users of
//! one pool, so the identity a field answers is the caller's own rather than a fixed string),
//! which of the API's configured POOLS minted the token (the first provider's and the second's),
//! the token KIND (an identity token, whose user name is the pool's namespaced claim, and an
//! access token, whose user name is the plain one), the DIRECTIVE the selected field is written
//! under (the user-pool mode's, and none at all), and the mode the CALL resolved to (the user
//! pool's, the API's Lambda authorizer's, and the `AWS_IAM` mode of a signed call).
//!
//! Three services have to agree for the rule to hold — Amazon Cognito user pools mints and
//! signs each token and holds the key set it is verified against, Lambda runs the authorizer
//! that admits the other caller, and AppSync publishes the endpoint, places the material and
//! judges each field — so this is the suite that can pin it.
//!
//! The sibling suite [`crate::appsync_multi_provider_field_directive_authorization`] pins the
//! same rule over the recorded arrangement, and owns the setup both suites share: how this
//! target reaches Amazon Cognito user pools and signs its users in, how such an API is created
//! and served, and how a refused field is read out of an answer.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    build_router, create_function, post_published_uri,
};
use crate::appsync_multi_provider_field_directive_authorization::{
    create_api_serving, pool_with_signed_in_users, refused_fields, sigv4_material, SignedInUser,
    AUTHORIZER_HANDLER, FIELD_ERROR_TYPE, FIELD_REFUSAL, GRANTED_TOKEN, REGION,
};

/// The schema the API serves: one field reserved for the user-pool mode, and one under no
/// directive at all — which is the arrangement the rule is read over.
const SCHEMA: &str = "\
schema {\n  query: Query\n}\n\
\n\
type Query {\n  \
member: String @aws_cognito_user_pools\n  \
plain: String\n}\n";

/// The type every selected field is declared on, which the refusal of one names beside it.
const QUERY_TYPE: &str = "Query";

/// The value the field under no directive resolves to, for the mode that owns it.
const PLAIN_VALUE: &str = "plain";

/// The three users this suite signs in: two of the API's first configured pool, so the identity
/// a field answers is read over more than one caller of one pool, and one of its second.
const FIRST_POOL_USERS: [&str; 2] = ["pool-reader", "pool-editor"];
const SECOND_POOL_USER: &str = "second-pool-auditor";

/// What one graded request asserts about a cross-row comparison below, beside its own case name.
const FIRST_USER: &str = "the identity token of the first pool's first user";
const OTHER_USER: &str = "the identity token of another user of the same pool";
const SAME_USER_ACCESS_TOKEN: &str = "the ACCESS token of the first pool's first user";

/// RULE: a field reserved for the user-pool mode answers the PRESENTED token's own identity,
/// and every other caller of the same API is told in band that the field is not theirs.
#[tokio::test]
async fn a_user_pool_field_answers_the_identity_of_the_token_presented() {
    let router = build_router();
    let authorizer = create_function(&router, "identity-authorizer", AUTHORIZER_HANDLER).await;
    // Two pools, so the API configures two user-pool providers: a token is admitted by whichever
    // of them issued it, and the identity it answers is that token's own.
    let first = pool_with_signed_in_users(&router, "identity-first-pool", &FIRST_POOL_USERS).await;
    let second =
        pool_with_signed_in_users(&router, "identity-second-pool", &[SECOND_POOL_USER]).await;
    let graphql_uri = create_api(
        &router,
        "user-pool-identities",
        &[&first.pool_id, &second.pool_id],
        &authorizer,
    )
    .await;

    /// One graded request: the field selected, the material the call presents, and the value
    /// `data.<field>` must carry — `None` for a field this caller may not access, which is
    /// reported as the one `Unauthorized` error of that field's own path.
    struct Row {
        case: &'static str,
        field: &'static str,
        material: String,
        served: Option<String>,
    }
    let reader = &first.users[0];
    let editor = &first.users[1];
    let auditor = &second.users[0];
    let rows: Vec<Row> = vec![
        Row {
            case: FIRST_USER,
            field: "member",
            material: reader.id_token.clone(),
            served: Some(identity(reader)),
        },
        Row {
            case: OTHER_USER,
            field: "member",
            material: editor.id_token.clone(),
            served: Some(identity(editor)),
        },
        Row {
            case: SAME_USER_ACCESS_TOKEN,
            field: "member",
            material: reader.access_token.clone(),
            served: Some(identity(reader)),
        },
        Row {
            case: "the identity token of a user of the API's second configured pool",
            field: "member",
            material: auditor.id_token.clone(),
            served: Some(identity(auditor)),
        },
        Row {
            case: "the field under no directive, read with a pool identity token",
            field: "plain",
            material: reader.id_token.clone(),
            served: None,
        },
        Row {
            case: "the field under no directive, read by the API's own mode",
            field: "plain",
            material: sigv4_material(),
            served: Some(PLAIN_VALUE.to_string()),
        },
        Row {
            case: "the user-pool field, read by the caller the Lambda authorizer admitted",
            field: "member",
            material: GRANTED_TOKEN.to_string(),
            served: None,
        },
        Row {
            case: "the user-pool field, read by a SigV4-signed caller",
            field: "member",
            material: sigv4_material(),
            served: None,
        },
    ];

    // What the ENDPOINT answered for each row's field, under the row's own case: the identities
    // compared afterwards are the ones it reported, never the ones this test built.
    let mut answered_fields: Vec<(&str, Value)> = Vec::new();
    for row in &rows {
        let case = row.case;
        let field = row.field;
        let (status, answered) = post_published_uri(
            case,
            &graphql_uri,
            &json!({"query": format!("query {{ {field} }}")}),
            &[("authorization", row.material.clone())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the endpoint to answer the request 200, got {status} and \
             {answered}"
        );
        let expected = row
            .served
            .as_ref()
            .map_or(Value::Null, |value| json!(value));
        assert_eq!(
            answered["data"][field], expected,
            "case {case:?}: expected data.{field} to be {expected}, got {answered}"
        );
        let expected_errors: Vec<(String, String, Vec<String>)> = match row.served {
            Some(_) => Vec::new(),
            None => vec![(
                FIELD_ERROR_TYPE.to_string(),
                format!("{FIELD_REFUSAL} {field} on type {QUERY_TYPE}"),
                vec![field.to_string()],
            )],
        };
        let reported = refused_fields(&answered);
        assert_eq!(
            reported, expected_errors,
            "case {case:?}: expected the errors {expected_errors:?}, got {answered}"
        );
        answered_fields.push((case, answered["data"][field].clone()));
    }

    // The answers themselves say the identity is the PRESENTED token's: two users of one pool are
    // answered different values, and the two token kinds of ONE user are answered the same value —
    // neither of which holds for a field answering anything fixed.
    let answered_for = |case: &str| {
        answered_fields
            .iter()
            .find(|(graded, _)| *graded == case)
            .map(|(_, answered)| answered.clone())
            .unwrap_or_else(|| panic!("case {case:?}: expected the row to have been graded"))
    };
    let (first_user, other_user) = (answered_for(FIRST_USER), answered_for(OTHER_USER));
    assert_ne!(
        first_user, other_user,
        "case two users of one pool: expected the endpoint to answer each caller's own identity, \
         got {first_user} and {other_user}"
    );
    let same_user_access_token = answered_for(SAME_USER_ACCESS_TOKEN);
    assert_eq!(
        first_user, same_user_access_token,
        "case one user's two token kinds: expected the endpoint to answer the same identity, got \
         {first_user} and {same_user_access_token}"
    );
}

/// What the user-pool field's resolver renders for one user: the name and the subject
/// `$context.identity` reports for the token that user presented.
fn identity(user: &SignedInUser) -> String {
    format!("{}|{}", user.username, user.subject)
}

/// Create the API with `AWS_IAM` as its own authentication type, one additional user-pool
/// provider per pool and one for the Lambda authorizer; install [`SCHEMA`] and attach the two
/// resolvers. Answers the URL the API published for its GraphQL endpoint.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    user_pool_ids: &[&str],
    authorizer_arn: &str,
) -> String {
    let mut providers: Vec<Value> = user_pool_ids
        .iter()
        .map(|user_pool_id| {
            json!({
                "authenticationType": "AMAZON_COGNITO_USER_POOLS",
                "userPoolConfig": {"userPoolId": user_pool_id, "awsRegion": REGION},
            })
        })
        .collect();
    providers.push(json!({
        "authenticationType": "AWS_LAMBDA",
        "lambdaAuthorizerConfig": {
            "authorizerUri": authorizer_arn,
            // No window at all, so every request is decided by its own invocation.
            "authorizerResultTtlInSeconds": 0,
        },
    }));
    // The user-pool field renders the caller's own name and subject, so what it answers is the
    // identity the API placed for the token presented and nothing the request carried; the field
    // under no directive answers a constant, so its refusal is the directive's and not its
    // resolver's.
    let plain_payload = format!("\"{PLAIN_VALUE}\"");
    let resolvers: &[(&str, &str, &str)] = &[
        (
            QUERY_TYPE,
            "member",
            "$util.toJson(\"${ctx.identity.username}|${ctx.identity.sub}\")",
        ),
        (QUERY_TYPE, "plain", plain_payload.as_str()),
    ];
    create_api_serving(
        router,
        name,
        json!({
            "authenticationType": "AWS_IAM",
            "additionalAuthenticationProviders": providers,
        }),
        SCHEMA,
        resolvers,
    )
    .await
}
