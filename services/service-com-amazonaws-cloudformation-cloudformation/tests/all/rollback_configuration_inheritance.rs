// SPDX-License-Identifier: CC0-1.0

//! Which `RollbackConfiguration` one stack operation runs under — the stack's saved one, or
//! the one the request states — end to end over the awsQuery wire, with the alarms the
//! triggers name in Amazon CloudWatch's own records.
//!
//! RULE: `RollbackConfiguration$RollbackTriggers` says what a request inherits and what it
//! replaces: "CloudFormation saves the rollback triggers specified for a stack and applies them
//! to any subsequent update operations for the stack, unless you specify otherwise. If you do
//! specify rollback triggers for this parameter, those triggers replace any list of triggers
//! previously specified for the stack … To remove all currently specified triggers, specify an
//! empty list for this parameter." So a request that states the member REPLACES the saved list
//! with exactly what it states — an empty list being the list of no triggers — and only a
//! request that states it NOWHERE runs under the list the stack saved. What the triggers then
//! are decides the operation: an update left monitored by an alarm in `ALARM` is rolled back
//! whole, and an update monitored by no trigger at all is carried out however many alarms are
//! in that state.
//!
//! The rows differ along what the rule generalises over: whether the request states the member
//! at all, states it EMPTY, states it empty beside a monitoring period, or states a DIFFERENT
//! trigger — and, with each, what the stack then reports as the configuration in force and
//! whether the property the update declares reaches the service that owns the resource.
//!
//! No alarm state is forced with `SetAlarmState`: the gate alarm reaches `ALARM` on
//! CloudWatch's own evaluation of a series nothing publishes a datapoint for, through the
//! `TreatMissingData` its configuration carries — so what a row is monitored by is a state
//! CloudWatch really computed, and a client re-configuring that alarm is what arms the gate.

use std::time::Instant;

use serde_json::{json, Value};

use crate::change_set_lifecycle::settle_the_store;
use crate::cloudwatch_alarm_and_ecs_service_resources::cloudwatch;
use crate::harness::{
    call, create_stack, member, router_with_engine, stack_event_reasons, xml_blocks, xml_text,
    xml_texts, SETTLE_DEADLINE, SETTLE_POLL_INTERVAL, REGION,
};
use crate::stack_lifecycle::sns;
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

/// The `Type` a trigger naming a metric alarm carries ("Specify either AWS::CloudWatch::Alarm
/// or AWS::CloudWatch::CompositeAlarm resource types", `RollbackTrigger$Type`).
const TRIGGER_TYPE: &str = "AWS::CloudWatch::Alarm";

/// The alarm lists `DescribeAlarms` reports a metric alarm in.
const METRIC_ALARMS: &str = "MetricAlarms";

/// The `TreatMissingData` behaviours that settle an alarm over a series with NO datapoints in
/// each state: "breaching — ALARM", "notBreaching — OK".
const BREACHING: &str = "breaching";
const NOT_BREACHING: &str = "notBreaching";

/// The two `StateValue` values the alarms below are read in.
const ALARM_STATE: &str = "ALARM";
const OK_STATE: &str = "OK";

/// The alarm every row's stack SAVES as its trigger when it is created, and which a client
/// then re-configures so CloudWatch computes it into `ALARM`.
const GATE_ALARM: &str = "rbc-gate";

/// A second alarm, which stays out of `ALARM` — the one a row that RESTATES the member names
/// instead of the saved one.
const SPARE_ALARM: &str = "rbc-spare";

/// The metric both alarms watch; nothing ever publishes a datapoint for it, so each alarm's
/// state is the one its own `TreatMissingData` decides.
const METRIC_NAMESPACE: &str = "Sim/Rollback";
const METRIC_NAME: &str = "GateErrors";

