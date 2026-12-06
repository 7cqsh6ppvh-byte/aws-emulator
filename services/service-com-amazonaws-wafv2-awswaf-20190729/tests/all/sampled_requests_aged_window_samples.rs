// SPDX-License-Identifier: CC0-1.0

//! What `GetSampledRequests` answers a caller whose `TimeWindow` reaches back to — or
//! past — the far edge of the sampling horizon, end to end over the wire through the same
//! router the emulator serves from, with the samples driven through the data plane first.
//!
//! RULE: both ends of a `TimeWindow` must be strictly after the far edge of the three-hour
//! sampling horizon. A window whose start or end is not is REFUSED — HTTP 400
//! `WAFInvalidParameterException` with the service's fixed sentence for that condition
//! (recorded behaviour: the `TimeWindow` member's doc states a narrowing outcome, "if you
//! specify a start time that's earlier than three hours ago, WAF sets it to three hours
//! ago" (`GetSampledRequests$TimeWindow`,
//! `smithy_query(query="operation", operation="GetSampledRequests")`), that the service
//! does not apply, and the recorded wire response for that input is the refusal) — while a
//! window inside the horizon is served and reports the requests the data plane recorded
//! inside it, with its end carried no further forward than the call instant, since no
//! request later than that has been inspected yet.
//!
//! So the window a retrieval client must compute is one whose start sits inside the
//! horizon, not at its edge: `EndTime` now and `StartTime` a little LESS than three hours
//! before it. The refusal is a report like any other — it reads the request and writes
//! nothing — so a window it refused is refused again on every re-poll, and a window inside
//! the horizon still reports the same samples afterwards.
//!
//! The rows span the class rather than one offset: a start exactly at the horizon's edge
//! (the pair the naive poll loop computes), one second past it (the drift that loop
//! accrues), ten minutes past it, ten hours back and a week back (a caller asking for far
//! more than WAF retains), against served rows from just inside the edge to just before
//! the call, each with its own end, at and after the call instant. The samples are driven
//! through the data plane's own entry point
//! ([`service_com_amazonaws_wafv2_awswaf_20190729::service::edge::decide`]) on the SAME
//! shared engine the service is mounted on, and read back over the wire, so what this
//! suite observes is what an SDK observes.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::service::edge::{self, InspectedRequest};

use crate::web_acl_lifecycle::{base64_of, visibility, Waf, TEST_REGION};

/// The `Scope` the web ACLs here live in: an API Gateway stage is a REGIONAL protected
/// resource.
const SCOPE: &str = "REGIONAL";

/// How far back a sampling window reaches, in seconds: "you can specify any time range in
/// the previous three hours", from the `TimeWindow` member's own doc. Written out here
/// rather than imported, so this suite does not restate the code under test.
const SAMPLING_HORIZON_SECS: f64 = 3.0 * 60.0 * 60.0;

/// The whole message WAF refuses a window reaching outside that horizon with — recorded
/// behaviour, written out here so the assertion does not agree with a constant that is
/// wrong.
const OUTSIDE_HORIZON_MESSAGE: &str =
    "Start time and end time must be strictly after current time - 3 hours";

/// How far the clock this suite reads may differ from the clock the handler read: both are
/// the system clock, so the difference is the time the call took. Generous enough that a
/// loaded machine does not fail a row, and far smaller than any offset that decides one.
const CLOCK_SLACK_SECS: f64 = 60.0;

/// The dimension the sample is asked for: the metric name of the web ACL rule that counts
/// the driven traffic.
const RULE_METRIC: &str = "aged-window-rule";

/// The header the counting rule matches on, and the value it matches.
const MARKER_HEADER: &str = "x-aged-window";
const MARKER_VALUE: &str = "sample-me";

/// How many matching requests each web ACL below has decided before its samples are read.
const DRIVEN_REQUESTS: usize = 2;

/// `SampledHTTPRequest$Action` for a request a `Count` rule matched: `RuleAction$Count`
/// "enables WAF to count requests that match the rule, without otherwise affecting what
/// happens to the request" (`ActionValue`).
const COUNTED: &str = "COUNT";

/// Seconds since the Unix epoch, truncated to a whole second so every offset is exactly
/// representable on the wire.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs() as f64
}

/// A stub protected resource: an API Gateway REST API stage, one of the resource forms
/// `AssociateWebACLRequest$ResourceArn` documents. Each web ACL binds its own, so no two
/// of them decide one request.
fn stage_arn(suffix: &str) -> String {
    format!("arn:aws:apigateway:{TEST_REGION}::/restapis/a1b2c3d4{suffix}/stages/prod")
}

