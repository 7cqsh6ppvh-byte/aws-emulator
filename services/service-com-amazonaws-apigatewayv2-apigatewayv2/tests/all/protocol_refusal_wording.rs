// SPDX-License-Identifier: CC0-1.0

//! The WORDS API Gateway v2 refuses a request with that asks an api for something its
//! `ProtocolType` does not serve, over the restJson1 wire.
//!
//! Two rules, each asserted over a table that spans what it generalises over. Both are about
//! the SENTENCE a refusal carries, which is part of the contract: a client branching on a
//! refusal reads the message, and the status (400) and the error code
//! (`BadRequestException`) alone do not tell it what to do next.
//!
//! 1. **An `AuthorizerType` the parent api's protocol does not admit is refused by naming the
//!    type that protocol is the home of**, whatever the request sent: an HTTP api admits
//!    `JWT` and `REQUEST` ("Specify JWT to use JSON Web Tokens (supported only for HTTP
//!    APIs)", `smithy_query(query="doc", shape="CreateAuthorizerRequest",
//!    member="AuthorizerType")`) and a WebSocket api admits `REQUEST` alone, so a request
//!    naming the other protocol's type, or a string that is no type's name in any letter
//!    case, is refused that way — while a request that states no type the service can
//!    resolve (the member left out, nothing but whitespace, or a name that matches a
//!    modelled one only up to case) is refused as the missing input it is. The rows vary the
//!    api's protocol, the FORM of the value (a listed type, a word of another vocabulary, a
//!    listed word in the wrong case, whitespace, the member absent) and the type's own
//!    validity, and the accepted rows are read back through `GetAuthorizer`.
//!
//! 2. **A `ContentHandlingStrategy` is refused on an api whose protocol does not perform the
//!    conversion** — "Supported only for WebSocket APIs. Specifies how to handle response
//!    payload content type conversions" (`smithy_query(query="doc",
//!    shape="CreateIntegrationRequest", member="ContentHandlingStrategy")`) — in the words
//!    that name the member and state that the protocol does not support it. The rows vary the
//!    strategy value (every value the modelled enum declares, read from the generated
//!    catalog) and the operation that carries it (`CreateIntegration`, `UpdateIntegration`),
//!    and the WebSocket api that DOES perform it stores each value and reports it back.

use serde_json::{json, Value};
use service_com_amazonaws_apigatewayv2_apigatewayv2::ops::types::{
    AUTHORIZER_TYPE_VALUES, CONTENT_HANDLING_STRATEGY_VALUES,
};
use service_com_amazonaws_apigatewayv2_apigatewayv2::state::{
    authorizer_types_admitted_by, HTTP_PROTOCOL_TYPE, WEBSOCKET_PROTOCOL_TYPE,
};

use crate::api_lifecycle::{as_str, call, emulator, error_code};

/// The sentence an authorizer type an HTTP api does not admit is refused with, as the
/// service words it: fixed text naming the type an HTTP api's protocol is the home of.
/// Written out here rather than asked of the crate, so a change to the service's own
/// sentence fails this suite instead of travelling through it.
const UNSUPPORTED_AUTHORIZER_TYPE_ON_HTTP: &str =
    "Invalid authorizer type. Only JWT authorizer type is supported on HTTP protocol Apis.";

/// The same sentence for a WebSocket api, whose one authorizer type is `REQUEST`.
const UNSUPPORTED_AUTHORIZER_TYPE_ON_WEBSOCKET: &str = "Invalid authorizer type. Only \
     REQUEST authorizer type is supported on WEBSOCKET protocol Apis.";

/// The sentence a `CreateAuthorizer` that states no authorizer type the service can resolve
/// is refused with.
const MISSING_AUTHORIZER_TYPE: &str =
    "Invalid request input. CreateAuthorizer input is missing authorizer type.";

