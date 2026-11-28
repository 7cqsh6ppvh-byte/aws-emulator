// SPDX-License-Identifier: CC0-1.0

//! WHAT a metric alarm reports while the only period its series has been published into is the
//! one the clock is still IN, end to end over the wire.
//!
//! ONE rule, asserted over a table: **an evaluation grades the periods of its range that have
//! CLOSED, so the closed periods of a series first published into a moment ago hold no datapoint
//! at all, and what they leave the alarm in is its `TreatMissingData` arm's to say — the two arms
//! that SUBSTITUTE a datapoint for a period that held none decide the alarm at the first
//! evaluation it is owed (`breaching` "treated as breaching the threshold", `notBreaching`
//! "treated as being within the threshold"), while the two that substitute nothing leave it where
//! it stands (`ignore`, under which "the current alarm state is maintained", and the default
//! `missing`). Either way the first evaluation whose range REACHES the published datapoint decides
//! over that datapoint, and the explanation the alarm then reports names it — even where that
//! evaluation computes the state the arm had already put the alarm in.**
//!
//! Where it comes from. `TreatMissingData` "sets how this alarm is to handle missing data points"
//! with "Valid Values: `breaching | notBreaching | ignore | missing`"
//! (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`), and
//! `PutMetricAlarm` says what a write owes: "When this operation creates an alarm, the alarm state
//! is immediately set to `INSUFFICIENT_DATA`. The alarm is then evaluated and its state is set
//! appropriately." So the state a written alarm reaches is the one its own configuration implies
//! over the periods its range covers, which for a series nothing has published into over the whole
//! of that range is its arm's. `StateReasonData` is "an explanation for the alarm state, in JSON
//! format" (`MetricAlarm$StateReasonData`), so the record of a state an arm decided names no
//! datapoint, and the record of one real datapoints decided names them.
//!
//! Why it matters beyond one request: a series ANOTHER service publishes starts the same way — a
//! cluster whose Container Insights setting was just turned on publishes its first counts into the
//! period the clock is in — so an alarm a client configures over such a series reports the state
//! its arm implies straight away rather than only once the first period of that series has closed.
//!
//! The rows differ along what the rule generalises over: the missing-data arm (all four documented
//! values), the alarm's `Period` (each sub-minute cadence and the minute), the direction of the
//! comparison, whether the published value breaches it, and the state the arm and the graded
//! datapoint each imply — including a row where the two agree, which only the explanation tells
//! apart.
//!
//! Every wait polls the CONDITION with a generous deadline; nothing here asserts how long a step
//! took. A row publishes only once enough of its own period is still ahead
//! ([`crate::harness::wait_for_period_room`]) — the period a datapoint falls in is fixed by its
//! time stamp, so the publish, the write and the read after them have to land in the period the
//! row placed that datapoint in.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    build_router, described_alarm, now_secs, ok, wait_for_evaluation, wait_for_period_room,
    AlarmKind,
};

/// The customer namespace every row publishes into.
const NAMESPACE: &str = "Custom/OpenPeriodArms";

/// The metric each row watches inside it, and the dimension that gives each row a series of its
/// own.
const METRIC: &str = "Depth";
const DIMENSION: &str = "Case";

/// The threshold every row is graded against, and the two values a row may publish: one on each
/// side of it.
const THRESHOLD: f64 = 10.0;
const ABOVE: f64 = 40.0;
const BELOW: f64 = 2.0;

/// The states a row may read, of the modelled catalog (`StateValue`: `OK | ALARM |
/// INSUFFICIENT_DATA`).
const OK: &str = "OK";
const ALARM: &str = "ALARM";
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// How long a row waits for the verdict over its published datapoint, and how often it looks.
///
/// The wait covers the CLOSE of the period that datapoint landed in — a minute for the widest row
/// here — and the evaluation behind it, with room to spare: a row that never grades the datapoint
/// fails on what it last read instead of hanging.
const GRADED_WITHIN: Duration = Duration::from_secs(150);
/// See [`GRADED_WITHIN`].
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How much of a row's period must still be ahead when it publishes: enough for the publish, the
/// alarm write and the read after the evaluation delay to all land while the period the datapoint
/// fell in is STILL open, and never the whole period
/// ([`crate::harness::wait_for_period_room`]).
const OPEN_PERIOD_ROOM_SECS: f64 = 8.0;

