// SPDX-License-Identifier: CC0-1.0

//! What a deployed method answers when its Lambda integration cannot reach the invoking
//! action, and what it answers when the integration request it carried is one Lambda refuses.
//!
//! The rules under test, each one level above any single configuration:
//!
//! > 1. The verb an `AWS`/`AWS_PROXY` integration DECLARES (`integrationHttpMethod`) is the
//! >    verb the call to the backend is made with, and AWS Lambda publishes its
//! >    function-invoking action at `POST` alone — "for Lambda integrations, you must set the
//! >    integration method to `POST`". An integration declaring any other verb therefore
//! >    reaches no action of that data plane: the stage answers `500` with
//! >    `{"message":"Internal server error"}` and the function is never invoked.
//! > 2. A refusal LAMBDA words about WHAT THE CALL CARRIED — the `400` of a payload it cannot
//! >    parse as JSON — is a CLIENT error about the request this method rendered, not a fault
//! >    of the api or of the backend: the caller is answered `400` with
//! >    `x-amzn-ErrorType: BadRequestException`, so an SDK does not retry a request that can
//! >    never succeed. A payload Lambda accepts is served from the function's own answer.
//!
//! Why they matter: an integration wired with the wrong backend verb would otherwise be served
//! as though the declaration said nothing, hiding a misconfiguration AWS fails loudly; and a
//! caller's malformed body reported as a server fault makes every client and SDK retry a
//! request whose outcome can never change.
//!
//! The rows differ along what the rule generalises over: the VERB the integration declares
//! (the one Lambda publishes the action at, and four that it does not), the integration TYPE
//! (the proxy type and the custom one, which differ in everything but this), and the FORM of
//! the payload a custom integration carries (a JSON object, a JSON array, a JSON string, a
//! bare word under a JSON content type, and plain text).
//!
//! The harness is [`crate::proxy_event_call_facts`]'s: API Gateway and Lambda over one engine,
//! so the function a row's integration names is the function this suite created.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, invoke, member, method_with_integration,
    resource, root_resource, ECHO_HANDLER, STAGE,
};

/// The function every integration of this suite names.
const FUNCTION: &str = "integration-verb-and-payload";

/// The handler behind it: a proxy row's method response is the envelope it returns, and a
/// custom row's is whatever the integration's own responses map — so one handler serves both.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    if isinstance(event, dict) and "requestContext" in event:
        return {
            "statusCode": 200,
            "headers": {"Content-Type": "application/json"},
            "body": json.dumps({"served": event.get("resource")}),
        }
    return {"served": "custom", "carried": json.dumps(event)}
"#;

/// The body API Gateway answers a method whose integration it could not perform with, and the
/// class that answer is reported under.
const INTERNAL_SERVER_ERROR: &str = "Internal server error";
const INTERNAL_SERVER_ERROR_CLASS: &str = "InternalServerErrorException";

/// The class a `400` of the request's own content is reported under, which is
/// `@httpError(400)` in the model (`smithy_query(query="shape", shape="BadRequestException")`).
const BAD_REQUEST_CLASS: &str = "BadRequestException";

/// How the invoking action opens its diagnostic about a payload it cannot read as JSON: the
/// request body is what could not be parsed. The sentence the caller is answered with is that
/// diagnostic, so the refusal names the body rather than the api.
const PARSE_FAULT_PREFIX: &str = "Could not parse request body into json";

/// One row of the verb table: the verb an integration declares and what the stage then
/// answers.
struct VerbRow {
    case: &'static str,
    /// The resource path part, which is also the `integrationHttpMethod` the row declares, in
    /// lower case.
    part: &'static str,
    verb: &'static str,
    status: u16,
}

const VERB_ROWS: &[VerbRow] = &[
    VerbRow {
        case: "the verb Lambda publishes its invoking action at",
        part: "post",
        verb: "POST",
        status: 200,
    },
    VerbRow {
        case: "a GET-declared integration, which reaches no action of that data plane",
        part: "get",
        verb: "GET",
        status: 500,
    },
    VerbRow {
        case: "a PUT-declared integration",
        part: "put",
        verb: "PUT",
        status: 500,
    },
    VerbRow {
        case: "a DELETE-declared integration",
        part: "delete",
        verb: "DELETE",
        status: 500,
    },
    VerbRow {
        case: "a HEAD-declared integration",
        part: "head",
        verb: "HEAD",
        status: 500,
    },
];

/// One row of the payload table: the body a CUSTOM integration carries to the function and
/// what the stage then answers.
struct PayloadRow {
    case: &'static str,
    content_type: &'static str,
    body: &'static str,
    status: u16,
    /// The `x-amzn-ErrorType` a refused row is reported under; `None` for a served one.
    class: Option<&'static str>,
}

const PAYLOAD_ROWS: &[PayloadRow] = &[
    PayloadRow {
        case: "a JSON object, which Lambda accepts as the event",
        content_type: "application/json",
        body: r#"{"id":"1"}"#,
        status: 200,
        class: None,
    },
    PayloadRow {
        case: "a JSON array, which is a document too",
        content_type: "application/json",
        body: r#"[1,2,3]"#,
        status: 200,
        class: None,
    },
    PayloadRow {
        case: "a quoted string, which is a JSON document",
        content_type: "application/json",
        body: r#""hello""#,
        status: 200,
        class: None,
    },
    PayloadRow {
        case: "a bare word under a JSON content type, which is no document at all",
        content_type: "application/json",
        body: "hello",
        status: 400,
        class: Some(BAD_REQUEST_CLASS),
    },
    PayloadRow {
        case: "plain text, which is no document either",
        content_type: "text/plain",
        body: "not json at all",
        status: 400,
        class: Some(BAD_REQUEST_CLASS),
    },
];

