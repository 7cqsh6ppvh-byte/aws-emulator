// SPDX-License-Identifier: CC0-1.0

//! The alarm a CloudFormation stack declares, read through Amazon CloudWatch after EVERY
//! deployment the stack settles from — the change set a client plans its update with included.
//!
//! RULE under test: **a resource a stack reports created or updated exists in the service that
//! OWNS it, under the identifier the stack publishes for it, after every deployment path the
//! stack is driven through — a `CreateChangeSet` + `ExecuteChangeSet` pair as much as a
//! `CreateStack` — so the alarm an `AWS::CloudWatch::Alarm` declares is the ONE entry
//! `DescribeAlarms(AlarmNames=[<the published name>])` reports once the stack reaches its
//! terminal status, carrying the configuration the REVISION just deployed declares and a
//! `StateValue` out of that member's own set; and CloudWatch evaluates THAT configuration, so the
//! alarm reaches `ALARM` once the series it watches breaches the declared threshold over the
//! declared evaluation periods and stays clean while it does not.**
//!
//! The reported workflow deployed a queue, the worker that drains it and an alarm over the
//! worker's backlog series, polled the stack to `CREATE_COMPLETE`, planned the queue-worker
//! revision as a change set, executed it, polled the stack to `UPDATE_COMPLETE` — and then found
//! `MetricAlarms` EMPTY for the name the stack published, so the alarm could never be read, never
//! be waited on and never reach `ALARM`, while both deployments reported success.
//!
//! Only a cross-service suite can ask this: the queue and the worker are created in Amazon SQS
//! and AWS Lambda by CloudFormation, the alarm in Amazon CloudWatch, and the series the alarm is
//! graded over is published into CloudWatch's own metric store.
//!
//! The rows differ along what the rule generalises over rather than restating that one workflow:
//!
//! * HOW the stack came into existence — `CreateStack`, and the `CreateChangeSet(CREATE)` +
//!   `ExecuteChangeSet` pair a reviewing client deploys with;
//! * WHAT the executed update revises — the queue and its worker alone with the alarm's
//!   declaration standing (the reported shape), the alarm's own threshold and comparison, its
//!   cadence and evaluation periods, and a revision that DECLARES the alarm for the first time,
//!   so the change set's execution is what creates it;
//! * the configuration itself: three statistics, three comparison operators, a cadence of half a
//!   minute, of one and of two, one and two evaluation periods, and a threshold spelled as an
//!   integer and as a fraction;
//! * which state the published datapoint drives the revised alarm to — `ALARM` where it breaches
//!   the revision's own comparison and `OK` where it does not. Where the revision MOVES the
//!   alarm's own declaration, its datapoint is chosen so the state it implies under the revision
//!   differs from the state it would have implied under the declaration the create deployed, so a
//!   configuration the update never applied cannot pass the row.
//!
//! Nothing is waited out: each stack is polled to the status its operation finished in, the
//! alarm's state is polled until the evaluation the clock owes has been materialised, and the
//! datapoints are stamped into period windows that have already CLOSED rather than being waited
//! for.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::{cloudformation, REGION};
use crate::cloudformation_event_source_mapping_stabilisation::{
    deployment_finished, failure_reasons,
};
use crate::cloudformation_lambda_ssm_sourced_update::reported_configuration;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{cw, router};
use crate::query_wire::{opt_element, outputs_of};
use crate::sqs_queue_metric_series::{now_secs, sqs};

/// The resource types the templates below declare.
const ALARM_TYPE: &str = "AWS::CloudWatch::Alarm";
const QUEUE_TYPE: &str = "AWS::SQS::Queue";
const ROLE_TYPE: &str = "AWS::IAM::Role";
const FUNCTION_TYPE: &str = "AWS::Lambda::Function";

/// The logical ids each revision declares its resources under.
const QUEUE_ID: &str = "WorkQueue";
const ROLE_ID: &str = "WorkerRole";
const WORKER_ID: &str = "Worker";
const ALARM_ID: &str = "BacklogAlarm";

