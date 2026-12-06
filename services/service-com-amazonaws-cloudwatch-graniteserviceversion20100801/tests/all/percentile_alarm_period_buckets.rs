// SPDX-License-Identifier: CC0-1.0

//! A PERCENTILE alarm's state against the `Period`-wide buckets of the series behind it, end to
//! end over the wire.
//!
//! ONE rule, asserted over a table: **an alarm reports `ALARM` only once `DatapointsToAlarm` of
//! the `EvaluationPeriods` most recent `Period`-wide buckets of its series hold a breaching
//! value of the alarm's own statistic, that value being the statistic over EVERY observation
//! stamped inside the bucket** — "The period, in seconds, over which the statistic is applied",
//! "The number of periods over which data is compared to the specified threshold", "The number
//! of data points that must be breaching to trigger the alarm. This is used only if you are
//! setting an "M out of N" alarm" (defaulting to `EvaluationPeriods`) and "The percentile
//! statistic for the metric associated with the alarm"
//! (`smithy_query(query="shape",shape="MetricAlarm")`). The same predicate decides the other
//! direction: the alarm reports `OK` once `EvaluationPeriods - DatapointsToAlarm + 1` of those
//! buckets do not breach, which is what a breach that has left the look-back is reported as.
//!
//! So a breach that has filled FEWER buckets than the alarm asks for leaves the alarm out of
//! `ALARM`, however hard the newest observations breach: a step change in the series needs
//! `DatapointsToAlarm` of the alarm's own periods to have passed before the state can move, and
//! that is what makes `EvaluationPeriods` / `DatapointsToAlarm` the suppression of a single
//! transient datapoint they are documented to be.
//!
//! The corollary the same rule gives a client that reads an alarm and then reads the series
//! behind it: every bucket an `ALARM` rests on really breaches in the data the metric reader
//! serves. Each row asserts that too — it reads every bucket the decision record cites back
//! through `GetMetricStatistics` at the alarm's own period ("CloudWatch aggregates all data
//! points with time stamps that fall within each one-hour period",
//! `smithy_query(query="doc",shape="GetMetricStatistics")`) and holds the record against it: the
//! bucket's percentile is the value the record cites, and its `SampleCount` the count the record
//! reports, so the two readers agree about which observations that bucket held.
//!
//! The rows differ along what the rule generalises over: the percentile (p50, p90, p99), the
//! width of a bucket (10, 30 and 60 seconds), how many evaluation periods the look-back has,
//! whether `DatapointsToAlarm` is set, how many of the newest buckets breach and where inside
//! the look-back they sit, the threshold, and HOW MUCH of a bucket breaches — a bucket that
//! straddles a step change in the series breaches on its percentile while its `Average` stays
//! below the threshold, which is what makes the configured statistic, and not the mean, the
//! thing the verdict rests on. The recorded case (p90 of a high-resolution series over
//! `Period` 30 with `EvaluationPeriods` 3, `TreatMissingData` `notBreaching` and `Unit`
//! `Milliseconds`) is the first row, with the two rows after it standing for the same series one
//! and two buckets into the breach.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{build_router, document_instant_secs, graded_window_stamp, ok, LOOK_INTERVAL};

/// The customer namespace every row publishes into.
const NAMESPACE: &str = "Custom/FramePipeline";

/// The metric every row watches.
const METRIC: &str = "Time";

/// The unit every row publishes its observations with, and the one its alarm selects them by:
/// "If you specify a unit, the operation returns only data that was collected with that unit
/// specified" (`MetricAlarm$Unit`).
const UNIT: &str = "Milliseconds";

/// The comparison every row is graded by, so a value ABOVE the threshold is the breaching one.
const COMPARISON: &str = "GreaterThanThreshold";

/// The missing-data arm every row configures, the one the recorded alarm carries: a bucket the
/// series holds nothing for "counts as not breaching"
/// (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`). Every row
/// publishes into every bucket of its look-back, so no row is decided by this arm — it is set so
/// that an alarm which moved on buckets it had no data for would be visible as a verdict no
/// published observation backs.
const TREAT_MISSING: &str = "notBreaching";

