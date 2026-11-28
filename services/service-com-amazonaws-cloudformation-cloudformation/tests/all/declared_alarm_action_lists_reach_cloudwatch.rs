// SPDX-License-Identifier: CC0-1.0

//! The ACTION LISTS of the alarm an `AWS::CloudWatch::Alarm` declares, read back through Amazon
//! CloudWatch's own wire after the stack that declared it reports the resource created.
//!
//! RULE under test: **a resource a stack reports created exists in the service that OWNS it,
//! under the identifier the stack publishes for it, configured with the properties the
//! declaration states and with nothing else** — so for an `AWS::CloudWatch::Alarm`,
//! `DescribeAlarms(AlarmNames=[<the published name>])` reports EXACTLY ONE `MetricAlarms` entry,
//! carrying its own ARN, the state its creation sets, and each action list exactly as declared:
//! the entries of a list the declaration states, in the order it states them and with every
//! intrinsic among them resolved to the ARN of the resource it names, and the EMPTY list for a
//! list the declaration does not state at all. Because those lists are the alarm's own stored
//! configuration rather than an echo of the request, the same alarm is also the one
//! `DescribeAlarms(ActionPrefix=<an action's ARN>)` resolves through the ACTION — and an alarm
//! whose lists do not name that ARN is not.
//!
//! Sources: "Ref returns the alarm name" for `AWS::CloudWatch::Alarm`, whose properties are
//! `PutMetricAlarm`'s own members; `OKActions`, `AlarmActions` and `InsufficientDataActions` are
//! each a `ResourceList` of `length 0..5` naming "the actions to execute when this alarm
//! transitions to" their state "from any other state", "specified as an Amazon Resource Name
//! (ARN)"
//! (`smithy_query(query="operation",operation="PutMetricAlarm")`,
//! `smithy_query(query="doc",shape="PutMetricAlarmInput",member="AlarmActions")`); "When this
//! operation creates an alarm, the alarm state is immediately set to INSUFFICIENT_DATA"
//! (`PutMetricAlarm`); and "only those alarms that use a certain alarm action"
//! (`smithy_query(query="doc",shape="DescribeAlarmsInput",member="ActionPrefix")`).
//!
//! The reported case deployed an alarm whose `AlarmActions` named an SNS topic of the same stack
//! and which stated NO `OKActions`, polled the stack to `CREATE_COMPLETE` and then read
//! `DescribeAlarms` for the name it had published: `MetricAlarms` came back EMPTY, so the first
//! read of the deploy-then-observe flow found no alarm at all — nothing to read a state off,
//! nothing to force, and no action list that could ever fire.
//!
//! The rows differ along what the rule generalises over rather than restating that one
//! template: WHICH of the three lists the declaration states (each of them alone, all three at
//! once, and none of them), HOW MANY entries a stated list carries (one and two), which
//! intrinsic each entry is written as (`Ref` of the topic, `Fn::GetAtt … TopicArn`), and — for
//! the two-entry row — a declaration order that is NOT the order the topics are declared in, so
//! the order read back is the declaration's own.
//!
//! Nothing is waited out: the stack is polled to its terminal status and the alarm's state is
//! polled until the evaluation the clock owes it has been materialised.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_and_ecs_service_resources::cloudwatch;
use crate::declared_alarm_is_readable_in_cloudwatch::settled_alarm;
use crate::dynamodb_table_resources::failure_reasons;
use crate::elbv2_resource_provisioning::poll_to_terminal;
use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, output_value, router, xml_text, REGION,
};

/// The three action lists an alarm carries, as both `AWS::CloudWatch::Alarm` and
/// `PutMetricAlarm` spell them — the member names every row asserts over.
const ACTION_LIST_MEMBERS: [&str; 3] = ["AlarmActions", "OKActions", "InsufficientDataActions"];

/// The logical ids every row's template declares its topics under, and the one it declares the
/// alarm under.
const TOPIC_IDS: [&str; 3] = ["TopicA", "TopicB", "TopicC"];
const ALARM_ID: &str = "Alarm";

/// The series every row's alarm watches: one namespace and metric of the client's own, so a
/// row's own action lists are the only thing that differs between the rows.
const NAMESPACE: &str = "Deployed/ActionLists";
const METRIC_NAME: &str = "Checks";

/// The state an alarm nothing has published a datapoint for, and which states no missing-data
/// treatment of its own, reports: the `INSUFFICIENT_DATA` its creation set, which the default
/// `missing` treatment leaves it in.
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// The stack output each identifier is published under.
const ALARM_NAME_OUTPUT: &str = "AlarmName";

