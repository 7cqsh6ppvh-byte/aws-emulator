// SPDX-License-Identifier: CC0-1.0

//! WHICH configuration writes an alarm's history records, end to end over the wire.
//!
//! ONE rule, asserted over a table: a `ConfigurationUpdate` item is the record of a CHANGE to
//! the alarm's stored configuration, so an alarm's history gains one for the write that created
//! it and for every later write that stored a configuration different from the one it held — and
//! NOTHING for a write that re-states the configuration the alarm already carries, which
//! overwrites that configuration with itself ("the update completely overwrites the previous
//! configuration of the alarm", `smithy_query(query="doc",shape="PutMetricAlarmInput",member="AlarmName")`).
//! It is the same question the configuration-change event is published on, asked once for both.
//!
//! The rule matters because the history is the audit trail a client reads to see what changed
//! and when: an item for a write that changed nothing reports a change that never happened,
//! shifts every real item down a position for a consumer that reads "the latest change" or pages
//! by index, and spends one of the `MaxRecords` a page carries.
//!
//! The rows differ along what the rule generalises over: the kind of alarm written (each of the
//! three `AlarmType` values and its own writer), what the second write changed (nothing, a
//! number, an enumerated value, free text, an action list, and a member a write is documented to
//! ignore), and whether the write that follows it changes anything in turn.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    alarm_history_items, build_router, log_alarm_request, merged, metric_alarm_request, ok,
    AlarmKind,
};

/// The item type under test (`smithy_query(query="shape",shape="HistoryItemType")`).
const CONFIGURATION_UPDATE: &str = "ConfigurationUpdate";

/// One row: a kind of alarm, and the patch a second write applies to the configuration the
/// create stored.
struct Row {
    /// What this row is, named by every assertion it makes.
    case: &'static str,
    /// The kind of alarm the row writes, which decides the writer and the base configuration.
    kind: AlarmKind,
    /// What the second write changes about the stored configuration; an empty patch re-states it.
    patch: Value,
    /// Whether that write CHANGED the stored configuration, and so whether it records an item.
    records: bool,
}

/// The write that configures an alarm of `kind` named `name`, as the row's patch leaves it.
async fn write(router: &MultiServiceRouter, kind: AlarmKind, name: &str, patch: &Value) {
    let (operation, base) = match kind {
        AlarmKind::Metric => ("PutMetricAlarm", metric_alarm_request(name)),
        AlarmKind::Composite => (
            "PutCompositeAlarm",
            json!({
                "AlarmName": name,
                "AlarmRule": format!("ALARM(\"{name}-child\")"),
            }),
        ),
        AlarmKind::Log => ("PutLogAlarm", log_alarm_request(name)),
    };
    ok(router, operation, &merged(base, patch)).await;
}

/// How many `ConfigurationUpdate` items the alarm `name` of `kind` has recorded.
async fn recorded_items(router: &MultiServiceRouter, kind: AlarmKind, name: &str) -> usize {
    alarm_history_items(router, kind, name, CONFIGURATION_UPDATE)
        .await
        .len()
}

