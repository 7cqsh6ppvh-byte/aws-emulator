// SPDX-License-Identifier: CC0-1.0

//! The MEMBER NAMES, MEMBER ORDER and MEMBER SET of the JSON documents an alarm read embeds
//! inside a string member, end to end over the wire.
//!
//! `MetricAlarm$StateReasonData` is "An explanation for the alarm state, in JSON format." and
//! `AlarmHistoryItem$HistoryData` is "Data about the alarm, in JSON format."
//! (`smithy_query(query="shape",shape="MetricAlarm")`,
//! `smithy_query(query="shape",shape="AlarmHistoryItem")`), so neither document's layout is
//! fixed by the model: what a client parses out of it is the member names, the order they are
//! written in and which members are there at all. Three rules, each asserted over a table whose
//! rows differ along what the rule generalises over:
//!
//! 1. A decision record names the statistic the evaluation folded its windows by under ONE
//!    member, `statistic`, carrying the name the alarm was configured with whichever of the two
//!    statistic members it arrived on (`MetricAlarm$Statistic`,
//!    `MetricAlarm$ExtendedStatistic`), and under that member only. Its members are stated in
//!    the order the record is written in: the version, the query the evaluation made, the
//!    statistic, the width of a period, the window of values, the threshold, and last the
//!    datapoints the verdict rests on.
//! 2. The record a client reads is the SAME document on every read path that reports the alarm
//!    (the name-scoped read, the metric-scoped read, and the state-transition history item that
//!    embeds it), because it is stored on the alarm once by the evaluation that computed it.
//! 3. An alarm-history snapshot states one statistic member in the alarm-history
//!    serialisation's own spelling, and an update item's delta names only the members the write
//!    changed that the REPLACED alarm had a value under — never a placeholder for a member that
//!    was never set.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    build_router, graded_window_stamp, history_statistic_text, ok, HISTORY_STATISTIC_MEMBER,
    LOOK_INTERVAL, REASON_STATISTIC_MEMBER, WORK_WAIT,
};

/// The namespace every alarm of this suite watches.
const NAMESPACE: &str = "Custom/DocumentForm";

/// The metric every alarm of this suite watches. The alarms are told apart by the one dimension
/// below, so each has a series of its own and they share one emulator.
const METRIC: &str = "Latency";

/// The dimension an alarm's own series is named by.
const SERIES_DIMENSION: &str = "Series";

/// The `Period` every alarm of this suite is evaluated on, in seconds.
const PERIOD_SECS: i64 = 60;

/// The threshold every alarm of this suite compares its folded window against.
const THRESHOLD: f64 = 10.0;

/// One row's alarm: `statistic` configured on the request member `configured_on`, watching the
/// row's own series, with `evaluation_periods` periods of look-back and the missing-data arm
/// `treat_missing`.
fn alarm_request(
    name: &str,
    configured_on: &str,
    statistic: &str,
    evaluation_periods: i64,
    treat_missing: &str,
) -> Value {
    json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": METRIC,
        "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
        configured_on: statistic,
        "Period": PERIOD_SECS,
        "EvaluationPeriods": evaluation_periods,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanThreshold",
        "TreatMissingData": treat_missing,
        "ActionsEnabled": false,
    })
}

