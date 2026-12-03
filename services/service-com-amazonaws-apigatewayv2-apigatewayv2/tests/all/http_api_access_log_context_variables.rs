// SPDX-License-Identifier: CC0-1.0

//! WHAT a deployed HTTP api stage's access-log record SAYS about the call it is about: the
//! `$context` variables the record's format names, resolved against that one call.
//!
//! The rule under test, one level above the recorded cases:
//!
//! > A record's `$context` variable resolves to the value THIS call produced for it, and only
//! > a variable the call has no value for renders as the unresolved placeholder. So
//! > `$context.protocol` is the protocol the request arrived over; `$context.dataProcessed` is
//! > the byte count of the data the stage moved for the call; `$context.integrationStatus`,
//! > `$context.integrationLatency` and `$context.integration.requestId` are the status, the
//! > duration and the id of the CALL the route's integration made — for a Lambda proxy
//! > integration the status Lambda answered the invocation with, whatever status the
//! > function's own payload then asks the client to be told, and the request id Lambda named
//! > that invocation by — and are unresolved only for a request no backend answered at all;
//! > `$context.authorizer.<key>` is the value the request's own authorizer returned under that
//! > key, beside the `principalId` it identified; and `$context.requestId` is the id the
//! > response reported, in the shape an HTTP api names a request: fifteen characters of the
//! > URL-safe base64 alphabet and the single padding character.
//!
//! Only a cross-service suite can pin this: the api, the stage and its logging configuration
//! are this service's, the route's answer and the authorizer's decision belong to functions
//! AWS Lambda holds and runs, and the group the records land in is CloudWatch Logs' — all
//! three on ONE engine, as `core/router/src/lib.rs` mounts them. Every assertion reads the
//! record back through CloudWatch Logs' own `FilterLogEvents`.
//!
//! The rows differ along what the rule generalises over: the status the route's function
//! answered WITH (which the integration's own status does not follow), the KIND of authorizer
//! that published the context (a simple response and a policy document), the TYPES of the
//! values it published (text and a number), and a request refused ahead of the integration, so
//! the call has no integration status at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_access_logging::{create_log_group, emulator, log_group_arn};
use crate::http_api_backend_dispatch::{
    control, given_function, lambda_integration, INTEGRATION_FAULT,
};
use crate::websocket_handshake_data_plane::send;

/// The Region the harness signs in and every ARN below names.
const REGION: &str = "us-east-1";

/// The destination every row points its stage at.
const GROUP: &str = "/apigwv2/context";

/// The route every row is served by, and the path within the `$default` stage that reaches it.
const ROUTE_KEY: &str = "GET /echo";
const ROUTE_PATH: &str = "/echo";

/// The header API Gateway reports the id of the request it processed in, which the record's
/// `$context.requestId` has to equal.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The format every row renders its records by: one member per `$context` variable under test,
/// so one record answers for all of them.
const FORMAT: &str = concat!(
    r#"{"rid":"$context.requestId","protocol":"$context.protocol","#,
    r#""integrationStatus":"$context.integrationStatus","#,
    r#""integrationLatency":"$context.integrationLatency","#,
    r#""integrationRequestId":"$context.integration.requestId","#,
    r#""dataProcessed":"$context.dataProcessed","status":"$context.status","#,
    r#""tenant":"$context.authorizer.tenant","n":"$context.authorizer.n","#,
    r#""principal":"$context.authorizer.principalId"}"#
);

/// The value a record carries for a variable the call produced none for.
const UNRESOLVED: &str = "-";

/// The identity source the authorizer in front of the route decides on, and the token a
/// request presents in it to be admitted.
const IDENTITY_SOURCE: &str = "$request.header.authorization";
const ADMITTED_TOKEN: &str = "let-me-in";

/// A handler that answers the structured response the `2.0` payload format defines, with
/// `statusCode` the status named in it — so the status the CLIENT is told is the function's
/// own, and the status of the INVOCATION is Lambda's.
const SERVING_HANDLER: &str = "import json\n\
                               \n\
                               \n\
                               def lambda_handler(event, context):\n\
                               \x20   return {\n\
                               \x20       'statusCode': 200,\n\
                               \x20       'body': json.dumps({'seen': event.get('rawPath')}),\n\
                               \x20   }\n";
