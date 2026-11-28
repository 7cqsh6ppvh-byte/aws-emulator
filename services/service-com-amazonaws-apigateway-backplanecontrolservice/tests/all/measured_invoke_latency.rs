// SPDX-License-Identifier: CC0-1.0

//! The LATENCY a simulated invocation reports: `TestInvokeMethod`'s `latency` member,
//! asserted on the wire.
//!
//! The RULE under test, one level above the recorded case:
//!
//! > A member that reports how long work this service PERFORMED took, in milliseconds,
//! > carries the MEASURED elapsed time of that work expressed in the whole milliseconds it
//! > ran in — so work that ran reports at least the one millisecond it ran inside, never the
//! > zero the member carries when nothing ran, and never more than the call it was measured
//! > inside took.
//!
//! `TestInvokeMethodResponse$latency` is "the execution latency, in ms, of the test invoke
//! request" (`smithy_query(query="doc", shape="TestInvokeMethodResponse",
//! member="latency")`), so it is the simulation's own measured duration: the emulator
//! performs that simulation in process and regularly finishes it inside a single
//! millisecond, which truncated towards zero would report an invocation that DID run as
//! having taken no time at all.
//!
//! The rows differ along what the rule generalises over — how much work the one invocation
//! does, which is the only thing a measurement of it can turn on: the size of the body the
//! simulated request carries, the size of the body the integration renders, how many
//! headers and query parameters the call carries, the verb the method was put under, and
//! whether the integration could be PERFORMED at all (an invocation answered through the
//! API's own gateway response ran just as much as one an integration answered).
//!
//! The reporting rule itself — which whole millisecond a measured span is reported as — is
//! pinned beside the one reading of it, in `crate::state::measured_duration`'s own tests;
//! these cases pin what a client reads off the wire. Every case drives the real wire path —
//! a `restJson1` request through the multi-service router into the mounted service —
//! through the crate's one wire-test harness ([`Gateway`]).

use std::time::Instant;

use serde_json::{json, Value};

use crate::integration_response::put_integration_response;
use crate::method_integration::{put_integration, put_method};
use crate::method_response::put_method_response;
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::test_invoke_method::test_invoke;

/// A millisecond in nanoseconds, for the test's OWN reading of an elapsed span: spelled out
/// here rather than taken from the service, so the bound each case holds the reported
/// latency to is computed independently of the code that reports it.
const NANOS_PER_MILLI: u128 = 1_000_000;

/// The least a measured span that ELAPSED may be reported as: the millisecond it ran in.
const AT_LEAST: i64 = 1;

/// One row: a configuration to simulate an invocation against, and the request to simulate.
struct Invocation {
    /// What makes this row its own case.
    case: &'static str,
    /// The path part of the resource this row stands its method up on.
    path_part: &'static str,
    /// The verb the method is put under, which is also the verb the simulation addresses.
    verb: &'static str,
    /// The `PutIntegration` request the method carries.
    integration: Value,
    /// The `PutIntegrationResponse` request for status `200`, where the row has one.
    integration_response: Option<Value>,
    /// The simulated request `TestInvokeMethod` is called with.
    request: Value,
    /// The status the simulated response carries, which says whether the integration could
    /// be performed — either way the invocation RAN and reports its latency.
    status: i64,
}

/// A body of `bytes` characters, as a JSON string member's worth of text: what makes one
/// row's invocation carry more to transform than another's.
fn sized_body(bytes: usize) -> String {
    json!({ "payload": "x".repeat(bytes) }).to_string()
}

/// The rows every assertion below runs over.
fn invocations() -> Vec<Invocation> {
    /// The larger payload the rows that carry one use: big enough that the invocation has
    /// real work to do, small enough to stay far inside the bounds this control plane holds
    /// a stored template and a simulated body to.
    const LARGE: usize = 8 * 1024;

    vec![
        Invocation {
            case: "a mock rendering a small body",
            path_part: "small",
            verb: "GET",
            integration: json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" }
            }),
            integration_response: Some(json!({
                "responseTemplates": { "application/json": "{\"ok\":true}" }
            })),
            request: json!({ "headers": { "Content-Type": "application/json" } }),
            status: 200,
        },
        Invocation {
            case: "a mock rendering a large body",
            path_part: "large-answer",
            verb: "GET",
            integration: json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" }
            }),
            integration_response: Some(json!({
                "responseTemplates": { "application/json": sized_body(LARGE) }
            })),
            request: json!({ "headers": { "Content-Type": "application/json" } }),
            status: 200,
        },
        Invocation {
            case: "a simulated request carrying a large body",
            path_part: "large-request",
            verb: "POST",
            integration: json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" }
            }),
            integration_response: Some(json!({
                "responseTemplates": { "application/json": "{\"ok\":true}" }
            })),
            request: json!({
                "headers": { "Content-Type": "application/json" },
                "body": sized_body(LARGE)
            }),
            status: 200,
        },
        Invocation {
            case: "a call carrying many headers and query parameters",
            path_part: "many-parameters",
            verb: "PUT",
            integration: json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": "{\"statusCode\": 200}" }
            }),
            integration_response: Some(json!({
                "responseTemplates": { "application/json": "{\"ok\":true}" }
            })),
            request: json!({
                "headers": {
                    "Content-Type": "application/json",
                    "X-One": "1",
                    "X-Two": "2",
                    "X-Three": "3",
                    "X-Four": "4"
                },
                "pathWithQueryString": "/many-parameters?a=1&b=2&c=3&d=4&e=5"
            }),
            status: 200,
        },
        Invocation {
            case: "an invocation whose integration cannot be performed",
            path_part: "unservable",
            verb: "GET",
            integration: json!({ "type": "MOCK" }),
            // No response is selected for the result the mock produced, so the call is
            // answered through the API's `API_CONFIGURATION_ERROR` gateway response — the
            // simulation ran all the same.
            integration_response: Some(json!({ "selectionPattern": "4\\d\\d" })),
            request: json!({}),
            status: 500,
        },
    ]
}

