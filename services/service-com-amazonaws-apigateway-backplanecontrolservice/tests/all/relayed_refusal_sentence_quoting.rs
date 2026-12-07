// SPDX-License-Identifier: CC0-1.0

//! How the `execute-api` endpoint QUOTES a refusal's sentence into the body it answers, driven
//! over the one refusal whose sentence a caller's own bytes decide: the diagnostic the backend
//! of a CUSTOM (non-proxy) Lambda integration words about a payload it cannot read as JSON.
//!
//! The rule under test, one level above any one body:
//!
//! > The endpoint writes a refusal's sentence into the response body as its QUOTED VALUE, and
//! > the quoting is JavaScript's rather than JSON's alone: "escapes the characters in a string
//! > using JavaScript string rules … this function will turn any regular single quotes (`'`)
//! > into escaped ones (`\'`)", of which AWS states that "escaped single quotes are not valid
//! > in JSON". So a sentence carrying single quotes reaches the caller with every one of them
//! > written BACKSLASH + apostrophe, and a sentence carrying none reaches it unchanged. The
//! > sentence itself is the backend's: a refusal Lambda words about WHAT THE CALL CARRIED is
//! > answered `400` with `x-amzn-ErrorType: BadRequestException`, carrying the invoking
//! > action's own diagnostic — which names the first unparseable token of the body and the
//! > position it stands at.
//!
//! Why it matters: a client, an SDK or a gateway test that matches on the refusal of a
//! malformed body matches on those BYTES. A body quoted as JSON alone answers a different
//! string than the endpoint sends, so the same malformed request is diagnosed one way against
//! AWS and another against this emulator.
//!
//! The rows differ along what the rule generalises over: the FORM of the offending token (a
//! word, a word carrying digits, one carrying an underscore, one carrying `$`, an upper-case
//! one), the content type the body is sent under, WHERE in the body the fault stands (its
//! first line and a later one, at a later column), and whether the sentence carries a single
//! quote at all — a body made of whitespace is refused with a sentence that carries none, and
//! a body that IS JSON is served by the function, which is what makes the rows above about the
//! quoting rather than about a blanket refusal.
//!
//! Two services have to agree for the rule to hold — API Gateway renders the refusal, Lambda
//! words the diagnostic it carries — so both are mounted on this suite's own engine, over
//! [`crate::proxy_event_call_facts`]'s harness.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, invoke, member, method_with_integration,
    resource, root_resource, ECHO_HANDLER, STAGE,
};

/// The function the CUSTOM integration of this suite names.
const FUNCTION: &str = "relayed-refusal-sentence";

/// The handler behind it: a custom integration's method response is whatever the integration
/// maps, so an answer at all says the payload reached the function.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {"carried": json.dumps(event)}
"#;

/// The class a `400` of the request's own content is reported under, which is
/// `@httpError(400)` in the model (`smithy_query(query="shape", shape="BadRequestException")`).
const BAD_REQUEST_CLASS: &str = "BadRequestException";

