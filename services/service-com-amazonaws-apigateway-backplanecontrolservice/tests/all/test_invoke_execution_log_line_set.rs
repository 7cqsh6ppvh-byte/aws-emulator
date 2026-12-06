// SPDX-License-Identifier: CC0-1.0

//! The LINE SET of the execution log `TestInvokeMethod` reports, and how that log states a
//! header map.
//!
//! The rule these cases assert, over a set of simulated invocations rather than one recorded
//! call:
//!
//! > An API Gateway execution log is a fixed sequence of steps — what the log is for, that the
//! > execution started, the verb and resource path, the method request's path parameters, query
//! > string, headers and body, the two transformation points of the integration call, then the
//! > method response's body and headers, how the execution ended and the status it completed
//! > with — and a HEADER MAP of any of those steps is stated AS A MAP,
//! > `{Name=value, Other=value}`, with the empty braces where the call carried none. The log
//! > states no step naming the integration's type, and no value of a header a caller's
//! > credential travels under. A call the method's own request validator REFUSED states that
//! > validator's finding where the integration's steps would have been, and no completed
//! > execution.
//!
//! What the rows span: how many headers the simulated request carries (none, one, several, a
//! repeated one carried in `multiValueHeaders`, and ones a credential travels under), the verb,
//! the parameters the request was made with, and whether the method's validator admitted the
//! request or refused it (and on which half, and how) — the log's line set turns on none of
//! them beyond that.
//!
//! Every case drives the real wire path — a `restJson1` request through the multi-service
//! router into the mounted service — through the crate's one wire-test harness ([`Gateway`]),
//! so what is asserted is what a client sees.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{put_integration, put_method};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::stage_request_validation::{create_model, create_validator, order_schema, GOOD_BODY};
use crate::test_invoke_execution_log_shape::{method_with, reported_log, simulate, SEPARATOR};

/// The steps a simulated invocation of a `MOCK` integration that ANSWERS states, in the order
/// the log states them. The first line of the log is the one line that is not a stamped step
/// (it names the invocation), so these are the steps after it.
///
/// The four transformation points of the call are among them, in the order the call crossed
/// them: the method request, the integration request the integration's own templates made of
/// it, the answer that came back, and the method response the integration response mapped.
const SERVED_STEPS: &[&str] = &[
    "Starting execution for request: ",
    "HTTP Method: ",
    "Method request path: ",
    "Method request query string: ",
    "Method request headers: ",
    "Method request body before transformations: ",
    "Endpoint request body after transformations: ",
    "Endpoint response body before transformations: ",
    "Method response body after transformations: ",
    "Method response headers: ",
    "Successfully completed execution",
    "Method completed with status: ",
];

/// What the log states in place of a value a caller's credential travels in, as the one line
/// builder of the service's execution log states it.
const WITHHELD: &str = "[TRUNCATED]";

/// The steps a simulated invocation the method's REQUEST VALIDATOR refused states, in order:
/// the validator's own finding stands where the integration's steps would have been, and the
/// log reports no completed execution, because none was.
const REFUSED_STEPS: &[&str] = &[
    "Starting execution for request: ",
    "HTTP Method: ",
    "Method request path: ",
    "Method request query string: ",
    "Method request headers: ",
    "Method request body before transformations: ",
    "", // the validator's finding, which the row itself states
    "Method response body after transformations: ",
    "Method response headers: ",
    "Method completed with status: ",
];

/// One row: the simulated request, and the header map its log must state.
struct Row {
    /// What makes this row its own case.
    case: &'static str,
    /// The path part of the resource this row stands its method up on.
    path_part: &'static str,
    /// The verb the method is put under.
    verb: &'static str,
    /// The `TestInvokeMethod` request.
    request: Value,
    /// The `Method request headers` map the log must state for it.
    headers: &'static str,
}

/// The steps of `log`, in order: every line after the opening one, with its stated instant and
/// the separator taken off. The log's own trailing line break is not a step.
fn steps(log: &str, case: &str) -> Vec<String> {
    log.strip_suffix('\n')
        .unwrap_or_else(|| {
            panic!("case {case}: expected the log to end with a line break, got {log:?}")
        })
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

/// The one step of `steps` opening with `prefix`.
fn step_at<'s>(steps: &'s [String], prefix: &str, case: &str) -> &'s str {
    let found: Vec<&String> = steps
        .iter()
        .filter(|step| step.starts_with(prefix))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case}: expected exactly one {prefix:?} step, got {found:?} in {steps:?}"
    );
    found[0].as_str()
}

