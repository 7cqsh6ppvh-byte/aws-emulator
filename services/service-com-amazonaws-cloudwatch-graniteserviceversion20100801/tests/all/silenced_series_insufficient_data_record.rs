// SPDX-License-Identifier: CC0-1.0

//! WHAT a metric alarm reports once the series real data had driven it goes SILENT, end to end
//! over the wire — the state, the sentence that explains it, and the machine-readable record
//! behind it.
//!
//! # The rule under test
//!
//! > A metric alarm is evaluated on the passage of its own periods rather than on the arrival of
//! > data, so a series nothing publishes into for longer than the evaluation range leaves every
//! > window that range covers empty: the alarm then leaves whatever state its real datapoints had
//! > driven it into for the state its `TreatMissingData` arm implies, and the explanation of that
//! > state describes the EMPTY windows rather than the datapoint that is no longer in range. Under
//! > the default arm that state is `INSUFFICIENT_DATA`, its `StateReason` counts the windows the
//! > evaluation had no value for — the only variable part of the sentence being that count, which
//! > is the alarm's own `EvaluationPeriods` — and its `StateReasonData` reports no recent
//! > datapoint at all and one entry per unknown window, each carrying only that window's own
//! > instant and every one of them later than the window the series was last published into.
//!
//! Where it comes from. "Sets how this alarm is to handle missing data points. If
//! `TreatMissingData` is omitted, the default behavior of `missing` is used … Valid Values:
//! `breaching | notBreaching | ignore | missing`"
//! (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`), and the
//! evaluation runs on the clock: "the alarm still attempts to gather data at the period rate that
//! you specify" (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="Period")`), so a
//! period nothing published into is still evaluated. `StateReason` is "an explanation for the
//! alarm state, in text format" and `StateReasonData` "an explanation for the alarm state, in JSON
//! format" (`smithy_query(query="doc",shape="MetricAlarm",member="StateReasonData")`) — so the
//! record of a state NO datapoint decided names the windows it had no value for, and names nothing
//! it did not measure.
//!
//! Why it matters beyond one request: a client watches `INSUFFICIENT_DATA` to learn that a
//! publisher has gone quiet — a stopped agent, a deleted resource — and wires
//! `InsufficientDataActions` or a composite alarm to that state. An alarm that keeps reporting the
//! state its last datapoint decided reports an outage as healthy, and anything following the
//! alarm's state-change events is short one transition.
//!
//! # What the rows span
//!
//! Every row drives its OWN series into a data-decided state with a single datapoint stamped
//! inside the evaluation range, stops publishing, and reads back the state the empty windows leave
//! it in. The rows differ along what the rule generalises over: how many periods the alarm
//! evaluates (one, two and three — the count the sentence reports), how many of them must breach
//! ("M out of N", `PutMetricAlarmInput$DatapointsToAlarm`), which way the comparison runs (four of
//! the modelled `ComparisonOperator` values), which statistic folds the window, and WHICH state
//! real data drove the alarm into first (`ALARM` for one row set, `OK` for the other) — because
//! what the silence does must not depend on the state it ends.
//!
//! Both waits poll the CONDITION with a generous deadline; nothing here asserts how long a step
//! took, and nothing sleeps for a span the assertions depend on.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    alarm_history_items, build_router, document_instant_secs, graded_window_stamp, ok,
    wait_for_period_room, AlarmKind,
};

/// The customer namespace every row publishes into, and the metric each row's alarm watches
/// inside it; the rows are told apart by their own `Case` dimension.
const NAMESPACE: &str = "Custom/SilencedSeries";
const METRIC: &str = "Load";
const DIMENSION: &str = "Case";

/// The threshold every row compares against, and the two values a row may publish: one on each
/// side of it.
const THRESHOLD: f64 = 50.0;
const ABOVE: f64 = 90.0;
const BELOW: f64 = 10.0;