/// How one declared action entry names its topic.
#[derive(Debug, Clone, Copy)]
enum Reference {
    /// `Ref` of the topic, which "returns the topic ARN".
    ByRef(usize),
    /// `Fn::GetAtt` of the topic's own `TopicArn` attribute.
    ByGetAtt(usize),
}

impl Reference {
    /// The index of the topic this entry names.
    fn topic(self) -> usize {
        match self {
            Self::ByRef(index) | Self::ByGetAtt(index) => index,
        }
    }

    /// The intrinsic the declaration writes this entry as.
    fn declared(self) -> Value {
        match self {
            Self::ByRef(index) => json!({"Ref": TOPIC_IDS[index]}),
            Self::ByGetAtt(index) => json!({"Fn::GetAtt": [TOPIC_IDS[index], "TopicArn"]}),
        }
    }
}

/// One row: the stack it deploys, the alarm it declares, and the entries each of the three
/// action lists is declared with — an empty slice for a list the declaration does not state.
struct Row {
    case: &'static str,
    stack: &'static str,
    alarm: &'static str,
    /// Indexed the way [`ACTION_LIST_MEMBERS`] is.
    declared: [&'static [Reference]; 3],
}

/// The rows, spanning the class the rule covers.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an alarm whose AlarmActions names the topic and which states no OK and no \
                   insufficient-data actions",
            stack: "deployed-alarm-actions-only",
            alarm: "deployed-alarm-actions-only",
            declared: [&[Reference::ByRef(0)], &[], &[]],
        },
        Row {
            case: "an alarm whose OKActions alone names the topic, by its own ARN attribute",
            stack: "deployed-alarm-ok-actions-only",
            alarm: "deployed-alarm-ok-actions-only",
            declared: [&[], &[Reference::ByGetAtt(1)], &[]],
        },
        Row {
            case: "an alarm whose InsufficientDataActions alone names the topic",
            stack: "deployed-alarm-insufficient-only",
            alarm: "deployed-alarm-insufficient-only",
            declared: [&[], &[], &[Reference::ByRef(2)]],
        },
        Row {
            case: "an alarm stating all three lists, each naming a different declared topic",
            stack: "deployed-alarm-every-list",
            alarm: "deployed-alarm-every-list",
            declared: [
                &[Reference::ByRef(0)],
                &[Reference::ByGetAtt(1)],
                &[Reference::ByRef(2)],
            ],
        },
        Row {
            case: "an alarm whose AlarmActions names two topics, in an order that is not the \
                   order the topics are declared in",
            stack: "deployed-alarm-two-actions",
            alarm: "deployed-alarm-two-actions",
            declared: [&[Reference::ByGetAtt(2), Reference::ByRef(0)], &[], &[]],
        },
        Row {
            case: "an alarm stating no action list at all",
            stack: "deployed-alarm-no-actions",
            alarm: "deployed-alarm-no-actions",
            declared: [&[], &[], &[]],
        },
    ]
}

/// The name one row's topic is declared under: the row's own, so no two rows share a topic.
fn topic_name(row: &Row, index: usize) -> String {
    format!("{}-topic-{index}", row.stack)
}

/// The output key one row's topic ARN is published under.
fn topic_output(index: usize) -> String {
    format!("TopicArn{index}")
}

/// The template one row deploys: its three topics, the alarm with the action lists the row
/// states, and the outputs publishing the alarm's name and every topic's ARN.
///
/// The three topics are declared by every row, whether or not its alarm names them, so the
/// estate the stack builds is the same in each and the only difference is the declaration under
/// test.
fn template_of(row: &Row) -> String {
    let mut alarm = json!({
        "AlarmName": row.alarm,
        "Namespace": NAMESPACE,
        "MetricName": METRIC_NAME,
        "Statistic": "Sum",
        "ComparisonOperator": "GreaterThanThreshold",
        "Period": 60,
        "EvaluationPeriods": 1,
        "Threshold": 1,
    });
    for (member, entries) in ACTION_LIST_MEMBERS.iter().zip(row.declared) {
        if entries.is_empty() {
            continue;
        }
        alarm[*member] = Value::Array(
            entries
                .iter()
                .map(|entry| Reference::declared(*entry))
                .collect(),
        );
    }
    let mut resources = json!({ALARM_ID: {"Type": "AWS::CloudWatch::Alarm", "Properties": alarm}});
    let mut outputs = json!({ALARM_NAME_OUTPUT: {"Value": {"Ref": ALARM_ID}}});
    for (index, id) in TOPIC_IDS.iter().enumerate() {
        resources[*id] = json!({
            "Type": "AWS::SNS::Topic",
            "Properties": {"TopicName": topic_name(row, index)},
        });
        outputs[topic_output(index)] = json!({"Value": {"Ref": *id}});
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an alarm and the topics its action lists name",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// Deploy one row's stack to `CREATE_COMPLETE` and answer the alarm name and the three topic
/// ARNs it publishes.
async fn deploy(router: &MultiServiceRouter, row: &Row) -> (String, Vec<String>) {
    let case = row.case;
    let (status, body) =
        create_stack(router, row.stack, &template_of(row), &acknowledging_iam(&[])).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
    );
    let described = poll_to_terminal(router, case, row.stack).await;
    let reported = xml_text(&described, "StackStatus");
    assert_eq!(
        reported.as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {reported:?} because {:?}",
        failure_reasons(router, row.stack).await
    );
    let name = output_value(&described, ALARM_NAME_OUTPUT).unwrap_or_else(|| {
        panic!("case {case:?}: the stack must publish the alarm's name, got {described}")
    });
    let topics = (0..TOPIC_IDS.len())
        .map(|index| {
            output_value(&described, &topic_output(index)).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the stack must publish the ARN of topic {index}, got \
                     {described}"
                )
            })
        })
        .collect();
    (name, topics)
}