/// One row: the arm, the cadence, the comparison, the value published into the open period, and
/// what each of the two verdicts over it must be.
struct Row {
    /// What this row varies, named by every assertion it makes.
    case: &'static str,
    /// `MetricAlarm$TreatMissingData`.
    treat_missing_data: &'static str,
    /// `MetricAlarm$Period`, in seconds: one of "10, 20, 30, and any multiple of 60"
    /// (`PutMetricAlarmInput$Period`).
    period: i64,
    /// `MetricAlarm$ComparisonOperator`, and the value published for the row to be graded on.
    comparison: &'static str,
    value: f64,
    /// The state the row must report while the only period its series holds a datapoint for is
    /// still open — its arm's verdict over a window holding nothing, or the state the creation
    /// left behind for an arm that substitutes nothing.
    before_grading: &'static str,
    /// The state the verdict over the published datapoint reaches.
    after_grading: &'static str,
}

/// The table: one row per shape the rule generalises over.
const ROWS: &[Row] = &[
    Row {
        // The recorded shape: a count watched for falling below what a client wants, under the
        // arm that counts a period holding nothing as a breach — which is the state the
        // datapoint itself then confirms, so only the explanation tells the two verdicts apart.
        case: "a breaching arm whose datapoint breaches too, on the minute",
        treat_missing_data: "breaching",
        period: 60,
        comparison: "LessThanThreshold",
        value: BELOW,
        before_grading: ALARM,
        after_grading: ALARM,
    },
    Row {
        // The breaching arm against a datapoint on the other side of the threshold: the arm's
        // verdict is taken back by the verdict over the series.
        case: "a breaching arm taken back by a datapoint that does not breach",
        treat_missing_data: "breaching",
        period: 10,
        comparison: "LessThanThreshold",
        value: ABOVE,
        before_grading: ALARM,
        after_grading: OK,
    },
    Row {
        // The other substituting arm, whose verdict over an empty window is the opposite one.
        case: "a notBreaching arm taken over by a breaching datapoint",
        treat_missing_data: "notBreaching",
        period: 30,
        comparison: "GreaterThanThreshold",
        value: ABOVE,
        before_grading: OK,
        after_grading: ALARM,
    },
    Row {
        // The arm that substitutes nothing and says what that leaves: the alarm keeps the state
        // it has, which for a just-written alarm is the one the write set.
        case: "an ignore arm, which maintains the current state",
        treat_missing_data: "ignore",
        period: 20,
        comparison: "GreaterThanThreshold",
        value: ABOVE,
        before_grading: INSUFFICIENT_DATA,
        after_grading: ALARM,
    },
    Row {
        // The default arm, which substitutes nothing either: an evaluation holding too few
        // datapoints reports insufficient data, which is the state the creation set.
        case: "the default missing arm, over a window with nothing to grade",
        treat_missing_data: "missing",
        period: 10,
        comparison: "GreaterThanThreshold",
        value: ABOVE,
        before_grading: INSUFFICIENT_DATA,
        after_grading: ALARM,
    },
];

/// The dimension set the row at `index` publishes and watches: its own, so one row's series is no
/// other's and all the rows share one emulator.
fn dimensions(index: usize) -> Value {
    json!([{"Name": DIMENSION, "Value": format!("row-{index}")}])
}

/// The `StorageResolution` every row publishes its datapoint at: "Setting this to 1 specifies
/// this metric as a high-resolution metric, so that CloudWatch stores the metric with sub-minute
/// resolution down to one second"
/// (`smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`).
///
/// The granularity a datapoint is stored at is what decides which window it falls in: a
/// REGULAR-resolution datapoint is aggregated into the whole minute it was published in, which for
/// a sub-minute period is a window that closes inside that minute, so a row at such a cadence
/// would be graded while its period was supposed to be the open one. At this resolution the
/// datapoint stays in the second it was published in, which is inside the period the clock is in
/// whatever that period's width.
const HIGH_RESOLUTION: i64 = 1;

/// Publish the row's one datapoint, stamped at the instant of the call — inside the period the
/// clock is in, which is the period no evaluation running now grades.
async fn publish(router: &MultiServiceRouter, row: &Row, index: usize) {
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": METRIC,
                "Dimensions": dimensions(index),
                "Value": row.value,
                "StorageResolution": HIGH_RESOLUTION,
                "Timestamp": now_secs(),
            }],
        }),
    )
    .await;
}

