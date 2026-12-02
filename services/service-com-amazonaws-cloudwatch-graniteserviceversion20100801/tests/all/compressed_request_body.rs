// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for a call whose BODY the client COMPRESSED.
//!
//! RULE: `PutMetricData` declares request compression in the model
//! (`@requestCompression{encodings:["gzip"]}`) and documents it ("You can send a payload
//! compressed by gzip"), so a request whose body is gzipped and marked `Content-Encoding: gzip`
//! is the same call as the uncompressed one: it is accepted, and what it published reads back
//! exactly as the uncompressed publish of the same payload does. The compression is how the
//! body travelled, not part of what it says.
//!
//! The rows span what the rule generalises over: which wire the call arrives on (the `awsQuery`
//! form body, whose `Action` field names the operation, and the `awsJson` body, which names it
//! in a header), how the client spells the coding (`gzip`, `GZIP`, and a list carrying it), and
//! whether the body is compressed at all — the uncompressed twin of each row is the control.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{build_router, ok, QUERY_API_VERSION, TARGET_PREFIX};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace this suite publishes into, and its form-encoded spelling.
const NAMESPACE: &str = "Metrics/Compressed";
const ENCODED_NAMESPACE: &str = "Metrics%2FCompressed";

/// The media type an `awsQuery` call carries its form body under.
const FORM: &str = "application/x-www-form-urlencoded";

/// The start of the minute the clock is in.
///
/// Every row publishes with no time stamp of its own — "If you do not specify a time stamp,
/// CloudWatch uses the time the data was received" (`MetricDatum$Timestamp`) — so the read
/// below spans the minute before and the minute after this one as well, and a publish that
/// crossed a minute boundary is still read where it landed.
fn current_minute() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE
}

/// `body` as a gzip stream, written by the maintained coder.
fn gzipped(body: &[u8]) -> Vec<u8> {
    use std::io::Write as _;

    let mut encoder =
        ::flate2::write::GzEncoder::new(Vec::new(), ::flate2::Compression::default());
    encoder.write_all(body).expect("the body compresses");
    encoder.finish().expect("the gzip stream closes")
}

/// Dispatch one request with `headers` and `body`, as its status and the answered text.
async fn dispatched(
    router: &smithy_server_runtime::MultiServiceRouter,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, String) {
    let mut builder = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "monitoring.us-east-1.amazonaws.com")
        // The SigV4 credential scope is what routes the request to the `monitoring` signing
        // name, exactly as it does for every other call of this crate's suites.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/monitoring/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef",
        );
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// The `awsQuery` form body of a publish of one datapoint of `metric`.
fn form_publish(metric: &str) -> Vec<u8> {
    format!(
        "Action=PutMetricData&Version={QUERY_API_VERSION}&Namespace={ENCODED_NAMESPACE}\
         &MetricData.member.1.MetricName={metric}&MetricData.member.1.Value=1.0"
    )
    .into_bytes()
}

/// The `awsJson` body of the same publish.
fn json_publish(metric: &str) -> Vec<u8> {
    json!({
        "Namespace": NAMESPACE,
        "MetricData": [{"MetricName": metric, "Value": 1.0}],
    })
    .to_string()
    .into_bytes()
}

/// What the series `metric` holds over the minute `at` opens and the minutes either side of it:
/// the sum of every value the read answers.
async fn stored_total(
    router: &smithy_server_runtime::MultiServiceRouter,
    metric: &str,
    at: f64,
) -> f64 {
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
            "StartTime": at - MINUTE,
            "EndTime": at + 2.0 * MINUTE,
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
                .map(|values| values.iter().filter_map(Value::as_f64).sum())
        })
        .unwrap_or_default()
}

/// RULE: a gzipped body is the same call as the uncompressed one — accepted, and read back the
/// same way — on either wire and however the client spells the coding.
#[tokio::test]
async fn a_gzipped_publish_is_the_same_call_as_the_uncompressed_one() {
    let router = build_router();
    let minute = current_minute();
    let target = format!("{TARGET_PREFIX}.PutMetricData");

    // (the case, the metric, the coding the client declares and compresses with, whether the
    // call travels on the form wire)
    let rows: [(&str, &str, Option<&str>, bool); 7] = [
        ("the uncompressed form body", "FormPlain", None, true),
        ("the gzipped form body", "FormGzip", Some("gzip"), true),
        ("the coding in upper case", "FormGzipUpper", Some("GZIP"), true),
        (
            "a coding list carrying gzip",
            "FormGzipListed",
            Some("identity, gzip"),
            true,
        ),
        ("the uncompressed json body", "JsonPlain", None, false),
        ("the gzipped json body", "JsonGzip", Some("gzip"), false),
        (
            "the gzipped json body with a coding list",
            "JsonGzipListed",
            Some("gzip, identity"),
            false,
        ),
    ];
    for (case, metric, coding, on_the_form_wire) in rows {
        let composed = if on_the_form_wire {
            form_publish(metric)
        } else {
            json_publish(metric)
        };
        let body = match coding {
            Some(_) => gzipped(&composed),
            None => composed,
        };
        let mut headers: Vec<(&str, &str)> = if on_the_form_wire {
            vec![("content-type", FORM)]
        } else {
            vec![
                ("content-type", "application/x-amz-json-1.0"),
                ("x-amz-target", target.as_str()),
            ]
        };
        if let Some(coding) = coding {
            headers.push(("content-encoding", coding));
        }
        let (status, answered) = dispatched(&router, &headers, body).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the publish to be accepted, got HTTP {status} with \
             {answered}"
        );
        let total = stored_total(&router, metric, minute).await;
        assert!(
            (total - 1.0).abs() < 1e-9,
            "case {case}: expected the published datapoint to read back, got a sum of {total}"
        );
    }
}