#[tokio::test]
async fn an_alarm_records_a_configuration_item_only_for_a_write_that_changed_it() {
    let rows = [
        Row {
            // The reported case: a write that re-states exactly the configuration the alarm
            // already carries.
            case: "a metric write that re-states the stored configuration",
            kind: AlarmKind::Metric,
            patch: json!({}),
            records: false,
        },
        Row {
            case: "a metric write that moves the threshold",
            kind: AlarmKind::Metric,
            patch: json!({"Threshold": 99.0}),
            records: true,
        },
        Row {
            case: "a metric write that turns the comparison around",
            kind: AlarmKind::Metric,
            patch: json!({"ComparisonOperator": "LessThanThreshold"}),
            records: true,
        },
        Row {
            case: "a metric write that adds a description",
            kind: AlarmKind::Metric,
            patch: json!({"AlarmDescription": "the orders API is slow"}),
            records: true,
        },
        Row {
            case: "a metric write that arms an action",
            kind: AlarmKind::Metric,
            patch: json!({"AlarmActions": ["arn:aws:sns:us-east-1:000000000000:pager"]}),
            records: true,
        },
        Row {
            // "If you are using this operation to update an existing alarm, any tags you
            // specify in this parameter are ignored."
            // (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="Tags")`) — a member
            // the write ignores cannot change the configuration, so it records nothing either.
            case: "a metric write that names tags an update ignores",
            kind: AlarmKind::Metric,
            patch: json!({"Tags": [{"Key": "team", "Value": "orders"}]}),
            records: false,
        },
        Row {
            case: "a composite write that re-states the stored configuration",
            kind: AlarmKind::Composite,
            patch: json!({}),
            records: false,
        },
        Row {
            case: "a composite write that adds a description",
            kind: AlarmKind::Composite,
            patch: json!({"AlarmDescription": "the estate is unhealthy"}),
            records: true,
        },
        Row {
            case: "a log write that re-states the stored configuration",
            kind: AlarmKind::Log,
            patch: json!({}),
            records: false,
        },
        Row {
            case: "a log write that moves the threshold",
            kind: AlarmKind::Log,
            patch: json!({"Threshold": 42.0}),
            records: true,
        },
    ];

    for row in &rows {
        let case = row.case;
        let router = build_router();
        let name = "audited-alarm";
        if row.kind == AlarmKind::Composite {
            // A composite alarm's rule references another alarm, so the child it names exists
            // before the rule is stored.
            ok(
                &router,
                "PutMetricAlarm",
                &metric_alarm_request(&format!("{name}-child")),
            )
            .await;
        }

        write(&router, row.kind, name, &json!({})).await;
        let after_create = recorded_items(&router, row.kind, name).await;
        assert_eq!(
            after_create, 1,
            "case {case:?}: the write that created the alarm records one item, got \
             {after_create}"
        );

        write(&router, row.kind, name, &row.patch).await;
        let after_second = recorded_items(&router, row.kind, name).await;
        let expected = 1 + usize::from(row.records);
        assert_eq!(
            after_second, expected,
            "case {case:?}: expected {expected} item(s) after the second write, got \
             {after_second}"
        );

        // Whatever that write did, repeating it stores the configuration the alarm now carries,
        // so it changes nothing and records nothing.
        write(&router, row.kind, name, &row.patch).await;
        let after_repeat = recorded_items(&router, row.kind, name).await;
        assert_eq!(
            after_repeat, after_second,
            "case {case:?}: repeating the write changes nothing, so it records nothing, got \
             {after_repeat}"
        );
    }
}

#[tokio::test]
async fn the_item_a_changing_write_records_names_the_members_it_changed() {
    // The item an update records is read for its DELTA, so the one item a sequence of writes
    // leaves behind for a changed member names that member and the value it replaced — and the
    // write that changed nothing in between leaves no item to read instead of it.
    let router = build_router();
    let name = "delta-alarm";
    ok(&router, "PutMetricAlarm", &metric_alarm_request(name)).await;
    // The configuration the create stored, re-stated: nothing changes.
    ok(&router, "PutMetricAlarm", &metric_alarm_request(name)).await;
    // …then one member really changes.
    let turned = merged(
        metric_alarm_request(name),
        &json!({"ComparisonOperator": "LessThanThreshold"}),
    );
    ok(&router, "PutMetricAlarm", &turned).await;
    // …and the new configuration is re-stated once more.
    ok(&router, "PutMetricAlarm", &turned).await;

    let items = alarm_history_items(&router, AlarmKind::Metric, name, CONFIGURATION_UPDATE).await;
    assert_eq!(
        items.len(),
        2,
        "two of the four writes changed the alarm, so two items are recorded, got {items:?}"
    );
    // The reader's default direction is newest first, so the update is the first item.
    let newest = items
        .first()
        .and_then(|item| item.get("HistoryData"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected an update item carrying a document, got {items:?}"));
    let document = serde_json::from_str::<Value>(newest)
        .unwrap_or_else(|error| panic!("HistoryData is not JSON: {error} in {newest}"));
    assert_eq!(
        document.pointer("/updatedAlarm/comparisonOperator"),
        Some(&Value::from("LessThanThreshold")),
        "the update names the configuration it stored, got {newest}"
    );
    assert_eq!(
        document.pointer("/originalUpdatedFields/comparisonOperator"),
        Some(&Value::from("GreaterThanThreshold")),
        "the update names the value the member it changed had, got {newest}"
    );
}
