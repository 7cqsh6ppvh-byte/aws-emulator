// SPDX-License-Identifier: CC0-1.0

//! What the FOUR `TreatMissingData` arms of a HIGH-RESOLUTION alarm make of one hole in the series
//! they watch, end to end over the wire: the state each arm leaves the alarm in, the sentence that
//! explains it, and what the alarm's history records of the move.
//!
//! # The rule under test
//!
//! > A metric alarm is evaluated on the passage of its own periods rather than on the arrival of
//! > data, and its evaluation range reaches back over a BOUNDED span of clock whatever its period
//! > and whatever resolution its series is stored at — so once the periods that range covers hold
//! > no real datapoint, the alarm's `TreatMissingData` arm decides it, and the four arms diverge:
//! > `breaching` substitutes a breaching datapoint for every empty period and moves the alarm to
//! > `ALARM`, `notBreaching` substitutes a non-breaching one and moves it to `OK`, `missing`
//! > substitutes none and leaves the evaluation too short of datapoints to decide, which is
//! > `INSUFFICIENT_DATA`, and `ignore` substitutes none either but keeps the state the alarm
//! > already reports. A mover's `StateReason` is the sentence for the treatment that decided it,
//! > with the period and datapoint counts taken from the alarm's own configuration, and the move is
//! > one `StateUpdate` out of the state real data had driven the alarm into; an arm that decides
//! > nothing writes no history item and no new `StateUpdatedTimestamp`.
//!
//! "Sets how this alarm is to handle missing data points. If `TreatMissingData` is omitted, the
//! default behavior of `missing` is used … Valid Values: `breaching | notBreaching | ignore |
//! missing`" (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`),
//! over an alarm that "still attempts to gather data at the period rate that you specify"
//! (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="Period")`) — so a period nothing
//! published into is evaluated all the same. `StateReason` is "an explanation for the alarm state,
//! in text format" and `DescribeAlarmHistory` reports a `StateUpdate` item per state change
//! (`smithy_query(query="doc",shape="DescribeAlarmHistoryInput",member="HistoryItemType")`), whose
//! summary names the state the change moved the alarm OUT of.
//!
//! Why it matters beyond one request: the four arms are how a client says what a gap in its own
//! telemetry means. Arms that cannot diverge make a dead publisher indistinguishable from a healthy
//! one — `breaching` never pages, `missing` never reports insufficient data, and `ignore` is
//! indistinguishable from the other three — and the `InsufficientDataActions` wired to that signal
//! never fire.
//!
//! # What the rows span
//!
//! Every row watches a series of its own on a HIGH-RESOLUTION, sub-minute period (`Period` 10 —
//! "Valid values are 10, 20, 30, and any multiple of 60"), drives that series to a state with ONE
//! publish placed near the old end of its alarm's evaluation range, and then publishes NOTHING: the
//! period boundaries carry the datapoint out of the range and the arm decides what follows. The
//! rows differ along what the rule generalises over: the missing-data arm (all four documented
//! values), the state real data drove the alarm into first (`OK` and `ALARM`, so what the arm does
//! cannot depend on the state it starts from), the comparison direction, and the alarm's
//! `EvaluationPeriods` / `DatapointsToAlarm` shape — one period and two, which is the count the
//! sentence reports and the one that decides whether it reads as one datapoint or several.
//!
//! Both waits poll the CONDITION with a generous deadline; nothing here asserts how long a step
//! took, and nothing sleeps for a span an assertion depends on.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    alarm_history_items, alarm_stamp, build_router, described_alarm, graded_window_stamp, ok,
    wait_for_period_room, AlarmKind,
};

/// The customer namespace every row publishes into, and the metric each row's alarm watches inside
/// it; the rows are told apart by their own `Arm` dimension.
const NAMESPACE: &str = "Custom/MissingDataArms";
const METRIC: &str = "HoleDriver";

/// The threshold every row compares against, and the two values a row may publish: one on each side
/// of it.
const THRESHOLD: f64 = 10.0;
const ABOVE: f64 = 99.0;
const BELOW: f64 = 1.0;

/// The states a row reads, of the modelled catalog (`StateValue`: `OK | ALARM |
/// INSUFFICIENT_DATA`).
const ALARM: &str = "ALARM";
const OK: &str = "OK";
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// The period every row is graded on, in seconds: the shortest an alarm may be evaluated at
/// ("Valid values are 10, 20, 30, and any multiple of 60",
/// `smithy_query(query="doc",shape="PutMetricAlarmInput",member="Period")`), which over a
/// high-resolution series makes a HIGH-RESOLUTION alarm — "Specifying 10, 20, or 30 also sets this
/// alarm as a high-resolution alarm".
const PERIOD_SECS: f64 = 10.0;