/// Whether `DescribeAlarms(ActionPrefix=<prefix>)` reports an alarm named `name` — the read that
/// resolves an alarm through an ACTION it is configured with rather than through its name.
async fn resolves_through_the_action(
    router: &MultiServiceRouter,
    case: &str,
    prefix: &str,
    name: &str,
) -> bool {
    let request = json!({"ActionPrefix": prefix});
    let (status, document) = cloudwatch(router, "DescribeAlarms", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeAlarms for the action {prefix:?}, got \
         {status} with {document}"
    );
    document["MetricAlarms"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|alarm| alarm.get("AlarmName").and_then(Value::as_str) == Some(name))
}

/// RULE: see the module header — the alarm a stack reports created is one CloudWatch holds under
/// the name the stack publishes, carrying each action list exactly as the declaration stated it
/// and the empty list for one it did not state.
#[tokio::test]
async fn a_declared_alarms_action_lists_are_the_ones_cloudwatch_holds() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let (name, topics) = deploy(&router, &row).await;
        assert_eq!(
            name, row.alarm,
            "case {case:?}: expected the stack to publish the declared alarm name {:?}, got \
             {name:?}",
            row.alarm
        );

        // The alarm itself: exactly one entry under the published name — the read the reported
        // case found empty — in the state its creation set.
        let alarm = settled_alarm(&router, case, &name, INSUFFICIENT_DATA).await;
        let state = alarm.get("StateValue").and_then(Value::as_str);
        assert_eq!(
            state,
            Some(INSUFFICIENT_DATA),
            "case {case:?}: expected the freshly created alarm to report {INSUFFICIENT_DATA}, \
             got {state:?} in {alarm}"
        );
        // "The ARN format of an alarm is arn:aws:cloudwatch:Region:account-id:alarm:alarm-name":
        // the account is the emulator's own, so the Region and the name are what is asserted.
        let arn = alarm
            .get("AlarmArn")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tail = format!(":alarm:{name}");
        assert!(
            arn.starts_with(&format!("arn:aws:cloudwatch:{REGION}:")) && arn.ends_with(&tail),
            "case {case:?}: expected the alarm's ARN to put it at {tail:?} in {REGION}, got \
             {arn:?}"
        );

        // Each of the three lists: the entries the declaration stated, resolved and in order,
        // or the empty list where it stated none.
        for (member, entries) in ACTION_LIST_MEMBERS.iter().zip(row.declared) {
            let expected: Vec<Value> = entries
                .iter()
                .map(|entry| json!(topics[Reference::topic(*entry)]))
                .collect();
            let reported = alarm.get(*member).cloned().unwrap_or(Value::Null);
            assert!(
                reported.is_array(),
                "case {case:?}: expected {member} to be reported as a list — a list of none \
                 where the declaration states no action — got {reported} in {alarm}"
            );
            let held = reported.as_array().cloned().unwrap_or_default();
            assert_eq!(
                held, expected,
                "case {case:?}: expected {member} to be {expected:?}, got {held:?} in {alarm}"
            );
        }

        // The lists are the alarm's own stored configuration: the alarm resolves through each
        // action ARN it was configured with, and through no other topic of the same stack.
        for (index, topic) in topics.iter().enumerate() {
            let configured = row
                .declared
                .iter()
                .flat_map(|entries| entries.iter())
                .any(|entry| Reference::topic(*entry) == index);
            let resolved = resolves_through_the_action(&router, case, topic, &name).await;
            assert_eq!(
                resolved, configured,
                "case {case:?}: an alarm configured with {topic:?} must be the one the action \
                 read reports and one that is not must not be: expected {configured}, got \
                 {resolved}"
            );
        }
    }
}
