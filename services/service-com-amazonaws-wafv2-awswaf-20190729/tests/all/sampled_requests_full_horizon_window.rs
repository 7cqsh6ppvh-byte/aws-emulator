// SPDX-License-Identifier: CC0-1.0

//! The window a client asking for "everything WAF still holds" sends, end to end over the
//! wire through the same router the emulator serves from.
//!
//! RULE: `GetSampledRequests` serves a `TimeWindow` whose two ends are strictly after the
//! far edge of the three-hour sampling horizon and REFUSES one whose start or end is not —
//! HTTP 400 `WAFInvalidParameterException` with the service's fixed sentence for that
//! condition. That is recorded behaviour: the `TimeWindow` member's doc states a narrowing
//! outcome ("if you specify a start time that's earlier than three hours ago, WAF sets it
//! to three hours ago", `GetSampledRequests$TimeWindow`,
//! `smithy_query(query="operation", operation="GetSampledRequests")`) that the service does
//! not apply, and the recorded wire response for exactly this input is the refusal, so the
//! recording is the contract.
//!
//! It is the window the naive poll loop computes that the bound bites: a caller that wants
//! the whole retained window takes `EndTime` now and `StartTime` three hours before it, and
//! that start is never strictly after the horizon's far edge by the time the call is
//! served, so WAF refuses the pair — on the first call and on every re-poll. The window a
//! client must ask for instead is one whose start sits INSIDE the horizon, and that one is
//! served and reported back as asked.
//!
//! Both halves are tables spanning the class rather than one offset: the refused rows put
//! the start exactly at the far edge, a second, a minute and an hour before it, ten hours
//! back (far more than WAF retains) and the pair re-polled with an end in the future; the
//! served rows walk the start from a minute inside the far edge down to a minute before the
//! call, with ends at and after the call instant. Each runs in both scopes.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::web_acl_lifecycle::{create_web_acl, rule, sqli_statement, Waf};

/// How far back a sampling window reaches, in seconds: "you can specify any time range in
/// the previous three hours", from the `TimeWindow` member's own doc. Written out here
/// rather than imported, so this suite does not restate the code under test.
const SAMPLING_HORIZON_SECS: f64 = 3.0 * 60.0 * 60.0;

/// The whole message WAF refuses a window reaching outside that horizon with — recorded
/// behaviour, written out here so the assertion does not agree with a constant that is
/// wrong.
const OUTSIDE_HORIZON_MESSAGE: &str =
    "Start time and end time must be strictly after current time - 3 hours";

/// The error code the refusal carries: `WAFInvalidParameterException` (HTTP 400), the one
/// parameter fault the model declares for this operation.
const INVALID_PARAMETER: &str = "WAFInvalidParameterException";

/// How far the clock this test reads may differ from the clock the handler read: both are
/// the system clock, so the difference is the time the call took. Generous enough that a
/// loaded machine does not fail a row, and far smaller than any offset below.
const CLOCK_SLACK_SECS: f64 = 60.0;

/// The rule every web ACL below carries, and the dimension the sample is asked for.
const RULE_METRIC: &str = "horizon-rule";

/// Seconds since the Unix epoch, truncated to a whole second so every offset is exactly
/// representable on the wire.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs() as f64
}

/// One end of the reported window, in seconds since the epoch.
fn window_end(body: &Value, member: &str) -> f64 {
    body["TimeWindow"][member]
        .as_f64()
        .unwrap_or_else(|| panic!("TimeWindow.{member} must be an epoch-seconds number, got {body}"))
}

/// One row: the case, and the offsets of the requested window's ends from the call instant.
struct Row {
    case: &'static str,
    start_offset: f64,
    end_offset: f64,
}

/// The rows the bound refuses: every way the full-horizon window a poll loop computes
/// reaches the far edge of the horizon or falls outside it.
fn refused_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the whole horizon, computed at the call instant",
            start_offset: -SAMPLING_HORIZON_SECS,
            end_offset: 0.0,
        },
        Row {
            case: "one second further back than the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS + 1.0),
            end_offset: 0.0,
        },
        Row {
            case: "a minute further back than the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS + 60.0),
            end_offset: 0.0,
        },
        Row {
            case: "an hour further back than the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS + 3600.0),
            end_offset: 0.0,
        },
        Row {
            case: "ten hours, far more than WAF retains",
            start_offset: -(10.0 * 60.0 * 60.0),
            end_offset: 0.0,
        },
        Row {
            case: "the whole horizon, re-polled with an end in the future",
            start_offset: -SAMPLING_HORIZON_SECS,
            end_offset: 300.0,
        },
    ]
}

