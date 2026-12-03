// SPDX-License-Identifier: CC0-1.0

//! What a payload-format-`1.0` event says about a request a field appeared more than once
//! in, and what the `1.0` authorizer event says about the identity sources it was given.
//!
//! The two rules the rows assert, each stated one level above its recorded case:
//!
//! > **(1) A REST-shaped event's single-valued maps hold a value that was SENT.** Under
//! > payload format `1.0` the `headers` and `queryStringParameters` maps carry the LAST value
//! > the request sent for a repeated name, and every value it sent is listed under
//! > `multiValueHeaders` / `multiValueQueryStringParameters` — so a handler reading
//! > `event.headers[name]` reads one of the values the client actually sent and never a
//! > synthetic join of them. A field sent ONCE whose own value contains a comma is that one
//! > value, unchanged. Payload format `2.0` reports the same request JOINED, which is that
//! > format's own reading, so the contrast rows pin both.
//! >
//! > **(2) A `1.0` authorizer event carries the identity sources as ONE TOKEN.** The
//! > `identitySource` of a REST-shaped `REQUEST` authorizer event is a plain string — the
//! > configured sources' resolved values in the order the authorizer declares them, joined by
//! > a comma — and the same token is stated under `authorizationToken` beside it, so a
//! > function that compares or splits a token string reads a string at either member. A
//! > `2.0` authorizer event carries the LIST under `identitySource` and no
//! > `authorizationToken` at all.
//!
//! Nothing here is a value this emulator fills in: every assertion is on the event a FUNCTION
//! was handed and echoed back, which is why AWS Lambda is mounted beside this service on one
//! engine. Rule (2) is read through the authorizer's OWN `context`, which the integration's
//! event reports — the only way a client sees what the authorizer was given.
//!
//! The rows span what the rules generalise over: how many times a field was sent (once,
//! twice, three times), whether it is a header or a query-string parameter, a single value
//! that itself contains the separator, both payload formats, and — for rule (2) — how many
//! identity sources the authorizer declares and which request part each names.
//!
//! `Integration$PayloadFormatVersion` ("supported values for Lambda proxy integrations are
//! 1.0 and 2.0") and `Authorizer$AuthorizerPayloadFormatVersion` are where each format is
//! chosen (`smithy_query(query="shape", shape="Integration")`).

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{
    control, emulator_with_lambda, given_api, given_function, lambda_integration, ECHO_EVENT,
};
use crate::websocket_handshake_data_plane::{send, Answer};

/// The Region the control-plane requests are signed for, and so the Region the authorizer's
/// Lambda URI names.
const REGION: &str = "eu-west-1";

/// The status an HTTP api answers for an integration that produced no response, and the one
/// it answers for a backend that did not answer in time: the two a FIRST invocation can earn
/// while the function's runtime is still starting, which the wait below looks past.
const INTEGRATION_FAULT: u16 = 500;
const TIMED_OUT: u16 = 503;

/// How long a request keeps being made while a function's runtime is still starting, and how
/// often it is made. The wait is for the ANSWER — a condition — and nothing here asserts on
/// the clock.
const ANSWER_WAIT: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The authorizer that reports what it was HANDED: it allows the route it was asked about and
/// returns the `identitySource` and the `authorizationToken` of its own event, and the first
/// value's Python type name, as its context — the only way a client observes the event the
/// authorizer received.
const REPORT_IDENTITY: &str = r#"
def lambda_handler(event, context):
    seen = event.get("identitySource")
    return {
        "principalId": "identity-reporter",
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": "Allow",
                    "Resource": event.get("methodArn") or event.get("routeArn"),
                }
            ],
        },
        "context": {
            "seen": seen,
            "seenType": type(seen).__name__,
            "token": event.get("authorizationToken"),
        },
    }
"#;

