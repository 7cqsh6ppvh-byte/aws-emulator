// SPDX-License-Identifier: CC0-1.0

//! The granularity rule EVERY Lightsail metric read holds its `period` to, driven
//! over the wire through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router — so the modelled-constraint walk, the
//! handler and the awsJson error envelope are all exercised rather than bypassed.
//!
//! The rule under test: a metric read's `period` is a granularity in SECONDS, and
//! Lightsail serves only whole minutes of it — a value the modelled `MetricPeriod`
//! range admits (`@range(min: 60, max: 86400)`,
//! `smithy_query(query="shape",shape="MetricPeriod")`) but that 60 does not divide
//! is refused with the modelled 400 `InvalidInputException`, in the sentence the
//! operation words that rule with, instead of being served a series whose window
//! boundaries no granularity of the service corresponds to. The rule is the
//! MEMBER's, not one operation's, so it is driven across every reader the member
//! appears on — the modelled range alone would pass each of these values through.
//!
//! Each row names the operation, so the three wordings this service is recorded
//! using stay distinguishable:
//!
//! * the bucket and distribution reads state the granularity rule in a sentence of
//!   its own, having stated the range in another;
//! * the container-service read states both rules of the member in ONE sentence;
//! * the instance, load balancer and relational database reads aggregate every
//!   request-level finding, so the granularity arrives as one finding in that
//!   envelope (the envelope itself is `metric_request_aggregated_findings.rs`).
//!
//! The other half of the rule is pinned too: a granularity that IS a whole number
//! of minutes is never refused for its granularity on any of those readers, and
//! the bucket read — for a bucket the account holds — serves it.

use serde_json::{json, Value};

use crate::bucket_metric_data::{datapoints, error_code, now_secs, request, Emulator, MAX_PERIOD, MIN_PERIOD};

