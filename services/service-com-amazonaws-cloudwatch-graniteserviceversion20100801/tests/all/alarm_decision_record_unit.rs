// SPDX-License-Identifier: CC0-1.0

//! The UNIT an evaluated metric alarm's decision record states, end to end over the wire.
//!
//! ONE rule, asserted over a table: the machine-readable explanation of a state an evaluation
//! computed ("An explanation for the alarm state, in JSON format.",
//! `smithy_query(query="shape",shape="MetricAlarm")`) states the unit the alarm SELECTED its
//! datapoints by under a `unit` member of its own — the alarm's `MetricAlarm$Unit` where it
//! names one ("The unit of the metric associated with the alarm.") and the NULL that member is
//! for an alarm that names none and so grades the series whatever unit its datapoints carry.
//! The member is part of the record whichever way the alarm is configured, so a consumer that
//! reconstructs how a state was decided reads the selection from the same place for every alarm
//! instead of having to tell an absent member from a record that reports no selection at all.
//!
//! The rows differ along what the rule generalises over: which `StandardUnit` the alarm selects
//! by (a time unit, a rate unit written with a solidus, the value the enumeration gives a
//! measurement that HAS no unit, and no unit at all), which member carried the statistic, what
//! the look-back held (a measured window, a window the series held nothing over) and which
//! direction the verdict went. The recorded case the issue was filed about — a percentile alarm
//! over a look-back that held nothing, whose record named no unit — is one row.
//!
//! The record is written once by the evaluation and read back through every path that reports
//! it, so each row asserts the member on the name-scoped read, on the metric-scoped read and on
//! the state-transition history item that embeds the document.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    build_router, graded_window_stamp, ok, LOOK_INTERVAL, REASON_STATISTIC_MEMBER, WORK_WAIT,
};

/// The namespace every alarm of this suite watches.
const NAMESPACE: &str = "Custom/RecordUnit";

/// The metric every alarm of this suite watches. The alarms are told apart by the one dimension
/// below, so each has a series of its own and they share one emulator.
const METRIC: &str = "Latency";

/// The dimension an alarm's own series is named by.
const SERIES_DIMENSION: &str = "Series";

/// The `Period` every alarm of this suite is evaluated on, in seconds.
const PERIOD_SECS: i64 = 60;

/// The threshold every alarm of this suite compares its folded window against.
const THRESHOLD: f64 = 10.0;

/// The value a row publishes when it publishes one: above [`THRESHOLD`], so a row that measures
/// its window reaches `ALARM` from the datapoint it really published.
const BREACHING_VALUE: f64 = 20.0;

/// One row of the table.
struct Row {
    /// What this row is, named by every assertion it makes.
    case: &'static str,
    /// The `Unit` the row's alarm selects its datapoints by, or `None` for an alarm that names
    /// none.
    unit: Option<&'static str>,
    /// The request member the row's statistic arrives on.
    configured_on: &'static str,
    /// The statistic the row's alarm folds its windows by.
    statistic: &'static str,
    /// How many periods of look-back the verdict covers.
    evaluation_periods: i64,
    /// The missing-data arm the row's alarm carries.
    treat_missing: &'static str,
    /// Whether the row publishes a datapoint into the window its alarm grades.
    publishes: bool,
}

/// The row's alarm request.
fn alarm_request(name: &str, row: &Row) -> Value {
    let mut request = json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
        row.configured_on: row.statistic,
        "Period": PERIOD_SECS,
        "EvaluationPeriods": row.evaluation_periods,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanThreshold",
        "TreatMissingData": row.treat_missing,
        "ActionsEnabled": false,
    });
    if let Some(unit) = row.unit {
        request["Unit"] = json!(unit);
    }
    request
}

