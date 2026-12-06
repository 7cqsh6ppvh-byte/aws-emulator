// SPDX-License-Identifier: CC0-1.0

//! A GraphQL API that set up THREE authorization modes — `AWS_IAM` as "the authentication
//! type" plus additional providers for `AMAZON_COGNITO_USER_POOLS` and `AWS_LAMBDA` — reached
//! the way a client reaches it: by POSTing to the address the API published for its GraphQL
//! endpoint.
//!
//! RULE — on such an API exactly ONE mode decides a call: the mode whose material the call
//! PRESENTED. A signature is the `AWS_IAM` mode's material; a token is the material of
//! whichever token mode can place it — the user pool mode where the pool the API configured
//! signed it, and the API's Lambda authorizer for what no other token mode placed — and the
//! modes that read a token all read the request's one `authorization` field, so a value one of
//! them has already verified and admitted the call on is never handed to another. The schema
//! then says, per field, which modes may reach it: the `@aws_*` directives written on the FIELD
//! where it writes any, else the ones written on its TYPE, else the API's own
//! `authenticationType`. A field whose modes do not include the call's own resolves to nothing
//! and is reported as an `Unauthorized` error of its own path — HTTP 200 all the same, with
//! every other field of the selection served — and a token the API's authorizer refuses reaches
//! no field at all and is answered that mode's `UnauthorizedException`.
//!
//! Three services have to agree for that to hold — Amazon Cognito user pools mints and signs
//! the identity token one caller presents, Lambda runs the authorizer that decides another, and
//! AppSync publishes the endpoint, places the material and judges each field — so this is the
//! suite that can pin it.
//!
//! The rows span what the rule generalises over: the MATERIAL a call presents (a SigV4
//! signature, a token the API's authorizer grants, an identity token the configured pool
//! signed, and a token the authorizer refuses); the directives a field is written under (one
//! naming each of the three modes, two naming two modes at once, none at all, and one written
//! on the TYPE that declares the field rather than on the field); and how many fields one call
//! selects (one, and two of which only one is reachable).

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appsync_lambda_data_source_and_authorizer::{
    appsync_ok, build_router, create_function, post_published_uri,
};

/// The Region every setup call here signs for, which is also the Region the API configures its
/// user pool provider in.
pub(crate) const REGION: &str = "us-east-1";

/// The long-term key every setup call is signed with, and the one a SigV4 caller of the data
/// plane presents.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The user this suite signs in, and a password satisfying a default pool's policy. Written for
/// this test and used nowhere else: the pool it is set in lives only in this test's own engine.
const USERNAME: &str = "directive-user";
const PASSWORD: &str = "Passw0rd!2024";

/// The claim the pool publishes the user's own subject under, which `$context.identity.sub`
/// reports for an admitted token.
const SUBJECT_ATTRIBUTE: &str = "sub";

/// The token the API's authorizer GRANTS, and the one it refuses. The handler grants a token of
/// the one prefix and publishes what follows it as the caller's `resolverContext`.
pub(crate) const GRANTED_TOKEN: &str = "grant-n1";
pub(crate) const GRANTED_NONCE: &str = "n1";
pub(crate) const REFUSED_TOKEN: &str = "deny-n1";

/// The authorizer every call presenting a token of that prefix is decided by: it publishes the
/// rest of the token as what a resolver reads under
/// `$context.identity.resolverContext`, and states a zero reuse window, so each request is one
/// decision of its own.
pub(crate) const AUTHORIZER_HANDLER: &str = r#"
def handler(event, context):
    token = event.get("authorizationToken", "")
    prefix = "grant-"
    granted = token.startswith(prefix)
    return {
        "isAuthorized": granted,
        "resolverContext": {"nonce": token[len(prefix):] if granted else ""},
        "ttlOverride": 0,
    }
"#;

/// The function that authorizer is.
const AUTHORIZER_FUNCTION: &str = "directive-authorizer";

/// The data source every resolver here resolves against: `NONE` is "there is no data source",
/// so the request template's own `payload` is the result the response template is handed.
pub(crate) const DATA_SOURCE: &str = "local";

/// The schema the API serves: one field per directive arrangement the rule covers, and one
/// object type carrying the directive on the TYPE rather than on its field.
const SCHEMA: &str = "\
schema {\n  query: Query\n}\n\
\n\
type Query {\n  \
iamOnly: String @aws_iam\n  \
lambdaOnly: String @aws_lambda\n  \
poolOnly: String @aws_cognito_user_pools\n  \
bothTokens: String @aws_lambda @aws_cognito_user_pools\n  \
plain: String\n  \
reserved: Reserved @aws_iam @aws_lambda @aws_cognito_user_pools\n}\n\
\n\
type Reserved @aws_cognito_user_pools {\n  value: String\n}\n";

