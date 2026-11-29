// SPDX-License-Identifier: CC0-1.0

//! What a metric alarm reports across a pause in publishing that lasts MINUTES, end to end over
//! the wire.
//!
//! # The rule under test
//!
//! > An alarm's state is decided by the most recent REAL datapoints its EVALUATION RANGE holds,
//! > and that range reaches back over a span of clock measured in minutes rather than over a few
//! > of the alarm's own periods — so an alarm whose newest non-missing datapoint still stands
//! > against its threshold keeps the state that datapoint decided for the whole of a window a
//! > client watches it across while nothing is published, and only data that contradicts it, or a
//! > silence longer than that span, moves it; a silence longer than the span is decided by the
//! > alarm's `TreatMissingData` arm.
//!
//! CloudWatch "attempts to retrieve a higher number of data points than the number specified as
//! Evaluation Periods", "the exact number of data points it attempts to retrieve depends on the
//! length of the alarm period and whether it is based on a metric with standard resolution or high
//! resolution", and "all real data points in the evaluation range are included in the evaluation"
//! — so a pause is not data. `TreatMissingData` ("Sets how this alarm is to handle missing data
//! points … Valid Values: `breaching | notBreaching | ignore | missing`",
//! `PutMetricAlarmInput$TreatMissingData`) decides only the windows no real datapoint of the range
//! stands for, which is what a silence longer than the range leaves behind.
//!
//! Why the length of the pause is the point: the windows an alarm's state is read ACROSS are
//! minutes long — a scaling cooldown, a suspension of one scaling dimension, a deploy or
//! maintenance freeze — and a client observes such a window by reading the alarm repeatedly while
//! publishing nothing. An alarm that un-latches part-way through one makes the window unobservable:
//! "nothing happened because the activity is suspended" cannot be told from "nothing happened
//! because the alarm stopped asking".
//!
//! # What the rows span
//!
//! Each row publishes ONE breaching datapoint into a series of its own, stamped a chosen number of
//! minutes before the newest window its own alarm grades, and reads the state back through
//! `DescribeAlarms`. They differ along what the rule generalises over: how long the pause is (one,
//! three, five, ten and twelve minutes, and half an hour — past every row's range), the alarm's
//! `Period` (10, 30, 60 and 300 seconds — "Valid values are 10, 20, 30, and any multiple of 60",
//! `PutMetricAlarmInput$Period`), the `StorageResolution` the series is stored at (1 and 60), the
//! comparison direction, the missing-data arm (`missing`, `notBreaching`, `breaching`, `ignore`),
//! the "M out of N" shape, and whether contradicting data arrives during the pause.
//!
//! Nothing here waits out a span of the clock: a pause of any length is driven by stamping the
//! row's datapoints in the windows its own alarm grades ([`crate::harness::graded_window_stamp`]).

use serde_json::{json, Value};

use crate::harness::{build_router, graded_window_stamp, ok, wait_for_evaluation};

/// The customer namespace every row publishes into.
const NAMESPACE: &str = "Custom/PauseOfMinutes";

/// The metric every row's alarm watches; the rows are told apart by their `Series` dimension.
const METRIC: &str = "SuspensionDriver";

/// The threshold every row's alarm carries, and the two values the rows publish: one above it and
/// one below it, so a row can breach either comparison direction and contradict the other.
const THRESHOLD: f64 = 100.0;
const ABOVE: f64 = 180.0;
const BELOW: f64 = 20.0;

/// One minute, in seconds: the unit the pauses below are expressed in.
const MINUTE: f64 = 60.0;

/// One datapoint a row publishes: its value and how many MINUTES before the newest window its
/// alarm's evaluation grades it is stamped.
#[derive(Debug, Clone, Copy)]
struct Datum {
    value: f64,
    age_minutes: f64,
}

/// A datapoint of `value` stamped `age_minutes` before the newest graded window.
const fn datum(value: f64, age_minutes: f64) -> Datum {
    Datum { value, age_minutes }
}

/// One row: the alarm's shape, the series it reads and the state the evaluation must compute.
struct Row {
    case: &'static str,
    /// The alarm's `Period`, in seconds.
    period: i64,
    /// The alarm's `EvaluationPeriods`.
    evaluation_periods: i64,
    /// The alarm's `DatapointsToAlarm`.
    datapoints_to_alarm: i64,
    /// The `StorageResolution` the row's datapoints are published with.
    storage_resolution: i64,
    /// The alarm's `ComparisonOperator`.
    comparison: &'static str,
    /// The alarm's `TreatMissingData`.
    treat_missing: &'static str,
    /// What the row publishes, oldest first.
    data: &'static [Datum],
    /// The `StateValue` the evaluation must report.
    expected: &'static str,
}

