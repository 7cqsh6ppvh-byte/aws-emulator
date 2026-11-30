// SPDX-License-Identifier: CC0-1.0

//! How an HTTP api reads the request TARGET of an invoke made at the address it published,
//! before it selects a route.
//!
//! RULE: **an HTTP api percent-decodes each segment of the request target exactly twice and
//! removes the segments that address nothing — the dot segments RFC 3986 §5.2.4 resolves away
//! and the EMPTY ones a repeated separator makes, except a trailing empty segment, which is
//! part of the path — before it matches a route key, and everything downstream of that match
//! (the route key selected, `rawPath`, `requestContext.http.path` and the `pathParameters`
//! captured off it) is that decoded, normalised path; a target a pass cannot read, because a
//! `%` begins no complete escape, is refused by the GATEWAY with `400`
//! `{"message":"Bad Request"}` and no invocation of the route's integration, while a target
//! nothing of the api serves is its `404` `{"message":"Not Found"}` — each refusal carrying
//! `application/json`, a `content-length` of the envelope's own bytes and the gateway's
//! request-id field, and no field of the integration's. The query string is NOT decoded:
//! `rawQueryString` carries it as the client wrote it, beside the decoded
//! `queryStringParameters`.**
//!
//! Why this suite exists beside `http_api_event_path.rs` (which owns WHICH path an event
//! reports) and the unit table in `service::invoke` (which owns the segment reading in
//! isolation): the contract is only observable END TO END, at the address the control plane
//! published, with the route's function actually running — a client writes a target, the
//! gateway decodes it, selects a route, captures parameters off it and hands them to a
//! backend, and the answer the client reads is what that backend saw. A target refused for a
//! malformed escape and a stage that never answers are indistinguishable to such a client, so
//! each row asserts the status, the envelope and the fields together.
//!
//! The rows span what the rule generalises over: how many escaped layers the target spells
//! (none, one, two, three), which escape it spells (a letter, the percent itself, the
//! separator), where the malformed escape appears (on the first pass and on the second), the
//! segments that address nothing (a self dot segment and a repeated separator) against the
//! trailing separator that does address one, the shape of the route key the path matches (a
//! literal, a path variable, the greedy remainder), a target no route matches at all, and a
//! query string carrying both an escaped space and an escaped separator.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{control, given_function, lambda_integration};
use crate::published_invoke_socket_front_door::{
    announced_parts, dialable_port, exchanged, member, request, served_emulator, Answered,
};
use crate::websocket_tls_transport::upgrade_to_tls;

/// The header the api's authorizer reads its identity source from, and the one token it
/// authorizes: every request below presents it, so what a row measures is the target reading
/// and never the gate in front of it.
const TOKEN_HEADER: &str = "x-token";
const TOKEN: &str = "let-me-in";

/// The response header the backend stamps its answer with, and the stamp itself: an answer
/// carrying it is one the FUNCTION produced, so a refusal carrying none is the gateway's own.
const PROBE_HEADER: &str = "x-probe";
const STAMP: &str = "stamped-by-the-backend";

/// The gateway's own refusals: the status, and the sentence its envelope carries.
const BAD_REQUEST: u16 = 400;
const BAD_REQUEST_MESSAGE: &str = "Bad Request";
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The media type every gateway envelope is served as.
const JSON: &str = "application/json";

/// The response field the gateway NAMES the request it answered in.
const REQUEST_ID_HEADER: &str = "apigw-requestid";

/// How long a row keeps asking while the gateway is still answering its own `500` for a
/// function whose runtime is starting, and how often it looks: generous, and bounding no
/// behaviour any row asserts on.
const ANSWER_WAIT: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The status the gateway answers for an integration that produced no response, which is what
/// a function whose runtime has not started yet is still answered with.
const INTEGRATION_FAULT: u16 = 500;

/// Every route key the api declares, and nothing else: no `$default` route and no root greedy
/// route, so a target none of these matches is one the api serves nothing at.
const ROUTE_KEYS: [&str; 6] = [
    "GET /items",
    "GET /items/{id}",
    "GET /pets/{proxy+}",
    "GET /a/b",
    "GET /b",
    "GET /q",
];

