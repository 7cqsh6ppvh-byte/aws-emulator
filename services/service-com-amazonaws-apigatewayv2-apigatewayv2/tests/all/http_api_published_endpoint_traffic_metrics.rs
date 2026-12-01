// SPDX-License-Identifier: CC0-1.0

//! The series a deployed HTTP api stage publishes for traffic driven AT THE ADDRESS THE API
//! PUBLISHED, over a real connection to it.
//!
//! The rule under test, one level above the recorded case:
//!
//! > **`Api$ApiEndpoint` is "the URI of the API … the stage name is typically appended to this
//! > URI to form a complete path to a deployed API stage", so the value an HTTP api publishes
//! > is an address THIS EMULATOR ANSWERS ON — dialled exactly as it was handed over, with no
//! > name only somebody else's resolver could place — and a request made there with the stage
//! > name and route path appended is served by the stage's own records and counted in API
//! > Gateway's `AWS/ApiGateway` namespace exactly as the same request made at any other
//! > address the api is reached at: one `Count` observation, one `4xx` and one `5xx` which are
//! > 1 for a request whose status is in that class and 0 otherwise, under the api's own
//! > dimensions and under those with the serving `Stage` beside them — and again under the
//! > route's own `Method` and `Resource` dimensions when the serving stage asks for detailed
//! > metrics.**
//!
//! Why this suite exists beside `http_api_request_metrics`, which pins WHAT each request
//! contributes to which series: that suite drives its traffic in process, at the api's own
//! `execute-api` host, so it cannot see whether the value the control plane HANDED the client
//! is an address that client can dial at all. A client of this emulator has nothing but the
//! published value — it resolves none of AWS's names — so an `ApiEndpoint` naming a host
//! nothing here answers for makes every one of these series unreachable: no request is
//! delivered and no datapoint exists. This suite therefore reads `ApiEndpoint`, asserts it
//! names an address of this emulator (the loopback address its socket landed on, carrying the
//! port it landed on), DIALS it over a real TCP connection, and reads the series back through
//! CloudWatch's own readers.
//!
//! Three crates have to agree for that to hold — this service publishes the address, resolves
//! the stage and answers the request, the answer a route is served with belongs to a function
//! AWS Lambda holds and runs, and the store the datapoints land in is CloudWatch's — all three
//! on ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! The rows differ along what the rule generalises over: the STATUS CLASS the route answered
//! with (a success, a client error, a server error), how MANY requests each row drives, how
//! many of them land in each class, WHICH stage serves them and therefore how the client
//! builds the path (a named stage behind its own segment, and the stage that serves the api's
//! root, reached with no stage segment at all), and whether the serving stage asks for the
//! route's own series.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::http_api_backend_dispatch::given_ungranted_function;
use crate::http_api_request_metrics::{
    emulator, series, total, API_ID, CLIENT_ERRORS, COUNT, METHOD, RESOURCE, SERVER_ERRORS, STAGE,
};
use crate::published_invoke_socket_front_door::{given_api, request, Published};

/// The endpoint this emulator is taken to be served at, which is what makes it publish a
/// dialable address for an api's data plane at all: a well-formed authority nothing here dials,
/// because the socket the api is published on binds a loopback port of its OWN and that is the
/// address the api announces.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The verb every route below is deployed under and every request below is made with.
const VERB: &str = "GET";

/// The reserved stage "that serves an api's root", which a client reaches with no stage segment
/// at all as well as with its name spelled out.
const DEFAULT_STAGE: &str = "$default";

/// The three route paths the api serves. The handler behind them decides its status from the
/// path it was reached at, so one function serves the success, the client-error and the
/// server-error arm.
const SERVED_PATH: &str = "/ok";
const CLIENT_ERROR_PATH: &str = "/bad";
const SERVER_ERROR_PATH: &str = "/boom";

/// The route keys those paths are deployed as.
const ROUTE_KEYS: [&str; 3] = ["GET /ok", "GET /bad", "GET /boom"];

/// The handler every route fronts: the status it answers is read off the path, so a row's
/// expected class is produced by the route's BACKEND rather than decided by the gateway.
const HANDLER_SOURCE: &str = "import json\n\
                              def lambda_handler(event, context):\n\
                              \x20   path = event.get('rawPath') or ''\n\
                              \x20   status = 500 if 'boom' in path else (400 if 'bad' in path \
                              else 200)\n\
                              \x20   return {'statusCode': status,\n\
                              \x20           'headers': {'content-type': 'application/json'},\n\
                              \x20           'body': json.dumps({'path': path})}\n";