/// The state every alarm is created in — "the alarm state is immediately set to
/// INSUFFICIENT_DATA" (`PutMetricAlarm`) — which is the state the `ignore` arm maintains for an
/// evaluation that decides nothing.
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

const ROWS: &[Row] = &[
    Row {
        case: "a minute of silence after the breach, on one-minute periods",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 1.0)],
        expected: "ALARM",
    },
    Row {
        case: "three minutes of silence after the breach, on one-minute periods",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 3.0)],
        expected: "ALARM",
    },
    Row {
        case: "five minutes of silence under the notBreaching arm, on one-minute periods",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 5.0)],
        expected: "ALARM",
    },
    Row {
        case: "ten minutes of silence after the breach, on one-minute periods",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 10.0)],
        expected: "ALARM",
    },
    Row {
        case: "twelve minutes of silence after the breach, on one-minute periods",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 12.0)],
        expected: "ALARM",
    },
    Row {
        case: "ten minutes of silence after a breach of the scale-in direction",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "LessThanThreshold",
        treat_missing: "missing",
        data: &[datum(BELOW, 10.0)],
        expected: "ALARM",
    },
    Row {
        case: "ten minutes of silence on ten-second periods over a high-resolution series",
        period: 10,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 10.0)],
        expected: "ALARM",
    },
    Row {
        case: "ten minutes of silence on thirty-second periods under the notBreaching arm",
        period: 30,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 10.0)],
        expected: "ALARM",
    },
    Row {
        case: "five minutes of silence on five-minute periods",
        period: 300,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 5.0)],
        expected: "ALARM",
    },
    Row {
        case: "ten minutes of silence after one breach of a one-of-three alarm",
        period: 60,
        evaluation_periods: 3,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 10.0)],
        expected: "ALARM",
    },
    Row {
        case: "five minutes of silence after data that contradicts the breach",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 10.0), datum(BELOW, 5.0)],
        expected: "OK",
    },
    Row {
        case: "half an hour of silence, past the range, under the missing arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 30.0)],
        expected: INSUFFICIENT_DATA,
    },
    Row {
        case: "half an hour of silence, past the range, under the notBreaching arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 30.0)],
        expected: "OK",
    },
    Row {
        case: "half an hour of silence, past the range, under the breaching arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "breaching",
        data: &[datum(BELOW, 30.0)],
        expected: "ALARM",
    },
    Row {
        // "ignore — the current alarm state is maintained": an evaluation that can decide
        // nothing leaves the alarm where it stands, which for an alarm nothing has moved yet is
        // the state its creation left it in.
        case: "half an hour of silence, past the range, under the ignore arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "ignore",
        data: &[datum(ABOVE, 30.0)],
        expected: INSUFFICIENT_DATA,
    },
];

/// The `Series` dimension that tells one row's series from another's.
fn series(case: &str) -> Value {
    json!([{ "Name": "Series", "Value": case }])
}

/// Put the alarm one row is about.
async fn put_alarm(router: &::smithy_server_runtime::MultiServiceRouter, row: &Row, name: &str) {
    ok(
        router,
        "PutMetricAlarm",
        &json!({
            "AlarmName": name,
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": series(row.case),
            "Statistic": "Maximum",
            "Period": row.period,
            "EvaluationPeriods": row.evaluation_periods,
            "DatapointsToAlarm": row.datapoints_to_alarm,
            "Threshold": THRESHOLD,
            "ComparisonOperator": row.comparison,
            "TreatMissingData": row.treat_missing,
        }),
    )
    .await;
}

/// Publish one row's datapoints, each stamped in the window its own alarm grades.
async fn publish(router: &::smithy_server_runtime::MultiServiceRouter, row: &Row) {
    #[allow(clippy::cast_precision_loss)]
    let base = graded_window_stamp(row.period as f64);
    let rendered: Vec<Value> = row
        .data
        .iter()
        .map(|datum| {
            json!({
                "MetricName": METRIC,
                "Dimensions": series(row.case),
                "Value": datum.value,
                "StorageResolution": row.storage_resolution,
                "Timestamp": base - datum.age_minutes * MINUTE,
            })
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({ "Namespace": NAMESPACE, "MetricData": rendered }),
    )
    .await;
}

#[tokio::test]
async fn an_alarm_holds_what_real_data_decided_across_a_pause_of_minutes() {
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let name = format!("pause-{index}");
        put_alarm(&router, row, &name).await;
        publish(&router, row).await;
        names.push(name);
    }
    wait_for_evaluation();

    for (row, name) in ROWS.iter().zip(&names) {
        let described = ok(&router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
        let reported = &described["MetricAlarms"][0];
        let state = reported.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(row.expected),
            "case {:?}: expected StateValue {}, got {state:?} in {reported}",
            row.case,
            row.expected
        );
    }
}