/// The keys a revision publishes its resources' identities under: "Ref returns the alarm name"
/// and `Fn::GetAtt … Arn` for an `AWS::CloudWatch::Alarm`, "Ref returns the queue URL" for an
/// `AWS::SQS::Queue`, whose `QueueName` attribute is the name that keys its series.
const ALARM_NAME_OUTPUT: &str = "AlarmName";
const ALARM_ARN_OUTPUT: &str = "AlarmArn";
const QUEUE_NAME_OUTPUT: &str = "QueueName";
const QUEUE_URL_OUTPUT: &str = "QueueUrl";

/// The series every row's alarm watches: the backlog gauge the worker publishes about the queue
/// it drains, in a namespace of the client's own, keyed by the queue's name.
const NAMESPACE: &str = "Sim/QueueWorker";
const METRIC_NAME: &str = "BacklogDepth";
const QUEUE_DIMENSION: &str = "QueueName";

/// The statuses a stack reports while a deployment runs, and the ones it finishes in. An update
/// that replaced a resource reports the cleanup status while it removes what it replaced, so a
/// wait that stopped there would read a running operation as a finished one.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const REVIEW_IN_PROGRESS: &str = "REVIEW_IN_PROGRESS";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_CLEANUP_IN_PROGRESS: &str = "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The names the plans below are created under: one for the change set that brings a stack into
/// existence and one for the change set that revises it, the way a deploying tool names its own.
const CREATE_PLAN: &str = "create-plan";
const UPDATE_PLAN: &str = "update-plan";

/// The status a change set whose plan was computed reports, and the one it offers execution in.
const PLAN_COMPLETE: &str = "CREATE_COMPLETE";
const PLAN_AVAILABLE: &str = "AVAILABLE";

/// The acknowledgement a template declaring an IAM role needs: the roles below are unnamed, so
/// the plain capability is the one that covers them.
const CAPABILITY: &str = "CAPABILITY_IAM";

/// The values `StateValue` publishes (`smithy_query(query="shape",shape="StateValue")`) — the
/// three states a readable alarm can report.
const STATE_VALUE_VALUES: [&str; 3] = ["OK", "ALARM", "INSUFFICIENT_DATA"];

/// The state an alarm no datapoint of its series has been published for reports: "When this
/// operation creates an alarm, the alarm state is immediately set to INSUFFICIENT_DATA"
/// (`PutMetricAlarm`), and the default missing-data treatment substitutes no datapoint for an
/// empty window ("If `TreatMissingData` is omitted, the default behavior of `missing` is used",
/// `smithy_query(query="doc",shape="PutMetricAlarmInput",member="TreatMissingData")`).
const UN_EVALUATED: &str = "INSUFFICIENT_DATA";

/// The worker's runtime, handler and body: nothing invokes it here — what is under test is that
/// the resources the stack reported deployed are the ones their own services hold.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";
const HANDLER_SOURCE: &str = "def handler(event, context):\n    return {}\n";

/// WHERE in the past a row's datapoints are stamped, as multiples of the alarm's own cadence.
///
/// A metric is aggregated into periods anchored on multiples of the period and only the periods
/// that have CLOSED are graded, so a datapoint a row wants graded is stamped at least one whole
/// period back; the half-period offset puts it inside a window whichever phase of a period the
/// suite happens to run in. Three consecutive windows are filled, so an alarm graded over two
/// evaluation periods finds its own datapoints however the clock crosses a boundary while the
/// publish and the read run.
const WINDOW_OFFSETS: [f64; 3] = [1.5, 2.5, 3.5];

/// The `StorageResolution` a datapoint is published at when the alarm's cadence is finer than a
/// minute: "1 for high resolution, 60 for regular resolution" (`MetricDatum$StorageResolution`)
/// — a series stored at regular resolution holds one datapoint per minute however often a client
/// publishes into it, so a sub-minute window can only hold a datapoint of its own at the finer
/// resolution.
const HIGH_RESOLUTION: i64 = 1;

/// How long a read waits for the state an evaluation the clock owes reaches, and how often it
/// looks again. Generous only so a failure is a failure rather than a hang: the wait is on the
/// CONDITION it is about rather than on a span of the clock.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How a row's stack came into existence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Created {
    /// `CreateStack` with the first revision's template.
    ByCreateStack,
    /// `CreateChangeSet(ChangeSetType=CREATE)` followed by `ExecuteChangeSet` — the pair a
    /// client that reviews its plan before deploying it makes.
    ByChangeSet,
}

