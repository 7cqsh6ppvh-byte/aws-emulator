// SPDX-License-Identifier: CC0-1.0

//! What a `REQUEST` authorizer is handed, and what the integration behind it is then told
//! about the authorizer's own invocation.
//!
//! The rules under test, each one level above any single request:
//!
//! > 1. A `REQUEST` authorizer's event describes the method request in MAPS: `resource` is the
//! >    resource path of the method the call addresses, `pathParameters` the parameters that
//! >    path bound, `queryStringParameters` the query string sent and `stageVariables` the
//! >    stage's own values — each an OBJECT, empty where the request binds no entry for it, so
//! >    an authorizer that authorizes per path parameter has a map to look a name up in
//! >    whatever the request matched. A SIMULATED invocation (`TestInvokeAuthorizer`) addresses
//! >    no resource of the api, so its `resource` is the api's root path and it binds no path
//! >    parameter at all.
//! > 2. API Gateway adds its OWN measurement of the authorizer's invocation to the context the
//! >    integration is handed: `requestContext.authorizer.integrationLatency`, the invocation's
//! >    latency in milliseconds, as a NUMBER — beside the authorizer's own published keys,
//! >    which are text.
//!
//! Why they matter: the common multi-tenant pattern authorizes per path parameter, and an
//! authorizer handed `null` instead of a map (or the concrete path instead of the template) has
//! nothing to authorize on; and a handler or an access-log format reading
//! `$context.authorizer.integrationLatency` reads nothing at all when the gateway publishes
//! none.
//!
//! Both halves are asserted where a client can see them: the authorizer publishes what it SAW
//! through the `context` map it returns, and the integration behind it echoes the whole
//! `requestContext` back as the method response — so a value that did not reach the function
//! cannot pass. The simulated half is read off `TestInvokeAuthorizer`'s own answer, whose
//! `principalId` the probe authorizer names after the event it was handed.
//!
//! The rows differ along what the rule generalises over: a path that BINDS a parameter against
//! one that binds none, and a request carrying a query string against one carrying none.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_event_call_facts::{
    apigw, created_function, grant, invocation_uri, invoke, member, method_with_integration,
    resource, root_resource, ECHO_HANDLER, STAGE, STAGE_VARIABLE, STAGE_VARIABLE_VALUE,
};

/// The function the methods of this suite are integrated with, and the one the authorizers
/// name. The two authorizer handlers live in the same package: what differs is the attribute
/// each function names.
const ECHO_FUNCTION: &str = "authorizer-event-echo";
const AUTHORIZER_FUNCTION: &str = "authorizer-event-decider";
const PROBE_FUNCTION: &str = "authorizer-event-probe";
const AUTHORIZER_HANDLER: &str = "lambda_function.decide";
const PROBE_HANDLER: &str = "lambda_function.probe";

/// The header the authorizers declare as their `identitySource`, and the token a row presents
/// in it. Each row presents its own, so no row is decided by the result another row left on
/// the stage.
const IDENTITY_HEADER: &str = "Authorization";

/// The authorizer's own published key, which is text — the half the gateway does not add.
const PUBLISHED_TIER: &str = "gold";

/// The handler the echoing integration runs: the whole `requestContext` it was handed.
const ECHO_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"Content-Type": "application/json"},
        "body": json.dumps(event.get("requestContext") or {}),
    }
"#;

/// The two authorizer handlers.
///
/// `decide` publishes what the event it was handed said about the method request, through the
/// `context` map — whose values can only be scalars ("you cannot set a JSON object or array as
/// a valid value of any key in the `context` map"), so each map it saw travels as the JSON text
/// of that map. `probe` names the same facts in its `principalId`, which is the member
/// `TestInvokeAuthorizer` reports back to its caller.
const AUTHORIZER_SOURCE: &str = r#"
import json


def _policy(event, effect):
    return {
        "Version": "2012-10-17",
        "Statement": [
            {
                "Action": "execute-api:Invoke",
                "Effect": effect,
                "Resource": event["methodArn"],
            }
        ],
    }


def _seen(event):
    return {
        "resource": event.get("resource"),
        "pathParameters": event.get("pathParameters"),
        "queryStringParameters": event.get("queryStringParameters"),
        "stageVariables": event.get("stageVariables"),
    }


def decide(event, context):
    seen = _seen(event)
    return {
        "principalId": "user-1",
        "policyDocument": _policy(event, "Allow"),
        "context": {
            "tier": "gold",
            "seenType": str(event.get("type")),
            "seenResource": json.dumps(seen["resource"]),
            "seenPathParameters": json.dumps(seen["pathParameters"]),
            "seenQueryStringParameters": json.dumps(seen["queryStringParameters"]),
            "seenStageVariables": json.dumps(seen["stageVariables"]),
        },
    }


