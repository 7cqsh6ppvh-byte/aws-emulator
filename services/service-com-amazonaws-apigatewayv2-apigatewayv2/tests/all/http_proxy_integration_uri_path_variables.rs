// SPDX-License-Identifier: CC0-1.0

//! Which PATH an `HTTP_PROXY` integration's hop is addressed at when its `IntegrationUri`
//! names the route's own path variables.
//!
//! RULE: an integration's `IntegrationUri` may carry the matched route's path variables in
//! the `{<name>}` spelling the route key declares them with, and the gateway resolves them
//! PER REQUEST — so the upstream a request reaches is the one the REQUEST's own path names,
//! and a route `GET /pets/{id}` fronting `.../pets/{id}` reaches `/pets/77` for `GET
//! /pets/77`. A reference naming a parameter the matched route captured none of is carried
//! through as written, and a URI naming no variable at all is addressed exactly as stored.
//!
//! Nothing here is a value this emulator fills in: every assertion is on the path a FUNCTION
//! ran and echoed back, which is why AWS Lambda is mounted beside this service on one engine
//! — the origin api behind each hop is a real api of this emulator whose own route reports
//! the `rawPath` it was reached at.
//!
//! The rows span what the rule generalises over: how many references the URI carries, where
//! in the path they sit, the greedy remainder (`{proxy+}`, "the remainder of the path"), the
//! value the request supplies for one reference across two requests of the same api, and —
//! as the control — a URI carrying no reference at all.
//!
//! What this suite does NOT restate: the hop's own header fields
//! (`http_proxy_hop_headers.rs`), which upstreams are forwarded to at all
//! (`http_api_backend_dispatch.rs`), and the `${stageVariables.*}` reference, which is the
//! stage's own and belongs to `http_api_stage_variable_lambda_target.rs`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{
    emulator_with_lambda, given_api, given_function, lambda_integration,
};
use crate::websocket_handshake_data_plane::{send, Answer};

/// The status an HTTP api answers for an integration that produced no response, and the one
/// it answers for a backend that did not answer in time: the two a FIRST invocation can earn
/// while the function's runtime is still starting, which the wait below looks past.
const INTEGRATION_FAULT: u16 = 500;
const TIMED_OUT: u16 = 503;

/// How long a request keeps being made while the origin's function is still starting, and how
/// often it is made. The wait is for the ANSWER — a condition — and nothing here asserts on
/// the clock.
const ANSWER_WAIT: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The handler behind the ORIGIN api's catch-all route: it echoes the path it was reached at.
const ECHO_PATH: &str = r#"
import json


def lambda_handler(event, context):
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps({"rawPath": event.get("rawPath")}),
    }
"#;

/// The ORIGIN api: one `AWS_PROXY` route over every path, running [`ECHO_PATH`] on the stage
/// that serves its root. Answers the host its `ApiEndpoint` names.
async fn given_origin(
    emulator: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
) -> String {
    let arn = given_function(emulator, engine, case, "path-origin", ECHO_PATH).await;
    let (_, host) = given_api(
        emulator,
        case,
        lambda_integration(&arn, "2.0"),
        "ANY /{proxy+}",
        json!({ "stageName": "$default", "autoDeploy": true }),
    )
    .await;
    host
}

/// A FRONT api: one `HTTP_PROXY` route `route_key` over `upstream`, on the stage that serves
/// its root. Answers the host its `ApiEndpoint` names.
async fn given_front(
    emulator: &MultiServiceRouter,
    case: &str,
    route_key: &str,
    upstream: &str,
) -> String {
    let (_, host) = given_api(
        emulator,
        case,
        json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": upstream,
            "integrationMethod": "ANY",
            "payloadFormatVersion": "1.0"
        }),
        route_key,
        json!({ "stageName": "$default", "autoDeploy": true }),
    )
    .await;
    host
}

