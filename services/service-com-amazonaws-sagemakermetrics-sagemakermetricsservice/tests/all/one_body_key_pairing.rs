// SPDX-License-Identifier: CC0-1.0

//! The ONE pairing of a request body's keys to the members of the input shape, read through
//! both families of envelope refusal.
//!
//! RULE: a body key names the member whose wire name it equals — the member's `@jsonName`
//! when the model gives one, else its Smithy member name (the same lookup this protocol's
//! JSON codec performs) — and a key naming no member of the shape it is read against states
//! nothing at all. Both halves of this service's envelope read a key that way: the pass that
//! refuses a value the member it is bound to cannot be read from, and the one that refuses a
//! member the request carries no value for. So for either operation, a key that names a
//! member reaches both passes, and a key that names none reaches neither — it neither earns
//! a deserialization refusal of its own value nor keeps the member it resembles from being
//! unset.
//!
//! Every row drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request) through `BatchGetMetrics` or `BatchPutMetrics`, so the framework's own reading of
//! the request, this service's envelope layer and both handlers are exercised.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The epoch second every point in this suite is written at.
const T0: i64 = 1_700_000_000;

/// The `Period`/`XAxisType` pair that keys a query to the iteration axis.
const ITERATION_NUMBER: &str = "IterationNumber";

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