/// The backend every route fronts: it answers the stamp and a document naming what the event
/// handed it about the request's target, so every value a row asserts is the FUNCTION's
/// reading of the event rather than anything this emulator filled in.
const BACKEND: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   return {'statusCode': 200,\n\
     \x20           'headers': {'content-type': 'application/json',\n\
     \x20                       'x-probe': 'stamped-by-the-backend'},\n\
     \x20           'body': json.dumps({'routeKey': event.get('routeKey'),\n\
     \x20                               'rawPath': event.get('rawPath'),\n\
     \x20                               'path': event['requestContext']['http']['path'],\n\
     \x20                               'rawQueryString': event.get('rawQueryString'),\n\
     \x20                               'pathParameters': event.get('pathParameters') or {},\n\
     \x20                               'queryStringParameters':\n\
     \x20                                   event.get('queryStringParameters') or {}})}\n";

/// The authorizer every route is gated by: a simple response that authorizes exactly the one
/// token the rows present.
const GATE: &str = "def lambda_handler(event, context):\n\
     \x20   return {'isAuthorized': event['headers'].get('x-token') == 'let-me-in'}\n";

/// The same gate for an authorizer whose identity source is the `Authorization` field, which is
/// where a client puts the token a Lambda authorizer reads.
const AUTHORIZATION_GATE: &str = "def lambda_handler(event, context):\n\
     \x20   return {'isAuthorized': event['headers'].get('authorization') == 'let-me-in'}\n";

/// What one row expects of the answer.
enum Expected {
    /// The route's integration answered: the route key it selected, the path the event
    /// reported as `rawPath` and as `requestContext.http.path`, the parameters captured off
    /// it, the query string as the client wrote it, and the decoded query parameters.
    Served {
        route_key: &'static str,
        raw_path: &'static str,
        path_parameters: Value,
        raw_query: &'static str,
        query_parameters: Value,
    },
    /// The GATEWAY answered: this status and this sentence, with no field of the integration's
    /// on the answer.
    Refused { status: u16, message: &'static str },
}

/// One row: the target the client writes within the stage, and what the api answers for it.
struct Row {
    case: &'static str,
    target: &'static str,
    expected: Expected,
}

/// A served row's expectation, with no query string involved.
fn served(route_key: &'static str, raw_path: &'static str, path_parameters: Value) -> Expected {
    Expected::Served {
        route_key,
        raw_path,
        path_parameters,
        raw_query: "",
        query_parameters: json!({}),
    }
}

/// The table every assertion below is driven from.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a literal route key, nothing escaped",
            target: "/items",
            expected: served("GET /items", "/items", json!({})),
        },
        Row {
            case: "one escaped layer, which the first pass decodes",
            target: "/items/a%41b",
            expected: served("GET /items/{id}", "/items/aAb", json!({ "id": "aAb" })),
        },
        Row {
            case: "two escaped layers, which the second pass decodes to the same text",
            target: "/items/a%2541b",
            expected: served("GET /items/{id}", "/items/aAb", json!({ "id": "aAb" })),
        },
        Row {
            case: "three escaped layers, whose innermost escape stays literal text",
            target: "/items/a%252541b",
            expected: served("GET /items/{id}", "/items/a%41b", json!({ "id": "a%41b" })),
        },
        Row {
            case: "an escaped percent, which both passes read and leaves the percent as text",
            target: "/items/a%2525b",
            expected: served("GET /items/{id}", "/items/a%b", json!({ "id": "a%b" })),
        },
        Row {
            case: "a malformed escape the second pass meets",
            target: "/items/a%25b",
            expected: Expected::Refused {
                status: BAD_REQUEST,
                message: BAD_REQUEST_MESSAGE,
            },
        },
        Row {
            case: "a malformed escape the first pass meets",
            target: "/items/a%zzb",
            expected: Expected::Refused {
                status: BAD_REQUEST,
                message: BAD_REQUEST_MESSAGE,
            },
        },
        Row {
            case: "an escaped separator, which separates no segment",
            target: "/pets/a%2Fb%2Fc",
            expected: served(
                "GET /pets/{proxy+}",
                "/pets/a/b/c",
                json!({ "proxy": "a/b/c" }),
            ),
        },
        Row {
            case: "a trailing separator, which is a segment of its own",
            target: "/items/",
            expected: served("GET /items/{id}", "/items/", json!({ "id": "" })),
        },
        Row {
            case: "a self dot segment, which addresses the path it stands in",
            target: "/a/./b",
            expected: served("GET /a/b", "/a/b", json!({})),
        },
        Row {
            case: "a repeated separator, whose empty segment addresses nothing",
            target: "/a//b",
            expected: served("GET /a/b", "/a/b", json!({})),
        },
        Row {
            case: "a parent dot segment, which takes the segment ahead of it with it",
            target: "/a/../b",
            expected: served("GET /b", "/b", json!({})),
        },
        Row {
            case: "a target no route key of the api matches",
            target: "/nothing",
            expected: Expected::Refused {
                status: NOT_FOUND,
                message: NOT_FOUND_MESSAGE,
            },
        },
        Row {
            case: "a query string carrying an escaped space and an escaped separator",
            target: "/q?a%20b=c%2Fd",
            expected: Expected::Served {
                route_key: "GET /q",
                raw_path: "/q",
                path_parameters: json!({}),
                raw_query: "a%20b=c%2Fd",
                query_parameters: json!({ "a b": "c/d" }),
            },
        },
    ]
}

