// SPDX-License-Identifier: CC0-1.0

//! The execution log `TestInvokeMethod` reports as a SEQUENCE OF LINES, and the steps it
//! states for the integration leg of the call and for the method's own request validator.
//!
//! The rule these cases assert, over a set of simulated invocations rather than one recorded
//! call:
//!
//! > An API Gateway execution log is a sequence of LINES, so it ends with the line break its
//! > last line ends with — a client that reads it line by line reads the last step like every
//! > other. The steps it states are the steps the service TOOK: the method's own request
//! > validator states that the payload it checked was ADMITTED, naming the content type the
//! > model was selected by; and an integration performed against an ENDPOINT states that
//! > call's own steps, in the order the call crossed them — the URI the request was addressed
//! > at, its payload after the integration's request transformation, that the request was
//! > carried there, the status the answer carried beside the latency of the call, the answer's
//! > headers, and its payload before the integration response mapped it. An integration
//! > answered from the api's OWN RECORDS reaches no endpoint, so it states only the two
//! > transformation points it did cross and no step of a call that was never made.
//!
//! What the rows span: the integration the simulation performs (a `MOCK` answered from the
//! api's records, an `HTTP_PROXY` whose answer IS the method response, and a standard `HTTP`
//! whose answer the integration's own responses map), and whether the method declares a
//! request validator that admits the payload, refuses it, or is not declared at all.
//!
//! Every case drives the real wire path — a `restJson1` request through the multi-service
//! router into the mounted service — through the crate's one wire-test harness ([`Gateway`]),
//! so what is asserted is what a client sees.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{
    deploy, json_template, method_response, mock_resource, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::stage_request_validation::{create_model, create_validator, order_schema, GOOD_BODY};
use crate::test_invoke_execution_log_shape::{reported_log, simulate, SEPARATOR};

/// The Region the backend's invoke host is addressed in.
const REGION: &str = "us-east-1";

/// The stage the BACKEND api is deployed to; the api under test is deployed to none.
const BACKEND_STAGE: &str = "back";

/// The step a validator that ADMITTED the payload states, naming the content type the model
/// was selected by.
const VALIDATED: &str = "Request validation succeeded for content type ";

/// The step a validator that REFUSED the payload states instead, naming that content type the
/// same way and carrying what the check found.
const REFUSED: &str = "Request body does not match model schema for content type ";

/// The step stating WHERE the integration request was addressed.
const ENDPOINT_URI: &str = "Endpoint request URI: ";

/// The step stating that the integration request was carried to that endpoint.
const SENDING: &str = "Sending request to ";

/// The step stating what the integration ANSWERED: its status and the latency of the call.
const RECEIVED: &str = "Received response. Status: ";

/// The step stating the headers that answer carried.
const ENDPOINT_RESPONSE_HEADERS: &str = "Endpoint response headers: ";

/// The two transformation points of the integration every performed call crosses.
const ENDPOINT_REQUEST_BODY: &str = "Endpoint request body after transformations: ";

/// See [`ENDPOINT_REQUEST_BODY`].
const ENDPOINT_RESPONSE_BODY: &str = "Endpoint response body before transformations: ";

/// The steps of `log`, in the order it states them: the opening line that names the invocation,
/// then one entry per stamped step with its instant and the separator taken off.
///
/// The log is a sequence of lines, so it ENDS with a line break and that break closes the last
/// step rather than opening an empty one — asserted here, because every case reads its steps
/// through this.
fn steps(log: &str, case: &str) -> Vec<String> {
    let stated = log.strip_suffix('\n').unwrap_or_else(|| {
        panic!("case {case}: expected the log to end with a line break, got {log:?}")
    });
    assert!(
        !stated.ends_with('\n'),
        "case {case}: expected one line break to end the log, got {log:?}"
    );
    stated
        .split('\n')
        .skip(1)
        .map(|line| {
            line.split_once(SEPARATOR)
                .unwrap_or_else(|| {
                    panic!("case {case}: expected every line to state an instant and a step, got {line:?}")
                })
                .1
                .to_string()
        })
        .collect()
}

/// Where the one step opening with `prefix` stands in `stated`, asserting there is exactly one.
fn at(stated: &[String], prefix: &str, case: &str) -> usize {
    let found: Vec<usize> = stated
        .iter()
        .enumerate()
        .filter(|(_, step)| step.starts_with(prefix))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case}: expected exactly one {prefix:?} step, got {found:?} in {stated:?}"
    );
    found[0]
}

/// Asserts that `stated` carries no step opening with `prefix`.
fn none_of(stated: &[String], prefix: &str, case: &str) {
    assert!(
        !stated.iter().any(|step| step.starts_with(prefix)),
        "case {case}: expected no {prefix:?} step, got {stated:?}"
    );
}