#[tokio::test]
async fn a_simulated_invocation_states_the_services_line_set_with_its_header_maps() {
    let rows: &[Row] = &[
        Row {
            case: "a request carrying no header at all",
            path_part: "bare",
            verb: "GET",
            request: json!({ "pathWithQueryString": "/bare" }),
            headers: "{}",
        },
        Row {
            case: "a request carrying one header",
            path_part: "one-header",
            verb: "GET",
            request: json!({
                "pathWithQueryString": "/one-header?view=full",
                "headers": { "Accept": "application/json" },
            }),
            headers: "{Accept=application/json}",
        },
        Row {
            case: "a request carrying several headers",
            path_part: "headers",
            verb: "POST",
            request: json!({
                "pathWithQueryString": "/headers",
                "headers": {
                    "Content-Type": "application/json",
                    "Accept": "application/json",
                    "X-Trace-Source": "console",
                },
                "body": "{\"name\":\"analytics\"}",
            }),
            headers: "{Accept=application/json, Content-Type=application/json, \
                      X-Trace-Source=console}",
        },
        Row {
            case: "a request carrying a repeated header",
            path_part: "repeated",
            verb: "GET",
            request: json!({
                "pathWithQueryString": "/repeated",
                "multiValueHeaders": { "X-Forwarded-For": ["203.0.113.7", "198.51.100.2"] },
            }),
            // A single-valued read of a repeated header is its FIRST value, which is the value
            // the step states beside the name.
            headers: "{X-Forwarded-For=203.0.113.7}",
        },
        Row {
            case: "a request carrying headers a credential travels in",
            path_part: "signed",
            verb: "DELETE",
            request: json!({
                "pathWithQueryString": "/signed",
                "headers": {
                    "Authorization": "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101",
                    "X-Amz-Security-Token": "FwoGZXIvYXdzEBYaD",
                    "x-api-key": "9kd0sjf03jf0s9djf",
                    "Accept": "application/json",
                },
            }),
            headers: "{Accept=application/json, Authorization=[TRUNCATED], \
                      X-Amz-Security-Token=[TRUNCATED], x-api-key=[TRUNCATED]}",
        },
    ];

    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "test-invoke-log-line-set").await;

    for row in rows {
        let case = row.case;
        let resource = resource_under(&gateway, &api, &root, row.path_part).await;
        method_with(
            &gateway,
            &api,
            &resource,
            row.verb,
            json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
            }),
            Some(json!({
                "responseTemplates": { "application/json": "{\"status\":\"ACTIVE\"}" },
            })),
        )
        .await;
        let reported = simulate(&gateway, &api, &resource, row.verb, row.request.clone()).await;
        let log = reported_log(&reported, case);
        let stated = steps(&log, case);

        // The line set, in order: one step per entry of the service's own sequence and no
        // other step at all, so a client greps for the step it wants and finds it where the
        // service puts it.
        let openings: Vec<&str> = SERVED_STEPS.to_vec();
        assert_eq!(
            stated.len(),
            openings.len(),
            "case {case}: expected the {} steps of a served invocation, got {stated:?}",
            openings.len()
        );
        for (index, opening) in openings.iter().enumerate() {
            assert!(
                stated[index].starts_with(opening),
                "case {case}: expected step {index} to open with {opening:?}, got {:?} in \
                 {stated:?}",
                stated[index]
            );
        }
        // No step names the integration's type: it is not one of the steps the service's
        // execution log states.
        assert!(
            !stated.iter().any(|step| step.starts_with("Integration type")),
            "case {case}: expected no step naming the integration type, got {stated:?}"
        );
        // The header map, stated as a map.
        let headers = step_at(&stated, "Method request headers: ", case);
        assert_eq!(
            headers,
            format!("Method request headers: {}", row.headers),
            "case {case}: expected the request's header map, got {headers:?}"
        );
        // And no credential a caller supplied is in the log, under any step: what the request
        // carried in one of those names is stated as withheld.
        for (name, value) in [
            ("Authorization", "AWS4-HMAC-SHA256"),
            ("X-Amz-Security-Token", "FwoGZXIvYXdzEBYaD"),
            ("x-api-key", "9kd0sjf03jf0s9djf"),
        ] {
            if row
                .request
                .get("headers")
                .and_then(|headers| headers.get(name))
                .is_none()
            {
                continue;
            }
            assert!(
                log.contains(&format!("{name}={WITHHELD}")),
                "case {case}: expected {name:?} to be stated as withheld, got {log:?}"
            );
            assert!(
                !log.contains(value),
                "case {case}: expected no {name:?} value in the log, got {log:?}"
            );
        }
        // The response's headers are a map of the same form: the answer's media type and the
        // tracing header API Gateway attaches, each beside the value it carries.
        let response_headers = step_at(&stated, "Method response headers: ", case);
        let map = response_headers
            .strip_prefix("Method response headers: ")
            .unwrap_or_else(|| panic!("case {case}: expected a response header map, got {response_headers:?}"));
        assert!(
            map.starts_with('{') && map.ends_with('}'),
            "case {case}: expected the response headers as a map, got {map:?}"
        );
        assert!(
            map.contains("Content-Type=application/json"),
            "case {case}: expected the answer's media type in the map, got {map:?}"
        );
    }
}