/// How long a row waits for the evaluation the clock owes to be materialised before calling the
/// state it wanted undelivered.
///
/// Generous on purpose: nothing asserted here is about how fast the host runs, and an evaluation
/// is owed a few seconds after the write that configured the alarm
/// (`crate::state::alarm_evaluation::WRITE_EVALUATION_DELAY_SECS`), so only a state that never
/// arrives at all fails a row.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How far two readings of ONE double may sit apart and still be the same number: the decision
/// record and the metric reader compute each bucket's percentile over the same observations, so
/// the only difference between them is the JSON rendering of the value.
const VALUE_TOLERANCE: f64 = 1e-9;

/// How far two instants may sit apart and still name the same bucket: a bucket's start is a
/// whole number of seconds in both readings.
const INSTANT_TOLERANCE_SECS: f64 = 0.001;

/// Where a HEALTHY observation sits relative to the alarm's threshold, as a factor of it: well
/// below, so no jitter can carry one across.
const HEALTHY_FACTOR: f64 = 0.3;

/// Where a BREACHING observation sits relative to the same threshold: well above it.
const BREACHING_FACTOR: f64 = 1.3;

/// How far the per-second jitter of a healthy observation reaches, so a bucket holds a
/// DISTRIBUTION rather than one repeated number.
const HEALTHY_JITTER: u32 = 5;

/// The same for a breaching observation.
const BREACHING_JITTER: u32 = 7;

/// The state an alarm whose buckets breach reports.
const ALARM: &str = "ALARM";

/// The state an alarm whose buckets do not reports.
const OK: &str = "OK";

/// One row of the table.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// What this row is about, named by every assertion it makes.
    case: &'static str,
    /// The alarm's `ExtendedStatistic`: the percentile each bucket is folded by.
    percentile: &'static str,
    /// The alarm's `Period`, in seconds — the width of one bucket, and (one observation per
    /// second) how many observations each bucket of this row holds.
    period: i32,
    /// The alarm's `EvaluationPeriods`.
    evaluation_periods: i32,
    /// The alarm's `DatapointsToAlarm`, where the row sets one.
    datapoints_to_alarm: Option<i32>,
    /// The alarm's `Threshold`.
    threshold: f64,
    /// How many of each bucket's observations breach, OLDEST bucket first — one entry per
    /// bucket the row publishes into, every bucket holding one observation per second of it.
    breaching_samples: &'static [u32],
    /// The state the evaluation must put the alarm in.
    state: &'static str,
    /// Whether the newest bucket the verdict cites has an `Average` BELOW the threshold, so
    /// only the configured percentile can have decided it.
    average_below_threshold: bool,
}

