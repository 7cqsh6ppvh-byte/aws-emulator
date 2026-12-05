// SPDX-License-Identifier: CC0-1.0

//! What an alarm reports once the series it watches has gone SILENT, end to end over the wire —
//! for a single-metric alarm and for one whose watched series is COMPUTED by a `Metrics` query
//! array.
//!
//! # The rule under test
//!
//! > An alarm's evaluation range reaches back over a bounded span of clock, so a series nothing
//! > has published into for longer than that span leaves every window the range covers empty, and
//! > the alarm is then decided by its `TreatMissingData` arm — `breaching` and `notBreaching`
//! > substitute a datapoint for each empty window and move the alarm to `ALARM` or `OK`, `missing`
//! > substitutes none and leaves the evaluation too short of datapoints to decide, which is
//! > `INSUFFICIENT_DATA`, and `ignore` keeps the state the alarm already reports. How the series
//! > the alarm watches is produced — one metric folded by a statistic, or an expression over such
//! > metrics — changes nothing about it.
//!
//! "Sets how this alarm is to handle missing data points. If `TreatMissingData` is omitted, the
//! default behavior of `missing` is used … Valid Values: `breaching | notBreaching | ignore |
//! missing`" (`PutMetricAlarmInput$TreatMissingData`), over the series the query carrying
//! `ReturnData=true` resolves to ("one must have true as the value for ReturnData. The result of
//! this expression is the value the alarm watches", `MetricDataQuery`). The evaluation is driven
//! by the passage of the alarm's periods, not by the arrival of data: "the alarm still attempts to
//! gather data at the period rate that you specify" (`PutMetricAlarmInput$Period`), so a period
//! nothing published into is still evaluated, and that is what lets a client detect a publisher
//! that stopped.
//!
//! # What the rows span
//!
//! The first table publishes ONE datapoint into a series of its own, stamped either inside the
//! range its own alarm searches or past it, and reads the state and `StateReason` back through
//! `DescribeAlarms`. Its rows differ along what the rule generalises over: the missing-data arm,
//! whether the watched series is one metric or an expression over one, the alarm's `Period` (10
//! and 60 seconds), the `StorageResolution` the series is stored at (1 and 60) and whether the
//! newest datapoint is still in the range.
//!
//! The second test is the same rule as a TRANSITION the clock makes: a breach stamped in the
//! OLDEST window the range still holds is carried out of it by the next period boundaries, with
//! nothing published after it, and the alarm moves off the state that breach decided — to the one
//! its arm says, and with a history item recording the move. It waits for that condition rather
//! than for a span of the clock.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    alarm_history_items, build_router, graded_window_stamp, ok, wait_for_evaluation,
    wait_for_period_room, AlarmKind,
};

/// The customer namespace every row publishes into.
const NAMESPACE: &str = "Custom/SilentSeries";

/// The metric every row's alarm watches; the rows are told apart by their `Series` dimension.
const METRIC: &str = "Errors";

/// The threshold every alarm here compares against, and the value the rows publish: one that
/// breaches it on its own and still breaches after the expression rows have doubled it.
const THRESHOLD: f64 = 100.0;
const BREACHING: f64 = 500.0;

/// One minute, in seconds: the unit a row's age is expressed in.
const MINUTE: f64 = 60.0;

/// The span of clock the evaluation range reaches back over at the least, in seconds
/// (`crate::state::alarm_evaluation::minimum_evaluation_range_span_secs`): the span every alarm's
/// range gets whatever its period and the resolution of its series, which for a regular-resolution
/// series the storage-span term widens further. A row that has to be INSIDE the range publishes
/// well under it, and one that has to be past it publishes well over it — past the widest range any
/// row here searches — so neither depends on where in a period the suite runs.
const MINIMUM_EVALUATION_RANGE_SPAN_SECS: f64 = 90.0;

/// How the series a row's alarm watches is produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    /// One metric, folded by the alarm's own `Statistic`.
    OneMetric,
    /// An expression over that metric, carried by a `Metrics` query array: a non-returning
    /// `MetricStat` and the returning expression that doubles it.
    AnExpression,
}

