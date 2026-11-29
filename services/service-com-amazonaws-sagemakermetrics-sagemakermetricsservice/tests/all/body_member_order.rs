// SPDX-License-Identifier: CC0-1.0

//! WHICH of several offending values this service's deserialization refusal names.
//!
//! RULE: a request body carrying more than one value the member it is bound to cannot be read
//! from is refused for the value the request carries FIRST — the order the body's own text
//! declares its members in, which is the order the codec reads them in — so one request earns
//! one sentence, whatever the keys spell and however the body was read into memory.
//!
//! The two passes of the envelope keep their own stated order (the body's own top level, then
//! the item bound, then the items of a batch, `src/service/envelope.rs`); what this suite pins
//! is which value WITHIN a pass is named, so every row states its unreadable values at one
//! depth.
//!
//! Every row sends the body as RAW TEXT down the real wire path
//! (`MultiServiceRouter::dispatch` with a restJson1 request), because the member order is the
//! fact under test: a body built through a general-purpose JSON value has already lost it.

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The fixed half of the sentence a deserialization refusal states, as the service states it
/// (`src/service/envelope.rs`: the CLASS of JSON that arrived, then this text).
const UNEXPECTED_JSON_TYPE: &str = " is not an expected Json type";

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what this suite pins.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Dispatch one restJson1 request whose body is `body` EXACTLY as written, and return
/// `(status, parsed body)`.
async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://metrics.sagemaker.us-east-1.amazonaws.com{path}"
        ))
        .header("host", "metrics.sagemaker.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is how the router picks the service; the signature
        // itself is not verified here (authentication is off above).
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20261129/us-east-1/sagemaker/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .body(bytes::Bytes::from(body.to_owned()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{method} {path}: response body is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, parsed)
}

/// RULE (see the module header): the sentence names the class of the FIRST unreadable value
/// the request carried.
///
/// The rows span what the rule generalises over: which value comes first (each order of the
/// same pair, so a walk that sorted the keys names the other one in at least one direction),
/// the class named (a number, a flag, a string, a list), the depth the values sit at (the
/// body's own members, an item of a put's batch, an item of a get's batch), how many
/// unreadable values the body carries, and which ITEM of a batch carries the first one. The
/// member names and their modelled types are the ones
/// `smithy_query(query="shape",shape="BatchPutMetricsRequest,RawMetricData,BatchGetMetricsRequest,MetricQuery")`
/// reports.
#[tokio::test]
async fn the_refusal_names_the_first_unreadable_value_the_body_carries() {
    let router = emulator();

    // (case, method, path, the body as sent, the class the sentence names)
    let rows: &[(&str, &str, &str, &str, &str)] = &[
        (
            "put: the name carried first is no name, the data member no list",
            "PUT",
            "/BatchPutMetrics",
            r#"{"TrialComponentName": 7, "MetricData": true}"#,
            "NUMBER_VALUE",
        ),
        (
            "put: the same two values the other way round",
            "PUT",
            "/BatchPutMetrics",
            r#"{"MetricData": true, "TrialComponentName": 7}"#,
            "BOOLEAN_VALUE",
        ),
        (
            "put: an unmodelled key carried before both of them states nothing",
            "PUT",
            "/BatchPutMetrics",
            r#"{"NotAMember": 7, "TrialComponentName": [], "MetricData": true}"#,
            "ARRAY_VALUE",
        ),
        (
            "put: a point's measurement, carried before its instant",
            "PUT",
            "/BatchPutMetrics",
            r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"Value": "x", "Timestamp": true}]}"#,
            "STRING_VALUE",
        ),
        (
            "put: the same point's values the other way round",
            "PUT",
            "/BatchPutMetrics",
            r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"Timestamp": true, "Value": "x"}]}"#,
            "BOOLEAN_VALUE",
        ),
        (
            "put: a readable value carried before two unreadable ones",
            "PUT",
            "/BatchPutMetrics",
            r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"MetricName": "loss", "Step": 1.5, "Value": []}]}"#,
            "NUMBER_VALUE",
        ),
        (
            "put: the first unreadable value sits in the batch's second item",
            "PUT",
            "/BatchPutMetrics",
            r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"MetricName": "loss", "Timestamp": 1700000000, "Value": 1.0},
                               {"Value": [], "Timestamp": "no"}]}"#,
            "ARRAY_VALUE",
        ),
        (
            "get: a query's start, carried before its name",
            "POST",
            "/BatchGetMetrics",
            r#"{"MetricQueries": [{"Start": "not-a-number", "MetricName": 7}]}"#,
            "STRING_VALUE",
        ),
        (
            "get: three unreadable values of one query",
            "POST",
            "/BatchGetMetrics",
            r#"{"MetricQueries": [{"XAxisType": [], "Period": 7, "MetricName": false}]}"#,
            "ARRAY_VALUE",
        ),
    ];

    for (case, method, path, body, class) in rows {
        let (status, answered) = call(&router, method, path, body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected status 400, got {status} ({answered:?})"
        );
        let expected = format!("{class}{UNEXPECTED_JSON_TYPE}");
        let stated = answered.get("Message").and_then(Value::as_str);
        assert_eq!(
            stated,
            Some(expected.as_str()),
            "case {case:?}: expected the sentence {expected:?} under Message, got {answered:?}"
        );
    }
}

/// RULE: the sentence is a property of the REQUEST and nothing else, so the same body answers
/// the same sentence however many times it is sent and whichever emulator serves it.
///
/// The rows are the one body in each of the two orders: a reading that lost the body's own
/// order would answer the same sentence for both, and a reading that kept it answers each
/// order its own — repeatedly.
#[tokio::test]
async fn one_body_answers_one_sentence_however_often_it_is_sent() {
    // (case, the body as sent, the class the sentence names)
    let rows: &[(&str, &str, &str)] = &[
        (
            "the flag carried first",
            r#"{"MetricData": true, "TrialComponentName": 7}"#,
            "BOOLEAN_VALUE",
        ),
        (
            "the number carried first",
            r#"{"TrialComponentName": 7, "MetricData": true}"#,
            "NUMBER_VALUE",
        ),
    ];
    for (case, body, class) in rows {
        let expected = format!("{class}{UNEXPECTED_JSON_TYPE}");
        // A fresh emulator for each attempt, so nothing of a previous call can be what
        // decides the sentence.
        for attempt in 0..3 {
            let router = emulator();
            let (status, answered) = call(&router, "PUT", "/BatchPutMetrics", body).await;
            assert_eq!(
                status, 400,
                "case {case:?} (attempt {attempt}): expected status 400, got {status} \
                 ({answered:?})"
            );
            assert_eq!(
                answered.get("Message").and_then(Value::as_str),
                Some(expected.as_str()),
                "case {case:?} (attempt {attempt}): expected {expected:?}, got {answered:?}"
            );
        }
    }
}