/// One request through the hop, asked again until the origin's own answer arrives or
/// [`ANSWER_WAIT`] passes: a function's FIRST invocation starts its runtime, which the
/// gateway answers its own [`INTEGRATION_FAULT`] (or [`TIMED_OUT`]) for while it is starting.
async fn answered(emulator: &MultiServiceRouter, case: &str, host: &str, path: &str) -> Answer {
    let deadline = Instant::now() + ANSWER_WAIT;
    loop {
        let answer = send(emulator, host, "GET", path, &[]).await;
        if answer.status == 200 {
            return answer;
        }
        assert!(
            matches!(answer.status, INTEGRATION_FAULT | TIMED_OUT) && Instant::now() < deadline,
            "case {case:?}: expected the origin's own answer through the hop, got {}",
            answer.summary()
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The `rawPath` the origin's handler echoed.
fn echoed_path(answer: &Answer) -> String {
    let echoed: Value = serde_json::from_str(&answer.text).unwrap_or(Value::Null);
    echoed
        .pointer("/rawPath")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One row: the front api's route key, the path of its `IntegrationUri` (interpolated with
/// the origin's host at run time), and the requests it is driven with — each with the path
/// the upstream must be reached at.
struct Row {
    case: &'static str,
    route_key: &'static str,
    /// The path part of the `IntegrationUri`, as the integration stores it.
    upstream_path: &'static str,
    /// `(the path the client requests, the path the upstream must read)`.
    requests: &'static [(&'static str, &'static str)],
}

const ROWS: [Row; 6] = [
    Row {
        case: "one reference at the end of the path, over two different values",
        route_key: "GET /pets/{id}",
        upstream_path: "/pets/{id}",
        requests: &[("/pets/77", "/pets/77"), ("/pets/8", "/pets/8")],
    },
    Row {
        case: "one reference in the middle of the path",
        route_key: "GET /pets/{id}/owner",
        upstream_path: "/pets/{id}/owner",
        requests: &[("/pets/5/owner", "/pets/5/owner")],
    },
    Row {
        case: "two references",
        route_key: "GET /{tenant}/pets/{id}",
        upstream_path: "/{tenant}/pets/{id}",
        requests: &[("/acme/pets/9", "/acme/pets/9")],
    },
    Row {
        case: "the same reference written twice in the URI",
        route_key: "GET /pets/{id}",
        upstream_path: "/pets/{id}/also/{id}",
        requests: &[("/pets/42", "/pets/42/also/42")],
    },
    Row {
        case: "the greedy remainder, which stands for the rest of the path",
        route_key: "GET /files/{proxy+}",
        upstream_path: "/files/{proxy}",
        requests: &[
            ("/files/a/b", "/files/a/b"),
            ("/files/one", "/files/one"),
        ],
    },
    // The control: a URI naming no reference is addressed exactly as stored, whatever the
    // request's own path was.
    Row {
        case: "a URI carrying no reference at all",
        route_key: "GET /pets/{id}",
        upstream_path: "/static/page",
        requests: &[("/pets/77", "/static/page"), ("/pets/8", "/static/page")],
    },
];

#[tokio::test]
async fn an_http_proxy_hop_is_addressed_at_the_path_the_request_itself_names() {
    let case = "an HTTP_PROXY route over an origin api that echoes the path it was reached at";
    let (emulator, engine) = emulator_with_lambda();
    let origin = given_origin(&emulator, &engine, case).await;

    for row in &ROWS {
        let case = row.case;
        let upstream = format!("https://{origin}{}", row.upstream_path);
        let front = given_front(&emulator, case, row.route_key, &upstream).await;
        for (requested, expected) in row.requests {
            let case = format!("{case}, requesting {requested:?}");
            let answer = answered(&emulator, &case, &front, requested).await;
            let reached = echoed_path(&answer);
            assert_eq!(
                reached, *expected,
                "case {case:?}: expected the upstream to be reached at {expected:?}, got \
                 {reached:?}"
            );
        }
    }
}
