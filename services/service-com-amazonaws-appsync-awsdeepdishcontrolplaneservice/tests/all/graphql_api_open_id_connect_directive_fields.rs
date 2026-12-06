// SPDX-License-Identifier: CC0-1.0

//! Which FIELDS of a GraphQL API's schema each of its authorization modes reaches when the
//! mode every call may use — the API's own `authenticationType` — is a TOKEN mode, driven over
//! the address the API published for its GraphQL endpoint.
//!
//! The rule these rows assert, which is the one the sibling suites read over other mode pairs
//! ([`crate::graphql_api_field_authorization`] over `API_KEY` plus `AWS_IAM`,
//! [`crate::graphql_api_user_pool_authorization`] over the user pool mode):
//!
//! > On an API that set up more than one authorization mode, exactly one mode decides a call —
//! > the mode whose material it presented — and the SCHEMA then says, per field, which modes
//! > reach it: the modes the field's own `@aws_*` directives name, else the modes its TYPE's
//! > directives name, else the API's own `authenticationType`. A call of a mode a field names
//! > is answered by the resolver attached to that field; a call of any other mode resolves the
//! > field to `null` and is reported as one `Unauthorized` error of the field's own path,
//! > naming the field and the type that declares it, with every sibling the call IS granted
//! > resolving beside it — HTTP 200 either way. The rule is over the MODE, not over which mode
//! > happens to be the API's own: whichever of the five modes AppSync names a directive for is
//! > written on a field decides that field, and whichever one the API set up as its
//! > `authenticationType` is the one a field under no directive at all is left to.
//!
//! What this pins beyond those suites: the directive `@aws_oidc`, which no other suite of this
//! tree writes, and an API whose own `authenticationType` is a mode decided by a TOKEN
//! (`OPENID_CONNECT`) rather than by a key or a signature — so the field under no directive is
//! reached by the token caller and refused to the key caller, the mirror image of the rows the
//! sibling suites span.
//!
//! The rows span what the rule generalises over: the material the call presents (an identity
//! token the configured provider really minted and signed, and an API key this API really
//! minted); the directives the field is written under (one naming the API's own mode, one
//! naming the additional mode, two naming both, none at all, and one written on the TYPE that
//! declares the field rather than on the field); and how many fields one selection carries
//! (one, and three of which each caller reaches some).
//!
//! Nothing asserted here is a value filled in for the assertion's sake: the token is one
//! `AdminInitiateAuth` minted for a user of a pool created through that service's own
//! operations, the key is one `CreateApiKey` minted, and every served field's value comes from
//! the resolver stored on it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{install_schema, try_post_answer, GRAPHQL_PATH};
use crate::graphql_api_user_pool_authorization::{
    claims_of, emulator, id_token, pool_with_client, sign_in, user_in_groups,
};

/// The error AppSync reports for a field the caller may not access; the service's own copies
/// are `service::graphql_api::field_auth::UNAUTHORIZED_FIELD_ERROR_TYPE` and
/// `unauthorized_field_message`.
const UNAUTHORIZED_FIELD_ERROR_TYPE: &str = "Unauthorized";
const UNAUTHORIZED_FIELD: &str = "Not Authorized to access";

/// The `runtime` every resolver of this suite is defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The data source every resolver of this suite resolves against: `NONE` is "There is no data
/// source", so the request half's own payload is the result.
const DATA_SOURCE: &str = "local";

/// The two authorization modes the API of this suite sets up — the one it sets up as "the
/// authentication type" and the one it adds beside it. Source: `AuthenticationType`'s own
/// values (`smithy_query(query="shape",shape="AuthenticationType")`).
const OIDC_MODE: &str = "OPENID_CONNECT";
const API_KEY_MODE: &str = "API_KEY";

/// The user this suite signs in, and the group list it is in — none, because what decides a
/// field here is the MODE and never a group claim.
const USERNAME: &str = "oidc-directive-user";

/// The schema the API serves: one field per directive arrangement the rule covers, plus one
/// object type carrying the directive on the TYPE rather than on its field, and one field that
/// reports the identity the call resolved to.
const SCHEMA: &str = "schema { query: Query }\n\
     \n\
     type Reserved @aws_api_key {\n  inside: String\n}\n\
     \n\
     type Query {\n  \
     oidcOnly: String @aws_oidc\n  \
     keyOnly: String @aws_api_key\n  \
     either: String @aws_oidc @aws_api_key\n  \
     unmarked: String\n  \
     reserved: Reserved @aws_oidc @aws_api_key\n  \
     whoami: String @aws_oidc\n}\n";

/// The scalar fields of [`SCHEMA`] a marker resolver is attached to.
const MARKED_FIELDS: [&str; 4] = ["oidcOnly", "keyOnly", "either", "unmarked"];