/// The table: one row per shape the rule generalises over.
const ROWS: &[Row] = &[
    Row {
        // The recorded case: p90 over 30-second buckets, three evaluation periods, the newest
        // three buckets wholly breaching.
        case: "p90 over three wholly breaching 30-second buckets",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[0, 0, 0, 30, 30, 30],
        state: ALARM,
        average_below_threshold: false,
    },
    Row {
        // One bucket short: the same series two buckets into the breach is NOT in ALARM.
        case: "p90 with only the two newest 30-second buckets breaching",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[0, 0, 0, 0, 30, 30],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // The instant after the step change: one breaching bucket moves nothing.
        case: "p90 with only the newest 30-second bucket breaching",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[0, 0, 0, 0, 0, 30],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // Buckets that STRADDLE the step change: a little over a quarter of each bucket
        // breaches, which is above the tenth of it p90 cuts off — while the mean of the same
        // bucket stays below the threshold.
        case: "p90 over three 30-second buckets a quarter of whose observations breach",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[0, 0, 0, 8, 8, 8],
        state: ALARM,
        average_below_threshold: true,
    },
    Row {
        // The other side of that cut: a bucket whose breaching observations are fewer than the
        // tail p90 cuts off has a healthy p90, so no bucket of the look-back breaches.
        case: "p90 over 30-second buckets with two breaching observations each",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[0, 0, 0, 2, 2, 2],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // The symmetric direction: the breach is behind the look-back, so the newest buckets
        // decide and the alarm is in OK.
        case: "p90 with the breaching 30-second buckets older than the look-back",
        percentile: "p90",
        period: 30,
        evaluation_periods: 3,
        datapoints_to_alarm: None,
        threshold: 15_000.0,
        breaching_samples: &[30, 30, 30, 0, 0, 0],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // "M out of N": three breaching buckets of five, not consecutive.
        case: "p90 with three breaching buckets of five and DatapointsToAlarm 3",
        percentile: "p90",
        period: 30,
        evaluation_periods: 5,
        datapoints_to_alarm: Some(3),
        threshold: 2_500.0,
        breaching_samples: &[0, 30, 0, 30, 0, 30],
        state: ALARM,
        average_below_threshold: false,
    },
    Row {
        // The same M out of N one bucket short of its minimum.
        case: "p90 with two breaching buckets of five and DatapointsToAlarm 3",
        percentile: "p90",
        period: 30,
        evaluation_periods: 5,
        datapoints_to_alarm: Some(3),
        threshold: 2_500.0,
        breaching_samples: &[0, 0, 0, 30, 0, 30],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // Another percentile and the regular bucket width: p50 breaches once more than half of
        // a minute's observations do — while the minute's Average is still below the
        // threshold, so the median and not the mean decided.
        case: "p50 over two 60-second buckets two thirds of whose observations breach",
        percentile: "p50",
        period: 60,
        evaluation_periods: 2,
        datapoints_to_alarm: Some(2),
        threshold: 500.0,
        breaching_samples: &[0, 0, 40, 40],
        state: ALARM,
        average_below_threshold: true,
    },
    Row {
        // The other side of the median: a third of each minute breaching leaves p50 healthy.
        case: "p50 over 60-second buckets a third of whose observations breach",
        percentile: "p50",
        period: 60,
        evaluation_periods: 2,
        datapoints_to_alarm: Some(2),
        threshold: 500.0,
        breaching_samples: &[0, 0, 20, 20],
        state: OK,
        average_below_threshold: false,
    },
    Row {
        // The shortest period an alarm may be evaluated on, a percentile at the very edge of
        // the distribution, and a verdict that rests on two of three buckets.
        case: "p99 over 10-second buckets with one breaching observation each",
        percentile: "p99",
        period: 10,
        evaluation_periods: 3,
        datapoints_to_alarm: Some(2),
        threshold: 42.5,
        breaching_samples: &[0, 0, 0, 1, 0, 1],
        state: ALARM,
        average_below_threshold: true,
    },
];

/// The alarm `row` configures, watching its own dimension set so every row is its own time
/// series and all of them share one emulator.
fn alarm_of(row: &Row, name: &str) -> Value {
    let mut alarm = json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [{"Name": "Case", "Value": name}],
        "ExtendedStatistic": row.percentile,
        "Period": row.period,
        "EvaluationPeriods": row.evaluation_periods,
        "Threshold": row.threshold,
        "ComparisonOperator": COMPARISON,
        "TreatMissingData": TREAT_MISSING,
        "Unit": UNIT,
        "ActionsEnabled": false,
    });
    if let Some(count) = row.datapoints_to_alarm {
        alarm["DatapointsToAlarm"] = json!(count);
    }
    alarm
}

/// How many observations one bucket of `row` holds: one per second of the alarm's period.
fn samples_per_bucket(row: &Row) -> u32 {
    u32::try_from(row.period).unwrap_or(1)
}

/// How many buckets `row` publishes into.
fn bucket_count(row: &Row) -> u32 {
    u32::try_from(row.breaching_samples.len()).unwrap_or(0)
}

/// The start of the newest bucket an evaluation of `row`'s alarm grades: a bucket is aggregated
/// out of every observation stamped inside it, so the newest one an alarm grades is the newest
/// that has CLOSED ([`crate::harness::graded_window_stamp`]).
fn newest_bucket_start(row: &Row) -> f64 {
    let period = f64::from(row.period);
    graded_window_stamp(period) - period / 2.0
}

