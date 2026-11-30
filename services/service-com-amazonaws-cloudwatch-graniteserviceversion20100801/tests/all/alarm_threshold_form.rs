// SPDX-License-Identifier: CC0-1.0

//! How a metric alarm may state the THRESHOLD it grades its watched series against.
//!
//! The rule under test: **an alarm states exactly ONE threshold source, and its
//! `ComparisonOperator` decides which source that is** — the three range operators
//! "LessThanLowerOrGreaterThanUpperThreshold, LessThanLowerThreshold, and
//! GreaterThanUpperThreshold are used only for alarms based on anomaly detection models"
//! (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="ComparisonOperator")`) and
//! read the band named by `ThresholdMetricId` ("If this is an alarm based on an anomaly
//! detection model, make this value match the ID of the ANOMALY_DETECTION_BAND function.",
//! `$ThresholdMetricId`), while every other operator reads the number in `Threshold`, which
//! "is required for alarms based on static thresholds, but should not be used for alarms based
//! on anomaly detection models" (`$Threshold`).
//!
//! So three requests state no single threshold and are refused with HTTP 400 — the class this
//! service answers a request whose members cannot stand together with, whose legacy query code
//! is `ValidationError` — before any alarm is created:
//!
//! * both sources at once;
//! * a band the request's own `Metrics` array holds no query of, so the designated bounds are
//!   computed by nothing;
//! * a range comparison with no band for it to read.
//!
//! The rows below differ along which operator the alarm carries (every value of the modelled
//! `ComparisonOperator` set), along which source it states, along the form the series is stated
//! in (one metric or a query array), and along how the designated id misses the array — not in
//! the name of an alarm or of a metric.

use serde_json::{json, Value};

use crate::harness::{build_router, call, described_alarm, error_code, error_message, AlarmKind};

/// The namespace and metric every row below watches: one series, so no row's outcome depends on
/// what is published.
const NAMESPACE: &str = "Custom/Thresholds";
const METRIC: &str = "Latency";

/// The error shape this service answers a request whose members cannot stand together with, as
/// the JSON wire names it.
const VALIDATION: &str = "ValidationException";

/// The values `ComparisonOperator` declares that compare against a BAND
/// (`smithy_query(query="shape",shape="ComparisonOperator")`, the three the member's own
/// documentation reserves for anomaly-detection alarms).
const RANGE_OPERATORS: [&str; 3] = [
    "GreaterThanUpperThreshold",
    "LessThanLowerThreshold",
    "LessThanLowerOrGreaterThanUpperThreshold",
];

/// The values it declares that compare against a NUMBER: the rest of the same set.
const STATIC_OPERATORS: [&str; 4] = [
    "GreaterThanOrEqualToThreshold",
    "GreaterThanThreshold",
    "LessThanThreshold",
    "LessThanOrEqualToThreshold",
];

/// How CloudWatch refuses a request stating both threshold sources.
const BOTH_SOURCES: &str = "Threshold and ThresholdMetricId cannot both be set";

/// How it refuses a range comparison that names no band.
const RANGE_WITHOUT_BAND: &str = "ComparisonOperators for ranges require ThresholdMetricId to be set";

/// How it refuses a band no query of the request's array computes.
const UNDESIGNATED_BAND: &str =
    "Metrics list must contain exactly one metric matching the ThresholdMetricId parameter";

/// The query that retrieves the series a band is drawn around, and that an array-form alarm
/// watches.
fn retrieval_query() -> Value {
    json!({
        "Id": "m1",
        "MetricStat": {
            "Metric": {"Namespace": NAMESPACE, "MetricName": METRIC},
            "Period": 60,
            "Stat": "Average",
        },
        "ReturnData": true,
    })
}

/// The query that computes the band an anomaly-detection alarm compares against.
fn band_query(id: &str) -> Value {
    json!({"Id": id, "Expression": "ANOMALY_DETECTION_BAND(m1, 2)", "ReturnData": true})
}

/// The members every row shares, less the ones that state the threshold and the series.
fn base_alarm(name: &str) -> Value {
    json!({"AlarmName": name, "EvaluationPeriods": 2})
}

/// `request` with `patch` merged in.
fn with(mut request: Value, patch: Value) -> Value {
    let members = request
        .as_object_mut()
        .expect("the request being patched is a JSON object");
    for (member, value) in patch.as_object().cloned().unwrap_or_default() {
        members.insert(member, value);
    }
    request
}

/// The single-metric form of the series an alarm watches.
fn single_metric_form() -> Value {
    json!({
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Statistic": "Average",
        "Period": 300,
    })
}

/// One row: the request it writes, and the refusal it must be answered with — `None` for a row
/// the service creates the alarm for.
struct Row {
    /// What this row varies, named in every assertion it makes.
    case: String,
    /// The request, less its alarm name.
    patch: Value,
    /// The sentence the refusal must carry, or `None` when the alarm is created.
    refusal: Option<&'static str>,
}