/// The backend api: one deployed `MOCK` route answering a body of its own, as its id.
async fn backend(gateway: &Gateway) -> String {
    let (api, root) = create_api(gateway, "test-invoke-leg-backend").await;
    mock_resource(
        gateway,
        &api,
        &root,
        "served",
        "GET",
        "200",
        json_template("{\"route\":\"served\"}"),
    )
    .await;
    deploy(gateway, &api, BACKEND_STAGE).await;
    api
}

/// The invoke URL of that backend's deployed route: the endpoint the method under test
/// integrates with.
fn backend_uri(api: &str) -> String {
    format!("https://{api}.execute-api.{REGION}.amazonaws.com/{BACKEND_STAGE}/served")
}

/// One resource of the api under test carrying `verb` with the integration `integration`, as
/// its resource id; `mapped` also declares the method response and the integration response
/// that MAP the integration's answer to it.
async fn method_with(
    gateway: &Gateway,
    api: &str,
    root: &str,
    path_part: &str,
    verb: &str,
    integration: Value,
    mapped: Option<Value>,
) -> String {
    let resource = resource_under(gateway, api, root, path_part).await;
    put_method(
        gateway,
        api,
        &resource,
        verb,
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(gateway, api, &resource, verb, integration).await;
    if let Some(mapped) = mapped {
        method_response(gateway, api, &resource, verb, "200", json!({})).await;
        let answer = gateway
            .call(
                "PUT",
                &format!(
                    "/restapis/{api}/resources/{resource}/methods/{verb}/integration/responses/200"
                ),
                Some(mapped),
            )
            .await;
        assert_eq!(
            answer.status, 201,
            "case PutIntegrationResponse({path_part}): expected 201, got {} with {:?}",
            answer.status, answer.body
        );
    }
    resource
}

/// RULE: an integration performed against an ENDPOINT states that call's own steps, in the
/// order the call crossed them; one answered from the api's own records states none of them.
#[tokio::test]
async fn the_log_states_the_endpoint_call_only_where_the_integration_addressed_one() {
    // The rows span the integration types that reach an endpoint — the proxy one, whose answer
    // IS the method response, and the standard one, whose answer the integration's own
    // responses map — beside the one answered from the api's own records.
    let rows: &[(&str, &str, Value, Option<Value>, bool)] = &[
        (
            "a proxy integration naming an endpoint",
            "proxied",
            json!({ "type": "HTTP_PROXY", "httpMethod": "GET" }),
            None,
            true,
        ),
        (
            "a standard integration naming an endpoint",
            "mapped",
            json!({ "type": "HTTP", "httpMethod": "GET" }),
            Some(json!({})),
            true,
        ),
        (
            "an integration answered from the api's own records",
            "mocked",
            json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
            }),
            Some(json!({
                "responseTemplates": { "application/json": "{\"status\":\"ACTIVE\"}" },
            })),
            false,
        ),
    ];

    let gateway = Gateway::new();
    let backend = backend(&gateway).await;
    let (api, root) = create_api(&gateway, "test-invoke-leg-subject").await;

    for (case, path_part, integration, mapped, addresses_endpoint) in rows {
        let mut integration = integration.clone();
        if *addresses_endpoint {
            integration["uri"] = json!(backend_uri(&backend));
        }
        let resource = method_with(
            &gateway,
            &api,
            &root,
            path_part,
            "GET",
            integration,
            mapped.clone(),
        )
        .await;
        let reported = simulate(
            &gateway,
            &api,
            &resource,
            "GET",
            json!({ "pathWithQueryString": format!("/{path_part}") }),
        )
        .await;
        let log = reported_log(&reported, case);
        let stated = steps(&log, case);

        // The two transformation points of the integration are crossed either way, so both are
        // stated whichever answered the call.
        let sent = at(&stated, ENDPOINT_REQUEST_BODY, case);
        let received = at(&stated, ENDPOINT_RESPONSE_BODY, case);
        assert!(
            sent < received,
            "case {case}: expected the request's payload stated before the answer's, got \
             {stated:?}"
        );
        if !*addresses_endpoint {
            // Nothing was put on a wire, so the log states no step of a call: no endpoint was
            // addressed, no request was sent to one and no answer came back from one.
            for absent in [ENDPOINT_URI, SENDING, RECEIVED, ENDPOINT_RESPONSE_HEADERS] {
                none_of(&stated, absent, case);
            }
            continue;
        }
        // The steps of the call that WAS made, in the order it crossed them.
        let uri = at(&stated, ENDPOINT_URI, case);
        let sending = at(&stated, SENDING, case);
        let answered = at(&stated, RECEIVED, case);
        let answered_headers = at(&stated, ENDPOINT_RESPONSE_HEADERS, case);
        assert!(
            uri < sent && sent < sending && sending < answered && answered < answered_headers
                && answered_headers < received,
            "case {case}: expected the endpoint's URI, the request's payload, the request being \
             sent, the answer's status, its headers and its payload in that order, got {stated:?}"
        );
        // Each of them names what it is about: the endpoint the request was addressed at, and
        // the status the answer carried beside the latency of the call in milliseconds.
        let addressed = backend_uri(&backend);
        assert_eq!(
            stated[uri],
            format!("{ENDPOINT_URI}{addressed}"),
            "case {case}: expected the step to name the endpoint, got {:?}",
            stated[uri]
        );
        assert_eq!(
            stated[sending],
            format!("{SENDING}{addressed}"),
            "case {case}: expected the step to name the endpoint, got {:?}",
            stated[sending]
        );
        let latency = stated[answered]
            .strip_prefix(&format!("{RECEIVED}200, Integration latency: "))
            .and_then(|stated| stated.strip_suffix(" ms"))
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: expected the answer's status and the call's latency, got {:?}",
                    stated[answered]
                )
            });
        assert!(
            latency.bytes().all(|byte| byte.is_ascii_digit()) && !latency.is_empty(),
            "case {case}: expected the latency in whole milliseconds, got {latency:?}"
        );
    }
}