/// The states a row reads, of the modelled catalog (`StateValue`: `OK | ALARM |
/// INSUFFICIENT_DATA`).
const ALARM: &str = "ALARM";
const OK: &str = "OK";
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// The period every row is graded on, in seconds: the shortest an alarm may be evaluated at
/// ("Valid values are 10, 20, 30, and any multiple of 60",
/// `smithy_query(query="doc",shape="PutMetricAlarmInput",member="Period")`), so the boundaries
/// that carry a datapoint out of the evaluation range are seconds apart rather than minutes.
const PERIOD_SECS: f64 = 10.0;

/// The `StorageResolution` every row publishes with: "Setting this to 1 specifies this metric as a
/// high-resolution metric" (`MetricDatum$StorageResolution`), the granularity at which a datapoint
/// of a sub-minute period sits in a window of its own.
const STORAGE_RESOLUTION: i64 = 1;

/// How many periods back in its own series a row stamps its single datapoint.
///
/// The evaluation range reaches back over a bounded span of clock
/// (`crate::state::alarm_evaluation::minimum_evaluation_range_span_secs`, the span every alarm's
/// range covers whatever its period and the resolution of its series — 90 seconds, which is nine of
/// the periods here), so this is three windows short of the oldest one that range still holds: the
/// datapoint is INSIDE the range while the alarm is first evaluated, whatever boundary the clock
/// crosses meanwhile, and the next few boundaries carry it out.
const AGE_PERIODS_BACK: f64 = 6.0;

/// How far before the newest graded window a row publishes, in seconds.
const AGE_SECS: f64 = AGE_PERIODS_BACK * PERIOD_SECS;

/// How much of a period a row needs ahead of it to publish its datapoint and write its alarm
/// inside one window ([`crate::harness::wait_for_period_room`]).
const ROOM_SECS: f64 = 6.0;

/// How long a wait for work the clock owes keeps looking, and how long it leaves between looks.
///
/// Generous on purpose, and only there so a state that never arrives fails on the value last read
/// instead of hanging: the datapoint leaves the range after a few of the ten-second boundaries
/// above.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The history item type a state change is recorded under
/// (`DescribeAlarmHistoryInput$HistoryItemType`).
const STATE_UPDATE: &str = "StateUpdate";

/// One row: what the alarm is configured with, the value its series is driven by, the state that
/// value decides, and the sentence the silence that follows must explain.
struct Row {
    /// What this row varies, named by every assertion it makes.
    case: &'static str,
    /// `MetricAlarm$EvaluationPeriods` — the N of the "M out of N" predicate, and the count the
    /// sentence below reports as unknown once the range holds nothing.
    evaluation_periods: i64,
    /// `MetricAlarm$DatapointsToAlarm` — the M.
    datapoints_to_alarm: i64,
    /// `MetricAlarm$ComparisonOperator`.
    comparison: &'static str,
    /// `MetricAlarm$Statistic`, which folds the one window the row's datapoint lands in.
    statistic: &'static str,
    /// The value the row publishes, on one side or the other of [`THRESHOLD`].
    value: f64,
    /// The state that one datapoint drives the alarm into while it is still in range.
    driven: &'static str,
    /// The `StateReason` the alarm must report once its series has gone silent, in full: the
    /// sentence CloudWatch words a state decided over no datapoint with, whose only variable part
    /// is the count of windows the evaluation had no value for.
    silent_reason: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "one evaluated period, driven to ALARM by a breach",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        comparison: "GreaterThanThreshold",
        statistic: "Maximum",
        value: ABOVE,
        driven: ALARM,
        silent_reason: "Insufficient Data: 1 datapoint was unknown.",
    },
    Row {
        case: "two evaluated periods, one of which is enough to alarm",
        evaluation_periods: 2,
        datapoints_to_alarm: 1,
        comparison: "GreaterThanThreshold",
        statistic: "Maximum",
        value: ABOVE,
        driven: ALARM,
        silent_reason: "Insufficient Data: 2 datapoints were unknown.",
    },
    Row {
        case: "three evaluated periods, one breach of which alarms, under a less-or-equal \
               comparison",
        evaluation_periods: 3,
        datapoints_to_alarm: 1,
        comparison: "LessThanOrEqualToThreshold",
        statistic: "Average",
        value: BELOW,
        driven: ALARM,
        silent_reason: "Insufficient Data: 3 datapoints were unknown.",
    },
    Row {
        case: "one evaluated period, driven to OK by a value the comparison does not hold for",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        comparison: "GreaterThanOrEqualToThreshold",
        statistic: "Minimum",
        value: BELOW,
        driven: OK,
        silent_reason: "Insufficient Data: 1 datapoint was unknown.",
    },
    Row {
        case: "two evaluated periods, both needed to alarm, driven to OK under a less-than \
               comparison",
        evaluation_periods: 2,
        datapoints_to_alarm: 2,
        comparison: "LessThanThreshold",
        statistic: "Minimum",
        value: ABOVE,
        driven: OK,
        silent_reason: "Insufficient Data: 2 datapoints were unknown.",
    },
    Row {
        case: "three evaluated periods, all needed to alarm, driven to OK",
        evaluation_periods: 3,
        datapoints_to_alarm: 3,
        comparison: "GreaterThanThreshold",
        statistic: "Maximum",
        value: BELOW,
        driven: OK,
        silent_reason: "Insufficient Data: 3 datapoints were unknown.",
    },
];