/// One row of the first table.
struct Row {
    case: &'static str,
    /// How the series the alarm watches is produced.
    watched: Watched,
    /// The alarm's `Period`, in seconds.
    period: i64,
    /// The `StorageResolution` the row's datapoint is published with.
    storage_resolution: i64,
    /// The alarm's `TreatMissingData`.
    treat_missing: &'static str,
    /// How many minutes before the newest window the alarm grades the datapoint is stamped.
    age_minutes: f64,
    /// The `StateValue` the evaluation must report.
    expected: &'static str,
    /// A fragment the `StateReason` must carry.
    ///
    /// An evaluation writes its explanation with the state it computed, and a state the alarm
    /// already reports is not a transition — so a row whose computed state is the one its
    /// creation left it in still reports the explanation of that creation. What the explanation of
    /// a COMPUTED `INSUFFICIENT_DATA` reads is asserted where the silence really moves an alarm
    /// into it ([`a_silence_moves_the_alarm_off_the_state_its_last_datapoint_decided`]).
    reason: &'static str,
}

/// The state every alarm is created in — "the alarm state is immediately set to
/// INSUFFICIENT_DATA" (`PutMetricAlarm`).
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// The explanation a creation leaves behind, which stands until an evaluation computes a state
/// that DIFFERS from the one the alarm reports: an evaluation that computes the state already
/// reported is no transition, so it writes no new explanation.
const CREATION_REASON: &str = "Unchecked: Initial alarm creation";

/// How far before the newest graded window a row that must still be inside the range publishes,
/// in minutes: a third of the minimum span, which is inside the range of every period and
/// resolution here and lands in the middle of a window rather than on a boundary.
const INSIDE_THE_RANGE_MINUTES: f64 = MINIMUM_EVALUATION_RANGE_SPAN_SECS / 3.0 / MINUTE;

/// How far before it a row that must be PAST the range publishes, in minutes: five times the
/// minimum span, which is past the range of every period and resolution here — the
/// regular-resolution rows' storage spans included.
const PAST_THE_RANGE_MINUTES: f64 = MINIMUM_EVALUATION_RANGE_SPAN_SECS * 5.0 / MINUTE;

const ROWS: &[Row] = &[
    Row {
        case: "a silent single-metric series under the default missing arm",
        watched: Watched::OneMetric,
        period: 60,
        storage_resolution: 60,
        treat_missing: "missing",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: INSUFFICIENT_DATA,
        reason: CREATION_REASON,
    },
    Row {
        case: "a silent single-metric series under the notBreaching arm",
        watched: Watched::OneMetric,
        period: 60,
        storage_resolution: 60,
        treat_missing: "notBreaching",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: "OK",
        reason: "1 missing datapoint was treated as [NonBreaching].",
    },
    Row {
        case: "a silent single-metric series under the breaching arm",
        watched: Watched::OneMetric,
        period: 60,
        storage_resolution: 60,
        treat_missing: "breaching",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: "ALARM",
        reason: "1 missing datapoint was treated as [Breaching].",
    },
    Row {
        case: "a silent single-metric series under the ignore arm",
        watched: Watched::OneMetric,
        period: 60,
        storage_resolution: 60,
        treat_missing: "ignore",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: INSUFFICIENT_DATA,
        reason: CREATION_REASON,
    },
    Row {
        case: "a single-metric series whose newest datapoint is still inside the range",
        watched: Watched::OneMetric,
        period: 60,
        storage_resolution: 60,
        treat_missing: "missing",
        age_minutes: INSIDE_THE_RANGE_MINUTES,
        expected: "ALARM",
        reason: "out of the last",
    },
    Row {
        case: "a silent computed series under the default missing arm",
        watched: Watched::AnExpression,
        period: 60,
        storage_resolution: 60,
        treat_missing: "missing",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: INSUFFICIENT_DATA,
        reason: CREATION_REASON,
    },
    Row {
        case: "a silent computed series under the notBreaching arm",
        watched: Watched::AnExpression,
        period: 60,
        storage_resolution: 60,
        treat_missing: "notBreaching",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: "OK",
        reason: "1 missing datapoint was treated as [NonBreaching].",
    },
    Row {
        case: "a computed series whose newest datapoint is still inside the range",
        watched: Watched::AnExpression,
        period: 60,
        storage_resolution: 60,
        treat_missing: "missing",
        age_minutes: INSIDE_THE_RANGE_MINUTES,
        expected: "ALARM",
        reason: "out of the last",
    },
    Row {
        case: "a silent high-resolution series graded at ten-second periods",
        watched: Watched::OneMetric,
        period: 10,
        storage_resolution: 1,
        treat_missing: "missing",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: INSUFFICIENT_DATA,
        reason: CREATION_REASON,
    },
    Row {
        case: "a silent high-resolution computed series under the notBreaching arm",
        watched: Watched::AnExpression,
        period: 10,
        storage_resolution: 1,
        treat_missing: "notBreaching",
        age_minutes: PAST_THE_RANGE_MINUTES,
        expected: "OK",
        reason: "1 missing datapoint was treated as [NonBreaching].",
    },
    Row {
        case: "a high-resolution series whose newest datapoint is still inside the range",
        watched: Watched::OneMetric,
        period: 10,
        storage_resolution: 1,
        treat_missing: "missing",
        age_minutes: INSIDE_THE_RANGE_MINUTES,
        expected: "ALARM",
        reason: "out of the last",
    },
];