/// Dispatch one restJson1 request and return `(status, parsed body)`.
async fn send(router: &MultiServiceRouter, method: &str, path: &str, body: &Value) -> (u16, Value) {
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
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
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

/// One well-formed data point.
fn point(metric_name: &str, step: i32, value: f64) -> Value {
    json!({
        "MetricName": metric_name,
        "Timestamp": T0 + i64::from(step),
        "Step": step,
        "Value": value,
    })
}

/// One well-formed query over `component`'s `metric_name` series, on the iteration axis.
fn query(metric_name: &str, component: &str) -> Value {
    json!({
        "MetricName": metric_name,
        "ResourceArn": format!(
            "arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{component}"
        ),
        "MetricStat": "Last",
        "Period": ITERATION_NUMBER,
        "XAxisType": ITERATION_NUMBER,
    })
}

/// What an envelope answer must be: the status, and the body member its sentence travels in
/// with that sentence — or no sentence member at all.
#[derive(Debug, Clone, Copy)]
struct Answer {
    status: u16,
    detail: Option<(&'static str, &'static str)>,
}

/// The deserialization refusal of a list member holding a number
/// (`src/service/envelope.rs`: the sentence names the CLASS of JSON that arrived).
const UNREADABLE_NUMBER: Answer = Answer {
    status: 400,
    detail: Some(("Message", "NUMBER_VALUE is not an expected Json type")),
};

/// The refusal a `BatchGetMetrics` carrying no queries earns: HTTP 500 with no detail.
const NO_QUERIES: Answer = Answer {
    status: 500,
    detail: None,
};

/// The refusal a `BatchPutMetrics` naming no trial component earns.
const INVALID_RESOURCE: Answer = Answer {
    status: 400,
    detail: Some(("message", "Invalid resource.")),
};

/// The refusal a `BatchPutMetrics` carrying no data points earns.
const UNHANDLED: Answer = Answer {
    status: 500,
    detail: Some(("message", "Unhandled internal failure")),
};

/// A call this service serves: HTTP 200 and no sentence at all.
const SERVED: Answer = Answer {
    status: 200,
    detail: None,
};

/// RULE (see the module header): both envelope passes pair a body key with the member whose
/// wire name it equals, so a key that names a member is judged for that member and a key
/// that names none states nothing — for either operation.
///
/// The rows span both operations, both passes, and the three relations a key can have to a
/// member's wire name: equal to it, differing from it only in case (`metricQueries`,
/// `trialComponentName`, `metricData` — the lowercase spellings a client might send), and
/// naming no member of the shape at all. A key of the latter two kinds carries a value no
/// member could be read from, so a pass that paired it to a member would refuse the call
/// with the deserialization sentence instead of the answer the row expects.
#[tokio::test]
async fn a_body_key_names_the_member_whose_wire_name_it_equals() {
    let router = emulator();

    // (case, method, path, the body as sent, the answer it earns)
    let rows: Vec<(&str, &str, &str, Value, Answer)> = vec![
        // The key that equals the member's wire name: judged for that member by the
        // unreadable pass (the former caller of the shared pairing).
        (
            "get: the queries member holds a number",
            "POST",
            "/BatchGetMetrics",
            json!({"MetricQueries": 7}),
            UNREADABLE_NUMBER,
        ),
        (
            "put: the data member holds a number",
            "PUT",
            "/BatchPutMetrics",
            json!({"TrialComponentName": "tc-pairing", "MetricData": 7}),
            UNREADABLE_NUMBER,
        ),
        // The same key, judged for the same member by the unset pass (the former
        // hand-rolled copy): a value it does carry is a value.
        (
            "get: the queries member holds no query",
            "POST",
            "/BatchGetMetrics",
            json!({"MetricQueries": []}),
            NO_QUERIES,
        ),
        (
            "put: the trial component member holds no name",
            "PUT",
            "/BatchPutMetrics",
            json!({"TrialComponentName": "", "MetricData": [point("loss", 0, 1.0)]}),
            INVALID_RESOURCE,
        ),
        // A key differing from the member's wire name only in case names NO member: the
        // unreadable pass ignores its value, and the member it resembles is unset.
        (
            "get: a lowercase spelling of the queries member",
            "POST",
            "/BatchGetMetrics",
            json!({"metricQueries": 7}),
            NO_QUERIES,
        ),
        (
            "put: a lowercase spelling of the trial component member",
            "PUT",
            "/BatchPutMetrics",
            json!({"trialComponentName": 7, "MetricData": [point("loss", 0, 1.0)]}),
            INVALID_RESOURCE,
        ),
        (
            "put: a lowercase spelling of the data member",
            "PUT",
            "/BatchPutMetrics",
            json!({"TrialComponentName": "tc-pairing", "metricData": 7}),
            UNHANDLED,
        ),
        // A key naming no member of the shape at all is ignored by both passes, whatever it
        // holds: the call is served on the members that do name one.
        (
            "get: an unknown key beside the queries member",
            "POST",
            "/BatchGetMetrics",
            json!({"MetricQueries": [query("loss", "tc-pairing")], "NotAMember": 7}),
            SERVED,
        ),
        (
            "put: an unknown key beside the data member",
            "PUT",
            "/BatchPutMetrics",
            json!({
                "TrialComponentName": "tc-pairing",
                "MetricData": [point("loss", 0, 1.0)],
                "NotAMember": 7,
            }),
            SERVED,
        ),
    ];

    for (case, method, path, body, expected) in rows {
        let (status, answered) = send(&router, method, path, &body).await;
        assert_eq!(
            status, expected.status,
            "case {case:?}: expected status {}, got {status} ({answered:?})",
            expected.status
        );
        match expected.detail {
            Some((member, sentence)) => {
                let stated = answered.get(member).and_then(Value::as_str);
                assert_eq!(
                    stated,
                    Some(sentence),
                    "case {case:?}: expected {member} {sentence:?}, got {answered:?}"
                );
            }
            None => {
                for member in ["message", "Message"] {
                    assert_eq!(
                        answered.get(member).and_then(Value::as_str),
                        None,
                        "case {case:?}: this answer states no sentence, got {answered:?}"
                    );
                }
            }
        }
    }
}

/// RULE: a key that names no member leaves the member it resembles unset, so the call is
/// answered for the UNSET member — and a member the request does name is read from that key,
/// end to end: a point put under the member's own wire name reads back through a query sent
/// under the query member's own wire name.
#[tokio::test]
async fn a_member_named_by_its_wire_name_is_read_and_a_resembling_key_is_not() {
    let router = emulator();

    // The put states both of its members by their wire names, so it is served.
    let (status, answered) = send(
        &router,
        "PUT",
        "/BatchPutMetrics",
        &json!({
            "TrialComponentName": "tc-roundtrip",
            "MetricData": [point("loss", 3, 0.5)],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a put naming both members by their wire names is served, got {status} ({answered:?})"
    );
    assert_eq!(
        answered
            .get("Errors")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "no point was refused, so the answer carries no per-index error, got {answered:?}"
    );

    // The same batch sent under a key that only resembles the data member: the member is
    // unset, so the call earns the unset refusal rather than ingesting anything.
    let (status, answered) = send(
        &router,
        "PUT",
        "/BatchPutMetrics",
        &json!({
            "TrialComponentName": "tc-roundtrip",
            "metricdata": [point("loss", 4, 0.25)],
        }),
    )
    .await;
    assert_eq!(
        status, 500,
        "a put whose data key names no member carries no data, got {status} ({answered:?})"
    );

    // The query is read from the queries member's own wire name, and answers with the point
    // the served put stored — and nothing from the refused one.
    let (status, answered) = send(
        &router,
        "POST",
        "/BatchGetMetrics",
        &json!({"MetricQueries": [query("loss", "tc-roundtrip")]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "a get naming its member by its wire name is served, got {status} ({answered:?})"
    );
    let results = answered
        .get("MetricQueryResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the get answers one result per query, got {answered:?}"));
    assert_eq!(
        results.len(),
        1,
        "one query was sent, so one result is answered, got {answered:?}"
    );
    let x_axis = results[0].get("XAxisValues").and_then(Value::as_array);
    assert_eq!(
        x_axis.map(Vec::len),
        Some(1),
        "only the point of the served put is stored, got {answered:?}"
    );
    assert_eq!(
        x_axis.and_then(|values| values.first()).and_then(Value::as_i64),
        Some(3),
        "the stored point is the one the served put carried, got {answered:?}"
    );
}