/// One request, asked again until the function's own answer arrives or [`ANSWER_WAIT`]
/// passes: a function's FIRST invocation starts its runtime, which the gateway answers its
/// own [`INTEGRATION_FAULT`] (or [`TIMED_OUT`]) for while it is starting.
async fn answered(
    emulator: &MultiServiceRouter,
    case: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Answer {
    let deadline = Instant::now() + ANSWER_WAIT;
    loop {
        let answer = send(emulator, host, "GET", path, headers).await;
        if answer.status == 200 {
            return answer;
        }
        assert!(
            matches!(answer.status, INTEGRATION_FAULT | TIMED_OUT) && Instant::now() < deadline,
            "case {case:?}: expected the function's own answer, got {}",
            answer.summary()
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The event the integration's handler echoed.
fn echoed_event(answer: &Answer) -> Value {
    serde_json::from_str(&answer.text).unwrap_or(Value::Null)
}

/// One row of rule (1): what the client sends, and what each format's maps must report.
struct FieldRow {
    case: &'static str,
    /// The headers the client sends, one entry per field line.
    headers: &'static [(&'static str, &'static str)],
    /// The query string the client sends, with no leading `?`.
    query: &'static str,
    /// The field this row is about, and where it is read from.
    name: &'static str,
    /// The value the `1.0` single-valued map must hold: the LAST one sent.
    last: &'static str,
    /// Every value the multi-valued map must list, in the order they arrived.
    every: &'static [&'static str],
    /// The value the `2.0` single-valued map must hold: the occurrences joined.
    joined: &'static str,
}

/// The header rows.
const HEADER_ROWS: [FieldRow; 4] = [
    FieldRow {
        case: "a header sent twice",
        headers: &[("x-dup", "one"), ("x-dup", "two")],
        query: "",
        name: "x-dup",
        last: "two",
        every: &["one", "two"],
        joined: "one,two",
    },
    FieldRow {
        case: "a header sent three times",
        headers: &[("x-dup", "one"), ("x-dup", "two"), ("x-dup", "three")],
        query: "",
        name: "x-dup",
        last: "three",
        every: &["one", "two", "three"],
        joined: "one,two,three",
    },
    FieldRow {
        case: "a header sent once",
        headers: &[("x-dup", "only")],
        query: "",
        name: "x-dup",
        last: "only",
        every: &["only"],
        joined: "only",
    },
    // A value that CONTAINS the separator was sent once and is one value: no reading of the
    // joined form could tell it from two.
    FieldRow {
        case: "a header sent once whose own value contains a comma",
        headers: &[("x-dup", "text/plain,text/html")],
        query: "",
        name: "x-dup",
        last: "text/plain,text/html",
        every: &["text/plain,text/html"],
        joined: "text/plain,text/html",
    },
];

/// The query-string rows: the same rule over the other kind of field.
const QUERY_ROWS: [FieldRow; 3] = [
    FieldRow {
        case: "a query parameter sent twice",
        headers: &[],
        query: "p=a&p=b",
        name: "p",
        last: "b",
        every: &["a", "b"],
        joined: "a,b",
    },
    FieldRow {
        case: "a query parameter sent three times",
        headers: &[],
        query: "p=a&p=b&p=c",
        name: "p",
        last: "c",
        every: &["a", "b", "c"],
        joined: "a,b,c",
    },
    FieldRow {
        case: "a query parameter sent once whose own value contains a comma",
        headers: &[],
        query: "p=a%2Cb",
        name: "p",
        last: "a,b",
        every: &["a,b"],
        joined: "a,b",
    },
];

/// The api every field row is driven against, in `payload_format`: one `AWS_PROXY` route
/// running [`ECHO_EVENT`]. Answers the host its `ApiEndpoint` names.
async fn given_echo_api(
    emulator: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    payload_format: &str,
) -> String {
    let arn = given_function(emulator, engine, case, "echo-event", ECHO_EVENT).await;
    let (_, host) = given_api(
        emulator,
        case,
        lambda_integration(&arn, payload_format),
        "GET /orders",
        json!({ "stageName": "$default", "autoDeploy": true }),
    )
    .await;
    host
}

#[tokio::test]
async fn a_payload_1_0_event_reports_the_last_value_sent_for_a_repeated_field() {
    let case = "a 1.0 Lambda proxy route echoing the event it was handed";
    let (emulator, engine) = emulator_with_lambda();
    let host = given_echo_api(&emulator, &engine, case, "1.0").await;

    for (row, single_member, multi_member) in HEADER_ROWS
        .iter()
        .map(|row| (row, "headers", "multiValueHeaders"))
        .chain(QUERY_ROWS.iter().map(|row| {
            (
                row,
                "queryStringParameters",
                "multiValueQueryStringParameters",
            )
        }))
    {
        let case = format!("{}, under payload format 1.0", row.case);
        let path = if row.query.is_empty() {
            "/orders".to_string()
        } else {
            format!("/orders?{}", row.query)
        };
        let answer = answered(&emulator, &case, &host, &path, row.headers).await;
        let event = echoed_event(&answer);
        let single = event.pointer(&format!("/{single_member}/{}", row.name)).cloned();
        assert_eq!(
            single,
            Some(json!(row.last)),
            "case {case:?}: expected {single_member}[{:?}] to hold the last value sent \
             ({:?}), got {single:?}",
            row.name,
            row.last
        );
        let multi = event.pointer(&format!("/{multi_member}/{}", row.name)).cloned();
        assert_eq!(
            multi,
            Some(json!(row.every)),
            "case {case:?}: expected {multi_member}[{:?}] to list every value sent, got \
             {multi:?}",
            row.name
        );
    }
}

#[tokio::test]
async fn a_payload_2_0_event_reports_the_same_repeated_field_joined() {
    // The CONTRAST leg, from the same table: `2.0` is the format that joins the occurrences,
    // so what the first test asserts is attributable to the format and to nothing else.
    let case = "a 2.0 Lambda proxy route echoing the event it was handed";
    let (emulator, engine) = emulator_with_lambda();
    let host = given_echo_api(&emulator, &engine, case, "2.0").await;

    for (row, member) in HEADER_ROWS
        .iter()
        .map(|row| (row, "headers"))
        .chain(QUERY_ROWS.iter().map(|row| (row, "queryStringParameters")))
    {
        let case = format!("{}, under payload format 2.0", row.case);
        let path = if row.query.is_empty() {
            "/orders".to_string()
        } else {
            format!("/orders?{}", row.query)
        };
        let answer = answered(&emulator, &case, &host, &path, row.headers).await;
        let event = echoed_event(&answer);
        let single = event.pointer(&format!("/{member}/{}", row.name)).cloned();
        assert_eq!(
            single,
            Some(json!(row.joined)),
            "case {case:?}: expected {member}[{:?}] to hold the occurrences joined ({:?}), \
             got {single:?}",
            row.name,
            row.joined
        );
    }
}

/// One row of rule (2): the authorizer's identity sources, the request that satisfies them,
/// and the token a `1.0` event must report.
struct IdentityRow {
    case: &'static str,
    sources: &'static [&'static str],
    /// The headers the client sends.
    headers: &'static [(&'static str, &'static str)],
    /// The query string the client sends, with no leading `?`.
    query: &'static str,
    /// The resolved values, in the order the authorizer declares its sources.
    values: &'static [&'static str],
}

const IDENTITY_ROWS: [IdentityRow; 3] = [
    IdentityRow {
        case: "one header source",
        sources: &["$request.header.x-user"],
        headers: &[("x-user", "user1")],
        query: "",
        values: &["user1"],
    },
    IdentityRow {
        case: "two sources, a header and a query-string parameter",
        sources: &["$request.header.x-user", "$request.querystring.tenant"],
        headers: &[("x-user", "user1")],
        query: "tenant=123",
        values: &["user1", "123"],
    },
    IdentityRow {
        case: "one query-string source alone",
        sources: &["$request.querystring.token"],
        headers: &[],
        query: "token=opaque-token",
        values: &["opaque-token"],
    },
];

/// The two functions every identity row shares: the integration's (always `2.0`, so the
/// authorizer's context is reported under `requestContext.authorizer.lambda`) and the
/// authorizer's. Created ONCE per emulator, because no row varies what either one runs.
async fn given_functions(
    emulator: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
) -> (String, String) {
    let backend = given_function(emulator, engine, case, "gated-echo", ECHO_EVENT).await;
    let gate = given_function(emulator, engine, case, "identity-reporter", REPORT_IDENTITY).await;
    (backend, gate)
}

/// The api one identity row drives: an api of its own over the two shared functions, with the
/// authorizer in `payload_format` over `sources`, the gated route and the stage. Answers the
/// invoke host.
async fn given_gated_api(
    emulator: &MultiServiceRouter,
    case: &str,
    payload_format: &str,
    sources: &[&str],
    functions: &(String, String),
) -> String {
    let (backend, gate) = functions;
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "identity-token-api", "protocolType": "HTTP" })),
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
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(lambda_integration(backend, "2.0")),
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
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/authorizers"),
        Some(json!({
            "name": "identity-reporter",
            "authorizerType": "REQUEST",
            "authorizerUri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{gate}/invocations"
            ),
            "authorizerPayloadFormatVersion": payload_format,
            "authorizerResultTtlInSeconds": 0,
            "identitySource": sources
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
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": "GET /orders",
            "target": format!("integrations/{integration_id}"),
            "authorizationType": "CUSTOM",
            "authorizerId": authorizer_id
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute answered {status} {route}"
    );
    let (status, stage) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": "$default", "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );
    host
}