/// The `Series` dimension that tells one row's series from another's.
fn series(case: &str) -> Value {
    json!([{ "Name": "Series", "Value": case }])
}

/// The `PutMetricAlarm` request one row's alarm is configured by: the members that say WHICH
/// series it watches differ with how that series is produced, and nothing else does.
fn alarm_request(row: &Row, name: &str) -> Value {
    let mut request = json!({
        "AlarmName": name,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanThreshold",
        "EvaluationPeriods": 1,
        "DatapointsToAlarm": 1,
        "TreatMissingData": row.treat_missing,
        "ActionsEnabled": false,
    });
    match row.watched {
        Watched::OneMetric => {
            request["Namespace"] = json!(NAMESPACE);
            request["MetricName"] = json!(METRIC);
            request["Dimensions"] = series(row.case);
            request["Statistic"] = json!("Maximum");
            request["Period"] = json!(row.period);
        }
        Watched::AnExpression => {
            request["Metrics"] = json!([
                {
                    "Id": "m1",
                    "ReturnData": false,
                    "MetricStat": {
                        "Metric": {
                            "Namespace": NAMESPACE,
                            "MetricName": METRIC,
                            "Dimensions": series(row.case),
                        },
                        "Period": row.period,
                        "Stat": "Maximum",
                    },
                },
                {"Id": "e1", "Expression": "m1 * 2", "Label": "weighted errors", "ReturnData": true},
            ]);
        }
    }
    request
}

/// Publish one breaching datapoint of a row's series, stamped `age_minutes` before the newest
/// window its own alarm grades.
async fn publish(router: &MultiServiceRouter, row: &Row, age_minutes: f64) {
    #[allow(clippy::cast_precision_loss)]
    let base = graded_window_stamp(row.period as f64);
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": METRIC,
                "Dimensions": series(row.case),
                "Value": BREACHING,
                "StorageResolution": row.storage_resolution,
                "Timestamp": base - age_minutes * MINUTE,
            }],
        }),
    )
    .await;
}

#[tokio::test]
async fn a_series_gone_silent_is_decided_by_the_alarms_missing_data_arm() {
    // Every row watches its own series, so they share one emulator and the evaluation delay is
    // waited out once rather than per row.
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let name = format!("silent-{index}");
        publish(&router, row, row.age_minutes).await;
        ok(&router, "PutMetricAlarm", &alarm_request(row, &name)).await;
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
        let reason = reported
            .get("StateReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            reason.contains(row.reason),
            "case {:?}: expected a StateReason carrying {:?}, got {reason:?}",
            row.case,
            row.reason
        );
    }
}