/// The `Case` dimension that tells one row's series from another's.
fn series(case: &str) -> Value {
    json!([{ "Name": DIMENSION, "Value": case }])
}

/// The `PutMetricAlarm` request one row's alarm is configured by: the default missing-data arm is
/// the one under test, so no row names `TreatMissingData` at all ("If `TreatMissingData` is
/// omitted, the default behavior of `missing` is used").
fn alarm_request(row: &Row, name: &str) -> Value {
    json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": series(row.case),
        "Statistic": row.statistic,
        "Period": PERIOD_SECS,
        "EvaluationPeriods": row.evaluation_periods,
        "DatapointsToAlarm": row.datapoints_to_alarm,
        "Threshold": THRESHOLD,
        "ComparisonOperator": row.comparison,
        "ActionsEnabled": false,
    })
}

/// Publish one datapoint of a row's series, stamped [`AGE_SECS`] before the newest window the
/// alarm grades, and answer the instant it was stamped at.
async fn publish(router: &MultiServiceRouter, row: &Row) -> f64 {
    let at = graded_window_stamp(PERIOD_SECS) - AGE_SECS;
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": METRIC,
                "Dimensions": series(row.case),
                "Value": row.value,
                "StorageResolution": STORAGE_RESOLUTION,
                "Timestamp": at,
            }],
        }),
    )
    .await;
    at
}

/// Look again at the alarm `name` until `DescribeAlarms` reports `wanted`, answering the alarm as
/// it was last read.
///
/// What this waits for is work the CLOCK owes — the first evaluation after the write, and then the
/// newest datapoint of a silent series leaving the evaluation range at a period boundary — so it
/// waits for the CONDITION rather than for a span of the clock, and nothing is published meanwhile.
async fn awaited_state(router: &MultiServiceRouter, name: &str, wanted: &str) -> Value {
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

/// The decision record a described alarm carries, parsed — its `StateReasonData`, "an explanation
/// for the alarm state, in JSON format".
fn decision_record(case: &str, reported: &Value) -> Value {
    let raw = reported
        .get("StateReasonData")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a StateReasonData document, got {reported}")
        });
    serde_json::from_str(raw).unwrap_or_else(|error| {
        panic!("case {case:?}: expected StateReasonData to be JSON, got {raw:?} ({error})")
    })
}

