// SPDX-License-Identifier: CC0-1.0

//! The `TimeWindow` a `GetSampledRequests` caller may ask about, end to end over the wire
//! through the same router the emulator serves from.
//!
//! RULE: WAF retains samples for the three hours before the call instant ("you can specify
//! any time range in the previous three hours", `GetSampledRequests$TimeWindow`), and BOTH
//! ends of the requested window must fall strictly inside that horizon:
//!
//! * a window either of whose ends is not strictly after the far edge of the horizon asks
//!   about an instant no sample can exist for any more, so it is refused — HTTP 400
//!   `WAFInvalidParameterException` with the service's fixed sentence for that condition
//!   (recorded behaviour: the model's member doc states a narrowing outcome the service
//!   does not apply, and the recorded wire response is the contract);
//! * a window whose two ends are inside the horizon is SERVED, reported as the range that
//!   was sampled, with an end later than the call instant carried back to it.
//!
//! The rows span that boundary rather than one offset: a start exactly at the far edge
//! (the pair a poll loop computes), a minute, ten minutes, an hour, a day and ten days
//! before it, and a window whose two ends are both far outside — against served rows just
//! inside the edge, well inside it, and ending at and after the call instant. Each runs in
//! both scopes, and the refused rows also assert that the refusal carries no part of the
//! request and that the call is refused on the window alone, before the web ACL the
//! request names is resolved.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::web_acl_lifecycle::{create_web_acl, rule, sqli_statement, Waf};

/// How far back a sampling window reaches, in seconds: "you can specify any time range in
/// the previous three hours", from the `TimeWindow` member's own doc. Written out here
/// rather than imported, so this suite does not restate the code under test.
const SAMPLING_HORIZON_SECS: f64 = 3.0 * 60.0 * 60.0;

/// The whole message WAF refuses a window outside that horizon with. Recorded behaviour,
/// written out here so the assertion does not agree with a constant that is wrong.
const OUTSIDE_HORIZON_MESSAGE: &str =
    "Start time and end time must be strictly after current time - 3 hours";

/// The error code the refusal carries (`WAFInvalidParameterException`, HTTP 400, the one
/// parameter fault the model declares for this operation).
const INVALID_PARAMETER: &str = "WAFInvalidParameterException";

/// The rule every web ACL below carries, and the dimension the sample is asked for.
const RULE_METRIC: &str = "horizon-bound-rule";

/// How far the clock this test reads may differ from the clock the handler read: both are
/// the system clock, so the difference is the time the call took. Generous enough that a
/// loaded machine does not fail a row, and far smaller than the offsets that decide one.
const CLOCK_SLACK_SECS: f64 = 60.0;

/// Seconds since the Unix epoch, truncated to a whole second so every offset is exactly
/// representable on the wire.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs() as f64
}

/// One row: the case, the offsets of the requested window's ends from the call instant,
/// and whether the window must be served.
struct Row {
    case: &'static str,
    start_offset: f64,
    end_offset: f64,
    served: bool,
}

/// The rows, spanning the far edge of the horizon from both sides.
///
/// The slack above is why no served row sits closer to the edge than a minute: a served
/// row's verdict must not depend on how long the call took. A refused row AT the edge is
/// decided either way — the handler's own clock is never earlier than the one this suite
/// read, so a start at `base - 3h` is never strictly after the handler's far edge.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a start exactly at the far edge, the pair a poll loop computes",
            start_offset: -SAMPLING_HORIZON_SECS,
            end_offset: 0.0,
            served: false,
        },
        Row {
            case: "a start a minute before the far edge",
            start_offset: -(SAMPLING_HORIZON_SECS + 60.0),
            end_offset: -60.0,
            served: false,
        },
        Row {
            case: "a start ten minutes before the far edge, the end inside the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS + 600.0),
            end_offset: -(SAMPLING_HORIZON_SECS - 600.0),
            served: false,
        },
        Row {
            case: "an end an hour before the far edge of the horizon",
            start_offset: -(SAMPLING_HORIZON_SECS + 7200.0),
            end_offset: -(SAMPLING_HORIZON_SECS + 3600.0),
            served: false,
        },
        Row {
            case: "an end a day before the far edge",
            start_offset: -(26.0 * 60.0 * 60.0),
            end_offset: -(24.0 * 60.0 * 60.0),
            served: false,
        },
        Row {
            case: "a window whose two ends are both far outside",
            start_offset: -(10.0 * 24.0 * 60.0 * 60.0),
            end_offset: -(9.0 * 24.0 * 60.0 * 60.0),
            served: false,
        },
        Row {
            case: "a one-second window just outside the far edge",
            start_offset: -(SAMPLING_HORIZON_SECS + 601.0),
            end_offset: -(SAMPLING_HORIZON_SECS + 600.0),
            served: false,
        },
        Row {
            case: "the widest window inside the horizon, a minute inside its far edge",
            start_offset: -(SAMPLING_HORIZON_SECS - 60.0),
            end_offset: -1.0,
            served: true,
        },
        Row {
            case: "a window inside the horizon at both ends",
            start_offset: -3600.0,
            end_offset: -600.0,
            served: true,
        },
        Row {
            case: "a window inside the horizon ending at the call instant",
            start_offset: -600.0,
            end_offset: 0.0,
            served: true,
        },
        Row {
            case: "a window whose end is in the future",
            start_offset: -600.0,
            end_offset: 600.0,
            served: true,
        },
    ]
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