/// The value each marker field resolves to, written in the resolver and nowhere in the
/// request: an answer carrying it came from the stored resolver.
fn marker(field: &str) -> String {
    format!("{field}-value")
}

/// One created GraphQL API: the address its GraphQL endpoint is served on, and a live API key.
struct MultiModeApi {
    graphql: String,
    api_key: String,
}

/// Which mode a call is made as, which is the material it presents.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// An identity token the provider the API's `openIDConnectConfig` names minted.
    OpenIdConnect,
    /// An API key this API minted.
    ApiKey,
}

#[tokio::test]
async fn each_field_resolves_only_for_the_modes_its_directives_name_under_an_oidc_api() {
    let (router, _engine) = emulator();
    let (user_pool_id, client_id) = pool_with_client(&router, "oidc-directives").await;
    user_in_groups(&router, &user_pool_id, USERNAME, &[]).await;
    let tokens = sign_in(&router, &user_pool_id, &client_id, USERNAME).await;
    let presented_token = id_token(&tokens);
    let claims = claims_of(&presented_token);
    let issuer = claims["iss"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: a minted token must claim an issuer, got {claims}"))
        .to_string();
    let subject = claims["sub"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: a minted token must claim a subject, got {claims}"))
        .to_string();
    let api = create_api(&router, "directives", &issuer).await;

    /// One row: which mode the call is of, the document it selects, the `data` the answer must
    /// hold, and the fields it must report as ones the caller may not access.
    struct Row {
        case: &'static str,
        mode: Mode,
        query: &'static str,
        data: Value,
        /// `(path, typeName, fieldName)` per refused field, in the order reported.
        refused: Vec<(&'static str, &'static str, &'static str)>,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "the field reserved for the API's own mode, for a token of it",
            mode: Mode::OpenIdConnect,
            query: "query { oidcOnly }",
            data: json!({"oidcOnly": marker("oidcOnly")}),
            refused: Vec::new(),
        },
        Row {
            case: "the field reserved for the API's own mode, for an api-key call",
            mode: Mode::ApiKey,
            query: "query { oidcOnly }",
            data: json!({"oidcOnly": Value::Null}),
            refused: vec![("oidcOnly", "Query", "oidcOnly")],
        },
        Row {
            case: "the field reserved for the additional mode, for an api-key call",
            mode: Mode::ApiKey,
            query: "query { keyOnly }",
            data: json!({"keyOnly": marker("keyOnly")}),
            refused: Vec::new(),
        },
        Row {
            case: "the field reserved for the additional mode, for a token call",
            mode: Mode::OpenIdConnect,
            query: "query { keyOnly }",
            data: json!({"keyOnly": Value::Null}),
            refused: vec![("keyOnly", "Query", "keyOnly")],
        },
        Row {
            case: "a field naming both modes, for a token call",
            mode: Mode::OpenIdConnect,
            query: "query { either }",
            data: json!({"either": marker("either")}),
            refused: Vec::new(),
        },
        Row {
            case: "a field naming both modes, for an api-key call",
            mode: Mode::ApiKey,
            query: "query { either }",
            data: json!({"either": marker("either")}),
            refused: Vec::new(),
        },
        Row {
            // The leg this suite is for: the mode a field under no directive is left to is the
            // API's OWN authenticationType, which here is the token mode.
            case: "the field under no directive, for a call of the API's own mode",
            mode: Mode::OpenIdConnect,
            query: "query { unmarked }",
            data: json!({"unmarked": marker("unmarked")}),
            refused: Vec::new(),
        },
        Row {
            case: "the field under no directive, for a call of the additional mode",
            mode: Mode::ApiKey,
            query: "query { unmarked }",
            data: json!({"unmarked": Value::Null}),
            refused: vec![("unmarked", "Query", "unmarked")],
        },
        Row {
            case: "a field whose DECLARING TYPE names the additional mode, for an api-key call",
            mode: Mode::ApiKey,
            query: "query { reserved { inside } }",
            data: json!({"reserved": {"inside": marker("inside")}}),
            refused: Vec::new(),
        },
        Row {
            case: "a field whose DECLARING TYPE names the additional mode, for a token call",
            mode: Mode::OpenIdConnect,
            query: "query { reserved { inside } }",
            data: json!({"reserved": {"inside": Value::Null}}),
            refused: vec![("reserved", "Reserved", "inside")],
        },
        Row {
            case: "three fields at once, for a token call",
            mode: Mode::OpenIdConnect,
            query: "query { oidcOnly keyOnly unmarked }",
            data: json!({
                "oidcOnly": marker("oidcOnly"),
                "keyOnly": Value::Null,
                "unmarked": marker("unmarked"),
            }),
            refused: vec![("keyOnly", "Query", "keyOnly")],
        },
        Row {
            case: "three fields at once, for an api-key call",
            mode: Mode::ApiKey,
            query: "query { oidcOnly keyOnly unmarked }",
            data: json!({
                "oidcOnly": Value::Null,
                "keyOnly": marker("keyOnly"),
                "unmarked": Value::Null,
            }),
            refused: vec![
                ("oidcOnly", "Query", "oidcOnly"),
                ("unmarked", "Query", "unmarked"),
            ],
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, answered) = post(
            case,
            &api,
            row.mode,
            &presented_token,
            &json!({"query": row.query}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a call a mode of the API decides is answered 200, got {status} and \
             {answered}"
        );
        assert_eq!(
            answered["data"], row.data,
            "case {case:?}: expected the data {}, got {answered}",
            row.data
        );
        let reported: Vec<(String, String, String)> = answered["errors"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|error| {
                (
                    error["path"][0].as_str().unwrap_or_default().to_string(),
                    error["errorType"].as_str().unwrap_or_default().to_string(),
                    error["message"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let expected: Vec<(String, String, String)> = row
            .refused
            .iter()
            .map(|(path, type_name, field_name)| {
                (
                    (*path).to_string(),
                    UNAUTHORIZED_FIELD_ERROR_TYPE.to_string(),
                    format!("{UNAUTHORIZED_FIELD} {field_name} on type {type_name}"),
                )
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected exactly the errors {expected:?}, got {answered}"
        );
    }

    // And what the served field reports about the caller is what the admitted TOKEN claims:
    // the field reserved for the API's own mode resolves the subject the provider minted.
    let case = "the identity a field reserved for the token mode resolves";
    let (status, answered) = post(
        case,
        &api,
        Mode::OpenIdConnect,
        &presented_token,
        &json!({"query": "query { whoami }"}),
    )
    .await;
    assert_eq!(
        (status, answered["data"]["whoami"].as_str()),
        (200, Some(subject.as_str())),
        "case {case:?}: expected the subject the token claims, got {status} and {answered}"
    );
}

/// Create one API with `OPENID_CONNECT` as its own `authenticationType` over `issuer` and
/// `API_KEY` as an additional provider, mint a key, install [`SCHEMA`] and attach one resolver
/// per field the rows select.
async fn create_api(router: &MultiServiceRouter, name: &str, issuer: &str) -> MultiModeApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("oidc-field-auth-{name}"),
            "authenticationType": OIDC_MODE,
            "openIDConnectConfig": {"issuer": issuer},
            "additionalAuthenticationProviders": [{"authenticationType": API_KEY_MODE}],
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api_id = created["graphqlApi"]["apiId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(
        &created["graphqlApi"],
        "GRAPHQL",
    );
    assert!(
        graphql.starts_with(&format!("{LOOPBACK_HOST}:")),
        "uris.GRAPHQL must be published on an address this emulator serves, got {graphql:?}"
    );
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, SCHEMA).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    create_resolvers(router, &api_id).await;
    MultiModeApi {
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// Attach the resolvers the rows select: one marker per scalar root field, the object the
/// type-directive rows reach through, and the field that reports the caller's own subject.
async fn create_resolvers(router: &MultiServiceRouter, api_id: &str) {
    for field in MARKED_FIELDS {
        let code = format!(
            "export function request(ctx) {{ return {{payload: \"{}\"}}; }}\n\
             export function response(ctx) {{ return ctx.result; }}",
            marker(field)
        );
        create_resolver(router, api_id, field, &code).await;
    }
    let inside = json!({"inside": marker("inside")});
    create_resolver(
        router,
        api_id,
        "reserved",
        &format!(
            "export function request(ctx) {{ return {{payload: {inside}}}; }}\n\
             export function response(ctx) {{ return ctx.result; }}"
        ),
    )
    .await;
    create_resolver(
        router,
        api_id,
        "whoami",
        "export function request(ctx) { return {}; }\n\
         export function response(ctx) { return ctx.identity.sub; }",
    )
    .await;
}

/// Attach one UNIT resolver written in `code` to `Query.<field>`.
async fn create_resolver(router: &MultiServiceRouter, api_id: &str, field: &str, code: &str) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Query/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            "code": code,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {field} must answer 200, got {created}"
    );
}

/// POST one document to the API's published endpoint as a call of `mode`: the identity token in
/// the request's `authorization` field for the token mode, and the key in `x-api-key` for the
/// API key mode.
async fn post(
    case: &str,
    api: &MultiModeApi,
    mode: Mode,
    token: &str,
    body: &Value,
) -> (u16, Value) {
    let fields: Vec<(&str, &str)> = match mode {
        Mode::OpenIdConnect => vec![("authorization", token)],
        Mode::ApiKey => vec![("x-api-key", api.api_key.as_str())],
    };
    let (status, _, document) =
        try_post_answer(case, &api.graphql, GRAPHQL_PATH, "POST", body, &fields)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the published GraphQL endpoint {:?} must answer this request",
                    api.graphql
                )
            });
    (status, document)
}