/// The sentence a `ContentHandlingStrategy` on an api that does not perform the conversion is
/// refused with, for an api of `protocol_type` — fixed text but for the protocol type the api
/// carries, so it is spelled out once here and the api's protocol filled in.
fn content_handling_unsupported(protocol_type: &str) -> String {
    format!(
        "Currently, a ContentHandlingStrategy is not supported for APIs with a protocol \
         type of {protocol_type}"
    )
}

/// A Lambda function URI of the form a `REQUEST` authorizer's `AuthorizerUri` takes.
fn lambda_uri(name: &str) -> String {
    format!(
        "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/\
         arn:aws:lambda:us-east-1:123456789012:function:{name}/invocations"
    )
}

/// Create one api of `protocol_type` and answer its `ApiId`.
async fn create_api(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    protocol_type: &str,
) -> String {
    let mut request = json!({
        "name": format!("wording-{protocol_type}"),
        "protocolType": protocol_type
    });
    if protocol_type == WEBSOCKET_PROTOCOL_TYPE {
        request["routeSelectionExpression"] = json!("$request.body.action");
    }
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(request)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// One `CreateAuthorizer` row: the authorizer type the request states (or none at all), the
/// protocol of the api it is aimed at, and the sentence the service answers.
struct AuthorizerRow {
    case: &'static str,
    protocol_type: &'static str,
    /// The value the body carries for `authorizerType`, or `None` for a body that leaves the
    /// member out entirely.
    stated: Option<Value>,
    /// `None` when the api admits the type, so the create is served.
    refusal: Option<String>,
}

fn authorizer_rows() -> Vec<AuthorizerRow> {
    let http_refusal = || Some(UNSUPPORTED_AUTHORIZER_TYPE_ON_HTTP.to_string());
    let websocket_refusal = || Some(UNSUPPORTED_AUTHORIZER_TYPE_ON_WEBSOCKET.to_string());
    let missing = || Some(MISSING_AUTHORIZER_TYPE.to_string());
    vec![
        // --- the types each protocol admits: served, not refused.
        AuthorizerRow {
            case: "REQUEST on an HTTP api, a type both protocols admit",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("REQUEST")),
            refusal: None,
        },
        AuthorizerRow {
            case: "JWT on an HTTP api, the type documented as HTTP-only",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("JWT")),
            refusal: None,
        },
        AuthorizerRow {
            case: "REQUEST on a WebSocket api, the one type it admits",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("REQUEST")),
            refusal: None,
        },
        // --- a LISTED type the api's protocol does not admit.
        AuthorizerRow {
            case: "JWT on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("JWT")),
            refusal: websocket_refusal(),
        },
        // --- a value naming NO modelled type, in each of its forms, on each protocol.
        AuthorizerRow {
            case: "a word of another vocabulary on an HTTP api",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("TOKEN")),
            refusal: http_refusal(),
        },
        AuthorizerRow {
            case: "a listed word in the wrong case on an HTTP api",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("request")),
            refusal: missing(),
        },
        AuthorizerRow {
            case: "a word of another vocabulary on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("LAMBDA")),
            refusal: websocket_refusal(),
        },
        AuthorizerRow {
            case: "the type of a later model on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("COGNITO_USER_POOLS")),
            refusal: websocket_refusal(),
        },
        // --- a name recognised only up to CASE: it resolves to no type, so the request
        // states none, on an api of either protocol.
        AuthorizerRow {
            case: "the HTTP-only type's name in lower case on an HTTP api",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("jwt")),
            refusal: missing(),
        },
        AuthorizerRow {
            case: "a listed word in mixed case on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("Request")),
            refusal: missing(),
        },
        // --- a request that states no type at all, in each of its forms.
        AuthorizerRow {
            case: "the member absent on an HTTP api",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: None,
            refusal: missing(),
        },
        AuthorizerRow {
            case: "the member absent on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: None,
            refusal: missing(),
        },
        AuthorizerRow {
            case: "the empty string on an HTTP api",
            protocol_type: HTTP_PROTOCOL_TYPE,
            stated: Some(json!("")),
            refusal: missing(),
        },
        AuthorizerRow {
            case: "whitespace alone on a WebSocket api",
            protocol_type: WEBSOCKET_PROTOCOL_TYPE,
            stated: Some(json!("   ")),
            refusal: missing(),
        },
    ]
}