/// The api every row is served by, with its published address.
struct Api {
    authority: String,
    base: String,
}

/// Create the api the rows are measured against: one `AWS_PROXY` integration over the backend,
/// one `REQUEST` authorizer over the gate, [`ROUTE_KEYS`] behind that authorizer, and the
/// `$default` stage with auto-deploy on — the stage that serves the api's root.
async fn given_api(
    emulator: &MultiServiceRouter,
    case: &str,
    backend: &str,
    gate: &str,
    token_header: &str,
) -> Api {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "target-decoding", "protocolType": "HTTP" })),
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
        Some(lambda_integration(backend, "2.0")),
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
            "name": "gate",
            "authorizerType": "REQUEST",
            "authorizerUri": format!(
                "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/{gate}/invocations"
            ),
            "authorizerPayloadFormatVersion": "2.0",
            "enableSimpleResponses": true,
            "authorizerResultTtlInSeconds": 300,
            "identitySource": [format!("$request.header.{token_header}")]
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateAuthorizer answered {status} {authorizer}"
    );
    let authorizer_id = member(case, &authorizer, "authorizerId");

    for route_key in ROUTE_KEYS {
        let (status, route) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key,
                "target": format!("integrations/{integration_id}"),
                "authorizationType": "CUSTOM",
                "authorizerId": authorizer_id
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute {route_key:?} answered {status} {route}"
        );
    }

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

    // The six keys and only those six are what the api serves, which is the precondition every
    // row below reads: a target matching none of them is one the api holds nothing for.
    let (status, routes) = control(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/routes"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetRoutes answered {status} {routes}"
    );
    let mut reported: Vec<String> = routes
        .get("items")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|route| route.get("routeKey").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    reported.sort();
    let mut declared: Vec<String> = ROUTE_KEYS.iter().map(|key| key.to_string()).collect();
    declared.sort();
    assert_eq!(
        reported, declared,
        "case {case:?}: expected GetRoutes to report exactly the declared keys, got {routes}"
    );

    let (authority, base) = announced_parts(case, &api_id, &announced);
    Api { authority, base }
}

