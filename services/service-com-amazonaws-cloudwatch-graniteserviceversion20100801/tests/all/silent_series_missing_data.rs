// SPDX-License-Identifier: CC0-1.0

//! What an alarm reports once the series it watches goes SILENT, end to end over the wire —
//! including an alarm whose configuration is a metric-math expression over a non-returning
//! `MetricStat`.
//!
//! ONE rule, asserted over a table: **an alarm is evaluated on the passage of its own evaluation
//! periods rather than on the arrival of data, so a period its query yields no datapoint for is
//! stood in for by the alarm's `TreatMissingData` — "Sets how this alarm is to handle missing data
//! points. If `TreatMissingData` is omitted, the default behavior of `missing` is used. … Valid
//! Values: breaching | notBreaching | ignore | missing"
//! (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`) — and that
//! substitution MOVES the state: `notBreaching` reaches `OK` and the default `missing` reaches
//! `INSUFFICIENT_DATA`, each with the explanation that treatment is worded in and each recording
//! its own `StateUpdate` item. An alarm whose `Metrics` array is an expression pair (a
//! non-returning `MetricStat` plus the `ReturnData` expression computed from it, "The result of
//! this expression is the value the alarm watches", `MetricDataQuery$ReturnData`) is evaluated
//! exactly like an alarm over one metric: the computed series is graded window by window and its
//! empty windows take the same substitution.**
//!
//! So a client learns from the alarm that its publisher stopped: the four treatments are
//! distinguishable, and an alarm that fired on real data does not latch that state once the series
//! it fired on is no longer inside the range it evaluates.
//!
//! The rows differ along what the rule generalises over: the treatment configured
//! (`notBreaching` and the `missing` default), and how the alarm names the series it grades (its
//! own `MetricName`/`Statistic`/`Period` members, and a `Metrics` query array whose returning
//! query is an expression over a high-resolution `MetricStat`). The second test drives the same
//! rule out of `ALARM`: the state is forced there with `SetAlarmState` — "Temporarily sets the
//! state of an alarm for testing purposes" — and the evaluation that takes the alarm back over
//! finds the series silent, so each arm leaves `ALARM` for the state its own treatment says.
//!
//! Every series here is published in the PAST, far enough back that no window of any evaluation
//! range holds it, so the silence is a property of the data rather than of how long the test
//! waits, and each wait below is a poll for the state rather than for a span of clock.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    alarm_history_items, build_router, described_alarm, now_secs, ok, AlarmKind,
};

/// The namespace every series of this suite is published under.
const NAMESPACE: &str = "MyApp/SilentSeries";

/// The metric every alarm of this suite watches.
const METRIC: &str = "Errors";

/// The high-resolution period the graded queries fold their series by: "Valid values are 10, 20,
/// 30, and any multiple of 60" (`PutMetricAlarmInput$Period`), the shortest of them.
const PERIOD_SECS: i64 = 10;

/// How far in the past the breaching observation is published: well beyond any evaluation range,
/// so every evaluation of these alarms grades periods the series has no datapoint in.
const PUBLISHED_SECS_AGO: f64 = 900.0;

/// The value published, which breaches the threshold below both directly and doubled.
const BREACHING_VALUE: f64 = 500.0;

/// The threshold every alarm of this suite compares against.
const THRESHOLD: f64 = 100.0;

/// How long a poll for an alarm's state keeps looking.
///
/// Generous: what it waits for is the evaluation that takes a forced state back, which stands
/// until the alarm's next scheduled evaluation, and the poll ends as soon as the state has moved.
const STATE_DEADLINE: Duration = Duration::from_secs(110);

/// How often the poll looks.
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// The treatments this suite tables, beside the state a silent series must leave the alarm in.
const TREATMENTS: [(&str, &str); 2] = [
    ("notBreaching", "OK"),
    // "If TreatMissingData is omitted, the default behavior of missing is used" — the arm that
    // reports that the series stopped arriving.
    ("missing", "INSUFFICIENT_DATA"),
];