/// RULE 1: `CreateAuthorizer` answers an `AuthorizerType` the api's protocol does not admit
/// with the sentence naming the type that protocol is the home of, answers a request that
/// states no type it can resolve with the sentence naming the missing input, and serves every
/// type the api admits.
#[tokio::test]
async fn an_authorizer_type_is_refused_in_the_words_of_the_apis_own_protocol() {
    let emulator = emulator();

    for row in authorizer_rows() {
        let api_id = create_api(&emulator, row.case, row.protocol_type).await;
        // Everything beside the type is valid for an authorizer of EITHER type on an api of
        // either protocol, so the only thing a row varies is the type itself.
        let mut request = json!({
            "name": "wording-probe",
            "identitySource": ["$request.header.Authorization"],
            "authorizerUri": lambda_uri("wording-probe"),
            "authorizerPayloadFormatVersion": "2.0",
            "jwtConfiguration": {
                "issuer": "https://login.example.com",
                "audience": ["probe-audience"]
            }
        });
        if let Some(stated) = row.stated.clone() {
            request["authorizerType"] = stated;
        }
        let (status, body) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/authorizers"),
            Some(request),
        )
        .await;

        let Some(expected) = row.refusal.as_deref() else {
            assert_eq!(
                status, 201,
                "case {:?}: expected 201 from CreateAuthorizer, got {status} {body}",
                row.case
            );
            // Read the authorizer back through the single-resource reader: an accepted type
            // is stored, not merely answered.
            let authorizer_id = as_str(&body, "authorizerId");
            let (status, fetched) = call(
                &emulator,
                "GET",
                &format!("/v2/apis/{api_id}/authorizers/{authorizer_id}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: expected 200 from GetAuthorizer, got {status} {fetched}",
                row.case
            );
            assert_eq!(
                as_str(&fetched, "authorizerType"),
                row.stated.as_ref().and_then(Value::as_str).unwrap_or_default(),
                "case {:?}: expected the stored authorizer to carry the type the create \
                 named, got {fetched}",
                row.case
            );
            continue;
        };

        assert_eq!(
            status, 400,
            "case {:?}: expected 400 from CreateAuthorizer, got {status} {body}",
            row.case
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {:?}: expected the modelled BadRequestException, got {body}",
            row.case
        );
        assert_eq!(
            as_str(&body, "message"),
            expected,
            "case {:?}: expected {expected:?}, got {body}",
            row.case
        );
        // A refused create wrote nothing: the api holds no authorizer.
        let (status, listed) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/authorizers"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected 200 from GetAuthorizers, got {status} {listed}",
            row.case
        );
        assert_eq!(
            listed.get("items").and_then(Value::as_array).map(Vec::len),
            Some(0),
            "case {:?}: expected the refused api to hold no authorizer, got {listed}",
            row.case
        );
    }
}

/// RULE 1, the catalog behind it: which types each protocol admits is read off the modelled
/// enum, so the rows above cannot drift from the model — a WebSocket api admits `REQUEST`
/// alone and an HTTP api admits every type `AUTHORIZER_TYPE_VALUES` declares.
#[test]
fn the_types_a_protocol_admits_are_read_from_the_modelled_catalog() {
    let mut http: Vec<&str> = authorizer_types_admitted_by(HTTP_PROTOCOL_TYPE);
    http.sort_unstable();
    let mut declared: Vec<&str> = AUTHORIZER_TYPE_VALUES.to_vec();
    declared.sort_unstable();
    assert_eq!(
        http, declared,
        "case {:?}: expected every modelled authorizer type, got {http:?}",
        "the HTTP protocol's catalog"
    );
    assert_eq!(
        authorizer_types_admitted_by(WEBSOCKET_PROTOCOL_TYPE),
        vec!["REQUEST"],
        "case {:?}: expected the one type a WebSocket api runs",
        "the WEBSOCKET protocol's catalog"
    );
}

