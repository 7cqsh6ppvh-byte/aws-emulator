// SPDX-License-Identifier: CC0-1.0

//! What a metric alarm reports across a PAUSE in publishing, and what it reports once that pause
//! has become a SILENCE, end to end over the wire.
//!
//! # The rule under test
//!
//! > An alarm's state is decided by the most recent REAL datapoints its EVALUATION RANGE holds,
//! > and that range reaches back over a BOUNDED span of clock: wide enough to outlast the gap
//! > between two consecutive datapoints of a series published at the coarsest granularity this
//! > store aggregates one at (a minute), so an alarm whose newest non-missing datapoint still
//! > stands against its threshold keeps the state that datapoint decided while a client's
//! > publishing pauses — and no wider, so a series that has gone quiet for longer than that span
//! > has no datapoint in the range at all and the alarm is decided by its `TreatMissingData` arm.
//!
//! CloudWatch "attempts to retrieve a higher number of data points than the number specified as
//! Evaluation Periods", "the exact number of data points it attempts to retrieve depends on the
//! length of the alarm period and whether it is based on a metric with standard resolution or high
//! resolution", and "all real data points in the evaluation range are included in the evaluation"
//! — so a gap between two publishes is not data, and a finer period buys a shorter list of
//! datapoints rather than a shorter memory of the series. `TreatMissingData` ("Sets how this alarm
//! is to handle missing data points … Valid Values: `breaching | notBreaching | ignore | missing`",
//! `PutMetricAlarmInput$TreatMissingData`) decides the windows no real datapoint of the range
//! stands for, which past the span is every window it covers.
//!
//! Why both halves of the bound are the point: an alarm that un-latches between two publishes
//! reports a breach that is still current as resolved, and an alarm that never un-latches reports
//! a publisher that has stopped as healthy — `INSUFFICIENT_DATA` (or the arm the client
//! configured) is the one signal a client has that its series went silent, so the memory of the
//! last datapoint has to end.
//!
//! # What the rows span
//!
//! Each row publishes into a series of its own, stamped a chosen number of minutes before the
//! newest window its own alarm grades, and reads the state back through `DescribeAlarms`. They
//! differ along what the rule generalises over: how long the quiet spell is and whether it is
//! inside the range or past it, the alarm's `Period` (10, 30, 60 and 300 seconds — "Valid values
//! are 10, 20, 30, and any multiple of 60", `PutMetricAlarmInput$Period`), the `StorageResolution`
//! the series is stored at (1 and 60), the comparison direction, the missing-data arm (`missing`,
//! `notBreaching`, `breaching`, `ignore`), the "M out of N" shape, and whether contradicting data
//! arrives during the pause.
//!
//! Nothing here waits out a span of the clock: a pause of any length is driven by stamping the
//! row's datapoints in the windows its own alarm grades ([`crate::harness::graded_window_stamp`]),
//! and the one wait is for a CONDITION — that the window the rows are placed relative to has room
//! left for the publishes and the reads that follow ([`crate::harness::wait_for_period_room`]), so
//! no row's placement depends on the phase of the clock the suite starts in.

use serde_json::{json, Value};

use crate::harness::{
    build_router, graded_window_stamp, ok, wait_for_evaluation, wait_for_period_room,
};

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

/// The finest `Period`, in seconds, any row below grades on — and the window whose boundaries
/// this suite stays clear of while it places its datapoints: every coarser period here is a
/// multiple of it, so a window of it with room to spare is a window of each of theirs too
/// (checked against the rows themselves in the test).
const FINEST_PERIOD: f64 = 10.0;

/// How much of that window the suite claims before it stamps anything: longer than its publishes,
/// the wait for the first evaluation and its reads take together, and shorter than the window.
const ROOM_FOR_THE_READS: f64 = 6.0;

