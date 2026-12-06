// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what the THROTTLE of a deployed HTTP api stage does to a client
//! that waits for each answer and then asks again at once — the caller a per-route rate limit
//! exists to meter.
//!
//! RULE: **a stage's route settings state a rate-and-burst pair, and what the pair asks the
//! gateway to shed is the EXCESS of what arrives at the matched route faster than the
//! `ThrottlingRateLimit` — which is only answerable over a span, so a route nothing has been
//! served on serves the run of requests that rate refills over the span the rate is held over
//! ([`::service_common::token_bucket::RATE_HELD_OVER`]), or the `ThrottlingBurstLimit` where
//! that is wider, and sheds the rest of a longer run `429`
//! `{"message":"Too Many Requests"}` without reaching the route's integration — while the twin
//! route of the same stage, metered by its generous `DefaultRouteSettings`, sheds nothing in
//! the same instant.**
//!
//! Every request here is answered before the next is sent — one task, one request at a time —
//! so nothing arrives TOGETHER and what decides each of them is the rate alone. That is the
//! difference from the neighbouring suites: `http_api_throttle_burst` drives requests that
//! arrive at one route at once, which the burst bounds; `http_api_metered_route_run` drives a
//! run at ONE pair (one request a second, a burst of one) and pins that the route keeps serving
//! rather than closing; `http_api_backend_dispatch` pins that a throttled route answers `429`
//! while its twin is served. None of them pins HOW MANY of a back-to-back run each pair owes,
//! which is what a client sizing a throttle to protect a backend measures and what the issue's
//! reproduction does.
//!
//! Nothing here sleeps or asserts on elapsed time: the counts the rows state are the ones the
//! capacity owes however fast the host runs, since a run that takes LONGER can only be served
//! more of its requests, which every assertion below allows for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{emulator_with_lambda, given_function, lambda_integration};
use crate::websocket_handshake_data_plane::{message, send};

/// The stage every row serves on, the route its settings meter, the twin route they do not, and
/// the paths a client reaches the two at.
const STAGE: &str = "$default";
const LIMITED_ROUTE: &str = "GET /limited";
const LIMITED_PATH: &str = "/limited";
const TWIN_ROUTE: &str = "GET /twin";
const TWIN_PATH: &str = "/twin";

/// The `DefaultRouteSettings` every row's stage states, generous enough that the twin route is
/// never shed by them.
const STAGE_RATE: f64 = 500.0;
const STAGE_BURST: i32 = 200;

/// The status the route's backend answers and the body it carries: a request the throttle served
/// reached the integration and carries what the function returned.
const SERVED: u16 = 200;
const SERVED_BODY: &str = r#"{"served": true}"#;

/// The status and sentence a request the stage's route settings shed.
const THROTTLED: u16 = 429;
const THROTTLED_MESSAGE: &str = "Too Many Requests";

/// The backend of both routes: it answers at once, so each request of a run is answered before
/// the next is sent and the run is as fast as the gateway can be driven.
const ANSWERS_AT_ONCE: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   return {'statusCode': 200, 'headers': {'content-type': 'application/json'},\n\
     \x20            'body': json.dumps({'served': True})}\n";

/// One row of the back-to-back table: the pair the stage states for the limited route, how many
/// requests the client sends one after another, and how many of them the capacity owes.
struct Row {
    case: &'static str,
    /// `ThrottlingRateLimit`.
    rate: f64,
    /// `ThrottlingBurstLimit`.
    burst: i32,
    /// How many requests the client sends at the route, each answered before the next.
    requests: usize,
    /// The fewest the route owes: the rate's worth of the span it is held over, or the burst
    /// where that is wider. A run that takes longer may be served more, never fewer.
    owed: usize,
    /// Whether the run is longer than the capacity, so the excess of it must be shed.
    sheds: bool,
}

/// The rows span what the rule generalises over: a pair whose rate names more capacity than its
/// burst (the recorded shape, one request a second with a burst of one), a rate in fractions of
/// a request, a burst wider than the rate's own worth of the span, and a pair a run of two dozen
/// never reaches.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded shape: one request a second with a burst of one",
            rate: 1.0,
            burst: 1,
            requests: 24,
            owed: 10,
            sheds: true,
        },
        Row {
            case: "half a request a second with a burst of one",
            rate: 0.5,
            burst: 1,
            requests: 24,
            owed: 5,
            sheds: true,
        },
        Row {
            case: "a burst wider than the rate's own worth of the span",
            rate: 0.05,
            burst: 3,
            requests: 24,
            owed: 3,
            sheds: true,
        },
        Row {
            case: "a pair a run of two dozen never reaches",
            rate: 500.0,
            burst: 200,
            requests: 24,
            owed: 24,
            sheds: false,
        },
    ]
}