/// Publish `values` into the newest window the alarm `name` grades, as the series that alarm's
/// dimension names.
async fn publish(router: &MultiServiceRouter, name: &str, values: &[f64]) {
    if values.is_empty() {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let at = graded_window_stamp(PERIOD_SECS as f64);
    let data: Vec<Value> = values
        .iter()
        .map(|value| {
            json!({
                "MetricName": METRIC,
                "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
                "Value": value,
                "Timestamp": at,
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

/// The alarm `name` as `DescribeAlarms` reports it.
async fn described(router: &MultiServiceRouter, name: &str) -> Value {
    let body = ok(router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
    body.pointer("/MetricAlarms/0").cloned().unwrap_or(Value::Null)
}

/// Look again until the alarm `name` reports the state its evaluation owes and the record that
/// explains it, or until a generous deadline has passed — the wait is for the CONDITION, so it
/// does not depend on how fast the host runs.
async fn until_explained(router: &MultiServiceRouter, case: &str, name: &str, wanted: &str) -> String {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let alarm = described(router, name).await;
        let state = alarm.get("StateValue").and_then(Value::as_str);
        let record = alarm.get("StateReasonData").and_then(Value::as_str);
        if let (Some(state), Some(record)) = (state, record) {
            if state == wanted {
                return record.to_string();
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {name:?} to reach {wanted} with a decision record, got \
             {alarm}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The members a decision record states, in the order it writes them.
fn record_member_order() -> Vec<&'static str> {
    vec![
        "version",
        "queryDate",
        "startDate",
        "unit",
        REASON_STATISTIC_MEMBER,
        "period",
        "recentDatapoints",
        "threshold",
        "evaluatedDatapoints",
    ]
}

/// Assert that `raw` states exactly the members [`record_member_order`] names, in that order.
fn assert_member_order(case: &str, raw: &str) {
    let document = serde_json::from_str::<Value>(raw)
        .unwrap_or_else(|error| panic!("case {case:?}: the record is not JSON: {error} in {raw}"));
    let members = document
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: a record is a JSON object, got {raw}"));
    let order = record_member_order();
    for member in members.keys() {
        assert!(
            order.contains(&member.as_str()),
            "case {case:?}: a record states no {member:?} member, got {raw}"
        );
    }
    let present: Vec<String> = members.keys().cloned().collect();
    assert_written_in_order(case, &present, raw);
}

/// Assert that `text` writes the members `present` where [`record_member_order`] places them.
///
/// The order is asserted on the TEXT, which is what a client parses: the position each member
/// is written at has to rise with its place in the order. A member of a nested entry cannot be
/// mistaken for a top-level one, because every member the order names before
/// `evaluatedDatapoints` is written before the list the entries live in.
fn assert_written_in_order(case: &str, present: &[String], text: &str) {
    let order = record_member_order();
    let mut written: Vec<(usize, &str)> = Vec::new();
    for member in &order {
        if !present.iter().any(|name| name == *member) {
            continue;
        }
        let at = text
            .find(&format!("\"{member}\":"))
            .unwrap_or_else(|| panic!("case {case:?}: expected {member:?} in {text}"));
        written.push((at, member));
    }
    let expected: Vec<&str> = written.iter().map(|(_, member)| *member).collect();
    let mut by_position = written.clone();
    by_position.sort_by_key(|(at, _)| *at);
    let got: Vec<&str> = by_position.iter().map(|(_, member)| *member).collect();
    assert_eq!(
        got, expected,
        "case {case:?}: expected the record to state its members as {expected:?}, got {text}"
    );
}

/// One row of the decision-record table.
struct Record {
    /// What this row is, named by every assertion it makes.
    case: &'static str,
    /// The request member the row's statistic arrives on.
    configured_on: &'static str,
    /// The statistic the row's alarm folds its windows by.
    statistic: &'static str,
    /// The values the row publishes into the window its alarm grades.
    published: &'static [f64],
    /// How many periods of look-back the row's alarm grades.
    evaluation_periods: i64,
    /// The missing-data arm the row's alarm carries.
    treat_missing: &'static str,
    /// The state the row's alarm must reach.
    state: &'static str,
}

#[tokio::test]
async fn a_decision_record_names_the_statistic_the_alarm_configured_and_states_its_members_in_order()
{
    // The rows differ along which member carried the statistic, which statistic it names, what
    // the look-back HELD (a window of values, a window with nothing in it at all), how many
    // periods the verdict covers and which direction it went — the whole span of inputs the
    // naming and the order generalise over.
    let rows = [
        Record {
            case: "a basic statistic over a breaching window",
            configured_on: "Statistic",
            statistic: "Average",
            published: &[20.0, 40.0],
            evaluation_periods: 1,
            treat_missing: "missing",
            state: "ALARM",
        },
        Record {
            case: "a basic statistic over a window below the threshold",
            configured_on: "Statistic",
            statistic: "Minimum",
            published: &[1.0, 40.0],
            evaluation_periods: 1,
            treat_missing: "missing",
            state: "OK",
        },
        Record {
            case: "the sample count of a window",
            configured_on: "Statistic",
            statistic: "SampleCount",
            published: &[1.0, 2.0, 3.0],
            evaluation_periods: 1,
            treat_missing: "missing",
            state: "OK",
        },
        Record {
            case: "a percentile over a breaching window",
            configured_on: "ExtendedStatistic",
            statistic: "p90",
            published: &[20.0, 40.0],
            evaluation_periods: 1,
            treat_missing: "missing",
            state: "ALARM",
        },
        Record {
            case: "a percentile over a window below the threshold",
            configured_on: "ExtendedStatistic",
            statistic: "p50",
            published: &[1.0, 2.0],
            evaluation_periods: 1,
            treat_missing: "missing",
            state: "OK",
        },
        Record {
            // The reported case: a percentile alarm over several periods that received no
            // datapoint at all, whose state the missing-data arm decides.
            case: "a percentile over a look-back the series held nothing over",
            configured_on: "ExtendedStatistic",
            statistic: "p90",
            published: &[],
            evaluation_periods: 3,
            treat_missing: "breaching",
            state: "ALARM",
        },
        Record {
            case: "a basic statistic over a look-back the series held nothing over",
            configured_on: "Statistic",
            statistic: "Maximum",
            published: &[],
            evaluation_periods: 2,
            treat_missing: "breaching",
            state: "ALARM",
        },
    ];

    // Every row watches a series of its own, so the rows are configured on ONE emulator and the
    // evaluation each of them owes is waited out by polling for its own record.
    let router = build_router();
    let mut names: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let name = format!("record-{index}");
        ok(
            &router,
            "PutMetricAlarm",
            &alarm_request(
                &name,
                row.configured_on,
                row.statistic,
                row.evaluation_periods,
                row.treat_missing,
            ),
        )
        .await;
        publish(&router, &name, row.published).await;
        names.push(name);
    }

    for (row, name) in rows.iter().zip(&names) {
        let case = row.case;
        let raw = until_explained(&router, case, name, row.state).await;
        assert_member_order(case, &raw);

        let document = serde_json::from_str::<Value>(&raw)
            .unwrap_or_else(|error| panic!("case {case:?}: the record is not JSON: {error}"));
        assert_eq!(
            document.get(REASON_STATISTIC_MEMBER).and_then(Value::as_str),
            Some(row.statistic),
            "case {case:?}: expected the statistic under {REASON_STATISTIC_MEMBER}, got {raw}"
        );
        // The statistic is named ONCE, whichever member the alarm configured it on: a client
        // reads it from the same place for a basic statistic and for a percentile.
        assert!(
            document.get(HISTORY_STATISTIC_MEMBER).is_none(),
            "case {case:?}: the statistic is named under one member only, got {raw}"
        );
        assert_eq!(
            document.get("threshold").and_then(Value::as_f64),
            Some(THRESHOLD),
            "case {case:?}: expected the threshold the windows were compared against, got {raw}"
        );
        let recent = document
            .get("recentDatapoints")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected recentDatapoints, got {raw}"));
        assert_eq!(
            recent.is_empty(),
            row.published.is_empty(),
            "case {case:?}: the window of values the evaluation had is what it measured, got {raw}"
        );
    }
}

#[tokio::test]
async fn every_read_path_reports_the_one_decision_record_the_evaluation_stored() {
    let router = build_router();

    // Two alarms, one per statistic member, so the shared record is asserted for both spellings.
    for (case, configured_on, statistic) in [
        ("a percentile alarm", "ExtendedStatistic", "p90"),
        ("a basic-statistic alarm", "Statistic", "Average"),
    ] {
        let name = format!("shared-{statistic}");
        ok(
            &router,
            "PutMetricAlarm",
            &alarm_request(&name, configured_on, statistic, 3, "breaching"),
        )
        .await;
        let by_name = until_explained(&router, case, &name, "ALARM").await;
        assert_member_order(case, &by_name);

        // The metric-scoped read describes the alarm identically to the name-scoped one.
        let mut request = json!({
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": [{"Name": SERIES_DIMENSION, "Value": name}],
            "Period": PERIOD_SECS,
        });
        request[configured_on] = json!(statistic);
        let for_metric = ok(&router, "DescribeAlarmsForMetric", &request).await;
        assert_eq!(
            for_metric
                .pointer("/MetricAlarms/0/StateReasonData")
                .and_then(Value::as_str),
            Some(by_name.as_str()),
            "case {case:?}: the metric-scoped read reports the same record, got {for_metric}"
        );

        // The state-transition history item embeds that same record, as the JSON document it is.
        let history = ok(
            &router,
            "DescribeAlarmHistory",
            &json!({"AlarmName": name, "HistoryItemType": "StateUpdate"}),
        )
        .await;
        let raw = history
            .pointer("/AlarmHistoryItems/0/HistoryData")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a transition item, got {history}"));
        let item = serde_json::from_str::<Value>(raw)
            .unwrap_or_else(|error| panic!("case {case:?}: HistoryData is not JSON: {error}"));
        let embedded = item
            .pointer("/newState/stateReasonData")
            .cloned()
            .unwrap_or(Value::Null);
        let stored = serde_json::from_str::<Value>(&by_name)
            .unwrap_or_else(|error| panic!("case {case:?}: the record is not JSON: {error}"));
        assert_eq!(
            embedded, stored,
            "case {case:?}: the history item embeds the record the alarm reports, got {raw}"
        );
        // …and embeds it with the same member order, which is what a consumer parsing the
        // history item's text reads.
        let nested = raw
            .find("\"stateReasonData\":")
            .map(|at| &raw[at..])
            .unwrap_or_else(|| panic!("case {case:?}: expected the embedded record, got {raw}"));
        let present: Vec<String> = stored
            .as_object()
            .map(|members| members.keys().cloned().collect())
            .unwrap_or_default();
        assert_written_in_order(case, &present, nested);
    }
}

/// One row of the configuration-update table: what the second write changes, and the members the
/// item's delta must name.
struct Update {
    /// What this row is.
    case: &'static str,
    /// The members the second write adds to or replaces on the first request; a member named
    /// `null` is dropped from it.
    patch: Value,
    /// The document members whose original value the delta must state, beside the instant the
    /// configuration was updated at, which every write moves on.
    changed: &'static [&'static str],
    /// Whether that write CHANGED the stored configuration, and so whether it records an item
    /// at all (`alarm_configuration_history_gating`).
    records: bool,
}

#[tokio::test]
async fn an_update_item_names_one_statistic_member_and_only_the_values_it_replaced() {
    let router = build_router();

    // The rows differ along WHAT the write changes and along whether the replaced alarm had a
    // value under the members it touched: a value replaced by another, a member the alarm had
    // nothing under at all (which has no original value to state), a value the write REMOVES,
    // the statistic swapped for a percentile, and a configuration written again unchanged.
    let rows = [
        Update {
            case: "a changed comparison",
            patch: json!({"ComparisonOperator": "LessThanThreshold"}),
            changed: &["comparisonOperator"],
            records: true,
        },
        Update {
            case: "a changed threshold and period",
            patch: json!({"Threshold": 42.5, "Period": 300}),
            changed: &["threshold", "period"],
            records: true,
        },
        Update {
            case: "a description added, which the alarm had none of",
            patch: json!({"AlarmDescription": "watches the queue"}),
            changed: &[],
            records: true,
        },
        Update {
            case: "actions added, which the alarm had none of",
            patch: json!({"AlarmActions": ["arn:aws:sns:us-east-1:000000000000:page"]}),
            changed: &[],
            records: true,
        },
        Update {
            case: "the treatment of missing data removed",
            patch: json!({"TreatMissingData": null}),
            changed: &["treatMissingData"],
            records: true,
        },
        Update {
            case: "the statistic replaced by a percentile",
            patch: json!({"Statistic": null, "ExtendedStatistic": "p90"}),
            changed: &[HISTORY_STATISTIC_MEMBER],
            records: true,
        },
        Update {
            case: "the same configuration written again",
            patch: json!({}),
            changed: &[],
            records: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("delta-{index}");
        let first = alarm_request(&name, "Statistic", "Average", 1, "missing");
        ok(&router, "PutMetricAlarm", &first).await;
        let created = update_snapshot(&router, case, &name, 0, "createdAlarm").await;
        // The snapshot states ONE statistic member, in the alarm-history spelling.
        assert_eq!(
            created.get(HISTORY_STATISTIC_MEMBER).and_then(Value::as_str),
            Some(history_statistic_text("Statistic", "Average").as_str()),
            "case {case:?}: expected the statistic under {HISTORY_STATISTIC_MEMBER}, got {created}"
        );
        assert!(
            created.get("statistic").is_none(),
            "case {case:?}: a snapshot names the statistic under one member only, got {created}"
        );

        let mut second = first.clone();
        for (member, value) in row.patch.as_object().cloned().unwrap_or_default() {
            if value.is_null() {
                second.as_object_mut().expect("a request object").remove(&member);
            } else {
                second[member] = value;
            }
        }
        ok(&router, "PutMetricAlarm", &second).await;
        if !row.records {
            // A write that re-states the configuration the alarm already carries changes
            // nothing, so it records no item and leaves no delta: the creation stays the only
            // configuration item (`alarm_configuration_history_gating`).
            let items = ok(
                &router,
                "DescribeAlarmHistory",
                &json!({"AlarmName": name, "HistoryItemType": "ConfigurationUpdate"}),
            )
            .await;
            assert_eq!(
                items["AlarmHistoryItems"].as_array().map(Vec::len),
                Some(1),
                "case {case:?}: a write that changed nothing records nothing, got {items}"
            );
            continue;
        }
        let item = configuration_item(&router, case, &name, 1).await;
        let document = history_document(case, &item);
        let delta = document
            .get("originalUpdatedFields")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: expected a delta, got {document}"));

        let mut reported: Vec<&str> = delta.keys().map(String::as_str).collect();
        reported.sort_unstable();
        let mut expected: Vec<&str> = row.changed.to_vec();
        expected.push("alarmConfigurationUpdatedTimestamp");
        expected.sort_unstable();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the delta to name {expected:?}, got {document}"
        );
        for (member, original) in &delta {
            // Each entry states the value the REPLACED alarm had under that member, and a
            // placeholder is never one: a member the alarm had no value under is left out.
            assert!(
                !original.is_null(),
                "case {case:?}: {member} is reported with no original value, got {document}"
            );
            if member != "alarmConfigurationUpdatedTimestamp" {
                assert_eq!(
                    Some(original),
                    created.get(member),
                    "case {case:?}: {member} must carry the value the alarm had, got {document}"
                );
            }
        }
    }
}

/// The `index`th configuration-update item of `name`, oldest first.
async fn configuration_item(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    index: usize,
) -> Value {
    let body = ok(
        router,
        "DescribeAlarmHistory",
        &json!({
            "AlarmName": name,
            "HistoryItemType": "ConfigurationUpdate",
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    body.pointer(&format!("/AlarmHistoryItems/{index}"))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a configuration item {index}, {body}"))
}

/// One item's `HistoryData`, parsed.
fn history_document(case: &str, item: &Value) -> Value {
    let raw = item
        .get("HistoryData")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected HistoryData, got {item}"));
    serde_json::from_str(raw)
        .unwrap_or_else(|error| panic!("case {case:?}: HistoryData is not JSON: {error}"))
}

/// The alarm snapshot the `index`th configuration item of `name` records, under `member`.
async fn update_snapshot(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    index: usize,
    member: &str,
) -> Value {
    let item = configuration_item(router, case, name, index).await;
    history_document(case, &item)
        .get(member)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} on item {index}"))
}