const ROWS: &[Row] = &[
    // ---- a pause the range outlasts: what real data decided still stands ----
    Row {
        case: "a minute of quiet after the breach, on one-minute periods",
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
        // The same pause on a high-resolution series graded at ten-second periods: a finer period
        // searches MORE windows over the same span of clock rather than a shorter stretch of the
        // series, so this breach is still the newest non-missing datapoint of the range.
        case: "a minute of quiet on ten-second periods over a high-resolution series",
        period: 10,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 1.0)],
        expected: "ALARM",
    },
    Row {
        case: "a minute of quiet on thirty-second periods under the notBreaching arm",
        period: 30,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 1.0)],
        expected: "ALARM",
    },
    Row {
        case: "a minute of quiet after a breach of the scale-in direction",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "LessThanThreshold",
        treat_missing: "missing",
        data: &[datum(BELOW, 1.0)],
        expected: "ALARM",
    },
    Row {
        // A five-minute period reaches back over its own periods, which are wider than the span
        // the range covers at the least, so a pause of one of them changes nothing.
        case: "five minutes of quiet on five-minute periods",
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
        // A wider look-back searches a wider range, so a 1-of-3 alarm keeps the state one breach
        // decided across a pause that is past a one-period alarm's range.
        case: "five minutes of quiet after one breach of a one-of-three alarm",
        period: 60,
        evaluation_periods: 3,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 5.0)],
        expected: "ALARM",
    },
    Row {
        // Data that CONTRADICTS the breach decides the alarm whatever the arm says: the newest
        // non-missing datapoint is the one under the threshold.
        case: "a pause after data that contradicts the breach",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 2.0), datum(BELOW, 1.0)],
        expected: "OK",
    },
    // ---- a silence past the range: the missing-data arm decides, one arm per row ----
    Row {
        case: "five minutes of silence, past the range, under the missing arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 5.0)],
        expected: INSUFFICIENT_DATA,
    },
    Row {
        case: "five minutes of silence, past the range, under the notBreaching arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 5.0)],
        expected: "OK",
    },
    Row {
        case: "five minutes of silence, past the range, under the breaching arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "breaching",
        data: &[datum(BELOW, 5.0)],
        expected: "ALARM",
    },
    Row {
        // "ignore — the current alarm state is maintained": an evaluation that can decide
        // nothing leaves the alarm where it stands, which for an alarm nothing has moved yet is
        // the state its creation left it in.
        case: "five minutes of silence, past the range, under the ignore arm",
        period: 60,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "ignore",
        data: &[datum(ABOVE, 5.0)],
        expected: INSUFFICIENT_DATA,
    },
    Row {
        // The high-resolution twin of the same silence: ten-second periods search the same span
        // of clock, so the series is just as silent there.
        case: "five minutes of silence on ten-second periods under the missing arm",
        period: 10,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 5.0)],
        expected: INSUFFICIENT_DATA,
    },
    Row {
        case: "five minutes of silence on ten-second periods under the notBreaching arm",
        period: 10,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 1,
        comparison: "GreaterThanThreshold",
        treat_missing: "notBreaching",
        data: &[datum(ABOVE, 5.0)],
        expected: "OK",
    },
    Row {
        // A silence past the range of a 1-of-3 alarm too: no datapoint reaches either direction's
        // minimum, and `missing` substitutes none, so nothing is decided.
        case: "a quarter of an hour of silence past a one-of-three alarm's range",
        period: 60,
        evaluation_periods: 3,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "missing",
        data: &[datum(ABOVE, 15.0)],
        expected: INSUFFICIENT_DATA,
    },
    Row {
        case: "half an hour of silence on five-minute periods under the breaching arm",
        period: 300,
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        storage_resolution: 60,
        comparison: "GreaterThanThreshold",
        treat_missing: "breaching",
        data: &[datum(BELOW, 30.0)],
        expected: "ALARM",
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
async fn an_alarm_holds_what_real_data_decided_only_while_the_range_still_holds_it() {
    let router = build_router();

    // Each row stamps its datapoints relative to the newest window its OWN alarm grades
    // ([`graded_window_stamp`]), while the window an evaluation counts back from is the one that
    // evaluation runs in — so a period boundary crossed between a row's publish and the read
    // below moves its datapoints one window further back, which for a row whose datapoint sits in
    // the oldest window of its evaluation range is the difference between grading it and not.
    // The suite therefore claims as much of the window as its publishes, its wait for the first
    // evaluation and its reads take, before it places anything: a CONDITION polled for by the
    // harness, not a span waited out, so what each row grades is the series it meant whatever
    // the phase of the clock the suite starts in.
    assert!(
        ROWS.iter().all(|row| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let finest = FINEST_PERIOD as i64;
            row.period >= finest && row.period % finest == 0
        }),
        "every row's Period must be a multiple of the {FINEST_PERIOD} seconds the room is \
         claimed of, or a boundary of its own could still fall inside that room"
    );
    wait_for_period_room(FINEST_PERIOD, ROOM_FOR_THE_READS).await;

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