/// Look again at the alarm `name` until `DescribeAlarms` reports `wanted`, answering the alarm it
/// last read.
///
/// What this waits for is a move the CLOCK makes — the newest datapoint of a silent series leaving
/// the evaluation range at a period boundary, and the evaluation that follows it — so it waits for
/// the CONDITION rather than for a span of the clock. The deadline is generous and only there so a
/// state that never arrives fails on the value last read instead of hanging.
async fn awaited_state(router: &MultiServiceRouter, name: &str, wanted: &str) -> Value {
    /// How long one such wait keeps looking, and how long it leaves between looks.
    const DEADLINE: Duration = Duration::from_secs(90);
    const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let described = ok(router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
        let reported = described["MetricAlarms"][0].clone();
        if reported.get("StateValue").and_then(Value::as_str) == Some(wanted)
            || Instant::now() >= giving_up_at
        {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The period the transition rows below are graded on, in seconds: the shortest an alarm may be
/// evaluated at ("Valid values are 10, 20, 30, and any multiple of 60",
/// `PutMetricAlarmInput$Period`), so the boundaries that carry a datapoint out of the range are
/// seconds apart rather than minutes.
const TRANSITION_PERIOD_SECS: f64 = 10.0;

/// How far before the newest graded window the transition rows publish, in seconds: three periods
/// inside the oldest window the range still holds, so a boundary crossed between the publish and
/// the first reading still leaves the datapoint in the range, and the next few carry it out.
const AGE_NEAR_THE_END_OF_THE_RANGE: f64 =
    MINIMUM_EVALUATION_RANGE_SPAN_SECS - 3.0 * TRANSITION_PERIOD_SECS;

/// How much of a period a transition row needs ahead of it to publish and read inside one window.
const ROOM_SECS: f64 = 5.0;

/// The history item type a state change is recorded under
/// (`DescribeAlarmHistoryInput$HistoryItemType`).
const STATE_UPDATE: &str = "StateUpdate";

/// How the summary of a state change OUT of `ALARM` opens: the summary names the state the change
/// moved the alarm from.
const LEFT_ALARM: &str = "Alarm updated from ALARM";

#[tokio::test]
async fn a_silence_moves_the_alarm_off_the_state_its_last_datapoint_decided() {
    // (case, the arm in force, the state the silence must move the alarm to, a fragment the
    //  explanation of that state must carry)
    let rows: [(&str, &str, &str, &str); 3] = [
        (
            "the missing arm",
            "missing",
            INSUFFICIENT_DATA,
            "Insufficient Data: 1 datapoint was unknown.",
        ),
        (
            "the notBreaching arm",
            "notBreaching",
            "OK",
            "1 missing datapoint was treated as [NonBreaching].",
        ),
        // "ignore — the current alarm state is maintained": the one arm under which the silence
        // moves the alarm nowhere, which is why it is a row of the same table — and the
        // explanation it keeps is the one the datapoint it graded left.
        ("the ignore arm", "ignore", "ALARM", "out of the last"),
    ];

    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(rows.len());
    wait_for_period_room(TRANSITION_PERIOD_SECS, ROOM_SECS).await;
    for (index, (case, arm, _, _)) in rows.iter().enumerate() {
        let name = format!("silenced-{index}");
        let row = Row {
            case,
            watched: Watched::OneMetric,
            #[allow(clippy::cast_possible_truncation)]
            period: TRANSITION_PERIOD_SECS as i64,
            storage_resolution: 1,
            treat_missing: arm,
            age_minutes: AGE_NEAR_THE_END_OF_THE_RANGE / MINUTE,
            expected: "ALARM",
            reason: "out of the last",
        };
        publish(&router, &row, row.age_minutes).await;
        ok(&router, "PutMetricAlarm", &alarm_request(&row, &name)).await;
        names.push(name);
    }

    // The breach is inside the range, so every row is driven into ALARM by real data first.
    for ((case, _, _, _), name) in rows.iter().zip(&names) {
        let reported = awaited_state(&router, name, "ALARM").await;
        assert_eq!(
            reported.get("StateValue").and_then(Value::as_str),
            Some("ALARM"),
            "case {case:?}: the breaching datapoint must drive the alarm into ALARM, got \
             {reported}"
        );
    }

    // Nothing is published after it: the period boundaries carry that datapoint out of the range,
    // and each row then reports what its own arm says about a range with no datapoint in it, with
    // the explanation that state rests on.
    for ((case, _, settled, explained), name) in rows.iter().zip(&names) {
        let reported = awaited_state(&router, name, settled).await;
        let state = reported.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(*settled),
            "case {case:?}: once the series is silent the alarm must report {settled}, got \
             {state:?} in {reported}"
        );
        let reason = reported
            .get("StateReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            reason.contains(explained),
            "case {case:?}: expected a StateReason carrying {explained:?}, got {reason:?}"
        );
    }

    // The two arms that moved recorded the move OUT of ALARM; the one that maintained the state
    // recorded no further transition.
    for ((case, _, settled, _), name) in rows.iter().zip(&names) {
        let items = alarm_history_items(&router, AlarmKind::Metric, name, STATE_UPDATE).await;
        let departure = format!("{LEFT_ALARM} to {settled}");
        let moved_off_alarm = items.iter().any(|item| {
            item.get("HistorySummary")
                .and_then(Value::as_str)
                .is_some_and(|summary| summary.starts_with(&departure))
        });
        assert_eq!(
            moved_off_alarm,
            *settled != "ALARM",
            "case {case:?}: expected a StateUpdate item {departure:?} only where the arm moves \
             the alarm, got {items:?}"
        );
    }
}