/// This service, AWS Lambda and CloudWatch on ONE engine, with this emulator taken to be SERVED
/// on a port — which is what makes an api publish a socket of its own rather than announcing the
/// endpoint a request arrived at.
fn served_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (mut router, engine) = emulator();
    router.set_url_base(EndpointUrl::parse(SERVED_AT).expect("a well-formed endpoint"));
    (router, engine)
}

/// One row: the stage that serves the traffic, whether it asks for the route's own series, and
/// the run of requests the row drives at the published address.
struct Row {
    case: &'static str,
    /// The stage the api is deployed to, which also decides how the client builds the path.
    stage_name: &'static str,
    /// Whether the stage's `DefaultRouteSettings` ask for detailed metrics, which is what adds
    /// each route's own `Method`/`Resource` series beside the stage's.
    detailed: bool,
    /// The requests the row drives, in order: the route path within the stage, and the status
    /// the answer read off the connection must carry.
    requests: &'static [(&'static str, u16)],
}

/// The rows: every status class, both stage forms, more than one request per row with a
/// different number per row, and both sides of the detailed-metrics opt-in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two requests a route served, on a named stage",
            stage_name: "live",
            detailed: false,
            requests: &[(SERVED_PATH, 200), (SERVED_PATH, 200)],
        },
        Row {
            case: "a route that answered the client-error class, beside one that served",
            stage_name: "live",
            detailed: false,
            requests: &[
                (CLIENT_ERROR_PATH, 400),
                (CLIENT_ERROR_PATH, 400),
                (SERVED_PATH, 200),
            ],
        },
        Row {
            case: "a route that answered the server-error class, beside one that served",
            stage_name: "live",
            detailed: false,
            requests: &[(SERVER_ERROR_PATH, 500), (SERVED_PATH, 200)],
        },
        Row {
            case: "the stage that serves the api's root, reached with no stage segment at all",
            stage_name: DEFAULT_STAGE,
            detailed: false,
            requests: &[
                (SERVED_PATH, 200),
                (SERVED_PATH, 200),
                (CLIENT_ERROR_PATH, 400),
                (SERVER_ERROR_PATH, 500),
            ],
        },
        Row {
            case: "a stage whose defaults ask for detailed metrics, over two routes",
            stage_name: "metered",
            detailed: true,
            requests: &[
                (SERVED_PATH, 200),
                (SERVED_PATH, 200),
                (SERVER_ERROR_PATH, 500),
            ],
        },
    ]
}

/// The stage this row creates: its name, auto-deploy, and the detailed-metrics opt-in on its
/// `DefaultRouteSettings`, which govern every route it states nothing of its own for.
fn stage_of(row: &Row) -> Value {
    let mut stage = json!({ "stageName": row.stage_name, "autoDeploy": true });
    if row.detailed {
        stage["defaultRouteSettings"] = json!({ "detailedMetricsEnabled": true });
    }
    stage
}

/// The path a client builds from the published value to reach `route_path` on this row's stage:
/// "the stage name is typically appended to this URI to form a complete path to a deployed API
/// stage" (`Api$ApiEndpoint`), so a NAMED stage is reached behind its own segment while the
/// stage that serves the api's root is reached with none at all.
fn invoke_path(row: &Row, published: &Published, route_path: &str) -> String {
    if row.stage_name == DEFAULT_STAGE {
        return format!("{}{route_path}", published.base);
    }
    format!("{}/{}{route_path}", published.base, row.stage_name)
}

/// The dimension pairs of a series, as the readers take them.
fn pairs(dimensions: &[(&str, String)]) -> Vec<(String, String)> {
    let mut held: Vec<(String, String)> = dimensions
        .iter()
        .map(|(name, value)| ((*name).to_string(), value.clone()))
        .collect();
    held.sort();
    held
}

/// How many of a row's requests landed in `class` — `4` for the client-error class and `5` for
/// the server-error one.
fn in_class(row: &Row, class: u16) -> f64 {
    row.requests
        .iter()
        .filter(|(_path, status)| status / 100 == class)
        .count() as f64
}

/// The route keys, in `Method`/`Resource` form, a row's requests reached, each with how many of
/// them reached it: a detailed-metrics stage publishes one series per route its traffic touched.
fn routes_touched(row: &Row) -> Vec<(&'static str, Vec<(&'static str, u16)>)> {
    let mut touched: Vec<(&'static str, Vec<(&'static str, u16)>)> = Vec::new();
    for (path, status) in row.requests {
        match touched.iter_mut().find(|(held, _)| held == path) {
            Some((_, requests)) => requests.push((path, *status)),
            None => touched.push((path, vec![(path, *status)])),
        }
    }
    touched
}

