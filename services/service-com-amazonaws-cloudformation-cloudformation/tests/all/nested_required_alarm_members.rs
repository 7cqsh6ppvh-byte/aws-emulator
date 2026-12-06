// SPDX-License-Identifier: CC0-1.0

//! The pre-deployment validation an `AWS::CloudWatch::Alarm` declaration is held to against
//! what the STRUCTURES INSIDE its properties require, end to end over the awsQuery wire.
//!
//! RULE under test: **CloudFormation validates each declared resource against its resource
//! type's schema before provisioning anything, and a property type is a structure with required
//! members of its own** — so a declaration that STATES such a structure without a member that
//! structure's contract marks required fails the operation before any resource is created: the
//! stack records a `PROPERTY_VALIDATION` validation result reading
//! `Required property [<member>] not found` at the JSON pointer of the structure that lacks the
//! member, nothing is asked of Amazon CloudWatch, and no alarm of that name exists. A
//! declaration whose structures each carry what they require is deployed as written, and the
//! alarm reads back through `DescribeAlarms`.
//!
//! The rows differ along what the rule generalises over: how DEEP the structure sits (an element
//! of a list-valued property, a structure inside such an element, a list three levels down),
//! WHICH element of the list it sits in, and WHICH member of a structure requiring several is
//! the missing one.
//!
//! Catalogue source: the required members of the property types these resources' declarations
//! nest — `smithy_query(query="shape",shape="MetricDataQuery,MetricStat,Dimension,\
//! AlarmTagsPropagation,WarmUpConfiguration,AlarmPromQLCriteria")` of the `cloudwatch` model,
//! where `MetricDataQuery$Id`, `MetricStat`'s `Metric`/`Period`/`Stat`, `Dimension`'s
//! `Name`/`Value`, `AlarmTagsPropagation$Enabled`,
//! `WarmUpConfiguration$WarmUpPeriodDurationInMinutes` and `AlarmPromQLCriteria$Query` are the
//! `@required` ones; the nested `Dimensions` of a query's own metric, and the tag propagation of
//! a COMPOSITE alarm — whose own put takes the same member — are structures the report that led
//! here did not cite.
//!
//! The reading of one validation result is the one the suite over another type's nested
//! structures already has (`nested_required_properties.rs`), so the two cannot disagree about
//! what this stage reports; what is new here is the closing read of Amazon CLOUDWATCH's own
//! store, which says that a refused declaration created no alarm.

use serde_json::{json, Value};

use crate::cloudwatch_alarm_and_ecs_service_resources::cloudwatch;
use crate::harness::{
    call, create_stack, member, router, settled_stack_status, stack_own_events, REGION,
};
use crate::nested_required_properties::{
    expected_validation_results, reported_validation_results, validation_failure_summary,
};

/// The logical id every row declares its alarm under.
const ALARM_ID: &str = "Alarm";

/// The logical id of the child a composite row rolls up, and the two resource types a row
/// declares.
const CHILD_ID: &str = "Child";
const METRIC_ALARM_TYPE: &str = "AWS::CloudWatch::Alarm";
const COMPOSITE_ALARM_TYPE: &str = "AWS::CloudWatch::CompositeAlarm";

/// The prefix every alarm name in this suite carries, so one read answers which of them Amazon
/// CloudWatch really holds.
const NAME_PREFIX: &str = "nested-alarm-";