/// The start of the OLDEST bucket `row` publishes into.
fn oldest_bucket_start(row: &Row) -> f64 {
    newest_bucket_start(row) - f64::from(bucket_count(row).saturating_sub(1)) * f64::from(row.period)
}

/// One observation of `row`: healthy well below its threshold, breaching well above it, each
/// with a jitter of its own so a bucket holds a distribution rather than one repeated value.
fn observation(row: &Row, second: u32, breaches: bool) -> f64 {
    if breaches {
        row.threshold * BREACHING_FACTOR + f64::from(second % BREACHING_JITTER)
    } else {
        row.threshold * HEALTHY_FACTOR + f64::from(second % HEALTHY_JITTER)
    }
}

/// Publish `row`'s series: one observation per second of every bucket it names, the newest
/// `breaching_samples` observations of each bucket breaching — the shape a series takes when a
/// step change lands part-way through a bucket.
///
/// Published at high resolution, which is the granularity a sub-minute bucket can resolve at
/// all: "Setting this to 1 specifies this metric as a high-resolution metric, so that CloudWatch
/// stores the metric with sub-minute resolution down to one second"
/// (`smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`).
///
/// Nothing is published into the bucket the clock is IN, or into any bucket newer than the ones
/// the row names: those buckets hold no observation whichever side of a boundary the publish and
/// the reading fall, so a row's placement is independent of where in a period it runs.
async fn publish(router: &MultiServiceRouter, name: &str, row: &Row) {
    let period = f64::from(row.period);
    let newest = newest_bucket_start(row);
    let buckets = bucket_count(row);
    let samples = samples_per_bucket(row);
    let mut data: Vec<Value> = Vec::new();
    for (index, breaching) in row.breaching_samples.iter().enumerate() {
        let position = u32::try_from(index).unwrap_or(0);
        // The table is oldest first; the bucket it names sits this many periods back from the
        // newest bucket the evaluation grades.
        let periods_back = buckets.saturating_sub(1).saturating_sub(position);
        let start = newest - f64::from(periods_back) * period;
        for second in 0..samples {
            let breaches = second + breaching >= samples;
            data.push(json!({
                "MetricName": METRIC,
                "Dimensions": [{"Name": "Case", "Value": name}],
                "Value": observation(row, second, breaches),
                "Unit": UNIT,
                "StorageResolution": 1,
                "Timestamp": start + f64::from(second),
            }));
        }
    }
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// The alarm as a read reports it, once its `StateValue` is `wanted` — looked for again until it
/// is, or until the deadline passes.
async fn settled(router: &MultiServiceRouter, name: &str, row: &Row) -> Value {
    let case = row.case;
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = ok(router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
        let reported = described["MetricAlarms"][0].clone();
        if reported.get("StateValue").and_then(Value::as_str) == Some(row.state) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected StateValue {}, got {reported}",
            row.state
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The `StateReasonData` of a described alarm, parsed: it is "an explanation for the alarm
/// state, in JSON format", so a consumer reads it as a document.
fn reason_data(case: &str, alarm: &Value) -> Value {
    let text = alarm
        .get("StateReasonData")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a StateReasonData member, got {alarm}"));
    serde_json::from_str(text)
        .unwrap_or_else(|_| panic!("case {case:?}: StateReasonData must be JSON, got {text:?}"))
}

/// The datapoints the verdict rests on, as the record reports them: the instant of the bucket
/// each stands for, the value the statistic took over it, and how many observations it held.
fn cited_datapoints(case: &str, record: &Value) -> Vec<(f64, f64, f64)> {
    record
        .get("evaluatedDatapoints")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected evaluatedDatapoints, got {record}"))
        .iter()
        .map(|entry| {
            let instant = entry
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(document_instant_secs)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a bucket instant, got {entry}")
                });
            let value = entry.get("value").and_then(Value::as_f64).unwrap_or_else(|| {
                panic!("case {case:?}: expected the value the statistic took, got {entry}")
            });
            let samples = entry
                .get("sampleCount")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected the observations counted, got {entry}")
                });
            (instant, value, samples)
        })
        .collect()
}

