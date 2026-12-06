// SPDX-License-Identifier: CC0-1.0

//! Every member the Amazon CloudWatch alarm puts take, declared by a template and read back
//! through CloudWatch's own wire.
//!
//! RULE under test: **an `AWS::CloudWatch::Alarm` / `AWS::CloudWatch::CompositeAlarm` property
//! set IS the member set of the call that creates the alarm (`PutMetricAlarm`,
//! `PutCompositeAlarm`), so EVERY member those calls take is a property a declaration may state
//! and the resource handler applies** — the stack reaches `CREATE_COMPLETE` and the alarm
//! CloudWatch holds under the name the stack published carries that member, as the TYPE the call
//! models it (a template's scalar being text wherever its author quoted it).
//!
//! What that buys: the alarm exists at all. A member the handler does not apply fails the
//! resource — the whole stack is rolled back and the alarm a client then reads by the name the
//! template named is not there, which is exactly what a conforming declaration of a metric-math
//! alarm with an `ActionConfiguration` ran into.
//!
//! The rows differ along what the rule generalises over: which call the member belongs to
//! (`PutMetricAlarm`, `PutCompositeAlarm`), the member's shape (a nested structure, a union, a
//! number), the FORM the template states its scalars in (JSON-typed, quoted text), and whether
//! the alarm watches a metric math query array, one metric, a PromQL query or other alarms.
//!
//! Member source: `smithy_query(query="operation",operation="PutMetricAlarm")` and
//! `smithy_query(query="operation",operation="PutCompositeAlarm")`, with the nested shapes under
//! them (`smithy_query(query="shape",shape="ActionConfiguration,AlarmTagsPropagation,\
//! WarmUpConfiguration,EvaluationWindow,EvaluationCriteria")`). Every value is read back through
//! Amazon CLOUDWATCH's own wire, not out of CloudFormation's record of the declaration.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_and_ecs_service_resources::cloudwatch;
use crate::harness::{
    call, create_stack, member, router, settled_stack_status, stack_event_reasons, xml_blocks,
    xml_text, REGION,
};

/// The two resource types a row declares.
const METRIC_ALARM_TYPE: &str = "AWS::CloudWatch::Alarm";
const COMPOSITE_ALARM_TYPE: &str = "AWS::CloudWatch::CompositeAlarm";

/// The logical id of the alarm under test, and of the child a composite row rolls up.
const ALARM_ID: &str = "Alarm";
const CHILD_ID: &str = "Child";

/// One row: the alarm a template declares, and what Amazon CloudWatch must then report for the
/// members under test.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The resource type the row declares.
    resource_type: &'static str,
    /// The alarm type `DescribeAlarms` is asked for, and the output list it answers in.
    alarm_type: &'static str,
    reported_in: &'static str,
    /// The declared properties, as the template states them.
    properties: Value,
    /// What CloudWatch must report, as `(member, value)` pairs — each value of the modelled
    /// TYPE rather than of the spelling the template used.
    reported: Vec<(&'static str, Value)>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a metric math alarm whose action configuration asks for its tags",
            stack: "alarm-members-metric-math",
            resource_type: METRIC_ALARM_TYPE,
            alarm_type: "MetricAlarm",
            reported_in: "MetricAlarms",
            properties: json!({
                "AlarmName": {"Fn::Sub": "${AWS::StackName}-latency"},
                "ComparisonOperator": "GreaterThanThreshold",
                "EvaluationPeriods": 1,
                "Threshold": 90,
                "Metrics": [{
                    "Id": "m1",
                    "ReturnData": true,
                    "MetricStat": {
                        "Metric": {"Namespace": "Flint/Frames", "MetricName": "Latency"},
                        "Period": 300,
                        "Stat": "Average",
                    },
                }],
                "ActionConfiguration": {"AlarmTagsPropagation": {"Enabled": true}},
            }),
            reported: vec![(
                "ActionConfiguration",
                json!({"AlarmTagsPropagation": {"Enabled": true}}),
            )],
        },
        Row {
            case: "a single-metric alarm whose warm-up, window and tag propagation are quoted",
            stack: "alarm-members-quoted-structures",
            resource_type: METRIC_ALARM_TYPE,
            alarm_type: "MetricAlarm",
            reported_in: "MetricAlarms",
            properties: json!({
                "Namespace": "AWS/Lambda",
                "MetricName": "Errors",
                "Statistic": "Sum",
                "Period": "300",
                "EvaluationPeriods": "1",
                "Threshold": "1",
                "ComparisonOperator": "GreaterThanOrEqualToThreshold",
                "EvaluationWindow": {"WallClockWindow": {"Timezone": "America/New_York"}},
                "WarmUpConfiguration": {
                    "WarmUpPeriodDurationInMinutes": "5",
                    "OnlyStartEvaluatingAfterWarmUpPeriodEnds": "true",
                },
                "ActionConfiguration": {
                    "AlarmTagsPropagation": {"Enabled": "true", "IncludedTagKeys": ["team"]},
                },
                "Tags": [{"Key": "team", "Value": "frames"}],
            }),
            reported: vec![
                (
                    "EvaluationWindow",
                    json!({"WallClockWindow": {"Timezone": "America/New_York"}}),
                ),
                (
                    "WarmUpConfiguration",
                    json!({
                        "WarmUpPeriodDurationInMinutes": 5,
                        "OnlyStartEvaluatingAfterWarmUpPeriodEnds": true,
                    }),
                ),
                (
                    "ActionConfiguration",
                    json!({
                        "AlarmTagsPropagation": {"Enabled": true, "IncludedTagKeys": ["team"]},
                    }),
                ),
            ],
        },
        Row {
            case: "an alarm over a PromQL query, whose interval and criteria periods are quoted",
            stack: "alarm-members-promql",
            resource_type: METRIC_ALARM_TYPE,
            alarm_type: "MetricAlarm",
            reported_in: "MetricAlarms",
            properties: json!({
                "AlarmName": "alarm-members-promql-contributors",
                "EvaluationCriteria": {"PromQLCriteria": {
                    "Query": "avg_over_time(latency[5m])",
                    "PendingPeriod": "60",
                    "RecoveryPeriod": "120",
                }},
                "EvaluationInterval": "60",
            }),
            reported: vec![
                ("EvaluationInterval", json!(60)),
                (
                    "EvaluationCriteria",
                    json!({"PromQLCriteria": {
                        "Query": "avg_over_time(latency[5m])",
                        "PendingPeriod": 60,
                        "RecoveryPeriod": 120,
                    }}),
                ),
            ],
        },
        Row {
            case: "a composite alarm whose action configuration excludes a tag key",
            stack: "alarm-members-composite",
            resource_type: COMPOSITE_ALARM_TYPE,
            alarm_type: "CompositeAlarm",
            reported_in: "CompositeAlarms",
            properties: json!({
                "AlarmRule": {"Fn::Sub": format!("ALARM(${{{CHILD_ID}}})")},
                "AlarmDescription": "the roll-up over the stack's own alarm",
                "ActionsEnabled": "true",
                "ActionConfiguration": {
                    "AlarmTagsPropagation": {"Enabled": "true", "ExcludedTagKeys": ["noisy"]},
                },
            }),
            reported: vec![(
                "ActionConfiguration",
                json!({
                    "AlarmTagsPropagation": {"Enabled": true, "ExcludedTagKeys": ["noisy"]},
                }),
            )],
        },
    ]
}