/// What the authorizer reported about the event it was handed, read out of the integration
/// event's `requestContext.authorizer.lambda`: the `identitySource`, its Python type name and
/// the `authorizationToken` beside it.
fn reported(answer: &Answer) -> (Option<Value>, String, Option<Value>) {
    let event = echoed_event(answer);
    let seen = event
        .pointer("/requestContext/authorizer/lambda/seen")
        .cloned();
    let kind = event
        .pointer("/requestContext/authorizer/lambda/seenType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let token = event
        .pointer("/requestContext/authorizer/lambda/token")
        .cloned();
    (seen, kind, token)
}

#[tokio::test]
async fn a_payload_1_0_authorizer_event_carries_the_identity_sources_as_one_token() {
    // One emulator for the whole table: no row varies what either function runs, so the two
    // are created once and each row gets an api of its own over them.
    let (emulator, engine) = emulator_with_lambda();
    let functions = given_functions(&emulator, &engine, "the 1.0 identity table").await;
    for row in &IDENTITY_ROWS {
        let case = format!("{}, under payload format 1.0", row.case);
        let host = given_gated_api(&emulator, &case, "1.0", row.sources, &functions).await;
        let path = if row.query.is_empty() {
            "/orders".to_string()
        } else {
            format!("/orders?{}", row.query)
        };
        let answer = answered(&emulator, &case, &host, &path, row.headers).await;
        let (seen, kind, token) = reported(&answer);
        let expected = row.values.join(",");
        assert_eq!(
            seen,
            Some(json!(expected)),
            "case {case:?}: expected identitySource to be the token {expected:?}, got {seen:?}"
        );
        assert_eq!(
            kind, "str",
            "case {case:?}: expected identitySource to reach the function as a string, got a \
             {kind:?}"
        );
        assert_eq!(
            token,
            Some(json!(expected)),
            "case {case:?}: expected authorizationToken to carry the same token \
             {expected:?}, got {token:?}"
        );
    }
}

#[tokio::test]
async fn a_payload_2_0_authorizer_event_carries_the_identity_sources_as_a_list() {
    // The CONTRAST leg, over the same rows: `2.0` is the format that carries the LIST, so
    // what the first test asserts is attributable to the format and to nothing else.
    let (emulator, engine) = emulator_with_lambda();
    let functions = given_functions(&emulator, &engine, "the 2.0 identity table").await;
    for row in &IDENTITY_ROWS {
        let case = format!("{}, under payload format 2.0", row.case);
        let host = given_gated_api(&emulator, &case, "2.0", row.sources, &functions).await;
        let path = if row.query.is_empty() {
            "/orders".to_string()
        } else {
            format!("/orders?{}", row.query)
        };
        let answer = answered(&emulator, &case, &host, &path, row.headers).await;
        let (seen, kind, token) = reported(&answer);
        assert_eq!(
            seen,
            Some(json!(row.values)),
            "case {case:?}: expected identitySource to be the list {:?}, got {seen:?}",
            row.values
        );
        assert_eq!(
            kind, "list",
            "case {case:?}: expected identitySource to reach the function as a list, got a \
             {kind:?}"
        );
        // A `2.0` authorizer event carries no `authorizationToken` at all: the member is the
        // REST-shaped event's own.
        assert_eq!(
            token,
            Some(Value::Null),
            "case {case:?}: expected a 2.0 event to carry no authorizationToken, got \
             {token:?}"
        );
    }
}