/// RULE: the method's own request validator states that the payload it checked was ADMITTED,
/// naming the content type the model was selected by — and states no such step for a request it
/// refused or for a method that declares no validator.
#[tokio::test]
async fn the_log_states_the_validators_finding_for_a_payload_it_admitted() {
    // The rows span what the validator made of the request: a payload it admitted, one it
    // refused, and a method declaring no validator at all.
    let rows: &[(&str, &str, bool, &str, bool)] = &[
        (
            "a payload the validator admits",
            "admitted",
            true,
            GOOD_BODY,
            true,
        ),
        (
            "a payload the validator refuses",
            "refused",
            true,
            r#"{"id":"a1"}"#,
            false,
        ),
        (
            "a method declaring no validator",
            "unchecked",
            false,
            r#"{"id":"a1"}"#,
            false,
        ),
    ];

    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "test-invoke-leg-validator").await;
    create_model(&gateway, &api, "Order", order_schema()).await;
    let validator = create_validator(&gateway, &api, "body", true, false).await;

    for (case, path_part, validated, body, admitted) in rows {
        let resource = resource_under(&gateway, &api, &root, path_part).await;
        let mut method = json!({
            "authorizationType": "NONE",
            "requestModels": { "application/json": "Order" },
        });
        if *validated {
            method["requestValidatorId"] = json!(validator);
        }
        put_method(&gateway, &api, &resource, "POST", method).await;
        put_integration(
            &gateway,
            &api,
            &resource,
            "POST",
            json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
            }),
        )
        .await;
        method_response(&gateway, &api, &resource, "POST", "200", json!({})).await;
        let mapped = gateway
            .call(
                "PUT",
                &format!(
                    "/restapis/{api}/resources/{resource}/methods/POST/integration/responses/200"
                ),
                Some(json!({
                    "responseTemplates": { "application/json": "{\"status\":\"ACTIVE\"}" },
                })),
            )
            .await;
        assert_eq!(
            mapped.status, 201,
            "case {case}: expected PutIntegrationResponse to answer 201, got {} with {:?}",
            mapped.status, mapped.body
        );

        let reported = simulate(
            &gateway,
            &api,
            &resource,
            "POST",
            json!({
                "pathWithQueryString": format!("/{path_part}"),
                "headers": { "Content-Type": "application/json" },
                "body": body,
            }),
        )
        .await;
        let log = reported_log(&reported, case);
        let stated = steps(&log, case);
        if !*admitted {
            none_of(&stated, VALIDATED, case);
            if *validated {
                // A payload the validator REFUSED states the finding instead, naming the same
                // content type the same way: bare, as every step that names one does.
                let found = at(&stated, REFUSED, case);
                assert!(
                    stated[found].starts_with(&format!("{REFUSED}application/json: ")),
                    "case {case}: expected the finding to name the checked content type, got {:?}",
                    stated[found]
                );
            }
            continue;
        }
        // The step names the content type the model was selected by, and stands after the
        // payload it checked and before the integration it admitted the request to.
        let checked = at(&stated, VALIDATED, case);
        assert_eq!(
            stated[checked],
            format!("{VALIDATED}application/json"),
            "case {case}: expected the step to name the checked content type, got {:?}",
            stated[checked]
        );
        let payload = at(&stated, "Method request body before transformations: ", case);
        let integrated = at(&stated, ENDPOINT_REQUEST_BODY, case);
        assert!(
            payload < checked && checked < integrated,
            "case {case}: expected the validator's finding between the payload it checked and \
             the integration it admitted the request to, got {stated:?}"
        );
    }
}