def probe(event, context):
    return {
        "principalId": json.dumps(_seen(event)),
        "policyDocument": _policy(event, "Allow"),
    }
"#;

/// One row: the request the client makes, and what the authorizer must then have been handed.
struct Row {
    case: &'static str,
    /// The path within the stage, query string included.
    path: &'static str,
    /// The token the row presents as the authorizer's identity source.
    token: &'static str,
    /// The `resource` the authorizer's event must report.
    resource: &'static str,
    /// The `pathParameters` map it must report.
    path_parameters: Value,
    /// The `queryStringParameters` map it must report.
    query: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a path that binds a parameter, with a query string",
            path: "/orders/42?q=1",
            token: "token-orders",
            resource: "/orders/{id}",
            path_parameters: json!({ "id": "42" }),
            query: json!({ "q": "1" }),
        },
        Row {
            case: "a literal path, which binds no parameter and carries no query string",
            path: "/gated",
            token: "token-gated",
            resource: "/gated",
            path_parameters: json!({}),
            query: json!({}),
        },
    ]
}

/// The whole wiring: the two functions, the api with one authorizer over two methods, and the
/// deployment. Answers the api id and the ids of the two authorizers.
async fn wired(router: &MultiServiceRouter) -> (String, String) {
    let echo = created_function(router, ECHO_FUNCTION, ECHO_HANDLER, ECHO_SOURCE).await;
    let decider =
        created_function(router, AUTHORIZER_FUNCTION, AUTHORIZER_HANDLER, AUTHORIZER_SOURCE)
            .await;
    let probe_arn = created_function(router, PROBE_FUNCTION, PROBE_HANDLER, AUTHORIZER_SOURCE)
        .await;
    // Each grant names no `SourceArn`, so it admits the invocation from every method and every
    // authorizer of every api: WHICH resource may invoke a function is not what this suite is
    // about.
    for function in [ECHO_FUNCTION, AUTHORIZER_FUNCTION, PROBE_FUNCTION] {
        grant(router, function, function, "apigateway-invoke", &[]).await;
    }

    let api = member(
        "CreateRestApi",
        &apigw(
            router,
            "CreateRestApi",
            "POST",
            "/restapis",
            Some(json!({ "name": "request-authorizer-event" })),
            201,
        )
        .await,
        "id",
    );
    let authorizer = member(
        "CreateAuthorizer",
        &apigw(
            router,
            "CreateAuthorizer",
            "POST",
            &format!("/restapis/{api}/authorizers"),
            Some(json!({
                "name": "request-authorizer",
                "type": "REQUEST",
                "authorizerUri": invocation_uri(&decider),
                "identitySource": format!("method.request.header.{IDENTITY_HEADER}"),
                // No result is HELD: every row's request invokes the authorizer, so each row
                // reads the event ITS request produced.
                "authorizerResultTtlInSeconds": 0,
            })),
            201,
        )
        .await,
        "id",
    );
    let probe = member(
        "CreateAuthorizer",
        &apigw(
            router,
            "CreateAuthorizer(probe)",
            "POST",
            &format!("/restapis/{api}/authorizers"),
            Some(json!({
                "name": "probe-authorizer",
                "type": "REQUEST",
                "authorizerUri": invocation_uri(&probe_arn),
                "identitySource": format!("method.request.header.{IDENTITY_HEADER}"),
                "authorizerResultTtlInSeconds": 0,
            })),
            201,
        )
        .await,
        "id",
    );

    let root = root_resource(router, &api).await;
    let orders = resource(router, &api, &root, "orders").await;
    let one_order = resource(router, &api, &orders, "{id}").await;
    let gated = resource(router, &api, &root, "gated").await;
    let integration = json!({
        "type": "AWS_PROXY",
        // `integrationHttpMethod` travels under its `jsonName`, which is what
        // `smithy_query(query="operation", operation="PutIntegration")` reports.
        "httpMethod": "POST",
        "uri": invocation_uri(&echo),
    });
    for resource_id in [&one_order, &gated] {
        method_with_integration(
            router,
            &api,
            resource_id,
            "GET",
            json!({ "authorizationType": "CUSTOM", "authorizerId": authorizer }),
            integration.clone(),
        )
        .await;
    }
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({
            "stageName": STAGE,
            "variables": { STAGE_VARIABLE: STAGE_VARIABLE_VALUE },
        })),
        201,
    )
    .await;
    (api, probe)
}

/// The JSON text an authorizer published under `name`, parsed back into the value it names.
fn published(case: &str, authorizer: &Value, name: &str) -> Value {
    let text = authorizer
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no {name:?} in {authorizer}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: {name} {text:?} is no JSON ({error})"))
}