/// RULE: of a run of requests a client sends one after another at a metered route, the ones the
/// capacity covers are served by the route's integration and the excess is shed `429`
/// `{"message":"Too Many Requests"}` with nothing of the integration in it, while the twin route
/// of the same stage sheds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_back_to_back_run_is_served_what_the_rate_holds_and_the_excess_is_shed() {
    for row in rows() {
        let case = row.case;
        let (emulator, engine) = emulator_with_lambda();
        let function = given_function(
            &emulator,
            &engine,
            case,
            "run-metered-function",
            ANSWERS_AT_ONCE,
        )
        .await;
        let host = given_metered_api(&emulator, &row, &function).await;

        // The run at the METERED route: each request is answered before the next is sent, so
        // what decides them is the rate the settings state and nothing in flight.
        let mut answers = Vec::with_capacity(row.requests);
        for _ in 0..row.requests {
            answers.push(send(&emulator, &host, "GET", LIMITED_PATH, &[]).await);
        }
        let statuses: Vec<u16> = answers.iter().map(|answer| answer.status).collect();
        let served = answers
            .iter()
            .filter(|answer| answer.status == SERVED)
            .count();
        assert!(
            served >= row.owed,
            "case {case:?}: expected at least {} of {} back-to-back requests served, got \
             {served} ({statuses:?})",
            row.owed,
            row.requests
        );
        assert_eq!(
            served < row.requests,
            row.sheds,
            "case {case:?}: expected the excess of the run shed {}, got {statuses:?}",
            row.sheds
        );
        // What was served is the run's PREFIX, and every answer is either the integration's or
        // the gateway's own sentence with nothing of the integration in it.
        for (position, answer) in answers.iter().enumerate() {
            if position < served {
                assert_eq!(
                    (answer.status, answer.text.as_str()),
                    (SERVED, SERVED_BODY),
                    "case {case:?}: request {position} of the run must be answered by the \
                     route's integration, got {}",
                    answer.summary()
                );
                continue;
            }
            assert_eq!(
                answer.status,
                THROTTLED,
                "case {case:?}: request {position} past the capacity must be shed, got {}",
                answer.summary()
            );
            assert_eq!(
                answer.body,
                json!({ "message": THROTTLED_MESSAGE }),
                "case {case:?}: a shed request carries the gateway's own envelope alone, got {}",
                answer.summary()
            );
            assert_ne!(
                answer.text.as_str(),
                SERVED_BODY,
                "case {case:?}: a shed request never reaches the route's integration, got {}",
                answer.summary()
            );
        }

        // The TWIN route of the same stage, metered by the stage's own generous defaults, sheds
        // nothing in the same instant — the throttle is the limited route's.
        for position in 0..row.requests {
            let answered = send(&emulator, &host, "GET", TWIN_PATH, &[]).await;
            assert_eq!(
                (answered.status, answered.text.as_str()),
                (SERVED, SERVED_BODY),
                "case {case:?}: request {position} at the twin route must be served by the \
                 function, got {}",
                answered.summary()
            );
            assert!(
                message(&answered).is_empty(),
                "case {case:?}: the twin route answers no sentence of the gateway's, got {}",
                answered.summary()
            );
        }
    }
}

/// An api with the limited route and its twin over `function`, and a `$default` stage whose
/// `RouteSettings` state the row's pair for the limited route alone. Answers the host its
/// `ApiEndpoint` names.
async fn given_metered_api(emulator: &MultiServiceRouter, row: &Row, function: &str) -> String {
    let case = row.case;
    let (status, api) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "metered-run-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = member(&api, "apiId");
    let host = member(&api, "apiEndpoint")
        .split_once("://")
        .map(|(_scheme, rest)| rest.to_string())
        .unwrap_or_default();

    let (status, integration) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(lambda_integration(function, "2.0")),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration answered {status} {integration}"
    );
    let integration_id = member(&integration, "integrationId");
    for route_key in [LIMITED_ROUTE, TWIN_ROUTE] {
        let (status, route) = call(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute answered {status} {route}"
        );
    }
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({
            "stageName": STAGE,
            "autoDeploy": true,
            "defaultRouteSettings": {
                "throttlingRateLimit": STAGE_RATE,
                "throttlingBurstLimit": STAGE_BURST
            },
            "routeSettings": {
                LIMITED_ROUTE: {
                    "throttlingRateLimit": row.rate,
                    "throttlingBurstLimit": row.burst
                }
            }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {created}"
    );
    // The stage reports the override for the metered route alone, so what the run below shows
    // is the setting read back from the resource the client created.
    let (status, stage) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/%24default"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetStage answered {status} {stage}"
    );
    assert_eq!(
        stage.pointer("/routeSettings"),
        Some(&json!({
            LIMITED_ROUTE: {
                "throttlingRateLimit": row.rate,
                "throttlingBurstLimit": row.burst
            }
        })),
        "case {case:?}: GetStage must report the override for {LIMITED_ROUTE:?} alone, got {stage}"
    );
    host
}

/// One control-plane request against this service, signed the way this crate's suites sign.
async fn call(
    emulator: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    crate::api_lifecycle::call(emulator, method, uri, body).await
}

/// One string member of an answer.
fn member(answer: &Value, name: &str) -> String {
    answer
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the answer carries no {name}: {answer}"))
        .to_string()
}