/// Create one `HTTP_PROXY` integration on `api_id` — the one integration type both protocols
/// support — and answer its `IntegrationId`.
async fn create_integration(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    api_id: &str,
    protocol_type: &str,
) -> String {
    let mut request = json!({
        "integrationType": "HTTP_PROXY",
        "integrationUri": "https://example.com/upstream",
        "integrationMethod": "GET"
    });
    if protocol_type == HTTP_PROTOCOL_TYPE {
        request["payloadFormatVersion"] = json!("1.0");
    }
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateIntegration, got {status} {created}"
    );
    as_str(&created, "integrationId")
}

/// RULE 2: a `ContentHandlingStrategy` on an HTTP api is refused — by the create that carries
/// it and by the patch that adds it — with the sentence that names the member and states that
/// the protocol does not support it, for every value the modelled enum declares.
#[tokio::test]
async fn a_content_handling_strategy_is_refused_as_unsupported_on_an_http_api() {
    let emulator = emulator();
    let expected = content_handling_unsupported(HTTP_PROTOCOL_TYPE);

    for strategy in CONTENT_HANDLING_STRATEGY_VALUES {
        let case = format!("CreateIntegration with contentHandlingStrategy {strategy:?}");
        let api_id = create_api(&emulator, &case, HTTP_PROTOCOL_TYPE).await;
        let (status, body) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({
                "integrationType": "HTTP_PROXY",
                "integrationUri": "https://example.com/upstream",
                "integrationMethod": "GET",
                "payloadFormatVersion": "1.0",
                "contentHandlingStrategy": strategy
            })),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateIntegration, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {case:?}: expected the modelled BadRequestException, got {body}"
        );
        assert_eq!(
            as_str(&body, "message"),
            expected,
            "case {case:?}: expected {expected:?}, got {body}"
        );

        // The same member on the PATCH of an integration the api does hold: one member, one
        // sentence, whichever operation carries it.
        let case = format!("UpdateIntegration with contentHandlingStrategy {strategy:?}");
        let integration_id =
            create_integration(&emulator, &case, &api_id, HTTP_PROTOCOL_TYPE).await;
        let (status, body) = call(
            &emulator,
            "PATCH",
            &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
            Some(json!({ "contentHandlingStrategy": strategy })),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from UpdateIntegration, got {status} {body}"
        );
        assert_eq!(
            as_str(&body, "message"),
            expected,
            "case {case:?}: expected {expected:?}, got {body}"
        );
    }
}

/// RULE 2, the other side of it: the api whose protocol DOES perform the conversion stores
/// every declared strategy and reports it back, so the sentence above is the refusal of a
/// protocol and not of the member.
#[tokio::test]
async fn a_websocket_api_stores_every_declared_content_handling_strategy() {
    let emulator = emulator();

    for strategy in CONTENT_HANDLING_STRATEGY_VALUES {
        let case = format!("a WebSocket integration with contentHandlingStrategy {strategy:?}");
        let api_id = create_api(&emulator, &case, WEBSOCKET_PROTOCOL_TYPE).await;
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(json!({
                "integrationType": "HTTP_PROXY",
                "integrationUri": "https://example.com/upstream",
                "integrationMethod": "GET",
                "contentHandlingStrategy": strategy
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateIntegration, got {status} {created}"
        );
        let integration_id = as_str(&created, "integrationId");
        let (status, fetched) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetIntegration, got {status} {fetched}"
        );
        assert_eq!(
            as_str(&fetched, "contentHandlingStrategy"),
            *strategy,
            "case {case:?}: expected the stored strategy to be the one the create named, \
             got {fetched}"
        );
    }
}