const REFUSING_HANDLER: &str = "import json\n\
                                \n\
                                \n\
                                def lambda_handler(event, context):\n\
                                \x20   return {\n\
                                \x20       'statusCode': 403,\n\
                                \x20       'body': json.dumps({'message': 'Forbidden'}),\n\
                                \x20   }\n";

/// A simple-response authorizer, which publishes a context map and no principal: one value is
/// TEXT and one is a NUMBER, so the record answers for both.
const SIMPLE_GATE: &str = "def lambda_handler(event, context):\n    \
     allowed = event['headers'].get('authorization') == 'let-me-in'\n    \
     return {'isAuthorized': allowed, 'context': {'tenant': 't1', 'n': 7}}\n";

/// A policy-document authorizer, which publishes a principal beside its context map.
const POLICY_GATE: &str = "def lambda_handler(event, context):\n    \
     effect = 'Allow' if event['headers'].get('authorization') == 'let-me-in' else 'Deny'\n    \
     arn = event.get('methodArn') or event.get('routeArn')\n    \
     return {'principalId': 'user-7', 'policyDocument': {'Version': '2012-10-17',\n    \
     'Statement': [{'Action': 'execute-api:Invoke', 'Effect': effect,\n    \
     'Resource': arn}]}, 'context': {'tenant': 't2', 'n': 11}}\n";

/// How long a row waits for the route's function to have STARTED — a function's first
/// invocation starts its runtime, and on a loaded host that start can overrun the deadline the
/// gateway gives it, a transient `500` the next request does not get. The wait is for the
/// ANSWER the row is about, and nothing here asserts on the clock.
const START_WAIT: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// One row: the api it drives and what the record it leaves has to say.
struct Row {
    case: &'static str,
    /// The authorizer's handler, the payload format it reads a decision under and whether it
    /// returns a simple response.
    gate: &'static str,
    payload_format: &'static str,
    simple_responses: bool,
    /// The integration's handler.
    handler: &'static str,
    /// The token the request presents, or `None` for a request presenting no identity source
    /// at all — which the gateway refuses without calling the authorizer or the integration.
    token: Option<&'static str>,
    /// The status the stage answers the request with.
    status: u16,
    /// What the record's `$context.integrationStatus` has to be.
    integration_status: &'static str,
    /// What the record's authorizer-published members have to be.
    tenant: &'static str,
    n: &'static str,
    principal: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a simple-response authorizer, and a function that served the call",
            gate: SIMPLE_GATE,
            payload_format: "2.0",
            simple_responses: true,
            handler: SERVING_HANDLER,
            token: Some(ADMITTED_TOKEN),
            status: 200,
            // Lambda ANSWERED the invocation, which is what the integration's status is about.
            integration_status: "200",
            tenant: "t1",
            n: "7",
            principal: UNRESOLVED,
        },
        Row {
            case: "a function whose own answer refuses the caller",
            gate: SIMPLE_GATE,
            payload_format: "2.0",
            simple_responses: true,
            handler: REFUSING_HANDLER,
            token: Some(ADMITTED_TOKEN),
            // The status the FUNCTION asked the gateway to answer with …
            status: 403,
            // … while the invocation the gateway made was answered by Lambda.
            integration_status: "200",
            tenant: "t1",
            n: "7",
            principal: UNRESOLVED,
        },
        Row {
            case: "a policy-document authorizer, which names a principal too",
            gate: POLICY_GATE,
            payload_format: "1.0",
            simple_responses: false,
            handler: SERVING_HANDLER,
            token: Some(ADMITTED_TOKEN),
            status: 200,
            integration_status: "200",
            tenant: "t2",
            n: "11",
            principal: "user-7",
        },
        Row {
            case: "a request presenting no identity source, refused ahead of the integration",
            gate: SIMPLE_GATE,
            payload_format: "2.0",
            simple_responses: true,
            handler: SERVING_HANDLER,
            token: None,
            status: 401,
            // No backend answered this request at all, so there is no integration status.
            integration_status: UNRESOLVED,
            tenant: UNRESOLVED,
            n: UNRESOLVED,
            principal: UNRESOLVED,
        },
    ]
}

