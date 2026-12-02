// SPDX-License-Identifier: CC0-1.0

//! What a client that holds nothing but an HTTP api's published `ApiEndpoint` observes of the
//! `REQUEST` (Lambda) authorizer in front of its route, and what the stage then publishes about
//! that traffic — the address DIALLED exactly as the control plane handed it over.
//!
//! The rule under test, one level above the recorded case:
//!
//! > **`Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this
//! > URI to form a complete path to a deployed API stage", so the value an HTTP api publishes is
//! > an address THIS EMULATOR ANSWERS ON — dialled as given, with no name only somebody else's
//! > resolver could place — and every answer the gateway owes a request made there is observable
//! > AND metered there: a request the route's authorizer refused is answered `403`
//! > `{"message":"Forbidden"}`, one presenting nothing at the authorizer's identity source
//! > `401` `{"message":"Unauthorized"}` without the authorizer's function being invoked, and
//! > each of them is counted in API Gateway's `AWS/ApiGateway` namespace exactly like a request
//! > the route's backend answered — one `Count` observation and one `4xx` of 1 (with `5xx` at 0)
//! > under `{ApiId}` and under `{ApiId, Stage}` — while contributing no `IntegrationLatency`
//! > sample, because no backend answered them.**
//!
//! `Authorizer$IdentitySource` states the precondition the `401` belongs to ("only when this is
//! true does the authorizer invoke the authorizer Lambda function. Otherwise, it returns a 401
//! Unauthorized response without calling the Lambda function"), and
//! `Authorizer$AuthorizerResultTtlInSeconds` the caching ("if it equals 0, authorization caching
//! is disabled"), so every request's own identity reaches the function and every count below is
//! per request.
//!
//! Why this suite exists beside the siblings: `http_api_integration_latency_samples` drives the
//! same mix of refused and admitted traffic IN PROCESS, at the api's own `execute-api` host, and
//! `http_api_published_endpoint_traffic_metrics` dials the published address but only for
//! statuses the route's BACKEND answered. Neither can see whether the refusal the GATEWAY ITSELF
//! takes is reachable — and therefore countable — at the one address a client of this emulator
//! was given: an `ApiEndpoint` naming a host nothing here answers for delivers no request at all,
//! so the `403` and its `4xx` datapoint cannot be observed. This suite therefore reads
//! `ApiEndpoint`, holds it to the reading every suite that drives a published address shares
//! (`published_invoke_socket_front_door::announced_parts`: the address the socket serving this
//! plane landed on, with the api behind the reserved data-plane path), DIALS it over a real TCP
//! connection, and reads the series back through CloudWatch's own reader.
//!
//! Three crates have to agree for that to hold — this service publishes the address, takes the
//! authorizer's decision and answers the request, the decision and the route's answer belong to a
//! function AWS Lambda holds and runs, and the store the datapoints land in is CloudWatch's — all
//! three on ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! The rows differ along what the rule generalises over: what the request presents at the
//! authorizer's identity source (a value its function admits, one it refuses, nothing at all),
//! the status class each of those is answered with, whether the route's backend is reached at
//! all, HOW MANY requests each row drives (a different number per row, so no row's totals can
//! stand in for another's), which stage serves them, and the form the client builds the invoke
//! URL in (a named stage behind its own segment, and the stage that serves the api's root,
//! reached with no stage segment at all as well as with its name spelled out).

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{control, given_function, lambda, lambda_integration};
use crate::http_api_request_metrics::{
    pairs, samples, served_emulator, series, total, API_ID, CLIENT_ERRORS, COUNT,
    INTEGRATION_LATENCY, SERVER_ERRORS, STAGE,
};
use crate::published_invoke_socket_front_door::{announced_parts, member, request, Answered};

/// The verb the route is deployed under and every request below is made with.
const VERB: &str = "GET";

/// The route this api serves, and the path within the stage that matches it.
const ROUTE_KEY: &str = "GET /orders";
const ROUTE_PATH: &str = "/orders";

/// The reserved stage "that serves an api's root" (`$default`), reached with no stage segment at
/// all as well as with its name spelled out.
const ROOT_STAGE: &str = "$default";

/// The header the api's authorizer declares as its one identity source, the value its function
/// admits, and a value it refuses — which is any other.
const TOKEN_HEADER: &str = "x-gate-token";
const ADMITTED_TOKEN: &str = "let-me-in";
const REFUSED_TOKEN: &str = "turned-away";