/// The `errorType` and the sentence a call no mode of the API authorizes is refused with, and
/// the status it carries.
pub(crate) const UNAUTHORIZED_STATUS: u16 = 401;
pub(crate) const UNAUTHORIZED_ERROR_TYPE: &str = "UnauthorizedException";
pub(crate) const UNAUTHORIZED_MESSAGE: &str = "You are not authorized to make this call.";

/// The `errorType` a field the caller may not access is reported under, and the fixed opening of
/// the sentence that names it.
pub(crate) const FIELD_ERROR_TYPE: &str = "Unauthorized";
pub(crate) const FIELD_REFUSAL: &str = "Not Authorized to access";

/// The type every field of the selections below is declared on.
const QUERY_TYPE: &str = "Query";

/// How long a poll loop waits for a state the clock owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host reaches a
/// transition.
pub(crate) const BUDGET: Duration = Duration::from_secs(120);
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The status a schema creation settles at once the document has been installed.
pub(crate) const SCHEMA_CREATED: &str = "SUCCESS";

/// What one caller of the data plane presents, and which mode of the API that makes its call.
struct Caller {
    case: &'static str,
    /// The value the call carries in its own `authorization` field.
    material: String,
}

/// One graded request: the field selected, and what the endpoint must answer for it.
struct Row {
    case: &'static str,
    /// The document's selection, as a client writes it.
    selection: &'static str,
    /// The `(field, value)` pairs `data` must carry, with `None` for a field that resolves to
    /// nothing.
    data: Vec<(&'static str, Option<String>)>,
    /// The fields reported as ones the caller may not access, in the order the result reports
    /// them.
    refused: Vec<&'static str>,
}

/// RULE: the material a call presents places it in exactly one of the API's modes, and the
/// schema's own directives then decide, field by field, whether a call of that mode reaches the
/// field — answered 200 with the field's value, or 200 with the field null and one
/// `Unauthorized` error of its path.
#[tokio::test]
async fn each_mode_of_a_multi_provider_api_reaches_the_fields_its_directives_name() {
    let router = build_router();
    let authorizer = create_function(&router, AUTHORIZER_FUNCTION, AUTHORIZER_HANDLER).await;
    let pool = pool_with_signed_in_user(&router, "directive-pool").await;
    let graphql_uri = create_api(&router, "multi-provider", &pool.pool_id, &authorizer).await;

    let identity = format!("{}|{}", pool.username, pool.subject);
    let callers: Vec<(Caller, Vec<Row>)> = vec![
        (
            Caller {
                case: "a SigV4-signed call, which is the AWS_IAM mode's material",
                material: sigv4_material(),
            },
            vec![
                Row {
                    case: "the field reserved for AWS_IAM",
                    selection: "{ iamOnly }",
                    data: vec![("iamOnly", Some("iam".to_string()))],
                    refused: Vec::new(),
                },
                Row {
                    case: "the field reserved for AWS_LAMBDA",
                    selection: "{ lambdaOnly }",
                    data: vec![("lambdaOnly", None)],
                    refused: vec!["lambdaOnly"],
                },
                Row {
                    case: "the field reserved for the user pool mode",
                    selection: "{ poolOnly }",
                    data: vec![("poolOnly", None)],
                    refused: vec!["poolOnly"],
                },
                Row {
                    case: "the field reserved for the two token modes",
                    selection: "{ bothTokens }",
                    data: vec![("bothTokens", None)],
                    refused: vec!["bothTokens"],
                },
                Row {
                    case: "the field under no directive, which the API's own mode reaches",
                    selection: "{ plain }",
                    data: vec![("plain", Some("plain".to_string()))],
                    refused: Vec::new(),
                },
            ],
        ),
        (
            Caller {
                case: "a token this API's authorizer grants",
                material: GRANTED_TOKEN.to_string(),
            },
            vec![
                Row {
                    case: "the field reserved for AWS_IAM",
                    selection: "{ iamOnly }",
                    data: vec![("iamOnly", None)],
                    refused: vec!["iamOnly"],
                },
                Row {
                    case: "the field reserved for AWS_LAMBDA, which answers the published context",
                    selection: "{ lambdaOnly }",
                    data: vec![("lambdaOnly", Some(GRANTED_NONCE.to_string()))],
                    refused: Vec::new(),
                },
                Row {
                    case: "the field reserved for the user pool mode",
                    selection: "{ poolOnly }",
                    data: vec![("poolOnly", None)],
                    refused: vec!["poolOnly"],
                },
                Row {
                    case: "the field reserved for the two token modes",
                    selection: "{ bothTokens }",
                    data: vec![("bothTokens", Some("both".to_string()))],
                    refused: Vec::new(),
                },
                Row {
                    case: "the field under no directive, reserved for the API's own mode",
                    selection: "{ plain }",
                    data: vec![("plain", None)],
                    refused: vec!["plain"],
                },
            ],
        ),
        (
            Caller {
                case: "an identity token the configured user pool signed",
                material: pool.id_token.clone(),
            },
            vec![
                Row {
                    case: "the field reserved for AWS_IAM",
                    selection: "{ iamOnly }",
                    data: vec![("iamOnly", None)],
                    refused: vec!["iamOnly"],
                },
                Row {
                    case: "the field reserved for AWS_LAMBDA",
                    selection: "{ lambdaOnly }",
                    data: vec![("lambdaOnly", None)],
                    refused: vec!["lambdaOnly"],
                },
                Row {
                    case: "the field reserved for the user pool mode, which answers the pool \
                           user's own identity",
                    selection: "{ poolOnly }",
                    data: vec![("poolOnly", Some(identity.clone()))],
                    refused: Vec::new(),
                },
                Row {
                    case: "the field reserved for the two token modes",
                    selection: "{ bothTokens }",
                    data: vec![("bothTokens", Some("both".to_string()))],
                    refused: Vec::new(),
                },
                Row {
                    case: "the field under no directive, reserved for the API's own mode",
                    selection: "{ plain }",
                    data: vec![("plain", None)],
                    refused: vec!["plain"],
                },
                Row {
                    case: "two fields of which this mode reaches one",
                    selection: "{ poolOnly plain }",
                    data: vec![
                        ("poolOnly", Some(identity.clone())),
                        ("plain", None),
                    ],
                    refused: vec!["plain"],
                },
            ],
        ),
    ];

    for (caller, rows) in &callers {
        for row in rows {
            let case = format!("{} / {}", caller.case, row.case);
            let (status, answered) = post_published_uri(
                &case,
                &graphql_uri,
                &json!({"query": format!("query {}", row.selection)}),
                &[("authorization", caller.material.clone())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the endpoint to answer the request, got {status} and \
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
                "case {case:?}: expected the refused fields to be reported as {expected:?}, got \
                 {answered}"
            );
        }
    }

    // And the token the authorizer REFUSES: no mode of the API authorizes the call, so it
    // reaches no field of the schema at all and is answered that refusal rather than a result.
    let case = "a token this API's authorizer refuses";
    let (status, answered) = post_published_uri(
        case,
        &graphql_uri,
        &json!({"query": "query { plain }"}),
        &[("authorization", REFUSED_TOKEN.to_string())],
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
    let errors: Vec<(String, String)> = answered["errors"]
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
        errors,
        vec![(
            UNAUTHORIZED_ERROR_TYPE.to_string(),
            UNAUTHORIZED_MESSAGE.to_string()
        )],
        "case {case:?}: expected exactly the one refusal this mode words, got {answered}"
    );
}

/// RULE, read through the TYPE that declares a field: a field writing no directive of its own
/// is reached by the modes its TYPE names, so the sub-selection of a field whose declared type
/// is reserved for the user pool mode resolves for that mode's caller and for nobody else.
#[tokio::test]
async fn a_directive_on_the_declaring_type_decides_the_fields_it_declares() {
    let router = build_router();
    let authorizer = create_function(&router, "type-directive-authorizer", AUTHORIZER_HANDLER).await;
    let pool = pool_with_signed_in_user(&router, "type-directive-pool").await;
    let graphql_uri = create_api(&router, "type-directive", &pool.pool_id, &authorizer).await;

    // Every caller selects the same document: `reserved` is granted to all three modes, and
    // `value` writes no directive, so what decides it is the directive on `Reserved`.
    let cases: Vec<(&str, String, Option<&str>)> = vec![
        (
            "a SigV4-signed call, which the declaring type does not name",
            sigv4_material(),
            None,
        ),
        (
            "a token this API's authorizer grants, which it does not name either",
            GRANTED_TOKEN.to_string(),
            None,
        ),
        (
            "an identity token of the pool the type's own directive names",
            pool.id_token.clone(),
            Some("reserved"),
        ),
    ];
    for (case, material, served) in cases {
        let (status, answered) = post_published_uri(
            case,
            &graphql_uri,
            &json!({"query": "query { reserved { value } }"}),
            &[("authorization", material)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the endpoint to answer the request, got {status} and \
             {answered}"
        );
        match served {
            Some(expected) => {
                assert_eq!(
                    answered["data"]["reserved"]["value"].as_str(),
                    Some(expected),
                    "case {case:?}: expected the sub-selection to resolve {expected:?}, got \
                     {answered}"
                );
                assert!(
                    answered.get("errors").is_none(),
                    "case {case:?}: expected no errors member, got {answered}"
                );
            }
            None => {
                let reported = refused_fields(&answered);
                assert_eq!(
                    reported,
                    vec![(
                        FIELD_ERROR_TYPE.to_string(),
                        format!("{FIELD_REFUSAL} value on type Reserved"),
                        vec!["reserved".to_string(), "value".to_string()],
                    )],
                    "case {case:?}: expected the field its declaring type reserves to be \
                     reported as one this caller may not access, got {answered}"
                );
            }
        }
    }
}

/// The `(errorType, message, path)` of every error a result reports, in the order it reports
/// them — which is how a refused field is named.
pub(crate) fn refused_fields(answered: &Value) -> Vec<(String, String, Vec<String>)> {
    answered["errors"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    (
                        entry["errorType"].as_str().unwrap_or_default().to_string(),
                        entry["message"].as_str().unwrap_or_default().to_string(),
                        entry["path"]
                            .as_array()
                            .map(|path| {
                                path.iter()
                                    .map(|segment| {
                                        segment.as_str().unwrap_or_default().to_string()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The SigV4 material a signed caller of the data plane presents: the ambient key, which is the
/// account's own published credential.
pub(crate) fn sigv4_material() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/appsync/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// The pool a caller's token comes from: the pool itself, the user it signed in and the
/// identity token of that sign-in.
pub(crate) struct Pool {
    pub(crate) pool_id: String,
    pub(crate) username: String,
    pub(crate) subject: String,
    pub(crate) id_token: String,
}

/// One user pool with one app client and one confirmed user, signed in — so the token a case
/// presents is one that pool really minted and signed.
pub(crate) async fn pool_with_signed_in_user(router: &MultiServiceRouter, name: &str) -> Pool {
    let pool = pool_with_signed_in_users(router, name, &[USERNAME]).await;
    let user = pool
        .users
        .into_iter()
        .next()
        .expect("setup: the pool signs its one user in");
    Pool {
        pool_id: pool.pool_id,
        username: user.username,
        subject: user.subject,
        id_token: user.id_token,
    }
}

/// One user of such a pool: the name the pool holds it under, the subject the pool minted for
/// it, and BOTH tokens its sign-in produced — an identity token, which states the user's name
/// under the pool's namespaced claim, and an access token, which states it under the plain one.
pub(crate) struct SignedInUser {
    pub(crate) username: String,
    pub(crate) subject: String,
    pub(crate) id_token: String,
    pub(crate) access_token: String,
}

/// One user pool with one app client and every named user confirmed and signed in.
pub(crate) struct SignedInPool {
    pub(crate) pool_id: String,
    pub(crate) users: Vec<SignedInUser>,
}

/// Create that pool: the ONE reading of how a suite of this target comes by tokens a user pool
/// really minted and signed, so a suite that needs several users of one pool, or an access token
/// beside an identity token, asks for them here rather than carrying a second setup of its own.
pub(crate) async fn pool_with_signed_in_users(
    router: &MultiServiceRouter,
    name: &str,
    usernames: &[&str],
) -> SignedInPool {
    let pool = cognito(router, "CreateUserPool", json!({"PoolName": name})).await;
    let pool_id = pool["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateUserPool must mint an id, got {pool}"))
        .to_string();
    let client = cognito(
        router,
        "CreateUserPoolClient",
        json!({
            "UserPoolId": pool_id,
            "ClientName": format!("{name}-client"),
            // The flow the sign-ins below use, plus the refresh flow AWS requires beside any
            // other `ALLOW_` flow.
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateUserPoolClient must mint an id, got {client}"))
        .to_string();
    let mut users = Vec::new();
    for username in usernames {
        cognito(
            router,
            "AdminCreateUser",
            json!({"UserPoolId": pool_id, "Username": username}),
        )
        .await;
        cognito(
            router,
            "AdminSetUserPassword",
            json!({
                "UserPoolId": pool_id,
                "Username": username,
                "Password": PASSWORD,
                "Permanent": true,
            }),
        )
        .await;
        let described = cognito(
            router,
            "AdminGetUser",
            json!({"UserPoolId": pool_id, "Username": username}),
        )
        .await;
        let subject = described["UserAttributes"]
            .as_array()
            .and_then(|attributes| {
                attributes
                    .iter()
                    .find(|attribute| attribute["Name"].as_str() == Some(SUBJECT_ATTRIBUTE))
                    .and_then(|attribute| attribute["Value"].as_str())
            })
            .unwrap_or_else(|| panic!("setup: {username} must carry a subject, got {described}"))
            .to_string();
        let signed_in = cognito(
            router,
            "AdminInitiateAuth",
            json!({
                "UserPoolId": pool_id,
                "ClientId": client_id,
                "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
                "AuthParameters": {"USERNAME": username, "PASSWORD": PASSWORD},
            }),
        )
        .await;
        let token = |member: &str| {
            signed_in["AuthenticationResult"][member]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("setup: the sign-in of {username} must mint {member}, got {signed_in}")
                })
                .to_string()
        };
        users.push(SignedInUser {
            username: (*username).to_string(),
            subject,
            id_token: token("IdToken"),
            access_token: token("AccessToken"),
        });
    }
    SignedInPool { pool_id, users }
}

/// One Amazon Cognito user pools call (awsJson1_1), asserting it was served.
async fn cognito(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let host = format!("cognito-idp.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={AMBIENT_KEY}/20260101/{REGION}/cognito-idp/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "setup: cognito-idp {operation} expected 200, got {status} {parsed}"
    );
    parsed
}

/// Create the API with `AWS_IAM` as its own authentication type and additional providers for
/// the user pool and for the Lambda authorizer, install [`SCHEMA`] and attach the resolvers.
/// Answers the URL the API published for its GraphQL endpoint.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    user_pool_id: &str,
    authorizer_arn: &str,
) -> String {
    // One resolver per field: each answers from its own template alone, so what a served field
    // reports is the caller the API placed and nothing else.
    let resolvers: &[(&str, &str, &str)] = &[
        (QUERY_TYPE, "iamOnly", "\"iam\""),
        (
            QUERY_TYPE,
            "lambdaOnly",
            "$util.toJson($ctx.identity.resolverContext.nonce)",
        ),
        (
            QUERY_TYPE,
            "poolOnly",
            "$util.toJson(\"${ctx.identity.username}|${ctx.identity.sub}\")",
        ),
        (QUERY_TYPE, "bothTokens", "\"both\""),
        (QUERY_TYPE, "plain", "\"plain\""),
        (QUERY_TYPE, "reserved", "{\"value\": \"reserved\"}"),
    ];
    create_api_serving(
        router,
        name,
        json!({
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
                        // No window at all, so every request is decided by its own invocation.
                        "authorizerResultTtlInSeconds": 0,
                    },
                },
            ],
        }),
        SCHEMA,
        resolvers,
    )
    .await
}

/// Create one GraphQL API from `configuration` — the `CreateGraphqlApi` request less its name —
/// install `schema` on it and attach one `UNIT` resolver per `(typeName, fieldName, payload)`
/// against a `NONE` data source, whose request template's own `payload` is the field's result.
/// Answers the URL the API published for its GraphQL endpoint.
///
/// The ONE reading of that setup for the suites of this target that grade a multi-provider API's
/// data plane, so a suite varying the configuration, the schema or the resolvers states only
/// what it varies: the schema creation is a transition the clock owes, so this looks until it has
/// settled rather than sleeping a span on the service's behalf.
pub(crate) async fn create_api_serving(
    router: &MultiServiceRouter,
    name: &str,
    configuration: Value,
    schema: &str,
    resolvers: &[(&str, &str, &str)],
) -> String {
    let members = configuration.as_object().unwrap_or_else(|| {
        panic!("setup: the configuration of {name} must be an object, got {configuration}")
    });
    let mut request = json!({"name": name});
    for (member, value) in members {
        request[member] = value.clone();
    }
    let created = appsync_ok(router, "POST", "/v1/apis", Some(request)).await;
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
        Some(json!({"definition": ::aws_smithy_types::base64::encode(schema)})),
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
    for (type_name, field, payload) in resolvers {
        appsync_ok(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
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