/// The alarm configuration one revision declares: properties of `AWS::CloudWatch::Alarm` that
/// are members of `PutMetricAlarm` under the same name
/// (`smithy_query(query="operation",operation="PutMetricAlarm")`), each of which `MetricAlarm`
/// reports back under that name too.
#[derive(Debug, Clone)]
struct Alarm {
    /// One of `Statistic`'s values (`smithy_query(query="shape",shape="Statistic")`).
    statistic: &'static str,
    /// One of `ComparisonOperator`'s values
    /// (`smithy_query(query="shape",shape="ComparisonOperator")`).
    comparison: &'static str,
    /// "Valid values are 10, 20, 30, and any multiple of 60."
    /// (`smithy_query(query="doc",shape="PutMetricAlarmInput",member="Period")`).
    period: i32,
    evaluation_periods: i32,
    /// The threshold exactly as the template spells it — an integer or a fraction, both of which
    /// CloudWatch holds as one `Double` (`PutMetricAlarmInput$Threshold`).
    threshold: Value,
}

/// One revision of a row's template: what the queue and its worker declare, and the alarm
/// declaration the revision carries — `None` for a revision that declares no alarm at all.
#[derive(Debug, Clone)]
struct Revision {
    /// The queue's `VisibilityTimeout` and the worker's `MemorySize`: the queue-worker
    /// properties a revision moves, read back through the services that own them so a row knows
    /// its revision really deployed.
    visibility_timeout: i64,
    memory_size: i64,
    alarm: Option<Alarm>,
}

/// One row: the stack, how it was created, the two revisions deployed onto it, and the state the
/// published datapoint must drive the revised alarm to.
struct Row {
    case: &'static str,
    stack: &'static str,
    created_by: Created,
    first: Revision,
    second: Revision,
    /// The value every datapoint this row publishes carries. Where the second revision moves the
    /// alarm's own declaration, it is chosen so the state it implies under that revision differs
    /// from the state it would imply under the first.
    datapoint: f64,
    evaluated_state: &'static str,
}

/// The rows, spanning the class the rule covers.
fn rows() -> Vec<Row> {
    vec![
        // The reported shape: a stack a CREATE change set deployed, revised by a change set that
        // touches the queue and its worker only, with the alarm's declaration standing.
        Row {
            case: "a change-set-created stack whose update revises the queue and its worker \
                   while the alarm's declaration stands",
            stack: "ccs-alarm-queue-worker",
            created_by: Created::ByChangeSet,
            first: Revision {
                visibility_timeout: 30,
                memory_size: 128,
                alarm: Some(Alarm {
                    statistic: "Sum",
                    comparison: "GreaterThanOrEqualToThreshold",
                    period: 60,
                    evaluation_periods: 1,
                    threshold: json!(1),
                }),
            },
            second: Revision {
                visibility_timeout: 90,
                memory_size: 256,
                alarm: Some(Alarm {
                    statistic: "Sum",
                    comparison: "GreaterThanOrEqualToThreshold",
                    period: 60,
                    evaluation_periods: 1,
                    threshold: json!(1),
                }),
            },
            // The backlog the worker reports breaches the threshold the alarm kept.
            datapoint: 5.0,
            evaluated_state: "ALARM",
        },
        // The alarm's OWN declaration revised: the threshold and the comparison the update
        // deploys are what the datapoint is graded by, so the state it reaches is the one the
        // revision implies and not the one the create's declaration would have.
        Row {
            case: "a CreateStack-created stack whose update revises the alarm's own threshold \
                   and comparison",
            stack: "ccs-alarm-threshold",
            created_by: Created::ByCreateStack,
            first: Revision {
                visibility_timeout: 30,
                memory_size: 128,
                alarm: Some(Alarm {
                    statistic: "Average",
                    comparison: "GreaterThanThreshold",
                    period: 60,
                    evaluation_periods: 1,
                    threshold: json!(10),
                }),
            },
            second: Revision {
                visibility_timeout: 30,
                memory_size: 512,
                alarm: Some(Alarm {
                    statistic: "Average",
                    comparison: "LessThanThreshold",
                    period: 60,
                    evaluation_periods: 2,
                    threshold: json!(10.5),
                }),
            },
            // Under the create's declaration this datapoint is clean; under the revision's it
            // breaches.
            datapoint: 2.0,
            evaluated_state: "ALARM",
        },
        // The alarm the EXECUTION creates: the first revision declares the queue and its worker
        // alone, so nothing holds the alarm until the change set is executed.
        Row {
            case: "an update that declares the alarm for the first time, at a sub-minute cadence",
            stack: "ccs-alarm-added",
            created_by: Created::ByCreateStack,
            first: Revision {
                visibility_timeout: 45,
                memory_size: 128,
                alarm: None,
            },
            second: Revision {
                visibility_timeout: 45,
                memory_size: 128,
                alarm: Some(Alarm {
                    statistic: "Sum",
                    comparison: "GreaterThanThreshold",
                    period: 30,
                    evaluation_periods: 1,
                    threshold: json!(2.5),
                }),
            },
            datapoint: 4.0,
            evaluated_state: "ALARM",
        },
        // The control: a revision that RAISES the threshold and widens the cadence, over a
        // datapoint the create's declaration would have alarmed on — so an alarm that reports
        // `OK` is one really graded by the configuration the update deployed.
        Row {
            case: "a change-set-created stack whose update raises the threshold and widens the \
                   cadence, leaving the alarm clean",
            stack: "ccs-alarm-widened",
            created_by: Created::ByChangeSet,
            first: Revision {
                visibility_timeout: 60,
                memory_size: 256,
                alarm: Some(Alarm {
                    statistic: "Maximum",
                    comparison: "GreaterThanOrEqualToThreshold",
                    period: 60,
                    evaluation_periods: 1,
                    threshold: json!(1),
                }),
            },
            second: Revision {
                visibility_timeout: 120,
                memory_size: 256,
                alarm: Some(Alarm {
                    statistic: "Maximum",
                    comparison: "GreaterThanOrEqualToThreshold",
                    period: 120,
                    evaluation_periods: 2,
                    threshold: json!(100),
                }),
            },
            datapoint: 50.0,
            evaluated_state: "OK",
        },
    ]
}