/// Configure the row's alarm over its own series.
async fn given_alarm(router: &MultiServiceRouter, row: &Row, index: usize, name: &str) {
    ok(
        router,
        "PutMetricAlarm",
        &json!({
            "AlarmName": name,
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": dimensions(index),
            "Statistic": "Maximum",
            "Period": row.period,
            "EvaluationPeriods": 1,
            "Threshold": THRESHOLD,
            "ComparisonOperator": row.comparison,
            "TreatMissingData": row.treat_missing_data,
            "ActionsEnabled": false,
        }),
    )
    .await;
}

/// The alarm `name` as `DescribeAlarms` reports it.
async fn reported(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    described_alarm(router, AlarmKind::Metric, name)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: DescribeAlarms reports no alarm {name}"))
}

/// The `StateValue` of a described alarm.
fn state_of(alarm: &Value) -> &str {
    alarm
        .get("StateValue")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The datapoints the explanation of a described alarm names, as its `recentDatapoints` — empty
/// for an alarm reporting no explanation at all, and for one whose state its missing-data arm
/// decided.
fn cited_datapoints(case: &str, alarm: &Value) -> Vec<f64> {
    let Some(text) = alarm.get("StateReasonData").and_then(Value::as_str) else {
        return Vec::new();
    };
    let record: Value = serde_json::from_str(text)
        .unwrap_or_else(|_| panic!("case {case:?}: StateReasonData must be JSON, got {text}"));
    record
        .get("recentDatapoints")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// Look again until the alarm's explanation names the datapoint the row published, and answer the
/// alarm as it then reads.
async fn graded_over_the_datapoint(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    value: f64,
) -> Value {
    let deadline = Instant::now() + GRADED_WITHIN;
    loop {
        let alarm = reported(router, case, name).await;
        if cited_datapoints(case, &alarm) == vec![value] {
            return alarm;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the verdict over the published datapoint {value}, got {alarm}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: the arm that substitutes a datapoint for a period that held none decides the alarm at the
/// evaluation its write owes, the arm that substitutes nothing leaves it where it stands, and the
/// evaluation that reaches the published datapoint decides over that datapoint and says so.
#[tokio::test]
async fn the_missing_data_arm_decides_while_the_period_just_published_into_is_still_open() {
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(ROWS.len());

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("open-period-arm-{index}");
        #[allow(clippy::cast_precision_loss)]
        let period = row.period as f64;
        // Enough of this row's period still ahead for the publish, the write and the read after
        // the evaluation delay to land inside the period the datapoint falls in.
        wait_for_period_room(period, OPEN_PERIOD_ROOM_SECS).await;
        publish(&router, row, index).await;
        given_alarm(&router, row, index, &name).await;

        // The evaluation the write owes has now run, and the period the datapoint fell in is
        // still open: what the row reports is what its own arm makes of a window holding
        // nothing, and the record of a state an arm decided names no datapoint.
        wait_for_evaluation();
        let alarm = reported(&router, case, &name).await;
        assert_eq!(
            state_of(&alarm),
            row.before_grading,
            "case {case:?}: expected the arm {:?} to leave the alarm in {}, got {alarm}",
            row.treat_missing_data,
            row.before_grading
        );
        assert!(
            cited_datapoints(case, &alarm).is_empty(),
            "case {case:?}: a state no datapoint decided must be explained by a record naming \
             none, got {alarm}"
        );
        names.push(name);
    }

    // And once the period that datapoint landed in has closed, every row's verdict is the one
    // over the datapoint, explained by a record that names it — including the row whose arm had
    // already put it in that same state, where only the record tells the two apart.
    for (row, name) in ROWS.iter().zip(&names) {
        let case = row.case;
        let alarm = graded_over_the_datapoint(&router, case, name, row.value).await;
        assert_eq!(
            state_of(&alarm),
            row.after_grading,
            "case {case:?}: expected the verdict over the published datapoint to be {}, got \
             {alarm}",
            row.after_grading
        );
        assert_eq!(
            cited_datapoints(case, &alarm),
            vec![row.value],
            "case {case:?}: expected the explanation to name the datapoint graded, got {alarm}"
        );
    }
}
