// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the metric math TIME functions: `MINUTE`, `HOUR`, `DAY`, `DATE`,
//! `MONTH`, `YEAR` and `EPOCH`.
//!
//! RULE: each answers, per datapoint, a field of that datapoint's own time stamp read in UTC —
//! `EPOCH` the seconds since the epoch — so an expression using one is a request the service
//! ANSWERS rather than refuses. The rows span the family (every function) and the instants it
//! is read at (several distinct minutes, hours and days), and the expectation for each row is
//! that field of the instant the row published, so a value that is not derived from the
//! datapoint's time stamp cannot pass.
//!
//! The suite drives the service over the wire it speaks (`awsJson1_0`, `POST /` with
//! `X-Amz-Target`).

use std::time::{SystemTime, UNIX_EPOCH};

use ::chrono::{DateTime, Datelike, Timelike};
use serde_json::{json, Value};

use crate::harness::{build_router, ok};

/// One minute, in the epoch seconds every published time stamp carries.
const MINUTE: f64 = 60.0;

/// The namespace this suite publishes into.
const NAMESPACE: &str = "Metrics/TimeFunctions";

/// A minute-aligned instant a few minutes in the past, which a publish may stamp ("as much as
/// two weeks before the current date", `PutMetricData`).
fn base_time() -> f64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 5.0 * MINUTE
}

/// The value of one time function over the one datapoint stamped `at`.
async fn time_field(
    router: &smithy_server_runtime::MultiServiceRouter,
    metric: &str,
    at: f64,
    function: &str,
) -> Vec<f64> {
    let body = ok(
        router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [
                {
                    "Id": "m1",
                    "ReturnData": false,
                    "MetricStat": {
                        "Metric": {"Namespace": NAMESPACE, "MetricName": metric},
                        "Period": 60,
                        "Stat": "Sum",
                    },
                },
                {"Id": "e1", "Expression": format!("{function}(m1)"), "Period": 60},
            ],
            "StartTime": at,
            "EndTime": at + MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetMetricData returns MetricDataResults, got {body}"));
    assert_eq!(
        results.len(),
        1,
        "case {function}: one returned query answers one result, got {body}"
    );
    results[0]
        .get("Values")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// RULE: each time function answers the named UTC field of each datapoint's own time stamp,
/// and a request using one is answered rather than refused.
#[tokio::test]
async fn a_time_function_answers_the_utc_field_of_each_time_stamp() {
    let router = build_router();
    let base = base_time();
    // The instants the rows read: distinct minutes of an hour, a different hour, and a
    // different day — the fields the functions report differ along each of them.
    let instants: [(&str, f64); 4] = [
        ("Now", base),
        ("MinutesBack", base - 7.0 * MINUTE),
        ("HoursBack", base - 3.0 * 60.0 * MINUTE),
        ("DaysBack", base - 4.0 * 24.0 * 60.0 * MINUTE),
    ];
    for (metric, at) in instants {
        ok(
            &router,
            "PutMetricData",
            &json!({
                "Namespace": NAMESPACE,
                "MetricData": [{"MetricName": metric, "Value": 1.0, "Timestamp": at}],
            }),
        )
        .await;
    }

    for (metric, at) in instants {
        // The time stamp the series is FOLDED at: a regular-resolution datapoint is aggregated
        // in the minute it was published in, and the time stamp of that period is what the
        // functions read.
        let period = (at / MINUTE).floor() * MINUTE;
        #[allow(clippy::cast_possible_truncation)]
        let utc = DateTime::from_timestamp(period as i64, 0).expect("the instant is a date");
        // (the function, the field of that instant it answers)
        let rows: [(&str, f64); 7] = [
            ("MINUTE", f64::from(utc.minute())),
            ("HOUR", f64::from(utc.hour())),
            ("DAY", f64::from(utc.weekday().number_from_monday())),
            ("DATE", f64::from(utc.day())),
            ("MONTH", f64::from(utc.month())),
            ("YEAR", f64::from(utc.year())),
            ("EPOCH", period),
        ];
        for (function, expected) in rows {
            let actual = time_field(&router, metric, at, function).await;
            assert_eq!(
                actual,
                vec![expected],
                "case {function} over {metric} at {period}: expected {expected}, got {actual:?}"
            );
        }
    }
}

/// RULE: a time function is applied to every series it is given, so over an ARRAY of series it
/// answers one series per member rather than refusing the operand.
#[tokio::test]
async fn a_time_function_reads_every_series_of_an_array() {
    let router = build_router();
    let base = base_time();
    for metric in ["ArrayOne", "ArrayTwo"] {
        ok(
            &router,
            "PutMetricData",
            &json!({
                "Namespace": NAMESPACE,
                "MetricData": [{"MetricName": metric, "Value": 1.0, "Timestamp": base}],
            }),
        )
        .await;
    }
    #[allow(clippy::cast_possible_truncation)]
    let utc = DateTime::from_timestamp(base as i64, 0).expect("the instant is a date");
    let expected = f64::from(utc.hour());

    let body = ok(
        &router,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "e1",
                "Expression": format!("HOUR(SEARCH('{{{NAMESPACE}}} Array', 'Sum', 60))"),
                "Period": 60,
            }],
            "StartTime": base,
            "EndTime": base + MINUTE,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let values: Vec<Vec<f64>> = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetMetricData returns MetricDataResults, got {body}"))
        .iter()
        .map(|result| {
            result
                .get("Values")
                .and_then(Value::as_array)
                .map(|listed| listed.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(
        values,
        vec![vec![expected], vec![expected]],
        "case HOUR over a searched array: expected the hour {expected} for each of the two \
         series, got {values:?}"
    );
}