/// Publish the row's datapoint into the newest window its alarm grades, under the unit that
/// alarm selects by — a datapoint published under another unit is not one the alarm grades
/// ("If you specify a unit, the operation returns only data that was collected with that unit
/// specified").
async fn publish(router: &MultiServiceRouter, name: &str, row: &Row) {
    if !row.publishes {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let at = graded_window_stamp(PERIOD_SECS as f64);
    let mut datum = json!({
        "MetricName": METRIC,
        "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
        "Value": BREACHING_VALUE,
        "Timestamp": at,
    });
    if let Some(unit) = row.unit {
        datum["Unit"] = json!(unit);
    }
    ok(
        router,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": [datum]}),
    )
    .await;
}

/// The alarm `name` as `DescribeAlarms` reports it.
async fn described(router: &MultiServiceRouter, name: &str) -> Value {
    let body = ok(router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
    body.pointer("/MetricAlarms/0")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Look again until the alarm `name` reports the decision record its evaluation owes, or until a
/// generous deadline passes — the wait is for the CONDITION, so it does not depend on how fast
/// the host runs.
async fn until_explained(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let alarm = described(router, name).await;
        if let Some(record) = alarm.get("StateReasonData").and_then(Value::as_str) {
            if alarm.get("StateValue").and_then(Value::as_str) == Some("ALARM") {
                return record.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {name:?} to reach ALARM with a decision record, got {alarm}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The `unit` the record `raw` states, as the JSON value it is.
fn stated_unit(case: &str, raw: &str) -> Value {
    let document = serde_json::from_str::<Value>(raw)
        .unwrap_or_else(|error| panic!("case {case:?}: the record is not JSON: {error} in {raw}"));
    let members = document
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: a record is a JSON object, got {raw}"));
    members
        .get("unit")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: a record states a unit member, got {raw}"))
}

/// Assert that `raw` writes the unit between the span the evaluation read and the statistic it
/// folded that span by, which is where a record of this service states it.
fn assert_unit_position(case: &str, raw: &str) {
    let at = |member: &str| {
        raw.find(&format!("\"{member}\":"))
            .unwrap_or_else(|| panic!("case {case:?}: expected {member:?} in {raw}"))
    };
    let unit = at("unit");
    let start_date = at("startDate");
    let statistic = at(REASON_STATISTIC_MEMBER);
    assert!(
        start_date < unit && unit < statistic,
        "case {case:?}: expected the unit between startDate and {REASON_STATISTIC_MEMBER}, got \
         {raw}"
    );
}

#[tokio::test]
async fn a_decision_record_states_the_unit_the_alarm_selected_its_datapoints_by() {
    // The units are values the `StandardUnit` enumeration declares
    // (`smithy_query(query="shape",shape="StandardUnit")`): a time unit, a rate unit whose name
    // carries a solidus, and `None` — the value that enumeration gives a measurement that has no
    // unit — beside alarms that name no unit at all.
    let rows = [
        Row {
            case: "an alarm selecting by a time unit over a measured window",
            unit: Some("Milliseconds"),
            configured_on: "Statistic",
            statistic: "Average",
            evaluation_periods: 1,
            treat_missing: "missing",
            publishes: true,
        },
        Row {
            case: "an alarm selecting by a rate unit over a measured window",
            unit: Some("Bytes/Second"),
            configured_on: "Statistic",
            statistic: "Maximum",
            evaluation_periods: 1,
            treat_missing: "missing",
            publishes: true,
        },
        Row {
            case: "an alarm selecting by the unit a measurement with no unit carries",
            unit: Some("None"),
            configured_on: "Statistic",
            statistic: "Sum",
            evaluation_periods: 1,
            treat_missing: "missing",
            publishes: true,
        },
        Row {
            case: "a percentile alarm selecting by a unit over a measured window",
            unit: Some("Percent"),
            configured_on: "ExtendedStatistic",
            statistic: "p90",
            evaluation_periods: 1,
            treat_missing: "missing",
            publishes: true,
        },
        Row {
            case: "an alarm naming no unit over a measured window",
            unit: None,
            configured_on: "Statistic",
            statistic: "Average",
            evaluation_periods: 1,
            treat_missing: "missing",
            publishes: true,
        },
        Row {
            // The reported case: a percentile alarm over several periods the series held nothing
            // over, whose state the missing-data arm decides and which names no unit.
            case: "an alarm naming no unit over a look-back the series held nothing over",
            unit: None,
            configured_on: "ExtendedStatistic",
            statistic: "p90",
            evaluation_periods: 3,
            treat_missing: "breaching",
            publishes: false,
        },
        Row {
            case: "an alarm selecting by a unit over a look-back the series held nothing over",
            unit: Some("Count"),
            configured_on: "Statistic",
            statistic: "Minimum",
            evaluation_periods: 2,
            treat_missing: "breaching",
            publishes: false,
        },
    ];

    // Every row watches a series of its own, so all of them are configured on ONE emulator and
    // each row's evaluation is waited out by polling for its own record.
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = format!("record-unit-{index}");
        ok(&router, "PutMetricAlarm", &alarm_request(&name, row)).await;
        publish(&router, &name, row).await;
        names.push(name);
    }

    for (row, name) in rows.iter().zip(&names) {
        let case = row.case;
        let expected = row.unit.map_or(Value::Null, Value::from);
        let raw = until_explained(&router, case, name).await;
        let stated = stated_unit(case, &raw);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the record to state the unit {expected:?}, got {raw}"
        );
        assert_unit_position(case, &raw);

        // The metric-scoped read reports the record the evaluation stored, so it carries the
        // same member.
        let mut request = json!({
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
            "Period": PERIOD_SECS,
        });
        request[row.configured_on] = json!(row.statistic);
        if let Some(unit) = row.unit {
            request["Unit"] = json!(unit);
        }
        let for_metric = ok(&router, "DescribeAlarmsForMetric", &request).await;
        let by_metric = for_metric
            .pointer("/MetricAlarms/0/StateReasonData")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the metric-scoped read to report the record, got {for_metric}")
            });
        assert_eq!(
            stated_unit(case, by_metric),
            expected,
            "case {case:?}: the metric-scoped read states the same unit, got {by_metric}"
        );

        // …and so does the state-transition history item that embeds the document.
        let history = ok(
            &router,
            "DescribeAlarmHistory",
            &json!({"AlarmName": name, "HistoryItemType": "StateUpdate"}),
        )
        .await;
        let item = history
            .pointer("/AlarmHistoryItems/0/HistoryData")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a transition item, got {history}"));
        let document = serde_json::from_str::<Value>(item)
            .unwrap_or_else(|error| panic!("case {case:?}: HistoryData is not JSON: {error}"));
        let embedded = document
            .pointer("/newState/stateReasonData/unit")
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the embedded record to state a unit, got {item}")
            });
        assert_eq!(
            embedded, expected,
            "case {case:?}: the history item embeds a record stating the same unit, got {item}"
        );
    }
}