/// A web ACL rule that COUNTS a request carrying the marker header, sampled under
/// [`RULE_METRIC`].
fn counting_rule() -> Value {
    json!({
        "Name": RULE_METRIC,
        "Priority": 0,
        "Statement": {
            "ByteMatchStatement": {
                "SearchString": base64_of(MARKER_VALUE),
                "FieldToMatch": { "SingleHeader": { "Name": MARKER_HEADER } },
                "TextTransformations": [{ "Priority": 0, "Type": "NONE" }],
                "PositionalConstraint": "EXACTLY",
            }
        },
        "Action": { "Count": {} },
        "VisibilityConfig": visibility(RULE_METRIC),
    })
}

/// One request as the edge inspects it, carrying the marker the counting rule matches.
fn marked_request() -> InspectedRequest {
    InspectedRequest {
        method: "GET".to_string(),
        uri_path: "/prod/orders".to_string(),
        query_string: String::new(),
        headers: vec![
            ("user-agent".to_string(), "aged-window".to_string()),
            (MARKER_HEADER.to_string(), MARKER_VALUE.to_string()),
        ],
        body: Vec::new(),
        client_ip: "198.51.100.9".to_string(),
    }
}

/// Create a web ACL whose one rule counts the marked request, associate it with
/// `resource`, drive [`DRIVEN_REQUESTS`] marked requests through the data plane, and
/// answer the web ACL's ARN.
async fn web_acl_counting_driven_traffic(
    waf: &Waf,
    shared: &Arc<engine::InMemoryEngine>,
    name: &str,
    resource: &str,
) -> String {
    let created = waf
        .ok(
            "CreateWebACL",
            json!({
                "Name": name,
                "Scope": SCOPE,
                "DefaultAction": { "Allow": {} },
                "VisibilityConfig": visibility(name),
                "Rules": [counting_rule()],
            }),
        )
        .await;
    let arn = created["Summary"]["ARN"]
        .as_str()
        .expect("Summary.ARN")
        .to_string();
    waf.ok(
        "AssociateWebACL",
        json!({ "WebACLArn": arn, "ResourceArn": resource }),
    )
    .await;
    for driven in 1..=DRIVEN_REQUESTS {
        let decision = edge::decide(&**shared, resource, &marked_request())
            .unwrap_or_else(|| panic!("request {driven}: the associated web ACL must decide it"));
        assert!(
            decision.action.is_allow(),
            "request {driven}: a counted match must not stop the request, got the action \
             {:?}",
            decision.action
        );
    }
    arn
}

/// The `GetSampledRequests` request for `arn` over the window `[start, end]`.
fn sampled_request(arn: &str, start: f64, end: f64) -> Value {
    json!({
        "WebAclArn": arn,
        "RuleMetricName": RULE_METRIC,
        "Scope": SCOPE,
        "TimeWindow": { "StartTime": start, "EndTime": end },
        "MaxItems": 100,
    })
}

/// One end of the reported window, in seconds since the epoch.
fn window_end(body: &Value, member: &str, case: &str) -> f64 {
    body["TimeWindow"][member].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: TimeWindow.{member} must be an epoch-seconds number, got {body}")
    })
}

/// Every served answer must report the driven traffic: the window the caller may ask for
/// still holds every sample the horizon holds.
fn assert_reports_the_driven_traffic(body: &Value, case: &str) {
    let samples = body["SampledRequests"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a SampledRequests list, got {body}"));
    assert_eq!(
        samples.len(),
        DRIVEN_REQUESTS,
        "case {case:?}: expected the {DRIVEN_REQUESTS} counted request(s) in the sample, got \
         {samples:?}"
    );
    for sample in samples {
        assert_eq!(
            sample["Action"].as_str(),
            Some(COUNTED),
            "case {case:?}: expected the counted sample's Action {COUNTED:?}, got {sample}"
        );
    }
    assert_eq!(
        body["PopulationSize"].as_i64(),
        Some(DRIVEN_REQUESTS as i64),
        "case {case:?}: expected the sample drawn from a population of {DRIVEN_REQUESTS}, got \
         {body}"
    );
}

/// One row: the case, and the offsets of the requested window's ends from the call instant.
struct Row {
    case: &'static str,
    start_offset: f64,
    end_offset: f64,
}

/// The rows reaching the horizon's far edge or falling outside it: a start at it, and a
/// second, ten minutes, ten hours and a week past it.
fn refused_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a start at the horizon's edge, the window the naive poll loop computes",
            start_offset: -SAMPLING_HORIZON_SECS,
            end_offset: 1.0,
        },
        Row {
            case: "a start one second past the edge, the drift that loop accrues",
            start_offset: -(SAMPLING_HORIZON_SECS + 1.0),
            end_offset: 1.0,
        },
        Row {
            case: "a start ten minutes past the edge",
            start_offset: -(SAMPLING_HORIZON_SECS + 600.0),
            end_offset: 60.0,
        },
        Row {
            case: "a start ten hours back, far more than WAF retains",
            start_offset: -(10.0 * 60.0 * 60.0),
            end_offset: 300.0,
        },
        Row {
            case: "a start a week back",
            start_offset: -(7.0 * 24.0 * 60.0 * 60.0),
            end_offset: 300.0,
        },
    ]
}