/// One row: the body the client posts to the custom integration, the content type it sends it
/// under, and the sentence the endpoint then quotes into the body it answers.
struct Row {
    case: &'static str,
    content_type: &'static str,
    body: &'static str,
    /// The offending token the diagnostic names and the line and column it begins at, for a
    /// body no JSON value can be read out of; `None` for a body refused with a sentence that
    /// names no token.
    token: Option<(&'static str, usize, usize)>,
}

/// The rows refused with the token-naming diagnostic, plus the one refused without a token.
const REFUSED_ROWS: &[Row] = &[
    Row {
        case: "plain text, whose first word is the offending token",
        content_type: "text/plain",
        body: "pallet count is nine",
        token: Some(("pallet", 1, 1)),
    },
    Row {
        case: "a bare word under a JSON content type",
        content_type: "application/json",
        body: "nope",
        token: Some(("nope", 1, 1)),
    },
    Row {
        case: "a token carrying digits",
        content_type: "text/plain",
        body: "shelf7 is full",
        token: Some(("shelf7", 1, 1)),
    },
    Row {
        case: "a token carrying an underscore",
        content_type: "text/plain",
        body: "order_total",
        token: Some(("order_total", 1, 1)),
    },
    Row {
        case: "a token carrying a dollar sign, which may begin an unquoted word",
        content_type: "text/plain",
        body: "$ref",
        token: Some(("$ref", 1, 1)),
    },
    Row {
        case: "an upper-case token",
        content_type: "text/plain",
        body: "NULL",
        token: Some(("NULL", 1, 1)),
    },
    Row {
        case: "a token on a later line, at a later column",
        content_type: "text/plain",
        body: "\n   undefined",
        token: Some(("undefined", 2, 4)),
    },
    Row {
        case: "a body made of whitespace, refused with a sentence carrying no single quote",
        content_type: "text/plain",
        body: "   ",
        token: None,
    },
];

/// The two prefixes the invoking action frames its diagnostic in: the request body, and the
/// payload inside it.
const RELAYED_PREFIX: &str =
    "Could not parse request body into json: Could not parse payload into json: ";

/// What a body holding nothing but whitespace is refused with — a sentence with no variable
/// part and no single quote in it.
const NO_CONTENT: &str = "No payload content found";

/// The body the endpoint answers for a row, byte for byte: the member, the space the service
/// writes after the separator, and the relayed sentence as the endpoint QUOTES it — every
/// single quote of it written backslash + apostrophe, and the newline before the location
/// clause written as the JSON escape it is.
///
/// Spelled out rather than built by re-quoting the sentence here, so the bytes under test are
/// compared against the text AWS answers rather than against this emulator's own rendering of
/// it.
fn expected_body(row: &Row) -> String {
    let Some((token, line, column)) = row.token else {
        return format!("{{\"message\": \"{RELAYED_PREFIX}{NO_CONTENT}\"}}");
    };
    format!(
        "{{\"message\": \"{RELAYED_PREFIX}Unrecognized token \\'{token}\\': was expecting (JSON \
         String, Number, Array, Object or token \\'null\\', \\'true\\' or \\'false\\')\\n at \
         [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: \
         {line}, column: {column}]\"}}"
    )
}

/// The whole wiring: the function, one CUSTOM (`AWS`) `POST` method the rows post to, and the
/// deployment. Answers the api id and the resource path the rows address.
async fn wired(router: &MultiServiceRouter) -> String {
    let function = created_function(router, FUNCTION, ECHO_HANDLER, HANDLER_SOURCE).await;
    // The grant names no `SourceArn`, so every method of the api may invoke the function:
    // WHICH method may is not what these rows vary.
    grant(router, "every method", FUNCTION, "apigateway-invoke", &[]).await;
    let api = member(
        "CreateRestApi",
        &apigw(
            router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "relayed-refusal-sentence-quoting" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(router, &api).await;
    let notes = resource(router, &api, &root, "notes").await;
    // No `requestTemplates` at all, so the integration request is the method request's own
    // body under the default `passthroughBehavior`: what the function is handed is the bytes
    // the client sent, which is what makes the diagnostic about the caller's body.
    method_with_integration(
        router,
        &api,
        &notes,
        "POST",
        json!({ "authorizationType": "NONE" }),
        json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation", operation="PutIntegration")` reports.
            "httpMethod": "POST",
            "uri": invocation_uri(&function),
        }),
    )
    .await;
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("/restapis/{api}/resources/{notes}/methods/POST/responses/200"),
        Some(json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!("/restapis/{api}/resources/{notes}/methods/POST/integration/responses/200"),
        Some(json!({ "statusCode": "200" })),
        201,
    )
    .await;
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    api
}

#[tokio::test]
async fn a_relayed_refusal_sentence_is_quoted_the_way_the_endpoint_quotes_one() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;

    for row in REFUSED_ROWS {
        let case = row.case;
        let answered = invoke(
            &router,
            &api,
            "POST",
            "/notes",
            &[("content-type", row.content_type)],
            Bytes::from_static(row.body.as_bytes()),
        )
        .await;
        assert_eq!(
            answered.status,
            400,
            "case {case:?} ({} {:?}): expected HTTP 400, got {} with {:?}",
            row.content_type,
            row.body,
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.header("x-amzn-errortype").as_deref(),
            Some(BAD_REQUEST_CLASS),
            "case {case:?}: expected the class {BAD_REQUEST_CLASS}, got {:?} with {:?}",
            answered.header("x-amzn-errortype"),
            answered.text()
        );
        let expected = expected_body(row);
        assert_eq!(
            answered.text(),
            expected,
            "case {case:?}: expected the quoted sentence {expected:?}, got {:?}",
            answered.text()
        );
    }
}

/// RULE (the other half): the quoting is of the SENTENCE and not of every body — a payload the
/// backend reads is served from the function's own answer, so nothing of a served call carries
/// an escaped quote.
#[tokio::test]
async fn a_payload_the_backend_reads_is_served_rather_than_quoted() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;

    // The rows span the JSON documents a payload may be: an object, an array and a string.
    for (case, body) in [
        ("an object", r#"{"text":"ok"}"#),
        ("an array", "[1,2,3]"),
        ("a quoted string", r#""ok""#),
    ] {
        let answered = invoke(
            &router,
            &api,
            "POST",
            "/notes",
            &[("content-type", "application/json")],
            Bytes::from(body.to_string()),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected the function's own answer, got {} with {:?}",
            answered.status,
            answered.text()
        );
        assert!(
            answered
                .json()
                .get("carried")
                .and_then(Value::as_str)
                .is_some(),
            "case {case:?}: expected the event the function was handed, got {:?}",
            answered.text()
        );
    }
}