/// The template one row deploys: the alarm, the child a composite row rolls up, and the output
/// the stack publishes the alarm's name in ("Ref returns the alarm name").
fn template(row: &Row) -> String {
    let mut resources = json!({
        ALARM_ID: {"Type": row.resource_type, "Properties": row.properties},
    });
    if row.resource_type == COMPOSITE_ALARM_TYPE {
        resources[CHILD_ID] = json!({
            "Type": METRIC_ALARM_TYPE,
            "Properties": {
                "Namespace": "Flint/Frames",
                "MetricName": "Dropped",
                "Statistic": "Sum",
                "Period": 60,
                "EvaluationPeriods": 1,
                "Threshold": 1,
                "ComparisonOperator": "GreaterThanThreshold",
            },
        });
    }
    json!({
        "Resources": resources,
        "Outputs": {"AlarmName": {"Value": {"Ref": ALARM_ID}}},
    })
    .to_string()
}

/// The `OutputValue` the stack reports for `key`, read INSIDE the `Outputs` block so a member of
/// another list in the envelope cannot be swept up with it.
fn output(xml: &str, key: &str) -> Option<String> {
    let block = xml_blocks(xml, "Outputs").into_iter().next()?;
    xml_blocks(&block, "member")
        .into_iter()
        .find(|entry| xml_text(entry, "OutputKey").as_deref() == Some(key))
        .and_then(|entry| xml_text(&entry, "OutputValue"))
}

/// The alarm Amazon CloudWatch holds under `name`, asked for exactly as a client reading a
/// stack's alarm output asks: by name, for the alarm type the row declared.
///
/// "If you omit this parameter, only metric alarms are returned, even if composite alarms or log
/// alarms exist in the account." (`DescribeAlarmsInput$AlarmTypes`) — so the read names the kind
/// it is about.
async fn held_alarm(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    alarm_type: &str,
    reported_in: &str,
) -> Value {
    let (status, document) = cloudwatch(
        router,
        "DescribeAlarms",
        &json!({"AlarmNames": [name], "AlarmTypes": [alarm_type]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeAlarms, got {status} with {document}"
    );
    let held: Vec<Value> = document
        .get(reported_in)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected CloudWatch to hold exactly the alarm {name:?} the stack \
         reports created, got {held:?}"
    );
    held.into_iter().next().unwrap_or(Value::Null)
}

#[tokio::test]
async fn every_member_the_alarm_puts_take_reaches_cloudwatch() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let (status, created) = create_stack(&router, row.stack, &template(&row), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {created}"
        );
        let reached = settled_stack_status(case, &router, REGION, row.stack).await;
        let reasons = stack_event_reasons(&router, REGION, row.stack).await;
        assert_eq!(
            reached, "CREATE_COMPLETE",
            "case {case:?}: expected the create to complete, got {reached} with {reasons:?}"
        );

        let (status, described) =
            call(&router, "DescribeStacks", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
        );
        let name = output(&described, "AlarmName").unwrap_or_default();
        assert!(
            !name.is_empty(),
            "case {case:?}: expected the stack to publish the alarm's name, got {described}"
        );

        let held = held_alarm(&router, case, &name, row.alarm_type, row.reported_in).await;
        for (reported, expected) in &row.reported {
            let value = held.get(*reported).cloned();
            assert_eq!(
                value.as_ref(),
                Some(expected),
                "case {case:?}: expected CloudWatch to report {reported} as {expected}, got \
                 {value:?} in {held}"
            );
        }
    }
}