/// The rows inside the horizon: from just inside its far edge to just before the call.
fn served_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a start a minute inside the edge, the widest window a client may ask for",
            start_offset: -(SAMPLING_HORIZON_SECS - 60.0),
            end_offset: 1.0,
        },
        Row {
            case: "a start ten minutes inside the edge",
            start_offset: -(SAMPLING_HORIZON_SECS - 600.0),
            end_offset: 60.0,
        },
        Row {
            case: "a start half an hour back, well inside the horizon",
            start_offset: -1800.0,
            end_offset: 300.0,
        },
        Row {
            case: "a start ten minutes back",
            start_offset: -600.0,
            end_offset: 60.0,
        },
    ]
}

/// RULE: a window reaching back to or past the horizon's far edge is refused with the
/// service's fixed sentence, and the refusal reports nothing about the samples.
#[tokio::test]
async fn a_window_reaching_past_the_horizon_is_refused() {
    let (waf, shared) = Waf::sharing_engine();
    let resource = stage_arn("e1");
    let arn = web_acl_counting_driven_traffic(&waf, &shared, "aged-window-acl", &resource).await;

    for row in refused_rows() {
        let case = row.case;
        let base = now_secs();
        let (status, body) = waf
            .call(
                "GetSampledRequests",
                sampled_request(&arn, base + row.start_offset, base + row.end_offset),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a window reaching outside the horizon must be refused, got \
             {status} with {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(OUTSIDE_HORIZON_MESSAGE),
            "case {case:?}: expected the message {OUTSIDE_HORIZON_MESSAGE:?}, got {body}"
        );
        assert!(
            body["SampledRequests"].is_null() && body["PopulationSize"].is_null(),
            "case {case:?}: a refusal reports no sample, got {body}"
        );
    }
}

/// RULE, the served side: a window inside the horizon reports the requests the data plane
/// recorded inside it, with its end carried no further forward than the call instant.
#[tokio::test]
async fn a_window_inside_the_horizon_reports_the_driven_traffic() {
    let (waf, shared) = Waf::sharing_engine();
    let resource = stage_arn("e2");
    let arn = web_acl_counting_driven_traffic(&waf, &shared, "aged-window-inside", &resource).await;

    for row in served_rows() {
        let case = row.case;
        let base = now_secs();
        let requested_start = base + row.start_offset;
        let requested_end = base + row.end_offset;
        let (status, body) = waf
            .call(
                "GetSampledRequests",
                sampled_request(&arn, requested_start, requested_end),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a window inside the horizon must be served, got {status} with \
             {body}"
        );

        let start = window_end(&body, "StartTime", case);
        let end = window_end(&body, "EndTime", case);
        assert_eq!(
            start, requested_start,
            "case {case:?}: a start inside the horizon must be reported as requested \
             ({requested_start}), got {start}"
        );
        assert!(
            end >= start && end <= requested_end && end <= base + CLOCK_SLACK_SECS,
            "case {case:?}: expected the reported end in [{start}, {requested_end}] and no \
             later than the call instant ({base}), got {end}"
        );

        assert_reports_the_driven_traffic(&body, case);
    }
}

/// RULE, the part that makes this a report: neither answer consumes the window, so the
/// SAME pinned pair earns the same answer on every re-poll — the refused full-horizon pair
/// stays refused, and a pinned window inside the horizon keeps reporting the same samples.
#[tokio::test]
async fn the_same_pinned_window_earns_the_same_answer_on_every_re_poll() {
    let (waf, shared) = Waf::sharing_engine();
    let resource = stage_arn("e3");
    let arn = web_acl_counting_driven_traffic(&waf, &shared, "aged-window-polled", &resource).await;

    // The two pairs a client computes ONCE and then re-polls, one reaching the horizon's
    // far edge and one inside it.
    let pinned = now_secs();
    for poll in 1..=3 {
        let case = format!("poll {poll} of the pinned full-horizon window");
        let (status, body) = waf
            .call(
                "GetSampledRequests",
                sampled_request(
                    &arn,
                    pinned - SAMPLING_HORIZON_SECS,
                    pinned + 300.0,
                ),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: every re-poll of the pinned full-horizon window must be refused, \
             got {status} with {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(OUTSIDE_HORIZON_MESSAGE),
            "case {case:?}: expected the message {OUTSIDE_HORIZON_MESSAGE:?}, got {body}"
        );

        let case = format!("poll {poll} of the pinned window inside the horizon");
        let requested_start = pinned - (SAMPLING_HORIZON_SECS - 600.0);
        let body = waf
            .ok(
                "GetSampledRequests",
                sampled_request(&arn, requested_start, pinned + 300.0),
            )
            .await;
        let start = window_end(&body, "StartTime", &case);
        assert_eq!(
            start, requested_start,
            "case {case:?}: expected the reported start as requested ({requested_start}), got \
             {start}"
        );
        assert_reports_the_driven_traffic(&body, &case);
    }
}