/// The topic property every row's update changes, and the two values it changes it between:
/// `DisplayName` is settable on a live topic, so the update is an in-place change and what
/// Amazon SNS holds afterwards says whether it was kept or put back.
const WATCHED_ATTRIBUTE: &str = "DisplayName";
const DEPLOYED: &str = "the revision in force";
const REVISED: &str = "the revision the update declares";

/// The template a row's stack is created with, and the one its update deploys.
fn template(topic: &str, display_name: &str) -> String {
    json!({
        "Resources": {
            "Topic": {
                "Type": "AWS::SNS::Topic",
                "Properties": {"TopicName": topic, "DisplayName": display_name},
            }
        }
    })
    .to_string()
}

/// Put one metric alarm, which both creates it and re-configures an alarm of that name.
async fn put_alarm(router: &MultiServiceRouter, name: &str, treat_missing: &str) {
    let (code, body) = cloudwatch(
        router,
        "PutMetricAlarm",
        &json!({
            "AlarmName": name,
            "Namespace": METRIC_NAMESPACE,
            "MetricName": METRIC_NAME,
            "Statistic": "Sum",
            "ComparisonOperator": "GreaterThanOrEqualToThreshold",
            "Period": 60,
            "EvaluationPeriods": 1,
            "Threshold": 1,
            "TreatMissingData": treat_missing,
        }),
    )
    .await;
    assert_eq!(
        code, 200,
        "PutMetricAlarm({name:?}, {treat_missing:?}) must answer 200, got {code} {body}"
    );
}

