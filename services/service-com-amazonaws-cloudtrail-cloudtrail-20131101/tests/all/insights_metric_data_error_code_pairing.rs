// SPDX-License-Identifier: CC0-1.0

//! `ListInsightsMetricData`: the coupling of `ErrorCode` to `InsightType`.
//!
//! Every case goes over the wire: an `awsJson1_1` `POST /` with
//! `X-Amz-Target: CloudTrail_20131101.ListInsightsMetricData` through the same
//! `MultiServiceRouter` the production router serves, so what is asserted here is what a
//! client sees — including the HTTP status, the error code and the refusal text.
//!
//! The rule under test, in both directions: `ErrorCode` is "conditionally required if the
//! InsightType parameter is set to ApiErrorRateInsight" and is "only returned if InsightType
//! parameter was set to ApiErrorRateInsight", so it belongs to that ONE value of the
//! `InsightType` enum and to no other. A request that pairs the two members any other way
//! names no series at all and is refused with `InvalidParameterException` (HTTP 400) in
//! CloudTrail's own wording, before any data is served — so a caller that mis-paired them
//! never receives a series it did not ask for.
//!
//! The rows span the class: every value of the modelled enum, each with and without an
//! `ErrorCode`, over error codes of several shapes and beside every other member the request
//! can carry.

use serde_json::{json, Value};

use super::emulator::{Emulator, HOME_REGION};

/// The operation under test.
const OPERATION: &str = "ListInsightsMetricData";

/// The HTTP status this `awsJson1_1` API answers a client refusal with:
/// `InvalidParameterException` is `@error("client")` with `@httpError(400)`.
const REFUSED_STATUS: u16 = 400;

/// The modelled error a request whose members are paired wrongly is refused with: "the
/// request includes a parameter that is not valid".
const REFUSAL_CODE: &str = "InvalidParameterException";

/// Every value of the `InsightType` enum, from the model
/// (`smithy_query(query="shape",shape="InsightType")`: `ApiCallRateInsight`,
/// `ApiErrorRateInsight`) — so the table below covers the whole enum rather than the one
/// value a single call happens to name.
const INSIGHT_TYPES: [&str; 2] = ["ApiCallRateInsight", "ApiErrorRateInsight"];

/// The one value of that enum whose series is keyed by an error code as well: the
/// error-rate Insights type, which "analyzes management API calls that result in error
/// codes".
const ERROR_RATE_INSIGHT: &str = "ApiErrorRateInsight";

/// Error codes a request may carry, each admitted by `ErrorCode`'s own constraints
/// (`smithy_query(query="shape",shape="ListInsightsMetricDataRequest")`: `@length` 0..128,
/// `@pattern ^[\w\d\s_.,\-:\[\]]+$`) — a bare code, a dotted one, one holding a space, one
/// holding brackets, and one exactly at the modelled maximum length.
fn error_code_shapes() -> Vec<(&'static str, String)> {
    vec![
        ("a bare code", "AccessDenied".to_string()),
        (
            "a dotted code",
            "Client.RequestLimitExceeded".to_string(),
        ),
        ("a code holding a space", "Access Denied".to_string()),
        ("a bracketed code", "[Throttling]".to_string()),
        ("a code at the modelled maximum length", "C".repeat(128)),
    ]
}

/// How CloudTrail words an `ErrorCode` missing from the Insights type whose series is keyed
/// by one: the fixed text around the single variable part, the `InsightType` the request
/// named.
///
/// Spelled out here as well as in the handler, so what a client reads is asserted rather
/// than whatever the handler happens to build.
fn must_be_provided(insight_type: &str) -> String {
    format!("ErrorCode must be provided with the InsightType {insight_type}.")
}

/// How CloudTrail words an `ErrorCode` carried by an Insights type whose series is not keyed
/// by one: the same fixed shape around the same single variable part.
fn must_be_empty(insight_type: &str) -> String {
    format!("ErrorCode must be empty with the InsightType {insight_type}.")
}

/// The refusal the pairing rule demands of `insight_type` and `error_code`, or `None` when
/// the two are paired as the model couples them.
fn expected_refusal(insight_type: &str, error_code: Option<&str>) -> Option<String> {
    match (insight_type == ERROR_RATE_INSIGHT, error_code.is_some()) {
        (true, false) => Some(must_be_provided(insight_type)),
        (false, true) => Some(must_be_empty(insight_type)),
        _ => None,
    }
}

/// A `ListInsightsMetricData` body naming `insight_type` for one series, carrying
/// `error_code` when the case supplies one, plus whatever `extra` members the case adds.
fn request(insight_type: &str, error_code: Option<&str>, extra: &Value) -> Value {
    let mut body = json!({
        "EventSource": "iam.amazonaws.com",
        "EventName": "CreateUser",
        "InsightType": insight_type,
    });
    if let Some(code) = error_code {
        body["ErrorCode"] = json!(code);
    }
    for (member, value) in extra.as_object().into_iter().flatten() {
        body[member.clone()] = value.clone();
    }
    body
}