/// One row: the alarm's declared properties, the name it asks for, and the `(member, pointer)`
/// pairs the validation must report in order — empty for a declaration whose nested structures
/// each carry every member they require.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The resource type the row declares.
    resource_type: &'static str,
    /// The name the declaration asks for, which is the name CloudWatch holds the alarm under
    /// where the declaration is deployed at all.
    alarm_name: &'static str,
    properties: Value,
    missing: &'static [(&'static str, &'static str)],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a complete metric math declaration, which is deployed as written",
            stack: "nested-alarm-complete",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-complete-latency",
            properties: json!({
                "AlarmName": "nested-alarm-complete-latency",
                "ComparisonOperator": "GreaterThanThreshold",
                "EvaluationPeriods": 1,
                "Threshold": 90,
                "Metrics": [{
                    "Id": "m1",
                    "ReturnData": true,
                    "MetricStat": {
                        "Metric": {
                            "Namespace": "Flint/Frames",
                            "MetricName": "Latency",
                            "Dimensions": [{"Name": "Camera_name", "Value": "ALL"}],
                        },
                        "Period": 300,
                        "Stat": "Average",
                    },
                }],
                "ActionConfiguration": {"AlarmTagsPropagation": {"Enabled": true}},
            }),
            missing: &[],
        },
        Row {
            case: "the SECOND query of three is the one missing the id it is referred to by",
            stack: "nested-alarm-query-id",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-query-id-latency",
            properties: json!({
                "AlarmName": "nested-alarm-query-id-latency",
                "ComparisonOperator": "GreaterThanThreshold",
                "EvaluationPeriods": 1,
                "Threshold": 90,
                "Metrics": [
                    {
                        "Id": "first",
                        "MetricStat": {
                            "Metric": {"Namespace": "Flint/Frames", "MetricName": "Latency"},
                            "Period": 300,
                            "Stat": "Average",
                        },
                        "ReturnData": false,
                    },
                    {"Expression": "first * 2", "ReturnData": false},
                    {"Id": "third", "Expression": "first + 1", "ReturnData": true},
                ],
            }),
            missing: &[("Id", "/Resources/Alarm/Properties/Metrics/1")],
        },
        Row {
            case: "a query's metric statistic stating neither the cadence nor the statistic",
            stack: "nested-alarm-metric-stat",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-metric-stat-latency",
            properties: json!({
                "AlarmName": "nested-alarm-metric-stat-latency",
                "ComparisonOperator": "GreaterThanThreshold",
                "EvaluationPeriods": 1,
                "Threshold": 90,
                "Metrics": [{
                    "Id": "m1",
                    "ReturnData": true,
                    "MetricStat": {
                        "Metric": {"Namespace": "Flint/Frames", "MetricName": "Latency"},
                    },
                }],
            }),
            missing: &[
                ("Period", "/Resources/Alarm/Properties/Metrics/0/MetricStat"),
                ("Stat", "/Resources/Alarm/Properties/Metrics/0/MetricStat"),
            ],
        },
        Row {
            case: "a dimension of the alarm's own metric, without the value it selects by",
            stack: "nested-alarm-dimension-value",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-dimension-value-errors",
            properties: json!({
                "AlarmName": "nested-alarm-dimension-value-errors",
                "Namespace": "AWS/Lambda",
                "MetricName": "Errors",
                "Statistic": "Sum",
                "Period": 60,
                "EvaluationPeriods": 1,
                "Threshold": 1,
                "ComparisonOperator": "GreaterThanThreshold",
                "Dimensions": [
                    {"Name": "FunctionName", "Value": "a-function"},
                    {"Name": "Resource"},
                ],
            }),
            missing: &[("Value", "/Resources/Alarm/Properties/Dimensions/1")],
        },
        Row {
            case: "a dimension three levels down, inside the metric a query retrieves",
            stack: "nested-alarm-query-dimension",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-query-dimension-latency",
            properties: json!({
                "AlarmName": "nested-alarm-query-dimension-latency",
                "ComparisonOperator": "GreaterThanThreshold",
                "EvaluationPeriods": 1,
                "Threshold": 90,
                "Metrics": [{
                    "Id": "m1",
                    "ReturnData": true,
                    "MetricStat": {
                        "Metric": {
                            "Namespace": "Flint/Frames",
                            "MetricName": "Latency",
                            "Dimensions": [{"Value": "ALL"}],
                        },
                        "Period": 300,
                        "Stat": "Average",
                    },
                }],
            }),
            missing: &[(
                "Name",
                "/Resources/Alarm/Properties/Metrics/0/MetricStat/Metric/Dimensions/0",
            )],
        },
        Row {
            case: "a tag propagation that says neither to include the tags nor to stop",
            stack: "nested-alarm-tag-propagation",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-tag-propagation-errors",
            properties: json!({
                "AlarmName": "nested-alarm-tag-propagation-errors",
                "Namespace": "AWS/Lambda",
                "MetricName": "Errors",
                "Statistic": "Sum",
                "Period": 60,
                "EvaluationPeriods": 1,
                "Threshold": 1,
                "ComparisonOperator": "GreaterThanThreshold",
                "ActionConfiguration": {"AlarmTagsPropagation": {"IncludedTagKeys": ["team"]}},
            }),
            missing: &[(
                "Enabled",
                "/Resources/Alarm/Properties/ActionConfiguration/AlarmTagsPropagation",
            )],
        },
        Row {
            case: "the same tag propagation on a COMPOSITE alarm, whose put takes the member too",
            stack: "nested-alarm-composite-tag-propagation",
            resource_type: COMPOSITE_ALARM_TYPE,
            alarm_name: "nested-alarm-composite-tag-propagation-rollup",
            properties: json!({
                "AlarmName": "nested-alarm-composite-tag-propagation-rollup",
                "AlarmRule": {"Fn::Sub": "ALARM(${Child})"},
                "ActionConfiguration": {"AlarmTagsPropagation": {"ExcludedTagKeys": ["noisy"]}},
            }),
            missing: &[(
                "Enabled",
                "/Resources/Alarm/Properties/ActionConfiguration/AlarmTagsPropagation",
            )],
        },
        Row {
            case: "a warm-up configuration stating no length for the warm-up it delays by",
            stack: "nested-alarm-warm-up",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-warm-up-errors",
            properties: json!({
                "AlarmName": "nested-alarm-warm-up-errors",
                "Namespace": "AWS/Lambda",
                "MetricName": "Errors",
                "Statistic": "Sum",
                "Period": 60,
                "EvaluationPeriods": 1,
                "Threshold": 1,
                "ComparisonOperator": "GreaterThanThreshold",
                "WarmUpConfiguration": {"OnlyStartEvaluatingAfterWarmUpPeriodEnds": true},
            }),
            missing: &[(
                "WarmUpPeriodDurationInMinutes",
                "/Resources/Alarm/Properties/WarmUpConfiguration",
            )],
        },
        Row {
            case: "PromQL criteria whose periods are stated but whose query is not",
            stack: "nested-alarm-promql-query",
            resource_type: METRIC_ALARM_TYPE,
            alarm_name: "nested-alarm-promql-query-contributors",
            properties: json!({
                "AlarmName": "nested-alarm-promql-query-contributors",
                "EvaluationCriteria": {"PromQLCriteria": {"PendingPeriod": 60}},
                "EvaluationInterval": 60,
            }),
            missing: &[(
                "Query",
                "/Resources/Alarm/Properties/EvaluationCriteria/PromQLCriteria",
            )],
        },
    ]
}