#[tokio::test]
async fn a_request_authorizer_is_handed_the_method_request_as_maps() {
    let router = crate::proxy_event_call_facts::emulator();
    let (api, _probe) = wired(&router).await;

    for row in rows() {
        let case = row.case;
        let answered = invoke(
            &router,
            &api,
            "GET",
            row.path,
            &[(IDENTITY_HEADER, row.token)],
            Bytes::new(),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?} (GET {}): expected HTTP 200, got {} with {:?}",
            row.path,
            answered.status,
            answered.text()
        );
        let reported = answered.json();
        let authorizer = reported.get("authorizer").cloned().unwrap_or(Value::Null);
        assert_eq!(
            published(case, &authorizer, "seenResource"),
            json!(row.resource),
            "case {case:?}: expected the authorizer's event to report the resource {:?}, got \
             {authorizer}",
            row.resource
        );
        assert_eq!(
            published(case, &authorizer, "seenPathParameters"),
            row.path_parameters,
            "case {case:?}: expected the authorizer's event to report the path parameters {}, \
             got {authorizer}",
            row.path_parameters
        );
        assert_eq!(
            published(case, &authorizer, "seenQueryStringParameters"),
            row.query,
            "case {case:?}: expected the authorizer's event to report the query {}, got \
             {authorizer}",
            row.query
        );
        assert_eq!(
            published(case, &authorizer, "seenStageVariables"),
            json!({ STAGE_VARIABLE: STAGE_VARIABLE_VALUE }),
            "case {case:?}: expected the authorizer's event to report the stage's variables, \
             got {authorizer}"
        );
        assert_eq!(
            authorizer.get("seenType").and_then(Value::as_str),
            Some("REQUEST"),
            "case {case:?}: expected the authorizer's own type on the event, got {authorizer}"
        );

        // The gateway's OWN measurement of the invocation it made, beside the authorizer's
        // published keys: a number of milliseconds, never a quoted one.
        let latency = authorizer
            .get("integrationLatency")
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            latency.as_i64().is_some_and(|millis| millis >= 0),
            "case {case:?}: expected requestContext.authorizer.integrationLatency as a \
             non-negative number, got {latency:?} in {authorizer}"
        );
        assert_eq!(
            authorizer.get("tier").and_then(Value::as_str),
            Some(PUBLISHED_TIER),
            "case {case:?}: expected the authorizer's own published key beside it, got \
             {authorizer}"
        );
        assert_eq!(
            authorizer.get("principalId").and_then(Value::as_str),
            Some("user-1"),
            "case {case:?}: expected the principal the authorizer named, got {authorizer}"
        );
    }
}

#[tokio::test]
async fn a_simulated_request_authorizer_addresses_no_resource_of_the_api() {
    let router = crate::proxy_event_call_facts::emulator();
    let (api, probe) = wired(&router).await;

    // `TestInvokeAuthorizer` simulates a request that reached no stage and no resource of the
    // api, so the event its authorizer is handed names the api's ROOT path and binds no path
    // parameter — whatever path the caller simulated. Every other map it carries is the one
    // the caller supplied.
    let simulated = apigw(
        &router,
        "TestInvokeAuthorizer",
        "POST",
        &format!("/restapis/{api}/authorizers/{probe}"),
        Some(json!({
            "headers": { IDENTITY_HEADER: "token-simulated" },
            "pathWithQueryString": "/orders/42?q=1",
            "stageVariables": { STAGE_VARIABLE: STAGE_VARIABLE_VALUE },
        })),
        200,
    )
    .await;
    let case = "a simulated invocation of a REQUEST authorizer";
    let seen = published(case, &simulated, "principalId");
    assert_eq!(
        seen.get("resource").cloned().unwrap_or(Value::Null),
        json!("/"),
        "case {case:?}: expected the api's root path as the event's resource, got {seen}"
    );
    assert_eq!(
        seen.get("pathParameters").cloned().unwrap_or(Value::Null),
        json!({}),
        "case {case:?}: expected no path parameter bound, as an empty map, got {seen}"
    );
    assert_eq!(
        seen.get("queryStringParameters").cloned().unwrap_or(Value::Null),
        json!({ "q": "1" }),
        "case {case:?}: expected the query the simulation supplied, got {seen}"
    );
    assert_eq!(
        seen.get("stageVariables").cloned().unwrap_or(Value::Null),
        json!({ STAGE_VARIABLE: STAGE_VARIABLE_VALUE }),
        "case {case:?}: expected the stage variables the simulation supplied, got {seen}"
    );
}
