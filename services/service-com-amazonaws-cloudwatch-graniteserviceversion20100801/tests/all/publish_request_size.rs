// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the per-call REQUEST SIZE `PutMetricData` publishes.
//!
//! RULE: a publish carries at most 5 MiB (5 242 880 bytes) of request; a request of exactly
//! that size is ingested, and one byte more is refused with HTTP 413 and the error code
//! `RequestEntityTooLarge`, whose message is the fixed text `Request size ` + the measured
//! request size in bytes + ` exceeded 5242880 bytes` — and nothing of the refused request is
//! stored, because the size is judged before anything reads it.
//!
//! The rows span the bound: well inside it, exactly on it, one byte past it, and far past it.
//! The padding is JSON whitespace between the document's tokens, so every row states the SAME
//! call at a different request size and nothing but the size can decide the answer.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, call, error_code, error_message, ok, TARGET_PREFIX};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace this suite publishes into.
const NAMESPACE: &str = "Metrics/RequestSize";

/// The bound the operation publishes, in bytes.
const LIMIT: usize = 5 * 1024 * 1024;

/// A minute-aligned instant a few minutes in the past.
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 5.0 * MINUTE
}

/// A publish of one datapoint of `metric`, as a request body of exactly `size` bytes.
///
/// The padding is whitespace between the JSON document's tokens, which JSON ignores: so every
/// size states the same call — one datum, one value, one time stamp — and what differs between
/// the rows is only how many bytes the request is.
fn publish_of_exactly(size: usize, metric: &str, at: f64) -> Vec<u8> {
    let document = json!({
        "Namespace": NAMESPACE,
        "MetricData": [{"MetricName": metric, "Value": 1.0, "Timestamp": at}],
    })
    .to_string();
    assert!(
        document.len() <= size,
        "case {size}: the call itself is {} bytes, which does not fit",
        document.len()
    );
    let mut body = Vec::with_capacity(size);
    body.push(b'{');
    body.resize(size - document.len() + 1, b' ');
    body.extend_from_slice(document.as_bytes().get(1..).unwrap_or_default());
    assert_eq!(body.len(), size, "the padded body is the size the row names");
    body
}

/// Dispatch `body` to `PutMetricData` over this service's wire, as its status and parsed body.
async fn publish(
    router: &smithy_server_runtime::MultiServiceRouter,
    body: Vec<u8>,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{TARGET_PREFIX}.PutMetricData"))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/monitoring/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef",
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The values the `Sum` read of `metric` answers over the window `at` opens.
async fn stored(
    router: &smithy_server_runtime::MultiServiceRouter,
    metric: &str,
    at: f64,
) -> Vec<f64> {
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "m1",
                "MetricStat": {
                    "Metric": {"Namespace": NAMESPACE, "MetricName": metric},
                    "Period": 60,
                    "Stat": "Sum",
                },
            }],
            "StartTime": at,
            "EndTime": at + MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    body.get("MetricDataResults")
        .and_then(Value::as_array)
        .and_then(|results| results.first().cloned())
        .and_then(|result| {
            result
                .get("Values")
                .and_then(Value::as_array)
                .map(|values| values.iter().filter_map(Value::as_f64).collect())
        })
        .unwrap_or_default()
}

/// RULE: a request of at most 5 MiB is ingested and one byte more is refused 413
/// `RequestEntityTooLarge`, naming the size sent and the size allowed — and the refused
/// request stores nothing.
#[tokio::test]
async fn a_publish_past_the_request_size_limit_is_refused_and_stores_nothing() {
    let router = build_router();
    let base = base_time();

    // (the case, the metric, the request size, whether the request is ingested)
    let rows: [(&str, &str, usize, bool); 4] = [
        ("well inside the bound", "Small", 1024, true),
        ("exactly the bound", "AtTheBound", LIMIT, true),
        ("one byte past the bound", "OneByteOver", LIMIT + 1, false),
        ("far past the bound", "FarOver", LIMIT * 2, false),
    ];
    for (case, metric, size, ingested) in rows {
        let (status, body) = publish(&router, publish_of_exactly(size, metric, base)).await;
        if ingested {
            assert_eq!(
                status, 200,
                "case {case}: expected HTTP 200 for a {size}-byte request, got {status} with \
                 body {body}"
            );
            assert_eq!(
                stored(&router, metric, base).await,
                vec![1.0],
                "case {case}: the ingested datapoint reads back"
            );
            continue;
        }
        assert_eq!(
            status, 413,
            "case {case}: expected HTTP 413 for a {size}-byte request, got {status} with body \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            "RequestEntityTooLarge",
            "case {case}: expected the entity-too-large code, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Request size {size} exceeded {LIMIT} bytes"),
            "case {case}: expected the message to name the size sent and the size allowed, got \
             {body}"
        );
        assert!(
            stored(&router, metric, base).await.is_empty(),
            "case {case}: a refused request stores nothing, yet the series holds data"
        );
    }
}

/// RULE: the bound is on the REQUEST, not on any member's value — a call well inside it is
/// answered by the operation's own validation, which the size guard never pre-empts.
#[tokio::test]
async fn a_request_inside_the_bound_is_judged_by_the_operation() {
    let router = build_router();
    // A publish that carries no datum at all is refused for the parameter it did not state,
    // not for its size: the guard in front of the operation changes no other refusal.
    let (status, body) = call(
        &router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": []}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case a publish with no datum: expected the parameter refusal, got {status} with body \
         {body}"
    );
    assert_eq!(
        error_code(&body),
        "MissingRequiredParameterException",
        "case a publish with no datum: expected the missing-parameter fault, got {body}"
    );
}