/// Assert the reply to `body` is what the pairing rule demands: the refusal, with its exact
/// wording and nothing of the series in it, or a served series echoing the identity the
/// request named.
async fn assert_pairing(emulator: &Emulator, case: &str, insight_type: &str, body: &Value) {
    let error_code = body.get("ErrorCode").and_then(Value::as_str);
    let reply = emulator.call(OPERATION, body).await;
    match expected_refusal(insight_type, error_code) {
        Some(message) => {
            reply.expect_error(case, REFUSED_STATUS, REFUSAL_CODE);
            assert_eq!(
                reply.message(),
                message,
                "case {case:?}: expected {message:?}, got {:?}",
                reply.body
            );
            // The pairing decides the call BEFORE any data is reported: a refused
            // request carries no series at all, so a 200 that should be a 400 cannot
            // be mistaken for a legitimately empty result.
            for member in ["Timestamps", "Values", "ErrorCode", "InsightType"] {
                assert!(
                    reply.body.get(member).is_none(),
                    "case {case:?}: the refusal carries {member}, got {:?}",
                    reply.body
                );
            }
        }
        None => {
            let served = reply.expect_ok(case);
            assert_eq!(
                served.get("InsightType").and_then(Value::as_str),
                Some(insight_type),
                "case {case:?}: expected the InsightType the request named, got {served:?}"
            );
            assert_eq!(
                served.get("ErrorCode").and_then(Value::as_str),
                error_code,
                "case {case:?}: expected ErrorCode {error_code:?}, got {served:?}"
            );
        }
    }
}

/// `ErrorCode` belongs to exactly one value of the `InsightType` enum: for every value the
/// model lists, the request is refused when the member is missing from the error-rate type
/// and when it is carried by any other, and served when the two agree.
#[tokio::test]
async fn error_code_is_coupled_to_one_insight_type() {
    let emulator = Emulator::new();

    for insight_type in INSIGHT_TYPES {
        for (shape, supplied) in [("without an ErrorCode", None), ("with an ErrorCode", Some("AccessDenied"))] {
            let case = format!("{insight_type} {shape}");
            let body = request(insight_type, supplied, &json!({}));
            assert_pairing(&emulator, &case, insight_type, &body).await;
        }
    }
}

/// The refusal names the `InsightType` the request carried and nothing else: its wording is
/// the same whatever shape the offending `ErrorCode` has, and whatever else the request says
/// about the window, the period, the page or the trail.
#[tokio::test]
async fn the_refusal_wording_depends_only_on_the_insight_type() {
    let emulator = Emulator::new();
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_secs(),
    )
    .unwrap_or(i64::MAX);

    emulator
        .call(
            "CreateTrail",
            &json!({ "Name": "insights-pairing-trail", "S3BucketName": "insights-pairing-bucket" }),
        )
        .await
        .expect_ok("CreateTrail");

    // Members a request may carry beside the two that are coupled: none, a window and a
    // page size, and the whole set including the trail the series is reported for.
    let extras: [(&str, Value); 3] = [
        ("bare", json!({})),
        (
            "with a window and a page size",
            json!({
                "StartTime": now - 7 * 86_400,
                "EndTime": now,
                "Period": 300,
                "MaxResults": 5,
            }),
        ),
        (
            "with every other member",
            json!({
                "StartTime": now - 3_600,
                "EndTime": now,
                "Period": 60,
                "MaxResults": 21_600,
                "DataType": "FillWithZeros",
                "TrailName": "insights-pairing-trail",
            }),
        ),
    ];

    for (extra_case, extra) in &extras {
        // The forbidden direction: every shape of code, carried by the call-rate type.
        for (shape, code) in error_code_shapes() {
            let insight_type = "ApiCallRateInsight";
            let case = format!("{insight_type} {extra_case} carrying {shape}");
            let body = request(insight_type, Some(&code), extra);
            assert_pairing(&emulator, &case, insight_type, &body).await;
        }
        // The required direction: the error-rate type with the member absent.
        let case = format!("{ERROR_RATE_INSIGHT} {extra_case} with no ErrorCode");
        let body = request(ERROR_RATE_INSIGHT, None, extra);
        assert_pairing(&emulator, &case, ERROR_RATE_INSIGHT, &body).await;
        // And the well-paired call, which is served for every shape of code.
        for (shape, code) in error_code_shapes() {
            let case = format!("{ERROR_RATE_INSIGHT} {extra_case} carrying {shape}");
            let body = request(ERROR_RATE_INSIGHT, Some(&code), extra);
            assert_pairing(&emulator, &case, ERROR_RATE_INSIGHT, &body).await;
        }
    }
}

/// Refusing a mis-paired request is a REPORTING decision: it leaves nothing behind, so the
/// well-paired call that follows it is served exactly as it would have been on its own, and
/// a repeated mis-pairing is refused the same way in every Region.
#[tokio::test]
async fn a_refused_pairing_changes_nothing_for_the_next_caller() {
    let emulator = Emulator::new();
    let paired = request(ERROR_RATE_INSIGHT, Some("AccessDenied"), &json!({}));

    let before = emulator
        .call(OPERATION, &paired)
        .await
        .expect_ok("the series before the refusals")
        .clone();

    for region in [HOME_REGION, "eu-west-1", "ap-southeast-2"] {
        for (insight_type, code) in [
            (ERROR_RATE_INSIGHT, None),
            ("ApiCallRateInsight", Some("AccessDenied")),
        ] {
            let case = format!("{insight_type} mis-paired in {region}");
            let body = request(insight_type, code, &json!({}));
            let reply = emulator.call_in(OPERATION, region, &body).await;
            reply.expect_error(&case, REFUSED_STATUS, REFUSAL_CODE);
            let message = expected_refusal(insight_type, code)
                .expect("the row is mis-paired, so the rule refuses it");
            assert_eq!(
                reply.message(),
                message,
                "case {case:?}: expected {message:?}, got {:?}",
                reply.body
            );
        }
    }

    let after = emulator
        .call(OPERATION, &paired)
        .await
        .expect_ok("the series after the refusals")
        .clone();
    assert_eq!(
        before, after,
        "case the refusals left state behind: expected the same series, got {before:?} \
         then {after:?}"
    );
}