/// One `GetMetricStatistics` read of `row`'s series at the alarm's own period, over the whole
/// span it published into: the datapoints it answers, as `(bucket start, value)` of `member`
/// read out of each.
async fn read_buckets(
    router: &MultiServiceRouter,
    name: &str,
    row: &Row,
    statistics: &Value,
    member: impl Fn(&Value) -> Option<f64>,
) -> Vec<(f64, f64)> {
    let mut request = json!({
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [{"Name": "Case", "Value": name}],
        "StartTime": oldest_bucket_start(row),
        "EndTime": newest_bucket_start(row) + f64::from(row.period),
        "Period": row.period,
        "Unit": UNIT,
    });
    for (key, value) in statistics.as_object().cloned().unwrap_or_default() {
        request[key.as_str()] = value;
    }
    let answered = ok(router, "GetMetricStatistics", &request).await;
    answered["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|datapoint| {
            let at = datapoint.get("Timestamp").and_then(Value::as_f64)?;
            member(datapoint).map(|value| (at, value))
        })
        .collect()
}

/// The value `buckets` reports for the bucket starting at `at`.
fn bucket_value(case: &str, what: &str, buckets: &[(f64, f64)], at: f64) -> f64 {
    buckets
        .iter()
        .find(|(start, _)| (start - at).abs() < INSTANT_TOLERANCE_SECS)
        .map(|(_, value)| *value)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected GetMetricStatistics to report {what} for the bucket at {at}, got {buckets:?}")
        })
}