/// One `GET` of `target` at the address the api published, presenting the authorizer's token,
/// asked again while the gateway is still answering its own `500` for a function whose runtime
/// is starting.
///
/// The wait is for an ANSWER the gateway computed rather than for a runtime to start, and
/// nothing here asserts on the clock.
async fn answered(case: &str, api: &Api, target: &str) -> Answered {
    let path = format!("{}{target}", api.base);
    let deadline = Instant::now() + ANSWER_WAIT;
    loop {
        let answer = request(
            case,
            &api.authority,
            "GET",
            &path,
            &api.authority,
            &[(TOKEN_HEADER, TOKEN)],
        )
        .await;
        if answer.status != INTEGRATION_FAULT || Instant::now() >= deadline {
            return answer;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The member `name` of the document the backend answered.
fn reported(case: &str, answer: &Answered, name: &str) -> Value {
    answer
        .json()
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the backend's answer names no {name}: {answer:?}"))
}

/// One `GET` of `target` at the address the api published, over the ENCRYPTED half of that one
/// address: the client negotiates TLS first, which is what a client dialling the `https` URL
/// the control plane published does, and writes the same request over it.
async fn answered_over_tls(case: &str, api: &Api, target: &str) -> Answered {
    let path = format!("{}{target}", api.base);
    let port = dialable_port(case, &api.authority);
    let stream = tokio::time::timeout(
        ANSWER_WAIT,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| panic!("case {case:?}: {} did not accept a connection", api.authority))
    .unwrap_or_else(|error| {
        panic!(
            "case {case:?}: {} refused a connection: {error}",
            api.authority
        )
    });
    let encrypted = upgrade_to_tls(stream).await;
    exchanged(
        case,
        encrypted,
        &api.authority,
        "GET",
        &path,
        &api.authority,
        &[(TOKEN_HEADER, TOKEN)],
        "",
    )
    .await
}

/// RULE (the whole contract, at the address the api published): every row's target is read as
/// the rule states — decoded twice, normalised, matched, captured — or refused by the gateway
/// in its own envelope.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_target_is_decoded_twice_and_normalised_before_a_route_is_selected() {
    let (emulator, engine) = served_emulator();
    let setup = "the api every row is served by";
    let backend = given_function(&emulator, &engine, setup, "target-backend", BACKEND).await;
    let gate = given_function(&emulator, &engine, setup, "target-gate", GATE).await;
    let api = given_api(&emulator, setup, &backend, &gate, TOKEN_HEADER).await;

    for row in rows() {
        let case = row.case;
        let answer = answered(case, &api, row.target).await;
        match row.expected {
            Expected::Served {
                route_key,
                raw_path,
                path_parameters,
                raw_query,
                query_parameters,
            } => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected the route's integration to answer {:?}, got {} {}",
                    row.target, answer.status, answer.body
                );
                assert_eq!(
                    answer.field(PROBE_HEADER),
                    Some(STAMP),
                    "case {case:?}: expected the backend's own stamp on the answer, got {answer:?}"
                );
                assert_eq!(
                    reported(case, &answer, "routeKey"),
                    json!(route_key),
                    "case {case:?}: expected the route key {route_key:?} to have been selected, \
                     got {}",
                    answer.body
                );
                for member in ["rawPath", "path"] {
                    assert_eq!(
                        reported(case, &answer, member),
                        json!(raw_path),
                        "case {case:?}: expected {member} {raw_path:?}, got {}",
                        answer.body
                    );
                }
                assert_eq!(
                    reported(case, &answer, "pathParameters"),
                    path_parameters,
                    "case {case:?}: expected the parameters {path_parameters} captured off the \
                     decoded path, got {}",
                    answer.body
                );
                assert_eq!(
                    reported(case, &answer, "rawQueryString"),
                    json!(raw_query),
                    "case {case:?}: expected the query string as the client wrote it \
                     ({raw_query:?}), got {}",
                    answer.body
                );
                assert_eq!(
                    reported(case, &answer, "queryStringParameters"),
                    query_parameters,
                    "case {case:?}: expected the decoded query parameters {query_parameters}, \
                     got {}",
                    answer.body
                );
                // A client FRAMES an answer by what the answer says its length is, so the
                // integration's own document is served under a `content-length` of its own
                // bytes and under no chunked encoding: an answer a minimal HTTP client cannot
                // frame is one it waits for forever.
                assert_eq!(
                    answer.field("content-length"),
                    Some(answer.body.len().to_string().as_str()),
                    "case {case:?}: expected a content-length of the document's own bytes, got \
                     {answer:?}"
                );
                assert_eq!(
                    answer.field("transfer-encoding"),
                    None,
                    "case {case:?}: expected the document framed by its length, got {answer:?}"
                );
            }
            Expected::Refused { status, message } => {
                assert_eq!(
                    answer.status, status,
                    "case {case:?}: expected the gateway's own {status} for {:?}, got {} {}",
                    row.target, answer.status, answer.body
                );
                assert_eq!(
                    answer.body,
                    format!("{{\"message\":\"{message}\"}}"),
                    "case {case:?}: expected the gateway's own envelope, got {}",
                    answer.body
                );
                assert_eq!(
                    answer.field("content-type"),
                    Some(JSON),
                    "case {case:?}: expected the envelope served as {JSON}, got {answer:?}"
                );
                assert_eq!(
                    answer.field("content-length"),
                    Some(answer.body.len().to_string().as_str()),
                    "case {case:?}: expected a content-length of the envelope's own bytes, got \
                     {answer:?}"
                );
                assert!(
                    answer.field(REQUEST_ID_HEADER).is_some_and(|id| !id.is_empty()),
                    "case {case:?}: expected the gateway to name the request it refused, got \
                     {answer:?}"
                );
                assert_eq!(
                    answer.field(PROBE_HEADER),
                    None,
                    "case {case:?}: a refusal the gateway made must carry no field of the \
                     integration's, got {answer:?}"
                );
            }
        }
    }
}