/// The rows the bound serves: a start inside the horizon, from just inside its far edge to
/// just before the call.
fn served_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the widest window a caller may ask for, a minute inside the far edge",
            start_offset: -(SAMPLING_HORIZON_SECS - 60.0),
            end_offset: 0.0,
        },
        Row {
            case: "ten minutes inside the far edge",
            start_offset: -(SAMPLING_HORIZON_SECS - 600.0),
            end_offset: -1.0,
        },
        Row {
            case: "half the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS / 2.0),
            end_offset: 0.0,
        },
        Row {
            case: "a minute before the call, re-polled with an end in the future",
            start_offset: -60.0,
            end_offset: 300.0,
        },
    ]
}

/// The two web ACLs every row is asked about, one per scope.
async fn web_acls(waf: &Waf) -> (String, String) {
    let (_regional_id, regional_arn, _regional_lock) = create_web_acl(
        waf,
        "REGIONAL",
        "horizon-regional",
        json!([rule(RULE_METRIC, sqli_statement())]),
    )
    .await;
    let (_cloudfront_id, cloudfront_arn, _cloudfront_lock) = create_web_acl(
        waf,
        "CLOUDFRONT",
        "horizon-cloudfront",
        json!([rule(RULE_METRIC, sqli_statement())]),
    )
    .await;
    (regional_arn, cloudfront_arn)
}

/// The `GetSampledRequests` request for `arn` in `scope` over the window `[start, end]`.
fn request(arn: &str, scope: &str, start: f64, end: f64) -> Value {
    json!({
        "WebAclArn": arn,
        "RuleMetricName": RULE_METRIC,
        "Scope": scope,
        "TimeWindow": { "StartTime": start, "EndTime": end },
        "MaxItems": 100,
    })
}

/// RULE: the full-horizon window is refused, because its start is not strictly after the
/// far edge of the horizon.
#[tokio::test]
async fn a_full_horizon_window_is_refused() {
    let waf = Waf::new();
    let (regional_arn, cloudfront_arn) = web_acls(&waf).await;

    for (scope, arn) in [
        ("REGIONAL", &regional_arn),
        ("CLOUDFRONT", &cloudfront_arn),
    ] {
        for row in refused_rows() {
            let case = format!("{scope} {}", row.case);
            let base = now_secs();
            let (status, body) = waf
                .call(
                    "GetSampledRequests",
                    request(
                        arn,
                        scope,
                        base + row.start_offset,
                        base + row.end_offset,
                    ),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: a window whose start is not strictly after the horizon's \
                 far edge must be refused, got {status} with {body}"
            );
            let error_type = body["__type"].as_str().unwrap_or_default();
            assert!(
                error_type.ends_with(INVALID_PARAMETER),
                "case {case:?}: expected {INVALID_PARAMETER}, got {error_type:?} in {body}"
            );
            assert_eq!(
                body["message"].as_str(),
                Some(OUTSIDE_HORIZON_MESSAGE),
                "case {case:?}: expected the message {OUTSIDE_HORIZON_MESSAGE:?}, got {body}"
            );
        }
    }
}

/// RULE, the other side of the bound: a start INSIDE the horizon is served, and the
/// response reports the range that was sampled — the requested one, with an end later than
/// the call instant carried back to it.
#[tokio::test]
async fn a_window_inside_the_horizon_is_served_and_reported_as_asked() {
    let waf = Waf::new();
    let (regional_arn, cloudfront_arn) = web_acls(&waf).await;

    for (scope, arn) in [
        ("REGIONAL", &regional_arn),
        ("CLOUDFRONT", &cloudfront_arn),
    ] {
        for row in served_rows() {
            let case = format!("{scope} {}", row.case);
            let base = now_secs();
            let requested_start = base + row.start_offset;
            let body = waf
                .ok(
                    "GetSampledRequests",
                    request(arn, scope, requested_start, base + row.end_offset),
                )
                .await;

            let start = window_end(&body, "StartTime");
            let end = window_end(&body, "EndTime");
            assert_eq!(
                start, requested_start,
                "case {case:?}: a start inside the horizon must be reported as requested \
                 ({requested_start}), got {start}"
            );
            assert!(
                end <= base + CLOCK_SLACK_SECS && end >= start,
                "case {case:?}: expected the reported end no later than the call instant \
                 ({base}) and no earlier than {start}, got {end}"
            );
            assert_eq!(
                body["SampledRequests"],
                json!([]),
                "case {case:?}: expected a sample of the requests inspected in that window, \
                 got {body}"
            );
            assert_eq!(
                body["PopulationSize"].as_i64(),
                Some(0),
                "case {case:?}: expected PopulationSize 0, got {body}"
            );
        }
    }
}