/// The `StorageResolution` every row publishes with: "Setting this to 1 specifies this metric as a
/// high-resolution metric, so that CloudWatch stores the metric with sub-minute resolution down to
/// one second" (`smithy_query(query="doc",shape="MetricDatum",member="StorageResolution")`) — the
/// granularity at which each of these ten-second windows can hold a datapoint of its own.
const STORAGE_RESOLUTION: i64 = 1;

/// How far before the newest graded window a row publishes, in seconds.
///
/// The evaluation range reaches back over a bounded span of clock
/// (`crate::state::alarm_evaluation::minimum_evaluation_range_span_secs`, the span every alarm's
/// range covers whatever its period and the resolution of its series — 90 seconds, which is nine of
/// the periods here), so this is three windows short of the oldest one that range still holds: the
/// datapoint is INSIDE the range while the alarm reaches its first evaluated state, whatever
/// boundary the clock crosses meanwhile, and the next few boundaries open the hole.
const AGE_SECS: f64 = 60.0;

/// How much of a period a row needs ahead of it to publish its datapoint and write its alarm inside
/// one window ([`crate::harness::wait_for_period_room`]).
const ROOM_SECS: f64 = 6.0;

/// How long a wait for work the clock owes keeps looking, and how long it leaves between looks.
///
/// Generous on purpose, and only there so a state that never arrives fails on the value last read
/// instead of hanging: the datapoint leaves the range after a few of the ten-second boundaries
/// above.
const DEADLINE: Duration = Duration::from_secs(90);
/// See [`DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The history item type a state change is recorded under
/// (`DescribeAlarmHistoryInput$HistoryItemType`).
const STATE_UPDATE: &str = "StateUpdate";

/// One datapoint a row publishes: its value, and how many SECONDS before [`AGE_SECS`] it is stamped
/// — a row needing a second graded window stamps one a period further back.
#[derive(Debug, Clone, Copy)]
struct Datum {
    value: f64,
    extra_age_secs: f64,
}

/// A datapoint of `value` in the window [`AGE_SECS`] names.
const fn datum(value: f64) -> Datum {
    Datum {
        value,
        extra_age_secs: 0.0,
    }
}

/// The same datapoint one period further back, for a row whose look-back needs two graded windows.
const fn datum_a_period_older(value: f64) -> Datum {
    Datum {
        value,
        extra_age_secs: PERIOD_SECS,
    }
}

/// One row: the alarm's shape and arm, the data that drives it, the state that data decides, and
/// what the hole that follows must leave behind.
struct Row {
    /// What this row varies, named by every assertion it makes.
    case: &'static str,
    /// `MetricAlarm$TreatMissingData` — the arm under test.
    treat_missing: &'static str,
    /// `MetricAlarm$ComparisonOperator`.
    comparison: &'static str,
    /// `MetricAlarm$EvaluationPeriods` — the N of the "M out of N" predicate, and the count the
    /// missing-data sentences below report.
    evaluation_periods: i64,
    /// `MetricAlarm$DatapointsToAlarm` — the M.
    datapoints_to_alarm: i64,
    /// What the row publishes before the hole, newest first.
    data: &'static [Datum],
    /// The state that data drives the alarm into while it is still inside the range.
    driven: &'static str,
    /// The state the hole must leave the alarm in.
    settled: &'static str,
    /// The `StateReason` the alarm must report once the hole has decided it, in full for a row the
    /// hole MOVES, and `None` for a row it moves nowhere — whose explanation is still the one its
    /// datapoint left.
    settled_reason: Option<&'static str>,
}