/// The states the alarm's history records it having moved into, oldest first.
async fn recorded_states(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let history = ok(
        router,
        "DescribeAlarmHistory",
        &json!({
            "AlarmName": name,
            "HistoryItemType": "StateUpdate",
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let mut states: Vec<String> = Vec::new();
    for item in history["AlarmHistoryItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let Some(text) = item.get("HistoryData").and_then(Value::as_str) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if let Some(state) = data
            .pointer("/newState/stateValue")
            .and_then(Value::as_str)
            .map(ToString::to_string)
        {
            states.push(state);
        }
    }
    states
}

/// How many datapoints the verdict of `row` rests on: `DatapointsToAlarm` breaching ones for an
/// `ALARM`, and the complement of that minimum over the same look-back —
/// `EvaluationPeriods - DatapointsToAlarm + 1` — for an `OK`.
fn cited_count(row: &Row) -> usize {
    let to_alarm = row.datapoints_to_alarm.unwrap_or(row.evaluation_periods);
    let minimum = if row.state == ALARM {
        to_alarm
    } else {
        row.evaluation_periods - to_alarm + 1
    };
    usize::try_from(minimum).unwrap_or(0)
}

#[tokio::test]
async fn a_percentile_alarms_state_rests_on_its_period_wide_buckets() {
    // Every row watches its own series, so all of them are configured on ONE emulator and the
    // evaluations the writes owe are waited for once rather than per row.
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let name = format!("period-buckets-{index}");
        ok(&router, "PutMetricAlarm", &alarm_of(row, &name)).await;
        publish(&router, &name, row).await;
        names.push(name);
    }

    for (row, name) in ROWS.iter().zip(&names) {
        let case = row.case;
        let reported = settled(&router, name, row).await;
        let record = reason_data(case, &reported);

        // The document says which statistic folded each bucket and how wide a bucket was, so a
        // reader can hold the verdict against the series itself.
        assert_eq!(
            record.get("statistic").and_then(Value::as_str),
            Some(row.percentile),
            "case {case:?}: the record must name the statistic the buckets were folded by, got \
             {record}"
        );
        assert_eq!(
            record.get("period").and_then(Value::as_f64),
            Some(f64::from(row.period)),
            "case {case:?}: the record must name the width of the buckets it graded, got {record}"
        );
        // The window the state was decided over is the alarm's own look-back: one value per
        // evaluation period, every one of them a bucket that really held observations.
        let graded = record
            .get("recentDatapoints")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            graded.len(),
            usize::try_from(row.evaluation_periods).unwrap_or(0),
            "case {case:?}: the record must report one value per evaluation period, got {record}"
        );

        // The datapoints the verdict rests on: as many as the direction it went needs.
        let cited = cited_datapoints(case, &record);
        assert_eq!(
            cited.len(),
            cited_count(row),
            "case {case:?}: expected the verdict to rest on {} datapoints, got {record}",
            cited_count(row)
        );

        // The series behind the alarm, read back through the metric reader at the alarm's own
        // period: the bucketing is the observations' own time stamps, so both readers see the
        // same buckets.
        let percentiles = read_buckets(
            &router,
            name,
            row,
            &json!({"ExtendedStatistics": [row.percentile]}),
            |datapoint| {
                datapoint
                    .pointer("/ExtendedStatistics")
                    .and_then(|map| map.get(row.percentile))
                    .and_then(Value::as_f64)
            },
        )
        .await;
        let averages = read_buckets(
            &router,
            name,
            row,
            &json!({"Statistics": ["Average", "SampleCount"]}),
            |datapoint| datapoint.get("Average").and_then(Value::as_f64),
        )
        .await;
        let counts = read_buckets(
            &router,
            name,
            row,
            &json!({"Statistics": ["Average", "SampleCount"]}),
            |datapoint| datapoint.get("SampleCount").and_then(Value::as_f64),
        )
        .await;

        let period = f64::from(row.period);
        let samples = f64::from(samples_per_bucket(row));
        for (at, value, counted) in &cited {
            assert!(
                at.rem_euclid(period) == 0.0,
                "case {case:?}: a cited bucket must begin on a {period}-second boundary, got \
                 {at} in {record}"
            );
            // THE RULE's comparison, per cited bucket: an ALARM rests on buckets whose
            // statistic breaches, and an OK on buckets whose statistic does not.
            if row.state == ALARM {
                assert!(
                    *value > row.threshold,
                    "case {case:?}: an ALARM must rest on buckets whose {} breaches {}, got \
                     {value} for the bucket at {at}",
                    row.percentile,
                    row.threshold
                );
            } else {
                assert!(
                    *value <= row.threshold,
                    "case {case:?}: an OK must rest on buckets whose {} does not breach {}, got \
                     {value} for the bucket at {at}",
                    row.percentile,
                    row.threshold
                );
            }
            // And the corollary: that bucket really holds those observations in the data the
            // metric reader serves.
            let served = bucket_value(case, row.percentile, &percentiles, *at);
            assert!(
                (served - value).abs() < VALUE_TOLERANCE,
                "case {case:?}: the bucket at {at} must carry the same {} the verdict rests on \
                 ({value}) in the data behind the alarm, got {served}",
                row.percentile
            );
            let served_count = bucket_value(case, "SampleCount", &counts, *at);
            assert!(
                (served_count - counted).abs() < VALUE_TOLERANCE && (counted - samples).abs() < VALUE_TOLERANCE,
                "case {case:?}: the bucket at {at} holds {samples} observations, so the record \
                 ({counted}) and the reader ({served_count}) must both count them"
            );
        }

        // Where the row says so, the newest cited bucket's MEAN is below the threshold: only the
        // configured percentile can have decided that verdict.
        if row.average_below_threshold {
            let newest = cited
                .iter()
                .map(|(at, _, _)| *at)
                .reduce(f64::max)
                .unwrap_or_else(|| panic!("case {case:?}: expected a cited bucket, got {record}"));
            let average = bucket_value(case, "Average", &averages, newest);
            assert!(
                average < row.threshold,
                "case {case:?}: the bucket at {newest} must have a mean below {} for its {} to \
                 be what decided the verdict, got {average}",
                row.threshold,
                row.percentile
            );
        }

        // The history says the same thing over time: a state only this rule's minimum could
        // have reached is recorded, and an alarm no bucket set breaching never reports one.
        let states = recorded_states(&router, name).await;
        if row.state == ALARM {
            assert!(
                states.iter().any(|state| state == ALARM),
                "case {case:?}: expected the transition into ALARM to be recorded, got {states:?}"
            );
        } else {
            assert!(
                !states.iter().any(|state| state == ALARM),
                "case {case:?}: a series that never filled the look-back with breaching buckets \
                 must never have reported ALARM, got {states:?}"
            );
        }
    }
}