/// A request dialled at the address the api PUBLISHED reaches the deployed stage, and every
/// such request is counted in the stage's own series — under the route's `Method`/`Resource`
/// dimensions too, where the stage asked for them.
#[tokio::test]
async fn traffic_dialled_at_the_published_endpoint_is_counted_in_the_stages_series() {
    for row in rows() {
        let case = row.case;
        // One emulator per row, so each row's series hold exactly its own traffic.
        let (router, engine) = served_emulator();
        let function_name = "published-metric-source";
        let function_arn =
            given_ungranted_function(&router, &engine, case, function_name, HANDLER_SOURCE).await;
        // `given_api` asserts the published value for us: an `https` URI over the ADDRESS the
        // socket serving this plane landed on — a loopback address literal carrying the port it
        // landed on, which a client dials as given — with the api named behind the reserved
        // data-plane path. A value naming anything else is not an address this emulator answers
        // on, and every assertion below would then be about traffic that was never delivered.
        let published = given_api(
            &router,
            case,
            "published-metrics-api",
            function_name,
            &function_arn,
            &ROUTE_KEYS,
            stage_of(&row),
        )
        .await;

        for (attempt, (route_path, expected)) in row.requests.iter().enumerate() {
            let path = invoke_path(&row, &published, route_path);
            let answered = request(
                case,
                &published.authority,
                VERB,
                &path,
                &published.authority,
                &[],
            )
            .await;
            assert_eq!(
                answered.status, *expected,
                "case {case:?}: expected request {attempt} dialled at \
                 {}{path} to be answered {expected}, got {} {}",
                published.authority, answered.status, answered.body
            );
        }

        let answered = row.requests.len() as f64;
        let client_errors = in_class(&row, 4);
        let server_errors = in_class(&row, 5);

        // The stage-level series: the api alone, and the api with the stage that served.
        let api_dimensions = vec![(API_ID, published.api_id.clone())];
        let stage_dimensions = vec![
            (API_ID, published.api_id.clone()),
            (STAGE, row.stage_name.to_string()),
        ];
        let mut expected_dimension_sets =
            vec![pairs(&api_dimensions), pairs(&stage_dimensions)];
        for (scope, dimensions) in [
            ("the api's own series", &api_dimensions),
            ("the stage's series", &stage_dimensions),
        ] {
            for (metric, expected) in [
                (COUNT, answered),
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
        }

        // The route's own series, which exist exactly where the stage asked for them: one per
        // route the traffic touched, carrying that route's own share of the requests.
        for (route_path, requests) in routes_touched(&row) {
            let route_dimensions = vec![
                (API_ID, published.api_id.clone()),
                (STAGE, row.stage_name.to_string()),
                (METHOD, VERB.to_string()),
                (RESOURCE, route_path.to_string()),
            ];
            if !row.detailed {
                continue;
            }
            expected_dimension_sets.push(pairs(&route_dimensions));
            let reached = requests.len() as f64;
            let route_client_errors = requests
                .iter()
                .filter(|(_path, status)| status / 100 == 4)
                .count() as f64;
            let route_server_errors = requests
                .iter()
                .filter(|(_path, status)| status / 100 == 5)
                .count() as f64;
            for (metric, expected) in [
                (COUNT, reached),
                (CLIENT_ERRORS, route_client_errors),
                (SERVER_ERRORS, route_server_errors),
            ] {
                let actual = total(&router, metric, &route_dimensions).await;
                assert_eq!(
                    actual,
                    Some(expected),
                    "case {case:?}: expected the series of the route at {route_path:?} to hold \
                     {expected} in {metric}, got {actual:?}"
                );
            }
        }

        // WHICH series the api holds at all: the stage-level ones, and a route's only where the
        // stage asked for it — so a row that asked for none publishes no route series, and the
        // dimension sets of the traffic that WAS delivered are exactly these.
        let held = series(&router, &published.api_id).await;
        let mut dimension_sets: Vec<Vec<(String, String)>> =
            held.iter().map(|(_, pairs)| pairs.clone()).collect();
        dimension_sets.sort();
        dimension_sets.dedup();
        expected_dimension_sets.sort();
        expected_dimension_sets.dedup();
        assert_eq!(
            dimension_sets, expected_dimension_sets,
            "case {case:?}: expected exactly these dimension sets for the api, got {held:?}"
        );
    }
}