const ROWS: &[Row] = &[
    // ---- the two arms that SUBSTITUTE a datapoint: each moves one baseline and holds the other --
    Row {
        case: "the breaching arm over a hole after an OK baseline",
        treat_missing: "breaching",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(BELOW)],
        driven: OK,
        settled: ALARM,
        settled_reason: Some(
            "Threshold Crossed: no datapoints were received for 1 period and 1 missing datapoint \
             was treated as [Breaching].",
        ),
    },
    Row {
        case: "the notBreaching arm over a hole after an ALARM baseline",
        treat_missing: "notBreaching",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: ALARM,
        settled: OK,
        settled_reason: Some(
            "Threshold Crossed: no datapoints were received for 1 period and 1 missing datapoint \
             was treated as [NonBreaching].",
        ),
    },
    Row {
        // The same arm whose substituted datapoint computes the state the alarm already reports:
        // nothing moves, so the explanation the datapoint left stands.
        case: "the breaching arm over a hole after an ALARM baseline",
        treat_missing: "breaching",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: ALARM,
        settled: ALARM,
        settled_reason: None,
    },
    Row {
        case: "the notBreaching arm over a hole after an OK baseline",
        treat_missing: "notBreaching",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(BELOW)],
        driven: OK,
        settled: OK,
        settled_reason: None,
    },
    // ---- the default arm, which substitutes nothing: both baselines reach insufficient data ----
    Row {
        case: "the missing arm over a hole after an ALARM baseline",
        treat_missing: "missing",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: ALARM,
        settled: INSUFFICIENT_DATA,
        settled_reason: Some("Insufficient Data: 1 datapoint was unknown."),
    },
    Row {
        case: "the missing arm over a hole after an OK baseline, on a reversed comparison",
        treat_missing: "missing",
        comparison: "LessThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: OK,
        settled: INSUFFICIENT_DATA,
        settled_reason: Some("Insufficient Data: 1 datapoint was unknown."),
    },
    // ---- the arm that maintains the state, from either baseline ----
    Row {
        case: "the ignore arm over a hole after an ALARM baseline",
        treat_missing: "ignore",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: ALARM,
        settled: ALARM,
        settled_reason: None,
    },
    Row {
        case: "the ignore arm over a hole after an OK baseline",
        treat_missing: "ignore",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 1,
        datapoints_to_alarm: 1,
        data: &[datum(BELOW)],
        driven: OK,
        settled: OK,
        settled_reason: None,
    },
    // ---- a wider look-back: the counts the sentences report are the alarm's own ----
    Row {
        // A look-back of two periods, both of which have to breach: the alarm is moved only once
        // the hole covers the WHOLE look-back, and the sentence reports both periods.
        case: "the breaching arm over a hole of two evaluated periods",
        treat_missing: "breaching",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 2,
        datapoints_to_alarm: 2,
        data: &[datum(BELOW), datum_a_period_older(BELOW)],
        driven: OK,
        settled: ALARM,
        settled_reason: Some(
            "Threshold Crossed: no datapoints were received for 2 periods and 2 missing \
             datapoints were treated as [Breaching].",
        ),
    },
    Row {
        case: "the missing arm over a hole of two evaluated periods",
        treat_missing: "missing",
        comparison: "GreaterThanThreshold",
        evaluation_periods: 2,
        datapoints_to_alarm: 1,
        data: &[datum(ABOVE)],
        driven: ALARM,
        settled: INSUFFICIENT_DATA,
        settled_reason: Some("Insufficient Data: 2 datapoints were unknown."),
    },
];

/// The `Arm` dimension that tells one row's series from another's.
fn series(case: &str) -> Value {
    json!([{ "Name": "Arm", "Value": case }])
}

/// The `PutMetricAlarm` request one row's alarm is configured by.
fn alarm_request(row: &Row, name: &str) -> Value {
    json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": series(row.case),
        "Statistic": "Maximum",
        "Period": PERIOD_SECS,
        "EvaluationPeriods": row.evaluation_periods,
        "DatapointsToAlarm": row.datapoints_to_alarm,
        "Threshold": THRESHOLD,
        "ComparisonOperator": row.comparison,
        "TreatMissingData": row.treat_missing,
        "ActionsEnabled": false,
    })
}