/// RULE: the far edge of the horizon decides which of the two answers a window earns, in
/// both scopes.
#[tokio::test]
async fn a_window_reaching_outside_the_horizon_is_refused_and_one_inside_it_is_served() {
    let waf = Waf::new();
    let (_regional_id, regional_arn, _regional_lock) = create_web_acl(
        &waf,
        "REGIONAL",
        "horizon-bound-regional",
        json!([rule(RULE_METRIC, sqli_statement())]),
    )
    .await;
    let (_cloudfront_id, cloudfront_arn, _cloudfront_lock) = create_web_acl(
        &waf,
        "CLOUDFRONT",
        "horizon-bound-cloudfront",
        json!([rule(RULE_METRIC, sqli_statement())]),
    )
    .await;

    for (scope, arn) in [
        ("REGIONAL", &regional_arn),
        ("CLOUDFRONT", &cloudfront_arn),
    ] {
        for row in rows() {
            let case = format!("{scope} {}", row.case);
            let base = now_secs();
            let requested_start = base + row.start_offset;
            let (status, body) = waf
                .call(
                    "GetSampledRequests",
                    request(arn, scope, requested_start, base + row.end_offset),
                )
                .await;

            if row.served {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a window inside the horizon must be served, got \
                     {status} with {body}"
                );
                let start = body["TimeWindow"]["StartTime"].as_f64();
                let end = body["TimeWindow"]["EndTime"].as_f64();
                let (Some(start), Some(end)) = (start, end) else {
                    panic!("case {case:?}: expected the sampled window back, got {body}");
                };
                assert_eq!(
                    start, requested_start,
                    "case {case:?}: a start inside the horizon must come back as requested \
                     ({requested_start}), got {start}"
                );
                assert!(
                    end <= base + CLOCK_SLACK_SECS && end >= start,
                    "case {case:?}: expected the reported end in [{start}, the call instant \
                     ({base})], got {end}"
                );
                continue;
            }

            assert_eq!(
                status, 400,
                "case {case:?}: a window reaching outside the horizon must be refused, got \
                 {status} with {body}"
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
            for leaked in [arn.as_str(), RULE_METRIC, scope] {
                assert!(
                    !body["message"]
                        .as_str()
                        .unwrap_or_default()
                        .contains(leaked),
                    "case {case:?}: the message must carry no part of the request \
                     ({leaked:?}), got {body}"
                );
            }
        }
    }
}

/// RULE, the part the ordering states: the window is read from the request alone, so a
/// call carrying a window outside the horizon is refused on it whether or not the web ACL
/// it names is one this endpoint holds.
#[tokio::test]
async fn the_window_is_refused_before_the_web_acl_is_resolved() {
    let waf = Waf::new();
    let base = now_secs();
    // A well-formed WAFv2 web ACL ARN of this account that no CreateWebACL minted: a
    // request naming it is answered about the window, not about the resource.
    let absent = "arn:aws:wafv2:us-west-2:000000000000:regional/webacl/never-minted/\
                  11111111-2222-3333-4444-555555555555";
    for (case, scope, arn) in [
        ("a web ACL this endpoint never minted", "REGIONAL", absent),
        (
            "a web ACL ARN of the other scope",
            "CLOUDFRONT",
            "arn:aws:wafv2:us-east-1:000000000000:global/webacl/never-minted/\
             11111111-2222-3333-4444-555555555555",
        ),
    ] {
        let (status, body) = waf
            .call(
                "GetSampledRequests",
                request(
                    arn,
                    scope,
                    base - 26.0 * 60.0 * 60.0,
                    base - 24.0 * 60.0 * 60.0,
                ),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the window refusal, got {status} with {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(OUTSIDE_HORIZON_MESSAGE),
            "case {case:?}: expected the window refusal's message, got {body}"
        );
    }
}