/// Publish ONE breaching high-resolution observation into the series `case` names, in the past.
async fn publish(router: &MultiServiceRouter, case: &str) {
    ok(
        router,
        "PutMetricData",
        &json!({
            "Namespace": NAMESPACE,
            "MetricData": [{
                "MetricName": METRIC,
                "Dimensions": [{"Name": "Case", "Value": case}],
                "Value": BREACHING_VALUE,
                // A sub-minute period resolves the detail only a high-resolution series stores
                // ("Setting this to 1 specifies this metric as a high-resolution metric",
                // `MetricDatum$StorageResolution`).
                "StorageResolution": 1,
                "Timestamp": now_secs() - PUBLISHED_SECS_AGO,
            }],
        }),
    )
    .await;
}

/// The `Metrics` array of the metric-math arm: a non-returning `MetricStat` and the expression
/// computed from it, which is the value the alarm watches.
fn expression_pair(case: &str) -> Value {
    json!([
        {
            "Id": "m1",
            "ReturnData": false,
            "MetricStat": {
                "Metric": {
                    "Namespace": NAMESPACE,
                    "MetricName": METRIC,
                    "Dimensions": [{"Name": "Case", "Value": case}],
                },
                "Period": PERIOD_SECS,
                "Stat": "Maximum",
            },
        },
        {
            "Id": "e1",
            "Expression": "m1 * 2",
            "Label": "weighted errors",
            "ReturnData": true,
        },
    ])
}

/// Write one alarm over the series `case` names, graded either through the alarm's own members or
/// through the expression pair above.
async fn put_alarm(router: &MultiServiceRouter, name: &str, case: &str, computed: bool, treat: &str) {
    let mut request = json!({
        "AlarmName": name,
        "EvaluationPeriods": 1,
        "DatapointsToAlarm": 1,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanThreshold",
        "TreatMissingData": treat,
        "ActionsEnabled": false,
    });
    let members = request.as_object_mut().expect("an object request");
    if computed {
        members.insert("Metrics".to_string(), expression_pair(case));
    } else {
        members.insert("Namespace".to_string(), json!(NAMESPACE));
        members.insert("MetricName".to_string(), json!(METRIC));
        members.insert(
            "Dimensions".to_string(),
            json!([{"Name": "Case", "Value": case}]),
        );
        members.insert("Statistic".to_string(), json!("Maximum"));
        members.insert("Period".to_string(), json!(PERIOD_SECS));
    }
    ok(router, "PutMetricAlarm", &request).await;
}