/// Publish one row's datapoints, each stamped [`AGE_SECS`] (and its own extra age) before the newest
/// window its alarm grades.
async fn publish(router: &MultiServiceRouter, row: &Row) {
    let base = graded_window_stamp(PERIOD_SECS) - AGE_SECS;
    let data: Vec<Value> = row
        .data
        .iter()
        .map(|datum| {
            json!({
                "MetricName": METRIC,
                "Dimensions": series(row.case),
                "Value": datum.value,
                "StorageResolution": STORAGE_RESOLUTION,
                "Timestamp": base - datum.extra_age_secs,
            })
        })
        .collect();
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// Look again at the alarm `name` until `DescribeAlarms` reports `wanted`, answering the alarm as it
/// was last read.
///
/// What this waits for is work the CLOCK owes — the first evaluation after the write, and then the
/// datapoint leaving the evaluation range at a period boundary — so it waits for the CONDITION
/// rather than for a span of the clock, and nothing is published meanwhile.
async fn awaited_state(router: &MultiServiceRouter, name: &str, wanted: &str) -> Value {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let reported = described_alarm(router, AlarmKind::Metric, name)
            .await
            .unwrap_or_else(|| panic!("DescribeAlarms reports no alarm {name}"));
        if reported.get("StateValue").and_then(Value::as_str) == Some(wanted)
            || Instant::now() >= giving_up_at
        {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The `StateUpdate` summaries recorded for `name`, in the order the reader answers them.
async fn state_update_summaries(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    alarm_history_items(router, AlarmKind::Metric, name, STATE_UPDATE)
        .await
        .iter()
        .filter_map(|item| {
            item.get("HistorySummary")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect()
}

#[tokio::test]
async fn the_four_missing_data_arms_diverge_over_one_hole_in_a_high_resolution_series() {
    // Every row watches a series of its own, so one emulator carries them all and the clock's work
    // for each advances while the others are read.
    let router = build_router();
    wait_for_period_room(PERIOD_SECS, ROOM_SECS).await;
    let mut names: Vec<String> = Vec::with_capacity(ROWS.len());
    for (index, row) in ROWS.iter().enumerate() {
        let name = format!("arm-{index}");
        publish(&router, row).await;
        ok(&router, "PutMetricAlarm", &alarm_request(row, &name)).await;
        names.push(name);
    }

    // While the datapoints are inside the range, each alarm reports what they decide.
    let mut baselines: Vec<Value> = Vec::with_capacity(ROWS.len());
    for (row, name) in ROWS.iter().zip(&names) {
        let reported = awaited_state(&router, name, row.driven).await;
        let state = reported.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(row.driven),
            "case {:?}: the published datapoints must drive the alarm to {}, got {state:?} in \
             {reported}",
            row.case,
            row.driven
        );
        let reason = reported
            .get("StateReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            reason.contains("out of the last"),
            "case {:?}: the baseline must be explained by the datapoints it graded, got {reason:?}",
            row.case
        );
        baselines.push(reported);
    }

    // Nothing is published after them: the period boundaries carry those datapoints out of the
    // evaluation range. Every row the hole MOVES is waited for first — the one whose look-back
    // spans two windows holds the oldest datapoint of the suite, so its move is what says the hole
    // is open for every row — and only then is each row read.
    for (row, name) in ROWS.iter().zip(&names) {
        if row.settled_reason.is_none() {
            continue;
        }
        let settled = awaited_state(&router, name, row.settled).await;
        let state = settled.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(row.settled),
            "case {:?}: over the hole the {:?} arm must move the alarm to {}, got {state:?} in \
             {settled}",
            row.case,
            row.treat_missing,
            row.settled
        );
    }

    // Each row then reports what its OWN arm makes of a range with no datapoint in it.
    for ((row, name), baseline) in ROWS.iter().zip(&names).zip(&baselines) {
        let case = row.case;
        let settled = described_alarm(&router, AlarmKind::Metric, name)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: DescribeAlarms reports no alarm {name}"));
        let state = settled.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(row.settled),
            "case {case:?}: over the hole the {:?} arm must leave the alarm in {}, got {state:?} \
             in {settled}",
            row.treat_missing,
            row.settled
        );

        let reason = settled
            .get("StateReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let baseline_reason = baseline
            .get("StateReason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let baseline_stamp = alarm_stamp(baseline, "StateUpdatedTimestamp");
        let settled_stamp = alarm_stamp(&settled, "StateUpdatedTimestamp");
        let summaries = state_update_summaries(&router, name).await;
        match row.settled_reason {
            // A row the hole MOVES: the sentence is the one its treatment words, the move is
            // recorded as one StateUpdate out of the state real data had driven it into, and the
            // alarm's own update instant moved with it.
            Some(expected) => {
                assert_eq!(
                    reason, expected,
                    "case {case:?}: expected the StateReason {expected:?}, got {reason:?}"
                );
                let departure = format!("Alarm updated from {} to {}", row.driven, row.settled);
                assert!(
                    summaries
                        .iter()
                        .any(|summary| summary.starts_with(&departure)),
                    "case {case:?}: expected a {STATE_UPDATE} item {departure:?}, got {summaries:?}"
                );
                assert_ne!(
                    settled_stamp, baseline_stamp,
                    "case {case:?}: a move must stamp the alarm's StateUpdatedTimestamp, got \
                     {settled:?}"
                );
            }
            // A row the hole moves NOWHERE: the alarm goes on reporting the explanation and the
            // instant of the evaluation that put it where it stands, and records no further move.
            None => {
                assert_eq!(
                    reason, baseline_reason,
                    "case {case:?}: an arm that decides nothing must leave the explanation its \
                     datapoints left, got {reason:?}"
                );
                assert_eq!(
                    settled_stamp, baseline_stamp,
                    "case {case:?}: an arm that decides nothing must leave \
                     StateUpdatedTimestamp where it was, got {settled:?}"
                );
                let left = format!("Alarm updated from {} to", row.driven);
                assert!(
                    !summaries
                        .iter()
                        .any(|summary| summary.starts_with(&left)),
                    "case {case:?}: expected no {STATE_UPDATE} item moving the alarm out of {}, \
                     got {summaries:?}",
                    row.driven
                );
            }
        }
    }
}