#[tokio::test]
async fn a_silenced_series_moves_the_alarm_to_insufficient_data_with_a_record_of_the_empty_windows()
{
    // Every row watches a series of its own, so one emulator carries them all and the clock's work
    // for each advances while the others are read.
    let router = build_router();
    wait_for_period_room(PERIOD_SECS, ROOM_SECS).await;
    let mut driven: Vec<(String, f64)> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let name = format!("silenced-{index}");
        let published_at = publish(&router, row).await;
        ok(&router, "PutMetricAlarm", &alarm_request(row, &name)).await;
        driven.push((name, published_at));
    }

    // While the datapoint is in range, the state is the one that datapoint decides.
    for (row, (name, _)) in ROWS.iter().zip(&driven) {
        let reported = awaited_state(&router, name, row.driven).await;
        let state = reported.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(row.driven),
            "case {:?}: the published datapoint must drive the alarm to {}, got {state:?} in \
             {reported}",
            row.case,
            row.driven
        );
    }

    // Nothing is published after it. The period boundaries carry that datapoint out of the
    // evaluation range, and the windows the range then covers hold nothing at all.
    for (row, (name, published_at)) in ROWS.iter().zip(&driven) {
        let case = row.case;
        let reported = awaited_state(&router, name, INSUFFICIENT_DATA).await;
        let state = reported.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(INSUFFICIENT_DATA),
            "case {case:?}: once the series is silent the alarm must report \
             {INSUFFICIENT_DATA}, got {state:?} in {reported}"
        );

        // The sentence that explains it counts the windows the evaluation had no value for, which
        // is the alarm's own `EvaluationPeriods`, and names no datapoint.
        let reason = reported.get("StateReason").and_then(Value::as_str);
        assert_eq!(
            reason,
            Some(row.silent_reason),
            "case {case:?}: expected the StateReason {:?}, got {reason:?}",
            row.silent_reason
        );

        // The record behind it: no value was measured over any window of the range, so it reports
        // no recent datapoint at all.
        let record = decision_record(case, &reported);
        let recent = record.get("recentDatapoints").and_then(Value::as_array);
        assert_eq!(
            recent.map(Vec::as_slice),
            Some(&[][..]),
            "case {case:?}: expected recentDatapoints to be empty, got {record}"
        );

        // One entry per unknown window, each naming that window's own instant and NOTHING else:
        // nothing was measured over it to report.
        let evaluated = record
            .get("evaluatedDatapoints")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected evaluatedDatapoints, got {record}"));
        assert_eq!(
            i64::try_from(evaluated.len()).ok(),
            Some(row.evaluation_periods),
            "case {case:?}: expected one evaluatedDatapoints entry per evaluated period ({}), \
             got {record}",
            row.evaluation_periods
        );
        for entry in evaluated {
            let members: BTreeSet<&str> = entry
                .as_object()
                .map(|members| members.keys().map(String::as_str).collect())
                .unwrap_or_default();
            assert_eq!(
                members,
                ["timestamp"].into_iter().collect::<BTreeSet<&str>>(),
                "case {case:?}: expected an unknown window to carry only its instant, got \
                 {entry} in {record}"
            );
            // And that instant is one of the windows the range covers NOW, every one of them
            // later than the window the series was last published into: the record describes the
            // silence, not the datapoint that is no longer in range.
            let at = entry
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(document_instant_secs)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a readable instant, got {entry}")
                });
            assert!(
                at > *published_at,
                "case {case:?}: expected the unknown window at {at} to be later than the \
                 published datapoint at {published_at}, got {entry}"
            );
        }

        // The move is a transition, so the alarm's own history records it leaving the state its
        // datapoint had decided.
        let items = alarm_history_items(&router, AlarmKind::Metric, name, STATE_UPDATE).await;
        let departure = format!("Alarm updated from {} to {INSUFFICIENT_DATA}", row.driven);
        let recorded = items.iter().any(|item| {
            item.get("HistorySummary")
                .and_then(Value::as_str)
                .is_some_and(|summary| summary.starts_with(&departure))
        });
        assert!(
            recorded,
            "case {case:?}: expected a {STATE_UPDATE} item {departure:?}, got {items:?}"
        );
    }
}