/// The names a row's resources are declared under, each built from the stack's own name so no
/// two rows address the same queue, worker, alarm or series.
fn queue_name(stack: &str) -> String {
    format!("{stack}-work")
}

fn worker_name(stack: &str) -> String {
    format!("{stack}-worker")
}

fn alarm_name(stack: &str) -> String {
    format!("{stack}-backlog")
}

/// The trust policy the worker's execution role carries: Lambda has to be able to assume the role
/// a function runs as.
fn trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "lambda.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// The dimension list a row's series is keyed by, as both `PutMetricAlarm$Dimensions` and
/// `MetricDatum$Dimensions` take it: the queue's own name, which is what makes the alarm an
/// alarm over THIS stack's queue.
fn dimensions(stack: &str) -> Vec<Value> {
    vec![json!({"Name": QUEUE_DIMENSION, "Value": queue_name(stack)})]
}

/// The template one revision deploys: the queue, the worker that drains it, and the alarm over
/// the worker's backlog series where the revision declares one — publishing the identities the
/// reads below address each resource by.
fn template(stack: &str, revision: &Revision) -> String {
    let mut resources = json!({
        QUEUE_ID: {
            "Type": QUEUE_TYPE,
            "Properties": {
                "QueueName": queue_name(stack),
                "VisibilityTimeout": revision.visibility_timeout,
            },
        },
        ROLE_ID: {
            "Type": ROLE_TYPE,
            "Properties": {"AssumeRolePolicyDocument": trust_policy()},
        },
        WORKER_ID: {
            "Type": FUNCTION_TYPE,
            "Properties": {
                "FunctionName": worker_name(stack),
                "Runtime": RUNTIME,
                "Handler": HANDLER,
                "Role": {"Fn::GetAtt": [ROLE_ID, "Arn"]},
                "MemorySize": revision.memory_size,
                "Code": {"ZipFile": HANDLER_SOURCE},
            },
        },
    });
    let mut outputs = json!({
        QUEUE_NAME_OUTPUT: {"Value": {"Fn::GetAtt": [QUEUE_ID, "QueueName"]}},
        QUEUE_URL_OUTPUT: {"Value": {"Ref": QUEUE_ID}},
    });
    if let Some(alarm) = &revision.alarm {
        resources[ALARM_ID] = json!({
            "Type": ALARM_TYPE,
            "Properties": {
                "AlarmName": alarm_name(stack),
                "Namespace": NAMESPACE,
                "MetricName": METRIC_NAME,
                "Dimensions": dimensions(stack),
                "Statistic": alarm.statistic,
                "ComparisonOperator": alarm.comparison,
                "Period": alarm.period,
                "EvaluationPeriods": alarm.evaluation_periods,
                "Threshold": alarm.threshold.clone(),
            },
        });
        outputs[ALARM_NAME_OUTPUT] = json!({"Value": {"Ref": ALARM_ID}});
        outputs[ALARM_ARN_OUTPUT] = json!({"Value": {"Fn::GetAtt": [ALARM_ID, "Arn"]}});
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a queue, the worker that drains it and the alarm over its backlog",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// One CloudFormation call that must answer 200.
async fn cfn(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = cloudformation(router, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudFormation {action}, got {status} with {body}"
    );
    body
}

/// Poll `DescribeChangeSet` the way a deploying tool's waiter does, and answer the status the
/// plan named `plan` SETTLED on, its execution status and the answer they were read from.
///
/// A poller of its own because neither sibling waiter can serve this suite: the one that takes a
/// plan's NAME (`cloudformation_domain_access_policy_revision::settled_change_set`) signs its
/// calls for its own Region, which addresses none of the stacks below, and the one signed for
/// this Region (`cfn_create_change_set_deploys_its_stack::settled_change_set`) addresses a single
/// hard-coded plan name, while each stack here is planned twice — once to bring it into
/// existence and once to revise it. The wait is on the CONDITION that the plan settled, looked at
/// again until it holds or [`DEADLINE`] passes.
async fn settled_plan(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    plan: &str,
) -> (String, String, String) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let described = cfn(
            router,
            case,
            "DescribeChangeSet",
            &[("StackName", stack), ("ChangeSetName", plan)],
        )
        .await;
        let status = opt_element(&described, "Status").unwrap_or_default();
        let execution = opt_element(&described, "ExecutionStatus").unwrap_or_default();
        if status == PLAN_COMPLETE || status == "FAILED" {
            return (status, execution, described);
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the plan {plan:?} of {stack:?} to settle, last saw \
             {status:?}/{execution:?} in {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Ask for a row's stack to come into existence, over the path the row states, and leave it
/// deploying.
async fn ask_for_the_create(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let body = template(row.stack, &row.first);
    match row.created_by {
        Created::ByCreateStack => {
            cfn(
                router,
                case,
                "CreateStack",
                &[
                    ("StackName", row.stack),
                    ("TemplateBody", &body),
                    ("Capabilities.member.1", CAPABILITY),
                ],
            )
            .await;
        }
        Created::ByChangeSet => {
            cfn(
                router,
                case,
                "CreateChangeSet",
                &[
                    ("StackName", row.stack),
                    ("ChangeSetName", CREATE_PLAN),
                    ("ChangeSetType", "CREATE"),
                    ("TemplateBody", &body),
                    ("Capabilities.member.1", CAPABILITY),
                ],
            )
            .await;
            let (status, execution, planned) =
                settled_plan(router, case, row.stack, CREATE_PLAN).await;
            assert_eq!(
                (status.as_str(), execution.as_str()),
                (PLAN_COMPLETE, PLAN_AVAILABLE),
                "case {case:?}: the plan must be offered for execution, got {planned}"
            );
            // A CREATE change set leaves the stack in review: "CloudFormation creates a stack
            // with a unique stack ID, but no template or resources", so nothing of the
            // declaration is deployed until the execute.
            let in_review = cfn(router, case, "DescribeStacks", &[("StackName", row.stack)]).await;
            assert_eq!(
                opt_element(&in_review, "StackStatus").as_deref(),
                Some(REVIEW_IN_PROGRESS),
                "case {case:?}: expected the stack to be in review before the execute, got \
                 {in_review}"
            );
            let absent = alarms_named(router, case, &alarm_name(row.stack)).await;
            assert!(
                absent.is_empty(),
                "case {case:?}: expected no alarm before the plan is executed, got {absent:?}"
            );
            cfn(
                router,
                case,
                "ExecuteChangeSet",
                &[("StackName", row.stack), ("ChangeSetName", CREATE_PLAN)],
            )
            .await;
        }
    }
}

/// Plan the row's second revision as a change set and execute it, leaving the stack updating.
async fn ask_for_the_update(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let body = template(row.stack, &row.second);
    cfn(
        router,
        case,
        "CreateChangeSet",
        &[
            ("StackName", row.stack),
            ("ChangeSetName", UPDATE_PLAN),
            ("ChangeSetType", "UPDATE"),
            ("TemplateBody", &body),
            ("Capabilities.member.1", CAPABILITY),
        ],
    )
    .await;
    let (status, execution, planned) = settled_plan(router, case, row.stack, UPDATE_PLAN).await;
    assert_eq!(
        (status.as_str(), execution.as_str()),
        (PLAN_COMPLETE, PLAN_AVAILABLE),
        "case {case:?}: the update's plan must be offered for execution, got {planned}"
    );
    cfn(
        router,
        case,
        "ExecuteChangeSet",
        &[("StackName", row.stack), ("ChangeSetName", UPDATE_PLAN)],
    )
    .await;
}

/// Wait for the deployment running on a row's stack to finish and assert it finished in
/// `wanted`, answering the `DescribeStacks` answer that status was read from.
async fn finished(
    router: &MultiServiceRouter,
    row: &Row,
    while_running: &[&str],
    wanted: &str,
) -> String {
    let (reached, described) = deployment_finished(router, row.stack, while_running).await;
    assert_eq!(
        reached, wanted,
        "case {:?}: expected the deployment to finish in {wanted}, got {described} with resource \
         failures {:?}",
        row.case,
        failure_reasons(router, row.stack).await
    );
    described
}

/// Every `MetricAlarms` entry `DescribeAlarms` reports for `name`.
///
/// A reader of its own, rather than a sibling suite's: the ones already here address CloudWatch
/// through a caller bound to their own Region, and this suite's resources live in the Region its
/// CloudFormation calls are signed for.
async fn alarms_named(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<Value> {
    let described = cw(
        router,
        case,
        REGION,
        "DescribeAlarms",
        &json!({"AlarmNames": [name]}),
    )
    .await;
    described["MetricAlarms"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The ONE entry `DescribeAlarms` reports for `name`, looked at again until its `StateValue` is
/// `wanted` — the state the evaluation the clock owes the alarm reaches, which that read
/// materialises.
///
/// A waiter of its own for the reason [`alarms_named`] is, and because every look also holds the
/// read to ONE entry and to a `StateValue` the model publishes, which is the half of the rule
/// about the alarm existing exactly once.
async fn settled_alarm(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &str,
) -> Value {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let reported = alarms_named(router, case, name).await;
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected exactly one MetricAlarms entry for {name:?}, got {reported:?}"
        );
        let last = reported.into_iter().next().expect("one entry");
        let state = last["StateValue"].as_str();
        assert!(
            state.is_some_and(|value| STATE_VALUE_VALUES.contains(&value)),
            "case {case:?}: expected a readable StateValue, one of {STATE_VALUE_VALUES:?}, got \
             {state:?} in {last}"
        );
        if state == Some(wanted) {
            return last;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the alarm {name:?} never reported {wanted:?}, last read {last}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Assert that CloudWatch holds `name` configured exactly as `declared` asks, over the series the
/// stack's queue keys.
fn assert_configuration(case: &str, stack: &str, alarm: &Value, declared: &Alarm) {
    for (member, expected) in [
        ("Namespace", NAMESPACE),
        ("MetricName", METRIC_NAME),
        ("Statistic", declared.statistic),
        ("ComparisonOperator", declared.comparison),
    ] {
        let held = alarm.get(member).and_then(Value::as_str);
        assert_eq!(
            held,
            Some(expected),
            "case {case:?}: expected CloudWatch to report {member} as {expected:?}, got {held:?}"
        );
    }
    for (member, expected) in [
        ("Period", i64::from(declared.period)),
        ("EvaluationPeriods", i64::from(declared.evaluation_periods)),
    ] {
        let held = alarm.get(member).and_then(Value::as_i64);
        assert_eq!(
            held,
            Some(expected),
            "case {case:?}: expected CloudWatch to report {member} as {expected}, got {held:?}"
        );
    }
    let held_threshold = alarm.get("Threshold").and_then(Value::as_f64);
    assert_eq!(
        held_threshold,
        declared.threshold.as_f64(),
        "case {case:?}: expected CloudWatch to report the declared threshold {}, got \
         {held_threshold:?}",
        declared.threshold
    );
    let held_dimensions = alarm.get("Dimensions").cloned().unwrap_or(json!([]));
    assert_eq!(
        held_dimensions,
        Value::Array(dimensions(stack)),
        "case {case:?}: expected the alarm to watch the series the stack's queue keys, got \
         {held_dimensions}"
    );
}

/// Assert that CloudWatch holds `alarm` at the ARN the stack published for it. The published
/// value has to NAME the alarm first ("The ARN format of an alarm is
/// arn:<partition>:cloudwatch:<Region>:<account-id>:alarm:<alarm-name>"), so an output the stack
/// never published cannot be compared equal to a reported ARN that is missing too.
fn assert_published_arn(
    case: &str,
    published: &BTreeMap<String, String>,
    name: &str,
    alarm: &Value,
) {
    let published_arn = published
        .get(ALARM_ARN_OUTPUT)
        .cloned()
        .unwrap_or_default();
    assert!(
        published_arn.ends_with(&format!(":alarm:{name}")),
        "case {case:?}: expected the stack to publish an ARN naming the alarm {name:?}, got \
         {published_arn:?}"
    );
    assert_eq!(
        alarm["AlarmArn"].as_str(),
        Some(published_arn.as_str()),
        "case {case:?}: expected CloudWatch to hold the alarm at the ARN the stack published \
         ({published_arn:?}), got {alarm}"
    );
}

/// Publish a row's datapoint into each of the period windows [`WINDOW_OFFSETS`] names, as the
/// worker whose backlog the alarm watches publishes it. The windows are measured against the
/// shared [`now_secs`], the epoch-seconds clock a metric's periods are anchored on.
async fn publish_the_series(router: &MultiServiceRouter, row: &Row, declared: &Alarm) {
    let period = f64::from(declared.period);
    let now = now_secs();
    let data: Vec<Value> = WINDOW_OFFSETS
        .iter()
        .map(|offset| {
            let mut datum = json!({
                "MetricName": METRIC_NAME,
                "Dimensions": dimensions(row.stack),
                "Value": row.datapoint,
                "Timestamp": now - offset * period,
            });
            if declared.period < 60 {
                datum["StorageResolution"] = json!(HIGH_RESOLUTION);
            }
            datum
        })
        .collect();
    cw(
        router,
        row.case,
        REGION,
        "PutMetricData",
        &json!({"Namespace": NAMESPACE, "MetricData": data}),
    )
    .await;
}

/// The `VisibilityTimeout` Amazon SQS holds for the queue at `url`.
async fn reported_visibility_timeout(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["VisibilityTimeout"]}),
    )
    .await;
    reported["Attributes"]["VisibilityTimeout"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Assert that the queue and the worker a revision declared are the ones their own services hold:
/// the revision really deployed, which is what makes the alarm read below a read after a
/// deployment rather than after a no-op.
async fn assert_the_queue_worker(
    router: &MultiServiceRouter,
    row: &Row,
    revision: &Revision,
    url: &str,
) {
    let case = row.case;
    let held = reported_visibility_timeout(router, case, url).await;
    assert_eq!(
        held,
        revision.visibility_timeout.to_string(),
        "case {case:?}: expected Amazon SQS to hold the declared VisibilityTimeout {}, got \
         {held:?}",
        revision.visibility_timeout
    );
    let (status, configuration) = reported_configuration(router, &worker_name(row.stack)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected AWS Lambda to hold the declared worker, got {status} with \
         {configuration}"
    );
    let memory = configuration.get("MemorySize").and_then(Value::as_i64);
    assert_eq!(
        memory,
        Some(revision.memory_size),
        "case {case:?}: expected AWS Lambda to report the declared MemorySize {}, got {memory:?}",
        revision.memory_size
    );
}

/// RULE: the alarm a stack declares is held by Amazon CloudWatch under the name the stack
/// publishes after EVERY deployment the stack settles from — the executed change set included —
/// carrying the configuration the deployed revision declares, and CloudWatch grades it by that
/// configuration.
#[tokio::test]
async fn an_executed_change_set_leaves_its_declared_alarm_in_cloudwatch() {
    let router = router();
    let rows = rows();

    // Every row's create is asked for first, so the stacks settle alongside one another rather
    // than one after the other.
    for row in &rows {
        ask_for_the_create(&router, row).await;
    }

    // ---- What the create deployed, before any revision of it. ----
    let mut queue_urls = Vec::new();
    for row in &rows {
        let case = row.case;
        let described = finished(
            &router,
            row,
            &[CREATE_IN_PROGRESS, REVIEW_IN_PROGRESS],
            CREATE_COMPLETE,
        )
        .await;
        let published = outputs_of(&described);
        let url = published
            .get(QUEUE_URL_OUTPUT)
            .cloned()
            .unwrap_or_default();
        assert!(
            !url.is_empty(),
            "case {case:?}: expected the stack to publish the queue's URL, got {described}"
        );
        assert_eq!(
            published.get(QUEUE_NAME_OUTPUT).map(String::as_str),
            Some(queue_name(row.stack).as_str()),
            "case {case:?}: expected the stack to publish the declared queue name, got \
             {published:?}"
        );
        assert_the_queue_worker(&router, row, &row.first, &url).await;
        queue_urls.push(url);

        match &row.first.alarm {
            Some(declared) => {
                let name = published
                    .get(ALARM_NAME_OUTPUT)
                    .cloned()
                    .unwrap_or_default();
                assert_eq!(
                    name,
                    alarm_name(row.stack),
                    "case {case:?}: expected the stack to publish the declared alarm name, got \
                     {published:?}"
                );
                let alarm = settled_alarm(&router, case, &name, UN_EVALUATED).await;
                assert_configuration(case, row.stack, &alarm, declared);
                assert_published_arn(case, &published, &name, &alarm);
            }
            None => {
                // A revision that declares no alarm leaves the name resolving to nothing, so the
                // entry the update's execution is about cannot have been there already.
                let reported = alarms_named(&router, case, &alarm_name(row.stack)).await;
                assert!(
                    reported.is_empty(),
                    "case {case:?}: expected no alarm while no revision declared one, got \
                     {reported:?}"
                );
            }
        }
    }

    // ---- The revision, planned as a change set and executed. ----
    for row in &rows {
        ask_for_the_update(&router, row).await;
    }

    for (row, url) in rows.iter().zip(queue_urls.iter()) {
        let case = row.case;
        let described = finished(
            &router,
            row,
            &[UPDATE_IN_PROGRESS, UPDATE_CLEANUP_IN_PROGRESS],
            UPDATE_COMPLETE,
        )
        .await;
        assert_the_queue_worker(&router, row, &row.second, url).await;

        let declared = row
            .second
            .alarm
            .as_ref()
            .expect("every row's second revision declares the alarm");
        let published = outputs_of(&described);
        let name = published
            .get(ALARM_NAME_OUTPUT)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            name,
            alarm_name(row.stack),
            "case {case:?}: expected the updated stack to publish the declared alarm name, got \
             {published:?}"
        );

        // THE ISSUE'S OWN OBSERVABLE: the alarm the executed change set deployed EXISTS, with
        // the configuration that revision declared.
        let alarm = settled_alarm(&router, case, &name, UN_EVALUATED).await;
        assert_configuration(case, row.stack, &alarm, declared);
        assert_published_arn(case, &published, &name, &alarm);

        // ...and it is GRADED by that configuration: the backlog the worker publishes drives the
        // state the revision's own threshold and comparison imply, which is the state
        // [`settled_alarm`] is asked for and gives up on at its own deadline.
        publish_the_series(&router, row, declared).await;
        let evaluated = settled_alarm(&router, case, &name, row.evaluated_state).await;
        let reason = evaluated["StateReason"].as_str().unwrap_or_default();
        assert!(
            !reason.is_empty(),
            "case {case:?}: expected the evaluated state to carry its own explanation, got \
             {evaluated}"
        );
    }
}