/// The statuses the gated stage answers: the backend's own for a request the authorizer
/// admitted, the `403` its deny earns, and the `401` a request presenting no identity source
/// earns without the authorizer's function being invoked at all.
const SERVED: u16 = 200;
const FORBIDDEN: u16 = 403;
const UNAUTHORIZED: u16 = 401;

/// The sentences the two refusals carry.
const FORBIDDEN_MESSAGE: &str = "Forbidden";
const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";

/// The body the route's function answers with: an answer carrying it is the FUNCTION's own
/// rather than one the gateway decided.
const BACKEND_BODY: &str = "served-by-the-function";

/// ONE function in BOTH roles a row needs — the route's `REQUEST` authorizer and the route's own
/// `AWS_PROXY` integration — told apart by the member an authorizer event carries and a proxy
/// event does not (`type`, "REQUEST"). As the authorizer it answers the simple decision payload
/// format `2.0` admits (`isAuthorized`) from the one header it is declared over; as the
/// integration it answers the marker.
const GATE_AND_BACKEND: &str = r#"def lambda_handler(event, context):
    if event.get("type") == "REQUEST":
        headers = event.get("headers") or {}
        return {"isAuthorized": headers.get("x-gate-token") == "let-me-in"}
    return {"statusCode": 200, "body": "served-by-the-function"}
"#;

/// How long the warm-up below is given, and how often it looks: generous, and bounding no
/// behaviour any row asserts on.
const START_WAIT: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// One request of a row: what it presents at the authorizer's identity source, the status the
/// stage answers it with, the sentence that answer carries, whether the route's BACKEND answered
/// it, and whether the client spelled the stage name in the path it built.
#[derive(Debug, Clone, Copy)]
struct Call {
    /// The value the request carries for [`TOKEN_HEADER`], or `None` for a request that carries
    /// the header not at all.
    presents: Option<&'static str>,
    status: u16,
    /// The sentence a refused answer carries, or `None` for a call the route's backend served.
    message: Option<&'static str>,
    /// Whether the route's integration was performed for it, which is the one reading the
    /// backend-latency series counts.
    reaches: bool,
    /// Whether the invoke URL names the stage in its path: a NAMED stage is reached only that
    /// way, and the stage that serves the api's root both ways.
    names_the_stage: bool,
}

/// One row: the stage that serves the traffic, and the calls made at the published address.
#[derive(Debug)]
struct Row {
    case: &'static str,
    stage_name: &'static str,
    calls: &'static [Call],
}

/// The rows: both stage forms, every presentation, and a different number of requests per row.
const ROWS: [Row; 2] = [
    Row {
        case: "a named stage: traffic the authorizer refused, traffic it admitted, and traffic \
               presenting nothing at its identity source",
        stage_name: "live",
        calls: &[
            Call {
                presents: Some(REFUSED_TOKEN),
                status: FORBIDDEN,
                message: Some(FORBIDDEN_MESSAGE),
                reaches: false,
                names_the_stage: true,
            },
            Call {
                presents: Some(REFUSED_TOKEN),
                status: FORBIDDEN,
                message: Some(FORBIDDEN_MESSAGE),
                reaches: false,
                names_the_stage: true,
            },
            Call {
                presents: Some(ADMITTED_TOKEN),
                status: SERVED,
                message: None,
                reaches: true,
                names_the_stage: true,
            },
            Call {
                presents: None,
                status: UNAUTHORIZED,
                message: Some(UNAUTHORIZED_MESSAGE),
                reaches: false,
                names_the_stage: true,
            },
            Call {
                presents: Some(REFUSED_TOKEN),
                status: FORBIDDEN,
                message: Some(FORBIDDEN_MESSAGE),
                reaches: false,
                names_the_stage: true,
            },
        ],
    },
    Row {
        case: "the stage that serves the api's root, reached with no stage segment at all and \
               with its name spelled out",
        stage_name: ROOT_STAGE,
        calls: &[
            Call {
                presents: Some(ADMITTED_TOKEN),
                status: SERVED,
                message: None,
                reaches: true,
                names_the_stage: false,
            },
            Call {
                presents: Some(REFUSED_TOKEN),
                status: FORBIDDEN,
                message: Some(FORBIDDEN_MESSAGE),
                reaches: false,
                names_the_stage: false,
            },
            Call {
                presents: Some(ADMITTED_TOKEN),
                status: SERVED,
                message: None,
                reaches: true,
                names_the_stage: true,
            },
            Call {
                presents: None,
                status: UNAUTHORIZED,
                message: Some(UNAUTHORIZED_MESSAGE),
                reaches: false,
                names_the_stage: true,
            },
        ],
    },
];