/// The whole wiring: the function, one `AWS_PROXY` method per verb row, one CUSTOM (`AWS`)
/// method the payload rows post to, and the deployment. Answers the api id.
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
            Some(json!({ "name": "lambda-integration-verb-and-payload" })),
            201,
        )
        .await,
        "id",
    );
    let root = root_resource(router, &api).await;
    for row in VERB_ROWS {
        let resource_id = resource(router, &api, &root, row.part).await;
        method_with_integration(
            router,
            &api,
            &resource_id,
            "GET",
            json!({ "authorizationType": "NONE" }),
            json!({
                "type": "AWS_PROXY",
                // `integrationHttpMethod` travels under its `jsonName`, which is what
                // `smithy_query(query="operation", operation="PutIntegration")` reports.
                "httpMethod": row.verb,
                "uri": invocation_uri(&function),
            }),
        )
        .await;
    }

    // The CUSTOM (non-proxy) integration the payload rows reach: the method request's own body
    // is the integration request, since no template maps it and the default
    // `passthroughBehavior` lets an unmapped body through.
    let custom = resource(router, &api, &root, "custom").await;
    method_with_integration(
        router,
        &api,
        &custom,
        "POST",
        json!({ "authorizationType": "NONE" }),
        json!({
            "type": "AWS",
            "httpMethod": "POST",
            "uri": invocation_uri(&function),
        }),
    )
    .await;
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("/restapis/{api}/resources/{custom}/methods/POST/responses/200"),
        Some(json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!("/restapis/{api}/resources/{custom}/methods/POST/integration/responses/200"),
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
async fn a_lambda_integration_is_performed_only_through_the_verb_that_action_is_published_at() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;

    for row in VERB_ROWS {
        let case = row.case;
        let answered = invoke(
            &router,
            &api,
            "GET",
            &format!("/{}", row.part),
            &[],
            Bytes::new(),
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?} (integrationHttpMethod {}): expected HTTP {}, got {} with {:?}",
            row.verb,
            row.status,
            answered.status,
            answered.text()
        );
        if row.status == 200 {
            assert_eq!(
                answered.json(),
                json!({ "served": format!("/{}", row.part) }),
                "case {case:?}: expected the function's own answer, got {:?}",
                answered.text()
            );
        } else {
            // The refusal is the api's own `API_CONFIGURATION_ERROR` gateway response: the
            // sentence API Gateway answers an integration it could not perform with, under the
            // class the endpoint reports a server-side fault in.
            assert_eq!(
                answered.json(),
                json!({ "message": INTERNAL_SERVER_ERROR }),
                "case {case:?}: expected the configuration error's own body, got {:?}",
                answered.text()
            );
            assert_eq!(
                answered.header("x-amzn-errortype").as_deref(),
                Some(INTERNAL_SERVER_ERROR_CLASS),
                "case {case:?}: expected the class {INTERNAL_SERVER_ERROR_CLASS}, got {:?}",
                answered.header("x-amzn-errortype")
            );
        }
    }
}

#[tokio::test]
async fn a_payload_lambda_refuses_is_reported_to_the_caller_as_its_own_request() {
    let router = crate::proxy_event_call_facts::emulator();
    let api = wired(&router).await;

    for row in PAYLOAD_ROWS {
        let case = row.case;
        let answered = invoke(
            &router,
            &api,
            "POST",
            "/custom",
            &[("content-type", row.content_type)],
            Bytes::from_static(row.body.as_bytes()),
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?} ({} {:?}): expected HTTP {}, got {} with {:?}",
            row.content_type,
            row.body,
            row.status,
            answered.status,
            answered.text()
        );
        match row.class {
            Some(class) => {
                assert_eq!(
                    answered.header("x-amzn-errortype").as_deref(),
                    Some(class),
                    "case {case:?}: expected the class {class}, got {:?} with {:?}",
                    answered.header("x-amzn-errortype"),
                    answered.text()
                );
                // The sentence is the one the BACKEND worded about the caller's body — the
                // invoking action's own parse diagnostic, which names which byte of the
                // payload it could not read — rather than the server-fault sentence. Read as
                // TEXT rather than parsed: the serializer API Gateway writes its own error
                // bodies with escapes a single quote in a sentence as backslash + apostrophe,
                // which is no JSON escape, and the diagnostic names the offending token in
                // single quotes (`crate::relayed_refusal_sentence_quoting` pins that quoting
                // byte for byte).
                let body = answered.text();
                let opening = format!("{{\"message\": \"{PARSE_FAULT_PREFIX}");
                assert!(
                    body.starts_with(&opening),
                    "case {case:?}: expected the backend's own diagnostic, which opens with \
                     {opening:?}, got {body:?}"
                );
                assert!(
                    !body.contains(INTERNAL_SERVER_ERROR),
                    "case {case:?}: expected a client-error sentence, got the server-fault one"
                );
            }
            None => {
                let served = answered.json();
                assert_eq!(
                    served.get("served").and_then(Value::as_str),
                    Some("custom"),
                    "case {case:?}: expected the function's own answer, got {:?}",
                    answered.text()
                );
                // The event the function was handed is the payload the caller sent, which is
                // what makes the served rows the same request path as the refused ones.
                assert!(
                    served.get("carried").and_then(Value::as_str).is_some(),
                    "case {case:?}: expected the event the function was handed, got {:?}",
                    answered.text()
                );
            }
        }
    }
}