/// The alarm `name` once CloudWatch reports it in `expected`, answered with the ARN CloudWatch
/// publishes for it.
///
/// An alarm's state is EVALUATED rather than written here, and each evaluation is due at an
/// instant that service records, so the state is POLLED for until it holds.
async fn alarm_in_state(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    expected: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (code, document) = cloudwatch(
            router,
            "DescribeAlarms",
            &json!({"AlarmNames": [name], "AlarmTypes": ["MetricAlarm"]}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeAlarms({name:?}) must answer 200, got {code} {document}"
        );
        let alarm = document
            .get(METRIC_ALARMS)
            .and_then(Value::as_array)
            .and_then(|alarms| alarms.first())
            .cloned()
            .unwrap_or(Value::Null);
        if alarm.get("StateValue").and_then(Value::as_str) == Some(expected) {
            let arn = alarm
                .get("AlarmArn")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert!(
                !arn.is_empty(),
                "case {case:?}: expected an AlarmArn for {name:?}, got {alarm}"
            );
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected CloudWatch to report {name:?} in {expected:?}, got {alarm}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// The `RollbackConfiguration` members naming one trigger per entry of `arns`, with the
/// monitoring period `monitoring` states.
///
/// An EMPTY `arns` with `states_triggers` set spells the member as an SDK spells an empty list
/// over this wire — the key itself, with no value — which is what "specify an empty list for
/// this parameter" is on the form-encoded request.
fn rollback_configuration(
    states_triggers: bool,
    arns: &[&str],
    monitoring: Option<&str>,
) -> Vec<(String, String)> {
    let mut members = Vec::new();
    if let Some(minutes) = monitoring {
        members.push(member(
            "RollbackConfiguration.MonitoringTimeInMinutes",
            minutes,
        ));
    }
    if states_triggers && arns.is_empty() {
        members.push(member("RollbackConfiguration.RollbackTriggers", ""));
    }
    for (index, arn) in arns.iter().enumerate() {
        let position = index + 1;
        members.push(member(
            &format!("RollbackConfiguration.RollbackTriggers.member.{position}.Arn"),
            arn,
        ));
        members.push(member(
            &format!("RollbackConfiguration.RollbackTriggers.member.{position}.Type"),
            TRIGGER_TYPE,
        ));
    }
    members
}

/// Settle every transition this store owes, and answer the `DescribeStacks` body the stack was
/// reported SETTLED by — the first read whose `StackStatus` is not an operation in flight.
async fn settled_stack(
    case: &str,
    router: &MultiServiceRouter,
    engine: &::std::sync::Arc<engine::InMemoryEngine>,
    stack: &str,
) -> String {
    for _ in 0..512 {
        settle_the_store(router, engine).await;
        let (code, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
    }
    panic!("case {case:?}: the stack {stack} never settled");
}

/// The trigger ARNs and the monitoring period a `DescribeStacks` answer reports as the
/// configuration in force on the stack.
fn reported_configuration(body: &str) -> (Vec<String>, Option<String>) {
    let block = xml_blocks(body, "RollbackConfiguration")
        .into_iter()
        .next()
        .unwrap_or_default();
    (
        xml_texts(&block, "Arn"),
        xml_text(&block, "MonitoringTimeInMinutes"),
    )
}

/// The `DisplayName` Amazon SNS holds for the topic `arn` names.
async fn display_name(case: &str, router: &MultiServiceRouter, arn: &str) -> String {
    let (code, body) = sns(router, "GetTopicAttributes", &[("TopicArn", arn)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetTopicAttributes({arn}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "entry")
        .iter()
        .find(|entry| xml_text(entry, "key").as_deref() == Some(WATCHED_ATTRIBUTE))
        .and_then(|entry| xml_text(entry, "value"))
        .unwrap_or_default()
}

/// The ARN the stack published for its topic — the handle the owning service is read by.
async fn topic_arn(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", "Topic"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackResource({stack}) must answer 200, got {code} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// What a row's update states about the rollback configuration.
#[derive(Clone, Copy)]
enum Stated {
    /// The member is not stated at all, so the stack's saved list stands.
    Nothing,
    /// `RollbackTriggers` stated as an empty list.
    NoTriggers,
    /// `RollbackTriggers` stated as an empty list, beside a monitoring period.
    NoTriggersFor(&'static str),
    /// `RollbackTriggers` stated as one trigger naming the spare alarm.
    TheSpare,
}

/// One row: what the update states, and what must then become of it.
struct Row {
    case: &'static str,
    stack: &'static str,
    stated: Stated,
    /// The terminal status the update must settle in.
    settles: &'static str,
    /// The `DisplayName` Amazon SNS must hold afterwards: the revised one where the update was
    /// carried out, the deployed one where it was rolled back.
    holds: &'static str,
    /// Whether the stack must then report the gate trigger as the configuration in force; a
    /// row that cleared or replaced it must report what it stated instead.
    reports_the_gate: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an update that states no rollback configuration inherits the saved trigger",
            stack: "rbc-inherited",
            stated: Stated::Nothing,
            settles: status::UPDATE_ROLLBACK_COMPLETE,
            holds: DEPLOYED,
            reports_the_gate: true,
        },
        Row {
            case: "an update that states an empty trigger list removes the saved trigger",
            stack: "rbc-cleared",
            stated: Stated::NoTriggers,
            settles: status::UPDATE_COMPLETE,
            holds: REVISED,
            reports_the_gate: false,
        },
        Row {
            case: "an update that states an empty trigger list and a monitoring period",
            stack: "rbc-cleared-monitored",
            stated: Stated::NoTriggersFor("1"),
            settles: status::UPDATE_COMPLETE,
            holds: REVISED,
            reports_the_gate: false,
        },
        Row {
            case: "an update that states another trigger replaces the saved one",
            stack: "rbc-replaced",
            stated: Stated::TheSpare,
            settles: status::UPDATE_COMPLETE,
            holds: REVISED,
            reports_the_gate: false,
        },
    ]
}

/// RULE (above): a request that states `RollbackTriggers` replaces the stack's saved triggers
/// with exactly what it states, an empty list included; only a request that states the member
/// nowhere inherits them.
#[tokio::test]
async fn a_stated_rollback_trigger_list_replaces_the_one_the_stack_saved() {
    let (router, engine) = router_with_engine();

    // The gate alarm is OUT of `ALARM` while the stacks are created, so each create completes
    // and really saves the trigger it states; the spare stays out of it throughout.
    put_alarm(&router, GATE_ALARM, NOT_BREACHING).await;
    put_alarm(&router, SPARE_ALARM, NOT_BREACHING).await;
    let gate_arn = alarm_in_state(&router, "the setup", GATE_ALARM, OK_STATE).await;
    let spare_arn = alarm_in_state(&router, "the setup", SPARE_ALARM, OK_STATE).await;

    let mut topics = Vec::new();
    for row in rows() {
        let case = row.case;
        let topic = format!("{}-topic", row.stack);
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(&topic, DEPLOYED),
            &rollback_configuration(true, &[&gate_arn], None),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the stack under test must be created, got {code} {body}"
        );
        let settled = settled_stack(case, &router, &engine, row.stack).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the stack under test must reach CREATE_COMPLETE, got {settled} \
             because {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        // The create SAVED the configuration it stated, which is what a later update inherits.
        let (triggers, _) = reported_configuration(&settled);
        assert_eq!(
            triggers,
            vec![gate_arn.clone()],
            "case {case:?}: expected the created stack to save the trigger it stated, got \
             {settled}"
        );
        topics.push(topic_arn(case, &router, row.stack).await);
    }

    // The gate is now ARMED: a client re-configures the alarm, and CloudWatch's own evaluation
    // puts it in `ALARM`. From here only the triggers an update is really monitored by decide
    // what becomes of it.
    put_alarm(&router, GATE_ALARM, BREACHING).await;
    alarm_in_state(&router, "arming the gate", GATE_ALARM, ALARM_STATE).await;

    for (row, topic) in rows().iter().zip(topics) {
        let case = row.case;
        // The gate really is in that state when this update begins, and the spare is not — so
        // what the row settles in is attributable to the triggers it is monitored by.
        alarm_in_state(&router, case, GATE_ALARM, ALARM_STATE).await;
        alarm_in_state(&router, case, SPARE_ALARM, OK_STATE).await;

        let stated = match row.stated {
            Stated::Nothing => Vec::new(),
            Stated::NoTriggers => rollback_configuration(true, &[], None),
            Stated::NoTriggersFor(minutes) => rollback_configuration(true, &[], Some(minutes)),
            Stated::TheSpare => rollback_configuration(true, &[&spare_arn], None),
        };
        let members = [
            vec![
                member("StackName", row.stack),
                member(
                    "TemplateBody",
                    &template(&format!("{}-topic", row.stack), REVISED),
                ),
            ],
            stated,
        ]
        .concat();
        let (code, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must be accepted, got {code} {body}"
        );

        let settled = settled_stack(case, &router, &engine, row.stack).await;
        let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, row.settles,
            "case {case:?}: expected the update to settle {:?}, got {reported:?} with the \
             reasons {:?}",
            row.settles,
            stack_event_reasons(&router, REGION, row.stack).await
        );

        // What the owning service holds says whether the update was carried out or put back.
        let held = display_name(case, &router, &topic).await;
        assert_eq!(
            held, row.holds,
            "case {case:?}: expected Amazon SNS to hold the {:?} display name, got {held:?}",
            row.holds
        );

        // ...and the stack reports the configuration this update left in force.
        let (triggers, monitoring) = reported_configuration(&settled);
        let expected: Vec<String> = match (row.reports_the_gate, row.stated) {
            (true, _) => vec![gate_arn.clone()],
            (false, Stated::TheSpare) => vec![spare_arn.clone()],
            (false, _) => Vec::new(),
        };
        assert_eq!(
            triggers, expected,
            "case {case:?}: expected the stack to report {expected:?} as its rollback \
             triggers, got {settled}"
        );
        if let Stated::NoTriggersFor(minutes) = row.stated {
            assert_eq!(
                monitoring.as_deref(),
                Some(minutes),
                "case {case:?}: expected the monitoring period the update stated to be \
                 reported, got {settled}"
            );
        }
    }
}