/// The function URI an `Authorizer$AuthorizerUri` names a function by: "a well-formed Lambda
/// function URI, for example,
/// arn:aws:apigateway:{region}:lambda:path/2015-03-31/functions/{function-arn}/invocations".
fn authorizer_uri(function_arn: &str) -> String {
    format!(
        "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/{function_arn}/invocations"
    )
}

/// Start the function's runtime BEFORE any request is counted, by invoking it through AWS
/// Lambda's own `Invoke`.
///
/// A function's first invocation starts that function's runtime, and on a loaded host that start
/// can overrun the budget the gateway gives the invocation it relays — a transient answer that
/// would be counted like any other and would make a row's totals depend on how fast the host
/// starts an interpreter. Started here instead: this invocation is Lambda's own, so no series of
/// the api under test observes it. The wait is for the runtime to ANSWER — a condition — and
/// nothing here asserts on the clock.
async fn started(router: &MultiServiceRouter, case: &str, function: &str) {
    let deadline = Instant::now() + START_WAIT;
    loop {
        let (status, answered) = lambda(
            router,
            "POST",
            &format!("/2015-03-31/functions/{function}/invocations"),
            Some(json!({})),
        )
        .await;
        if status == 200 && answered.get("errorMessage").is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the function must answer an invocation before the traffic the row \
             counts is made, got {status} {answered}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The api of one row: an `AWS_PROXY` integration over `function_arn`, a `REQUEST` authorizer
/// over the same function, the route that binds them and the row's auto-deploying stage.
///
/// Answers `(ApiId, the authority the api PUBLISHED, the base path published beneath it)` —
/// read off `CreateApi`'s own answer and held to the reading every suite that dials a published
/// address shares, so a value naming anything but an address this emulator answers on fails the
/// row before any request is made.
async fn given_gated_api(
    emulator: &MultiServiceRouter,
    case: &str,
    function_arn: &str,
    stage_name: &str,
) -> (String, String, String) {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "published-gated-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = member(case, &api, "apiId");
    let announced = member(case, &api, "apiEndpoint");

    let (status, integration) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(lambda_integration(function_arn, "2.0")),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration answered {status} {integration}"
    );
    let integration_id = member(case, &integration, "integrationId");

    let (status, authorizer) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/authorizers"),
        Some(json!({
            "name": "published-gate",
            "authorizerType": "REQUEST",
            "authorizerUri": authorizer_uri(function_arn),
            "authorizerPayloadFormatVersion": "2.0",
            "enableSimpleResponses": true,
            // "If it equals 0, authorization caching is disabled", so each request's own
            // identity reaches the function and each answer below is that function's.
            "authorizerResultTtlInSeconds": 0,
            "identitySource": [format!("$request.header.{TOKEN_HEADER}")],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateAuthorizer answered {status} {authorizer}"
    );
    let authorizer_id = member(case, &authorizer, "authorizerId");

    // `CUSTOM` is the `AuthorizationType` "for using a Lambda authorizer"
    // (`Route$AuthorizationType`), bound to the authorizer by `AuthorizerId`.
    let (status, route) = control(
        emulator,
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
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": stage_name, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );

    let (authority, base) = announced_parts(case, &api_id, &announced);
    (api_id, authority, base)
}

/// The path a client builds from the published value for `call`: "the stage name is typically
/// appended to this URI to form a complete path to a deployed API stage" (`Api$ApiEndpoint`), so
/// a named stage is reached behind its own segment while the stage that serves the api's root is
/// reached with none at all.
fn invoke_path(row: &Row, base: &str, call: &Call) -> String {
    if call.names_the_stage {
        return format!("{base}/{}{ROUTE_PATH}", row.stage_name);
    }
    format!("{base}{ROUTE_PATH}")
}

/// The sentence a refusal read off the connection carries, under the member these bodies state
/// it in.
fn sentence(answered: &Answered) -> String {
    answered
        .json()
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// How many of a row's calls satisfy `which`.
fn calls_where(row: &Row, which: impl Fn(&Call) -> bool) -> f64 {
    row.calls.iter().filter(|call| which(call)).count() as f64
}

/// RULE: the refusal a deployed HTTP api stage's `REQUEST` authorizer earns a request is both
/// observable and metered AT THE ADDRESS THE API PUBLISHED — the `403` its deny and the `401` its
/// absent identity source, each answered on a real connection to that address and each counted in
/// the stage's own `AWS/ApiGateway` series exactly like a request the route's backend answered,
/// with no backend-latency sample for the requests no backend answered.
///
/// The row whose stage is a NAMED one, reached behind its own path segment.
#[tokio::test(flavor = "multi_thread")]
async fn an_authorizers_refusal_is_answered_and_metered_at_a_named_stages_published_address() {
    driven(&ROWS[0]).await;
}

/// The same rule for the stage that serves the api's root, reached with no stage segment at all
/// as well as with its name spelled out — a row of its own, so a failure of either stage form is
/// reported on its own.
#[tokio::test(flavor = "multi_thread")]
async fn an_authorizers_refusal_is_answered_and_metered_at_the_root_stages_published_address() {
    driven(&ROWS[1]).await;
}

/// Drive one row: its api on an emulator of its own, its traffic at the address that api
/// published, and what the stage then published about it.
async fn driven(row: &Row) {
    let case = row.case;
    // One emulator per row, so each row's series hold exactly its own traffic.
    let (router, engine) = served_emulator();
    let function = "published-gate-and-backend";
    let function_arn = given_function(&router, &engine, case, function, GATE_AND_BACKEND).await;
    started(&router, case, function).await;
    let (api_id, authority, base) =
        given_gated_api(&router, case, &function_arn, row.stage_name).await;

    for (attempt, call) in row.calls.iter().enumerate() {
        let path = invoke_path(row, &base, call);
        let headers: Vec<(&str, &str)> = call
            .presents
            .map(|token| vec![(TOKEN_HEADER, token)])
            .unwrap_or_default();
        let answered = request(case, &authority, VERB, &path, &authority, &headers).await;
        assert_eq!(
            answered.status, call.status,
            "case {case:?}: expected call {attempt} presenting {:?} at {authority}{path} to be \
             answered {}, got {answered:?}",
            call.presents, call.status
        );
        match call.message {
            Some(expected) => assert_eq!(
                sentence(&answered),
                expected,
                "case {case:?}: expected call {attempt} to carry the refusal {expected:?}, got \
                 {answered:?}"
            ),
            None => assert_eq!(
                answered.body, BACKEND_BODY,
                "case {case:?}: expected call {attempt} to be answered by the route's own \
                 function, got {answered:?}"
            ),
        }
    }

    // What the stage published about all of it: both counters are published for every answered
    // request, so each series holds one observation per request and its `Sum` is how many of them
    // were of that class — the refused requests among them.
    let requests_made = row.calls.len() as f64;
    let client_errors = calls_where(row, |call| (400..500).contains(&call.status));
    let server_errors = calls_where(row, |call| (500..600).contains(&call.status));
    let reaching = calls_where(row, |call| call.reaches);
    let api_dimensions = vec![(API_ID, api_id.clone())];
    let stage_dimensions = vec![
        (API_ID, api_id.clone()),
        (STAGE, row.stage_name.to_string()),
    ];
    for (scope, dimensions) in [
        ("the api's own series", &api_dimensions),
        ("the stage's series", &stage_dimensions),
    ] {
        for (metric, expected) in [
            (COUNT, requests_made),
            (CLIENT_ERRORS, client_errors),
            (SERVER_ERRORS, server_errors),
        ] {
            let actual = total(&router, metric, dimensions).await;
            assert_eq!(
                actual,
                Some(expected),
                "case {case:?}: expected {scope} to hold {expected} in {metric} for traffic \
                 dialled at the published address, got {actual:?}"
            );
        }
        // The BACKEND's own latency is the one series a refused request contributes nothing to:
        // the refusals reached no integration at all, so the `SampleCount` is how many requests
        // one answered.
        let actual = samples(&router, INTEGRATION_LATENCY, dimensions).await;
        assert_eq!(
            actual,
            Some(reaching),
            "case {case:?}: expected {scope} to hold {reaching} {INTEGRATION_LATENCY} \
             observation(s), got {actual:?}"
        );
    }

    // WHICH series the api holds at all: the two stage-level sets and no route's, because this
    // stage asked for none — so the traffic that WAS delivered is dimensioned exactly this way.
    let held = series(&router, &api_id).await;
    let mut dimension_sets: Vec<Vec<(String, String)>> =
        held.iter().map(|(_, pairs)| pairs.clone()).collect();
    dimension_sets.sort();
    dimension_sets.dedup();
    let mut expected_dimension_sets = vec![pairs(&api_dimensions), pairs(&stage_dimensions)];
    expected_dimension_sets.sort();
    assert_eq!(
        dimension_sets, expected_dimension_sets,
        "case {case:?}: expected exactly the stage-level dimension sets, got {held:?}"
    );
}