/// RULE (the same contract on an emulator that VERIFIES request signatures): the reading of the
/// target is the same for a request whose authorizer takes its identity source from the
/// `Authorization` field — the token a `REQUEST` authorizer is handed is the authorizer's input,
/// not a credential this emulator verifies, so a request carrying one is served by the route it
/// addresses rather than refused by the front door.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_in_the_authorization_field_is_the_authorizers_input_on_a_verifying_emulator() {
    let (mut emulator, engine) = served_emulator();
    let setup = "the api whose authorizer reads the Authorization field";
    let backend = given_function(&emulator, &engine, setup, "verified-backend", BACKEND).await;
    let gate = given_function(&emulator, &engine, setup, "verified-gate", AUTHORIZATION_GATE).await;
    let api = given_api(&emulator, setup, &backend, &gate, "authorization").await;

    // From here on the SAME emulator verifies request signatures, as it does when it is started
    // with request authentication on — which the control plane of this very emulator shows by
    // refusing the unsigned call the setup above was made with.
    emulator.set_request_authentication(true);
    let (status, refused) = control(&emulator, "GET", "/v2/apis", None).await;
    assert_eq!(
        status, 403,
        "case {setup:?}: a verifying emulator must refuse the setup's own unsigned credential, \
         got {status} {refused}"
    );

    let case = "a bearer-shaped token in the Authorization field";
    let path = format!("{}/items", api.base);
    let deadline = Instant::now() + ANSWER_WAIT;
    let mut answer = request(
        case,
        &api.authority,
        "GET",
        &path,
        &api.authority,
        &[("authorization", TOKEN)],
    )
    .await;
    while answer.status == INTEGRATION_FAULT && Instant::now() < deadline {
        tokio::time::sleep(LOOK_INTERVAL).await;
        answer = request(
            case,
            &api.authority,
            "GET",
            &path,
            &api.authority,
            &[("authorization", TOKEN)],
        )
        .await;
    }
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the route's integration to answer, got {} {}",
        answer.status, answer.body
    );
    assert_eq!(
        reported(case, &answer, "rawPath"),
        json!("/items"),
        "case {case:?}: expected the decoded path, got {}",
        answer.body
    );
}

/// RULE (the same contract over the ENCRYPTED half of the one published address): a client that
/// negotiates TLS first — which is what dialling the `https` URL the control plane published
/// means — reads the same reading of the target, because the encryption is negotiated in band
/// and decides nothing about the request.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_target_reading_reaches_a_client_that_negotiated_tls_first() {
    let (emulator, engine) = served_emulator();
    let setup = "the api the encrypted rows are served by";
    let backend = given_function(&emulator, &engine, setup, "tls-target-backend", BACKEND).await;
    let gate = given_function(&emulator, &engine, setup, "tls-target-gate", GATE).await;
    let api = given_api(&emulator, setup, &backend, &gate, TOKEN_HEADER).await;

    // The rows the transport can change nothing about, one of each kind the plaintext table
    // holds: a served literal, a target whose escapes both passes read, one the gateway refuses,
    // and one the api serves nothing for.
    let rows: [(&str, &str, u16, &str); 4] = [
        ("a literal route key", "/items", 200, "/items"),
        ("two escaped layers", "/items/a%2541b", 200, "/items/aAb"),
        ("a malformed escape", "/items/a%25b", BAD_REQUEST, ""),
        ("a target no route matches", "/nothing", NOT_FOUND, ""),
    ];
    for (case, target, status, raw_path) in rows {
        // The first answer over the encrypted half may still be the gateway's own `500` while
        // the backend's runtime is starting, exactly as it may in the clear.
        let deadline = Instant::now() + ANSWER_WAIT;
        let mut answer = answered_over_tls(case, &api, target).await;
        while answer.status == INTEGRATION_FAULT && Instant::now() < deadline {
            tokio::time::sleep(LOOK_INTERVAL).await;
            answer = answered_over_tls(case, &api, target).await;
        }
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status} over TLS for {target:?}, got {} {}",
            answer.status, answer.body
        );
        if status == 200 {
            assert_eq!(
                reported(case, &answer, "rawPath"),
                json!(raw_path),
                "case {case:?}: expected rawPath {raw_path:?} over TLS, got {}",
                answer.body
            );
            assert_eq!(
                answer.field(PROBE_HEADER),
                Some(STAMP),
                "case {case:?}: expected the backend's own stamp over TLS, got {answer:?}"
            );
        } else {
            assert!(
                answer.field(REQUEST_ID_HEADER).is_some_and(|id| !id.is_empty()),
                "case {case:?}: expected the gateway to name the request it refused over TLS, \
                 got {answer:?}"
            );
        }
    }
}