/// Every row of the table, built from the operator sets rather than from one recorded request.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();

    // A band alarm: the array holds the query the threshold comes from, under each operator that
    // reads a band.
    for operator in RANGE_OPERATORS {
        rows.push(Row {
            case: format!("a band alarm under {operator}"),
            patch: json!({
                "Metrics": [retrieval_query(), band_query("ad1")],
                "ThresholdMetricId": "ad1",
                "ComparisonOperator": operator,
            }),
            refusal: None,
        });
        // The same request with a number beside the band: two sources for one comparison.
        rows.push(Row {
            case: format!("a band and a number together under {operator}"),
            patch: json!({
                "Metrics": [retrieval_query(), band_query("ad1")],
                "ThresholdMetricId": "ad1",
                "Threshold": 100.0,
                "ComparisonOperator": operator,
            }),
            refusal: Some(BOTH_SOURCES),
        });
        // A range comparison with the number alone, in the single-metric form.
        rows.push(Row {
            case: format!("a number alone under {operator}, as one metric"),
            patch: with(
                single_metric_form(),
                json!({"Threshold": 100.0, "ComparisonOperator": operator}),
            ),
            refusal: Some(RANGE_WITHOUT_BAND),
        });
        // And with neither source, in the array form.
        rows.push(Row {
            case: format!("no threshold at all under {operator}, as a query array"),
            patch: json!({
                "Metrics": [retrieval_query()],
                "ComparisonOperator": operator,
            }),
            refusal: Some(RANGE_WITHOUT_BAND),
        });
        // A band the array does not compute: the id names no query of it.
        rows.push(Row {
            case: format!("a band id absent from the array under {operator}"),
            patch: json!({
                "Metrics": [retrieval_query(), band_query("ad1")],
                "ThresholdMetricId": "ad_missing",
                "ComparisonOperator": operator,
            }),
            refusal: Some(UNDESIGNATED_BAND),
        });
    }

    // A static alarm under every operator that reads a number, in both forms the series can be
    // stated in.
    for operator in STATIC_OPERATORS {
        rows.push(Row {
            case: format!("a number under {operator}, as one metric"),
            patch: with(
                single_metric_form(),
                json!({"Threshold": 100.0, "ComparisonOperator": operator}),
            ),
            refusal: None,
        });
        rows.push(Row {
            case: format!("a number under {operator}, as a query array"),
            patch: json!({
                "Metrics": [retrieval_query()],
                "Threshold": 100.0,
                "ComparisonOperator": operator,
            }),
            refusal: None,
        });
        // A band under an operator that reads a number is still a band the array has to compute.
        rows.push(Row {
            case: format!("a band id absent from the array under {operator}"),
            patch: json!({
                "Metrics": [retrieval_query()],
                "ThresholdMetricId": "ad1",
                "ComparisonOperator": operator,
            }),
            refusal: Some(UNDESIGNATED_BAND),
        });
    }

    // A band with no array at all: nothing computes the bounds the id designates.
    rows.push(Row {
        case: "a band id with no query array, as one metric".to_string(),
        patch: with(
            single_metric_form(),
            json!({
                "ThresholdMetricId": "ad1",
                "ComparisonOperator": RANGE_OPERATORS[0],
            }),
        ),
        refusal: Some(UNDESIGNATED_BAND),
    });

    rows
}

#[tokio::test]
async fn an_alarm_is_created_only_when_it_states_one_threshold_its_operator_reads() {
    let router = build_router();
    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("threshold-form-{index}");
        let case = &row.case;
        let request = with(base_alarm(&name), row.patch);
        let (status, body) = call(&router, "PutMetricAlarm", &request).await;
        let stored = described_alarm(&router, AlarmKind::Metric, &name).await;
        match row.refusal {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the alarm to be created, got HTTP {status} with \
                     {body}"
                );
                assert!(
                    stored.is_some(),
                    "case {case:?}: an accepted write must leave the alarm readable, got \
                     {stored:?}"
                );
            }
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, VALIDATION),
                    "case {case:?}: expected HTTP 400 {VALIDATION}, got {status} with {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the refusal {expected:?}, got {message:?}"
                );
                assert_eq!(
                    stored, None,
                    "case {case:?}: a refused write must create no alarm, got {stored:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_band_an_accepted_alarm_names_round_trips_through_the_reader() {
    let router = build_router();
    let name = "band-threshold-roundtrip";
    let request = with(
        base_alarm(name),
        json!({
            "Metrics": [retrieval_query(), band_query("ad1")],
            "ThresholdMetricId": "ad1",
            "ComparisonOperator": "GreaterThanUpperThreshold",
        }),
    );
    let (status, body) = call(&router, "PutMetricAlarm", &request).await;
    assert_eq!(
        status, 200,
        "the band alarm must be created, got HTTP {status} with {body}"
    );

    let stored = described_alarm(&router, AlarmKind::Metric, name)
        .await
        .unwrap_or_default();
    assert_eq!(
        stored.get("ThresholdMetricId").and_then(Value::as_str),
        Some("ad1"),
        "the alarm must report the query its threshold comes from, got {stored}"
    );
    assert!(
        stored.get("Threshold").is_none(),
        "an alarm thresholded by a band carries no number, got {stored}"
    );

    // A second write that adds the number to the alarm that already exists is refused, and the
    // alarm it would have replaced keeps the band it was created with.
    let (status, body) = call(
        &router,
        "PutMetricAlarm",
        &with(
            base_alarm(name),
            json!({
                "Metrics": [retrieval_query(), band_query("ad1")],
                "ThresholdMetricId": "ad1",
                "Threshold": 100.0,
                "ComparisonOperator": "GreaterThanUpperThreshold",
            }),
        ),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, VALIDATION),
        "a write stating both sources is refused, got {status} with {body}"
    );
    assert_eq!(
        error_message(&body),
        BOTH_SOURCES,
        "expected the two-source refusal, got {body}"
    );
    let after = described_alarm(&router, AlarmKind::Metric, name)
        .await
        .unwrap_or_default();
    assert_eq!(
        after.get("ThresholdMetricId").and_then(Value::as_str),
        Some("ad1"),
        "the refused write must leave the alarm as it was, got {after}"
    );
    assert!(
        after.get("Threshold").is_none(),
        "the refused write must not add a number to the alarm, got {after}"
    );
}