/// The `StateValue` `DescribeAlarms` reports for `name`.
async fn state_of(router: &MultiServiceRouter, name: &str) -> String {
    described_alarm(router, AlarmKind::Metric, name)
        .await
        .and_then(|alarm| {
            alarm
                .get("StateValue")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| panic!("DescribeAlarms reports no state for {name}"))
}

/// Poll `DescribeAlarms` until the alarm `name` reports `wanted`, answering the last state seen.
///
/// A wait for the CONDITION: it ends as soon as the evaluation has moved the alarm, and the
/// deadline only bounds the failure.
async fn until_state(router: &MultiServiceRouter, name: &str, wanted: &str) -> String {
    let deadline = Instant::now() + STATE_DEADLINE;
    let mut last = state_of(router, name).await;
    while last != wanted && Instant::now() < deadline {
        tokio::time::sleep(LOOK_INTERVAL).await;
        last = state_of(router, name).await;
    }
    last
}

/// The `(from, to)` state pairs the `StateUpdate` history items of `name` record, oldest first.
async fn state_updates(router: &MultiServiceRouter, name: &str) -> Vec<(String, String)> {
    let items = alarm_history_items(router, AlarmKind::Metric, name, "StateUpdate").await;
    let mut updates: Vec<(f64, (String, String))> = items
        .iter()
        .map(|item| {
            let document: Value = item
                .get("HistoryData")
                .and_then(Value::as_str)
                .and_then(|text| ::serde_json::from_str(text).ok())
                .unwrap_or(Value::Null);
            let state = |member: &str| {
                document
                    .get(member)
                    .and_then(|state| state.get("stateValue"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (
                item.get("Timestamp").and_then(Value::as_f64).unwrap_or(0.0),
                (state("oldState"), state("newState")),
            )
        })
        .collect();
    updates.sort_by(|left, right| left.0.total_cmp(&right.0));
    updates.into_iter().map(|(_at, pair)| pair).collect()
}

#[tokio::test]
async fn a_silent_series_is_substituted_per_treat_missing_data() {
    let router = build_router();

    for (treat, expected) in TREATMENTS {
        for computed in [false, true] {
            let kind = if computed { "computed" } else { "metric" };
            let case = format!("{kind}-{treat}");
            let name = format!("silent-{case}");
            publish(&router, &case).await;
            put_alarm(&router, &name, &case, computed, treat).await;

            let got = until_state(&router, &name, expected).await;
            assert_eq!(
                got, expected,
                "case {case:?}: a period the series holds no datapoint for is stood in for by \
                 TreatMissingData {treat:?}, so the alarm must report {expected}, got {got}"
            );

            if computed {
                // The control the recorded case asserts first: the array reads back as the pair
                // it was written as, with the period on the query that names the metric.
                let alarm = described_alarm(&router, AlarmKind::Metric, &name)
                    .await
                    .unwrap_or_else(|| panic!("case {case:?}: no alarm {name}"));
                let queries = alarm
                    .get("Metrics")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let ids: Vec<&str> = queries
                    .iter()
                    .filter_map(|query| query.get("Id").and_then(Value::as_str))
                    .collect();
                assert_eq!(
                    ids,
                    vec!["m1", "e1"],
                    "case {case:?}: expected the array to read back as the pair it was written \
                     as, got {alarm}"
                );
                assert_eq!(
                    queries[0]
                        .get("MetricStat")
                        .and_then(|stat| stat.get("Period"))
                        .and_then(Value::as_i64),
                    Some(PERIOD_SECS),
                    "case {case:?}: expected the metric query to keep its own Period, got {alarm}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_alarm_whose_series_is_silent_leaves_alarm() {
    // The same rule out of ALARM: the state is forced there, and the evaluation that takes the
    // alarm back over grades windows the series holds nothing in — so each arm ends in the state
    // its own treatment says, and the move is recorded as a StateUpdate out of ALARM.
    let router = build_router();

    // Every arm is written and forced BEFORE any of them is polled, so the three waits overlap.
    let mut arms: Vec<(String, String, &str, &str)> = Vec::new();
    for (treat, expected) in TREATMENTS {
        for computed in [false, true] {
            let kind = if computed { "computed" } else { "metric" };
            let case = format!("latched-{kind}-{treat}");
            let name = format!("silent-{case}");
            publish(&router, &case).await;
            put_alarm(&router, &name, &case, computed, treat).await;
            ok(
                &router,
                "SetAlarmState",
                &json!({
                    "AlarmName": name,
                    "StateValue": "ALARM",
                    "StateReason": "forced for this case",
                }),
            )
            .await;
            assert_eq!(
                state_of(&router, &name).await,
                "ALARM",
                "case {case:?}: a forced state stands for the caller's own read"
            );
            arms.push((case, name, treat, expected));
        }
    }

    for (case, name, treat, expected) in arms {
        let got = until_state(&router, &name, expected).await;
        assert_eq!(
            got, expected,
            "case {case:?}: once the series is silent the alarm must leave ALARM for the state \
             TreatMissingData {treat:?} says, got {got}"
        );
        let updates = state_updates(&router, &name).await;
        let last = updates.last().cloned().unwrap_or_default();
        assert_eq!(
            last,
            ("ALARM".to_string(), expected.to_string()),
            "case {case:?}: expected the last StateUpdate to record the move out of ALARM, got \
             {updates:?}"
        );
        if expected == "OK" {
            // The recorded requirement: the notBreaching arm goes straight from ALARM to OK, with
            // no INSUFFICIENT_DATA item in between — the treatment substitutes a datapoint, so no
            // evaluation of it is short of data.
            let after_alarm = updates
                .iter()
                .skip_while(|(_from, to)| to != "ALARM")
                .any(|(_from, to)| to == "INSUFFICIENT_DATA");
            assert!(
                !after_alarm,
                "case {case:?}: expected no INSUFFICIENT_DATA item after the ALARM, got \
                 {updates:?}"
            );
        }
    }
}