#[tokio::test]
async fn a_simulated_invocation_the_validator_refuses_states_the_validators_finding() {
    // Rows differ along which half of the method's validator refused the request and how:
    // a payload missing a property the model requires, a payload whose property is of the
    // wrong type, a payload that is no JSON document at all, and a request missing a
    // parameter the method declares required.
    let rows: &[(&str, &str, Value, &str, &str)] = &[
        (
            "a payload missing a required property",
            "missing-property",
            json!({
                "pathWithQueryString": "/missing-property?tenant=acme",
                "headers": { "Content-Type": "application/json" },
                "body": r#"{"id":"a1"}"#,
            }),
            "Request body does not match model schema for content type application/json: ",
            "400",
        ),
        (
            "a payload whose property is of the wrong type",
            "wrong-type",
            json!({
                "pathWithQueryString": "/wrong-type?tenant=acme",
                "headers": { "Content-Type": "application/json" },
                "body": r#"{"id":"a1","qty":"two"}"#,
            }),
            "Request body does not match model schema for content type application/json: ",
            "400",
        ),
        (
            "a payload that is no JSON document",
            "not-json",
            json!({
                "pathWithQueryString": "/not-json?tenant=acme",
                "headers": { "Content-Type": "application/json" },
                "body": "not a document",
            }),
            "Request body does not match model schema for content type application/json: ",
            "400",
        ),
        (
            "a request missing a parameter the method declares required",
            "missing-parameter",
            json!({
                "pathWithQueryString": "/missing-parameter",
                "headers": { "Content-Type": "application/json" },
                "body": GOOD_BODY,
            }),
            "Missing required request parameters: [tenant]",
            "400",
        ),
    ];

    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "test-invoke-log-validator").await;
    create_model(&gateway, &api, "Order", order_schema()).await;
    let validator = create_validator(&gateway, &api, "both", true, true).await;

    for (case, path_part, request, finding, status) in rows {
        let resource = resource_under(&gateway, &api, &root, path_part).await;
        put_method(
            &gateway,
            &api,
            &resource,
            "POST",
            json!({
                "authorizationType": "NONE",
                "requestValidatorId": validator,
                "requestModels": { "application/json": "Order" },
                "requestParameters": { "method.request.querystring.tenant": true },
            }),
        )
        .await;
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

        let reported = simulate(&gateway, &api, &resource, "POST", request.clone()).await;
        let log = reported_log(&reported, case);
        let stated = steps(&log, case);
        assert_eq!(
            stated.len(),
            REFUSED_STEPS.len(),
            "case {case}: expected the {} steps of a refused invocation, got {stated:?}",
            REFUSED_STEPS.len()
        );
        for (index, opening) in REFUSED_STEPS.iter().enumerate() {
            let expected = if opening.is_empty() {
                (*finding).to_string()
            } else if *opening == "Method completed with status: " {
                format!("{opening}{status}")
            } else {
                (*opening).to_string()
            };
            assert!(
                stated[index].starts_with(&expected),
                "case {case}: expected step {index} to open with {expected:?}, got {:?} in \
                 {stated:?}",
                stated[index]
            );
        }
        // A refused call completed no execution, so the log states none: the step a served
        // invocation ends its account with is not there.
        assert!(
            !log.contains("Successfully completed execution"),
            "case {case}: expected no completed execution in the log of a refused call, got \
             {log:?}"
        );
    }
}