/// Stand `row`'s method up and answer the resource it lives on.
async fn configured(gateway: &Gateway, api: &str, root: &str, row: &Invocation) -> String {
    let case = row.case;
    let resource = resource_under(gateway, api, root, row.path_part).await;
    put_method(gateway, api, &resource, row.verb).await;
    let answer = put_integration(gateway, api, &resource, row.verb, row.integration.clone()).await;
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected 201 from PutIntegration, got {} with {:?}",
        answer.status, answer.body
    );
    if let Some(integration_response) = &row.integration_response {
        let answer = put_method_response(gateway, api, &resource, row.verb, "200", json!({})).await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected 201 from PutMethodResponse, got {} with {:?}",
            answer.status, answer.body
        );
        let answer = put_integration_response(
            gateway,
            api,
            &resource,
            row.verb,
            "200",
            integration_response.clone(),
        )
        .await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected 201 from PutIntegrationResponse, got {} with {:?}",
            answer.status, answer.body
        );
    }
    resource
}

#[tokio::test]
async fn a_simulated_invocation_reports_the_whole_milliseconds_it_ran_in() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "measured-invoke-latency").await;

    for row in &invocations() {
        let case = row.case;
        let resource = configured(&gateway, &api, &root, row).await;

        // The call is measured from OUTSIDE it too, so each case holds the reported latency
        // to the span it was measured inside: the simulation happens within this one
        // request, so a reported figure larger than the whole request took was not measured
        // over it. Both spans are read in the same whole milliseconds, and nothing here
        // turns on how long either takes.
        let started = Instant::now();
        let simulated = test_invoke(&gateway, &api, &resource, row.verb, row.request.clone()).await;
        let whole_call = Instant::now().saturating_duration_since(started);
        let at_most = i64::try_from(whole_call.as_nanos().div_ceil(NANOS_PER_MILLI))
            .unwrap_or(i64::MAX)
            .max(AT_LEAST);

        assert_eq!(
            simulated.http_status, 200,
            "case {case:?}: expected the operation to answer 200, got {} with {:?}",
            simulated.http_status, simulated.body
        );
        assert_eq!(
            simulated.status(),
            row.status,
            "case {case:?}: expected simulated status {}, got {:?}",
            row.status,
            simulated.body
        );
        // `latency` is modelled a `Long`, so a whole number of milliseconds is what the
        // member carries at all.
        let latency = simulated
            .body
            .get("latency")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a whole-number latency, got {:?}", simulated.body)
            });
        assert!(
            latency >= AT_LEAST,
            "case {case:?}: expected an invocation that ran to report at least {AT_LEAST} ms, \
             got {latency}"
        );
        assert!(
            latency <= at_most,
            "case {case:?}: expected the reported latency to be the span the invocation ran \
             in, which cannot exceed the {at_most} ms the whole call took, got {latency}"
        );
    }
}

#[tokio::test]
async fn every_simulation_of_one_method_reports_its_own_measurement() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "measured-invoke-latency-repeated").await;
    let row = &invocations()[0];
    let resource = configured(&gateway, &api, &root, row).await;

    // Each call is measured on its own: the member is not a value stamped on the method's
    // records once, so simulating the SAME method again reports that call's own span — at
    // least the millisecond it ran in, and no more than that call took.
    for attempt in 0..4 {
        let case = format!("{} (attempt {attempt})", row.case);
        let started = Instant::now();
        let simulated = test_invoke(&gateway, &api, &resource, row.verb, row.request.clone()).await;
        let whole_call = Instant::now().saturating_duration_since(started);
        let at_most = i64::try_from(whole_call.as_nanos().div_ceil(NANOS_PER_MILLI))
            .unwrap_or(i64::MAX)
            .max(AT_LEAST);
        let latency = simulated
            .body
            .get("latency")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a whole-number latency, got {:?}", simulated.body)
            });
        assert!(
            (AT_LEAST..=at_most).contains(&latency),
            "case {case:?}: expected a measurement between {AT_LEAST} and {at_most} ms, got \
             {latency}"
        );
    }
}