/// The template one row deploys: the alarm, plus the child a composite row's rule rolls up.
fn template(row: &Row) -> String {
    let mut resources = json!({
        ALARM_ID: {"Type": row.resource_type, "Properties": row.properties},
    });
    if row.resource_type == COMPOSITE_ALARM_TYPE {
        resources[CHILD_ID] = json!({
            "Type": METRIC_ALARM_TYPE,
            "Properties": {
                "AlarmName": format!("{}-child", row.stack),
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
    json!({"Resources": resources}).to_string()
}

/// Every metric alarm Amazon CloudWatch holds whose name starts with this suite's prefix, by
/// name: a read over the prefix rather than over one name, so an alarm a REFUSED declaration
/// should never have created cannot hide behind a read that only asks about the good one.
async fn alarms_held(router: &smithy_server_runtime::MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, document) = cloudwatch(
        router,
        "DescribeAlarms",
        &json!({"AlarmNamePrefix": NAME_PREFIX, "AlarmTypes": ["MetricAlarm"]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeAlarms, got {status} with {document}"
    );
    let mut names: Vec<String> = document
        .get("MetricAlarms")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_nested_structure_of_an_alarm_missing_a_required_member_fails_the_operation() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let (code, created) = create_stack(&router, row.stack, &template(&row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} {created}"
        );
        let reached = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            reached == "CREATE_COMPLETE",
            row.missing.is_empty(),
            "case {case:?}: expected the operation to complete only where every nested \
             structure is complete, got {reached}"
        );

        // The detail of the failure, where there is one: an event about the resource NOTHING was
        // done to, naming the validation, its status, how its failure was handled, the member
        // that is missing and the pointer of the structure it is missing from.
        let (code, events) =
            call(&router, "DescribeEvents", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the operation's events must be readable, got {code} {events}"
        );
        let reported = reported_validation_results(&events);
        let expected = expected_validation_results(ALARM_ID, row.missing);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the validation results {expected:?}, got {reported:?}"
        );

        // ...and the STACK itself counts the errors the stage found, which is one per missing
        // member.
        if !row.missing.is_empty() {
            let reasons: Vec<String> = stack_own_events(&router, case, row.stack)
                .await
                .into_iter()
                .map(|event| event.reason)
                .collect();
            let summary = validation_failure_summary(row.missing.len());
            assert!(
                reasons.contains(&summary),
                "case {case:?}: expected the stack to report {summary:?}, got {reasons:?}"
            );
        }
    }

    // The backed outcome over the whole table: Amazon CloudWatch holds exactly the alarm the ONE
    // complete declaration asked for, and not one of the names a refused declaration stated —
    // because nothing was asked of CloudWatch for those at all.
    let case = "the alarms CloudWatch holds after the table";
    let held = alarms_held(&router, case).await;
    let complete: Vec<String> = rows()
        .iter()
        .filter(|row| row.missing.is_empty())
        .map(|row| row.alarm_name.to_string())
        .collect();
    assert_eq!(
        held, complete,
        "case {case:?}: expected CloudWatch to hold exactly {complete:?}, got {held:?}"
    );
}