/// Everything one row drives: the two functions, the api, the gated route and the stage that
/// logs. Answers the host of the api's own endpoint.
async fn given_logged_api(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
) -> String {
    let case = row.case;
    let backend = given_function(router, engine, case, "context-backend", row.handler).await;
    let gate = given_function(router, engine, case, "context-gate", row.gate).await;
    let (status, api) = control(
        router,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "access-log-context", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = api
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let host = api
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_once("://")
        .map(|(_scheme, rest)| rest.to_string())
        .unwrap_or_default();
    let (status, integration) = control(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(lambda_integration(&backend, "2.0")),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration answered {status} {integration}"
    );
    let integration_id = integration
        .get("integrationId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (status, authorizer) = control(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/authorizers"),
        Some(json!({
            "name": "context-authorizer",
            "authorizerType": "REQUEST",
            "authorizerUri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{gate}/invocations"
            ),
            "authorizerPayloadFormatVersion": row.payload_format,
            "enableSimpleResponses": row.simple_responses,
            // No caching, so every request below is decided by the function itself.
            "authorizerResultTtlInSeconds": 0,
            "identitySource": [IDENTITY_SOURCE],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateAuthorizer answered {status} {authorizer}"
    );
    let authorizer_id = authorizer
        .get("authorizerId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let (status, route) = control(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": ROUTE_KEY,
            "target": format!("integrations/{integration_id}"),
            "authorizationType": "CUSTOM",
            "authorizerId": authorizer_id,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute answered {status} {route}"
    );
    let (status, stage) = control(
        router,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({
            "stageName": "$default",
            "autoDeploy": true,
            "accessLogSettings": {
                "destinationArn": log_group_arn(GROUP),
                "format": FORMAT,
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );
    host
}

/// Whether `id` has the shape an HTTP api names a request in: fifteen characters of the
/// URL-safe base64 alphabet followed by the single padding character.
///
/// The SHAPE is the requirement; the characters are this request's own, so nothing here
/// asserts on them.
fn is_request_id(id: &str) -> bool {
    let Some(body) = id.strip_suffix('=') else {
        return false;
    };
    body.len() == 15
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Every record delivered to this suite's destination, parsed as the JSON the format is.
async fn records(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    crate::http_api_access_logging::delivered_to(router, GROUP)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: no destination group {GROUP:?} at all"))
        .iter()
        .map(|record| {
            serde_json::from_str(record).unwrap_or_else(|error| {
                panic!("case {case:?}: the record {record:?} is not the JSON the format is: {error}")
            })
        })
        .collect()
}

/// The text a record carries under `member`.
fn member(case: &str, record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the record carries no {member}, got {record}"))
        .to_string()
}

#[tokio::test]
async fn a_record_resolves_every_context_variable_the_call_produced() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = emulator();
        create_log_group(&router, GROUP).await;
        let host = given_logged_api(&router, &engine, &row).await;

        // Asked again while the route's function is still starting, up to a generous
        // deadline: the wait is for the answer this row is about.
        let headers: Vec<(&str, &str)> = row
            .token
            .map(|token| vec![("authorization", token)])
            .unwrap_or_default();
        let deadline = Instant::now() + START_WAIT;
        let answered = loop {
            let answer = send(&router, &host, "GET", ROUTE_PATH, &headers).await;
            if answer.status != INTEGRATION_FAULT
                || row.status == INTEGRATION_FAULT
                || Instant::now() >= deadline
            {
                break answer;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        };
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {} from the stage, got {}",
            row.status,
            answered.summary()
        );
        let request_id = answered
            .header(REQUEST_ID_HEADER)
            .unwrap_or_else(|| panic!("case {case:?}: the response named no request id"));

        let delivered = records(&router, case).await;
        let record = delivered
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: no record in {GROUP:?}"));
        // The record is about THIS request, and it names it the way an HTTP api does.
        assert_eq!(
            member(case, record, "rid"),
            request_id,
            "case {case:?}: expected the record to name the request the response named, got \
             {record}"
        );
        assert!(
            is_request_id(&request_id),
            "case {case:?}: expected 15 url-safe base64 characters and one '=', got \
             {request_id:?}"
        );
        for (name, expected) in [
            ("protocol", "HTTP/1.1".to_string()),
            ("status", row.status.to_string()),
            ("integrationStatus", row.integration_status.to_string()),
            ("tenant", row.tenant.to_string()),
            ("n", row.n.to_string()),
            ("principal", row.principal.to_string()),
        ] {
            let got = member(case, record, name);
            assert_eq!(
                got, expected,
                "case {case:?}: expected {name} to be {expected:?}, got {got:?} in {record}"
            );
        }
        // The data the stage moved for the call is a byte count, and a call that moved
        // something is never zero.
        let processed = member(case, record, "dataProcessed");
        assert!(
            processed.parse::<u64>().is_ok_and(|bytes| bytes > 0),
            "case {case:?}: expected dataProcessed to be a byte count above zero, got \
             {processed:?} in {record}"
        );
        // And the integration's own latency is a duration in whole milliseconds exactly where
        // a backend answered — the same requests that have an integration status — and the
        // call it made is named by the id the backend reported for it.
        let integration_latency = member(case, record, "integrationLatency");
        let integration_request_id = member(case, record, "integrationRequestId");
        if row.integration_status == UNRESOLVED {
            assert_eq!(
                integration_latency, UNRESOLVED,
                "case {case:?}: a request no backend answered has no integration latency, got \
                 {integration_latency:?} in {record}"
            );
            assert_eq!(
                integration_request_id, UNRESOLVED,
                "case {case:?}: a request no backend answered names no integration request, \
                 got {integration_request_id:?} in {record}"
            );
        } else {
            assert!(
                integration_latency.parse::<u64>().is_ok(),
                "case {case:?}: expected integrationLatency in whole milliseconds, got \
                 {integration_latency:?} in {record}"
            );
            // The id is the BACKEND's own name for the call, so it is neither this request's
            // id nor the placeholder.
            assert!(
                integration_request_id != UNRESOLVED
                    && !integration_request_id.is_empty()
                    && integration_request_id != request_id,
                "case {case:?}: expected the id the backend named its call by, got \
                 {integration_request_id:?} against the request id {request_id:?} in {record}"
            );
        }
    }
}

/// Two requests served by one stage leave two records, each naming its OWN request: the id a
/// record carries is minted per request, so no two records share one.
#[tokio::test]
async fn each_record_names_its_own_request() {
    let case = "two requests to one logged stage";
    let (router, engine) = emulator();
    create_log_group(&router, GROUP).await;
    let row = Row {
        case,
        gate: SIMPLE_GATE,
        payload_format: "2.0",
        simple_responses: true,
        handler: SERVING_HANDLER,
        token: Some(ADMITTED_TOKEN),
        status: 200,
        integration_status: "200",
        tenant: "t1",
        n: "7",
        principal: UNRESOLVED,
    };
    let host = given_logged_api(&router, &engine, &row).await;

    let mut named = Vec::new();
    for probe in 0..2 {
        let deadline = Instant::now() + START_WAIT;
        let answered = loop {
            let answer = send(
                &router,
                &host,
                "GET",
                ROUTE_PATH,
                &[("authorization", ADMITTED_TOKEN)],
            )
            .await;
            if answer.status != INTEGRATION_FAULT || Instant::now() >= deadline {
                break answer;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        };
        assert_eq!(
            answered.status, 200,
            "case {case:?} / request {probe}: expected the function's own 200, got {}",
            answered.summary()
        );
        named.push(
            answered
                .header(REQUEST_ID_HEADER)
                .unwrap_or_else(|| panic!("case {case:?}: the response named no request id")),
        );
    }
    let delivered = records(&router, case).await;
    let ids: Vec<String> = delivered
        .iter()
        .map(|record| member(case, record, "rid"))
        .collect();
    assert_eq!(
        ids, named,
        "case {case:?}: expected one record per request, each naming its own, got {ids:?} \
         against {named:?}"
    );
    assert!(
        ids.iter().all(|id| is_request_id(id)),
        "case {case:?}: every record names its request in the shape an HTTP api mints, got \
         {ids:?}"
    );
}