/// The wire error (awsJson `__type`) of every refusal in this suite: the modelled
/// shape's own name, the one client-input error these operations model
/// (`smithy_query(query="shape",shape="InvalidInputException")`, `httpError 400`).
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` the readers that state one sentence at a time carry.
const INVALID_INPUT_CODE: &str = "InvalidInputException";

/// The body `code` the readers that aggregate their findings carry.
const INVALID_PARAMS_CODE: &str = "InvalidParams";

/// The Region every call here is signed for. The distribution APIs are served from
/// this one alone, and every other reader is Region-scoped rather than
/// Region-restricted, so one Region serves the whole table.
const REGION: &str = "us-east-1";

/// The window every row asks over: well formed and short enough that no row's
/// granularity puts it over the service's datapoint limit, so the only rule a
/// refusal can be about is the one the row varies.
const WINDOW_START: i64 = 1_760_000_000;
/// See [`WINDOW_START`].
const WINDOW_END: i64 = WINDOW_START + 3_600;

/// The seconds a granularity has to be a whole number of.
///
/// SOURCE: the sentence the service states the rule with, in every one of its
/// three wordings — a whole number of minutes.
const GRANULARITY: i64 = 60;

/// Granularities INSIDE the modelled range that no whole minute divides, differing
/// along what the rule generalises over: one second past the published minimum, a
/// minute and a half, one second either side of a five-minute granularity, one past
/// the hour, one short of a day and one short of the published maximum.
const OFF_THE_MINUTE: &[i64] = &[
    MIN_PERIOD + 1,
    90,
    299,
    301,
    3_601,
    86_341,
    MAX_PERIOD - 1,
];

/// Granularities the rule admits: both published bounds of the modelled range, and
/// whole minutes between them — a minute, two, five, an hour and half a day.
const WHOLE_MINUTES: &[i64] = &[MIN_PERIOD, 2 * MIN_PERIOD, 300, 3_600, 43_200, MAX_PERIOD];

/// A name of the right modelled form (`ResourceName`, `^\w[\w\-]*\w$`) that nothing
/// is created under: the granularity is a rule about the REQUEST, so it is answered
/// before the resource the request names is resolved.
const MISSING_NAME: &str = "never-created-metric-target";

/// The bucket a case stands up, so the whole-minute half of the rule is proved by a
/// read that is actually SERVED rather than only by one that is not refused.
const HELD_BUCKET: &str = "granularity-store";

/// One metric reader, as the operation plus the member carrying the resource name
/// and the rest of the request's own parameters, and the refusal an off-the-minute
/// granularity earns from it.
struct Reader {
    operation: &'static str,
    /// The request body, without `period`.
    body: Value,
    /// The whole `message` of the refusal, and the body `code` beside it.
    message: String,
    code: &'static str,
}

/// Every reader the modelled `period` member appears on, with the sentence each
/// words the granularity rule in.
///
/// SOURCE of the set: `smithy_query(query="digest")` — `GetBucketMetricData`,
/// `GetContainerServiceMetricData`, `GetDistributionMetricData`,
/// `GetInstanceMetricData`, `GetLoadBalancerMetricData` and
/// `GetRelationalDatabaseMetricData` are the operations whose input carries a
/// `MetricPeriod` member. Each `metricName`/`unit` pair below is one the named
/// resource publishes, so a row's only fault is its granularity.
fn readers() -> Vec<Reader> {
    // The two sentences that state one rule at a time, and the one that states
    // both rules of the member together. Every character of each is the service's
    // own fixed text.
    let own_sentence = format!("Invalid period, must be a multiple of {GRANULARITY}.");
    let both_rules = format!(
        "Period must be between {MIN_PERIOD} and {MAX_PERIOD} and must be a multiple of \
         {GRANULARITY}"
    );
    // The aggregating readers report one finding per rule broken, after the count
    // of findings; a row here breaks exactly this one.
    let one_finding = format!(
        "There were 1 issues found with your request. Period must be greater than 0 and a \
         multiple of {GRANULARITY}."
    );

    vec![
        Reader {
            operation: "GetBucketMetricData",
            body: json!({
                "bucketName": MISSING_NAME,
                "metricName": "NumberOfObjects",
                "unit": "Count",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            message: own_sentence.clone(),
            code: INVALID_INPUT_CODE,
        },
        Reader {
            operation: "GetDistributionMetricData",
            body: json!({
                "distributionName": MISSING_NAME,
                "metricName": "Requests",
                "unit": "None",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Sum"],
            }),
            message: own_sentence,
            code: INVALID_INPUT_CODE,
        },
        Reader {
            operation: "GetContainerServiceMetricData",
            body: json!({
                "serviceName": MISSING_NAME,
                "metricName": "CPUUtilization",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            message: both_rules,
            code: INVALID_INPUT_CODE,
        },
        Reader {
            operation: "GetInstanceMetricData",
            body: json!({
                "instanceName": MISSING_NAME,
                "metricName": "CPUUtilization",
                "unit": "Percent",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            message: one_finding.clone(),
            code: INVALID_PARAMS_CODE,
        },
        Reader {
            operation: "GetLoadBalancerMetricData",
            body: json!({
                "loadBalancerName": MISSING_NAME,
                "metricName": "RequestCount",
                "unit": "Count",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Sum"],
            }),
            message: one_finding.clone(),
            code: INVALID_PARAMS_CODE,
        },
        Reader {
            operation: "GetRelationalDatabaseMetricData",
            body: json!({
                "relationalDatabaseName": MISSING_NAME,
                "metricName": "CPUUtilization",
                "unit": "Percent",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            message: one_finding,
            code: INVALID_PARAMS_CODE,
        },
    ]
}

/// `body` with `period` set to `period`.
fn at_period(body: &Value, period: i64) -> Value {
    let mut request = body.clone();
    request["period"] = json!(period);
    request
}

/// The `message` of a refusal body, or a stand-in naming its absence.
fn message_of(body: &Value) -> &str {
    body["message"].as_str().unwrap_or("<no message>")
}

/// RULE: a `period` the modelled range admits but 60 does not divide is refused
/// with the modelled 400 `InvalidInputException` and the sentence the operation
/// words the granularity rule with — on every reader the member appears on, and
/// without echoing the rejected value.
#[tokio::test]
async fn an_off_the_minute_period_is_refused_by_every_metric_reader() {
    let emulator = Emulator::new();

    for reader in readers() {
        for period in OFF_THE_MINUTE {
            let case = format!("{} at a period of {period}", reader.operation);
            let (status, body) = emulator
                .call(REGION, reader.operation, at_period(&reader.body, *period))
                .await;
            assert_eq!(
                status, 400,
                "case {case}: expected HTTP 400, got {status} {body:?}"
            );
            assert_eq!(
                error_code(&body),
                INVALID_INPUT,
                "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
            );
            assert_eq!(
                body["code"].as_str(),
                Some(reader.code),
                "case {case}: expected the body code {}, got {body:?}",
                reader.code
            );
            assert_eq!(
                message_of(&body),
                reader.message.as_str(),
                "case {case}: expected the message {:?}, got {body:?}",
                reader.message
            );
            // The sentence is fixed text: it states the rule, and carries no value
            // the request supplied.
            let message = message_of(&body);
            assert!(
                !message.contains(&period.to_string()),
                "case {case}: expected the rule stated without the rejected value, got \
                 {message:?}"
            );
            assert!(
                !message.contains(MISSING_NAME),
                "case {case}: expected a refusal about the request rather than the resource, \
                 got {message:?}"
            );
        }
    }
}

/// RULE: the other side of the same rule — a `period` that IS a whole number of
/// minutes is never refused for its granularity, at either published bound of the
/// modelled range or between them, on any of those readers.
#[tokio::test]
async fn a_whole_number_of_minutes_is_never_refused_for_its_granularity() {
    let emulator = Emulator::new();

    for reader in readers() {
        for period in WHOLE_MINUTES {
            let case = format!("{} at a period of {period}", reader.operation);
            let (_, body) = emulator
                .call(REGION, reader.operation, at_period(&reader.body, *period))
                .await;
            let message = message_of(&body);
            assert!(
                !message.contains("multiple of"),
                "case {case}: expected a whole number of minutes to pass the granularity rule, \
                 got {message:?}"
            );
            assert_ne!(
                message,
                reader.message.as_str(),
                "case {case}: expected a whole number of minutes to pass the granularity rule, \
                 got {body:?}"
            );
        }
    }
}

/// RULE: a granularity the rule admits is SERVED — read back through a reader whose
/// resource the account holds, every whole minute of the modelled range answers the
/// bucket's measurement as one datapoint, so the accepted half of the rule is
/// proved by a served answer rather than only by an absent refusal.
#[tokio::test]
async fn every_whole_minute_granularity_is_served_for_a_held_resource() {
    let emulator = Emulator::new();
    emulator.create_bucket(REGION, HELD_BUCKET, false).await;

    for period in WHOLE_MINUTES {
        let case = format!("GetBucketMetricData at a period of {period}");
        // A window wide enough to hold the instant the measurement is taken at
        // whatever granularity it is cut at.
        let body = emulator
            .ok(
                REGION,
                "GetBucketMetricData",
                request(
                    HELD_BUCKET,
                    "NumberOfObjects",
                    "Count",
                    *period,
                    now_secs() - MAX_PERIOD,
                    now_secs() + MAX_PERIOD,
                    &["Average"],
                ),
                200,
            )
            .await;
        let points = datapoints(&case, &body);
        assert_eq!(
            points.len(),
            1,
            "case {case}: expected the one measurement this read takes, got {body:?}"
        );
        let timestamp = points[0]["timestamp"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case}: expected a timestamp, got {body:?}"));
        let window_start = timestamp as i64;
        assert_eq!(
            window_start.rem_euclid(*period),
            0,
            "case {case}: expected the datapoint at the start of a {period}-second window, got \
             {body:?}"
        );
    }
}
