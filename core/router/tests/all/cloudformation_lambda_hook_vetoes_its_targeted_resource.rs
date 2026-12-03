// SPDX-License-Identifier: CC0-1.0

//! What an activated `AWS::CloudFormation::LambdaHook` does to the resources of the stack
//! operations it targets — through the WHOLE mounted service set, the one
//! `core/router/src/lib.rs` assembles for the binary.
//!
//! The RULE under test: **a CloudFormation Hook that is ENABLED is INVOKED at the invocation
//! point its own filters target, for every resource action of a stack its stack filters admit,
//! and the Hook's verdict decides what becomes of that action — a `FAIL`-mode Hook whose
//! handler refuses the target fails that action, so a resource vetoed at `PRE_PROVISION` is
//! never created in the service that owns it, while a `WARN`-mode refusal lets the operation
//! continue. Both halves of each invocation are recorded on the TARGETED resource's own stack
//! events: `HookStatus` `HOOK_IN_PROGRESS` as the Hook is invoked and `HOOK_COMPLETE_SUCCEEDED`
//! / `HOOK_COMPLETE_FAILED` when it has answered, each carrying `HookType` (the Hook's type
//! name), `HookInvocationPoint`, `HookInvocationId`, `HookFailureMode` and — on the answer —
//! the `HookStatusReason` the handler reported.**
//!
//! Four crates have to agree for that to hold: CloudFormation activates the Hook and drives
//! the deployment it judges, IAM holds the two roles the estate is written with, Lambda RUNS
//! the handler whose answer is the verdict, and Amazon SQS is where the judged resource is
//! created — or is not, which is the half of the rule only the owning service can answer. So no
//! single-service suite can ask it. What the neighbours pin and this one does not repeat:
//! `service-…-cloudformation/tests/all/hook_resource_return_values` pins what a declared Hook
//! PUBLISHES, and `all/sns_sqs_pipeline_absent_queue_refusal` pins Amazon SQS's own refusal of
//! a queue the account does not hold.
//!
//! The rows differ along what the rule generalises over: the handler's VERDICT on the resource
//! (it passes the declaration, it refuses it), the Hook's `FailureMode` (`FAIL`, which stops
//! provisioning, and `WARN`, which does not), and whether the Hook's `StackFilters` admit the
//! stack at all (a stack no activated Hook names is deployed with no invocation and no Hook
//! event). Every expected value is computed here from what the row declares, except the
//! handler's own sentence, which is read back from the events it was reported on.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_apigatewayv2_resources::cloudformation;
use crate::cloudformation_firehose_stream_stabilisation::stack_status;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::query_wire::{elements, members_of, opt_element, outputs_of};
use crate::sns_sqs_pipeline_absent_queue_refusal::{
    sqs_answer, sqs_ok, Dialect, AWS_SENTENCE, NON_EXISTENT_QUEUE_REPORT, QUERY_ERROR_HEADER,
    QUEUE_DOES_NOT_EXIST, REFUSAL_STATUS,
};

/// The `StackStatus` a create reports while it runs, the one a completed create reports, and
/// the one a create whose resource failed settles in.
const CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
const ROLLBACK_IN_PROGRESS: &str = "ROLLBACK_IN_PROGRESS";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The `ResourceStatus` the judged resource reports when its create went through, and the one
/// it reports when a Hook stopped it.
const RESOURCE_CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const RESOURCE_CREATE_FAILED: &str = "CREATE_FAILED";

/// The `HookStatus` values of the model's enum this suite asserts
/// (`smithy_query(query="shape", shape="HookStatus")`: HOOK_IN_PROGRESS |
/// HOOK_COMPLETE_SUCCEEDED | HOOK_COMPLETE_FAILED | HOOK_FAILED).
const HOOK_IN_PROGRESS: &str = "HOOK_IN_PROGRESS";
const HOOK_COMPLETE_SUCCEEDED: &str = "HOOK_COMPLETE_SUCCEEDED";
const HOOK_COMPLETE_FAILED: &str = "HOOK_COMPLETE_FAILED";

/// The one value of the model's `HookInvocationPoint` enum, and the two of its
/// `HookFailureMode` enum.
const PRE_PROVISION: &str = "PRE_PROVISION";
const FAIL: &str = "FAIL";
const WARN: &str = "WARN";

/// The stack the Hook estate is deployed as, and the logical ids it declares.
const ESTATE_STACK: &str = "xsvc-hook-estate";
const COUNTER_QUEUE: &str = "CounterQueue";
const HANDLER_ROLE: &str = "HandlerRole";
const HANDLER_FUNCTION: &str = "Handler";
const HOOK_ROLE: &str = "HookRole";
const VETO_HOOK: &str = "VetoHook";
const WARNING_HOOK: &str = "WarningHook";

/// The keys the estate publishes its identifiers under.
const FUNCTION_NAME_OUTPUT: &str = "HandlerFunctionName";
const COUNTER_QUEUE_OUTPUT: &str = "CounterQueueUrl";
const VETO_HOOK_ARN_OUTPUT: &str = "VetoHookArn";
const WARNING_HOOK_ARN_OUTPUT: &str = "WarningHookArn";

/// The type names the two Hooks are activated under — their `Alias`, "the type name alias for
/// the Hook … in the form `Private::Hook::MyCustomHook`", which is the `HookType` their events
/// carry.
const VETO_HOOK_TYPE: &str = "Private::Sqs::VetoQueueName";
const WARNING_HOOK_TYPE: &str = "Private::Sqs::WarnQueueName";

/// The logical id every target stack declares its one judged resource under, and the type that
/// resource is — which is also the only type the two Hooks' `TargetFilters` name.
const QUEUE: &str = "Queue";
const QUEUE_TYPE: &str = "AWS::SQS::Queue";

/// The function name the estate's handler is deployed under.
const HANDLER_NAME: &str = "xsvc-hook-handler";

/// The AWS-managed policy the handler's execution role is written with, which grants the run
/// the log calls its output travels through.
const BASIC_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// The service principal a Hook's execution role is trusted by: CloudFormation invokes a
/// Lambda Hook's handler as the Hooks service.
const HOOKS_PRINCIPAL: &str = "hooks.cloudformation.amazonaws.com";

/// How long one invocation is given, as the handler's own `Timeout`: well past what a run needs
/// on any host, because what is under test is the verdict and not how fast an interpreter gets
/// through a handler.
const HANDLER_TIMEOUT: u64 = 120;

/// The environment variable the handler reads the counter queue's url out of.
const COUNTER_QUEUE_VARIABLE: &str = "COUNTER_QUEUE_URL";

/// The prefix the handler refuses a queue name for, and the sentence it reports when it does.
///
/// The handler's own policy, not CloudFormation's: what the suite asserts about it is that the
/// sentence reaches the event as the `HookStatusReason`, so it is written once here and
/// computed per row below.
const REFUSED_PREFIX: &str = "deny-";

/// How long this suite waits for work the clock owes — a stack's resources coming up, a create
/// settling into its terminal status, and the log line a Hook's run leaves behind — and how
/// long it hands the runtime back between two looks.
///
/// Generous slack over the spans the services here choose: a row fails only when the work did
/// not happen at all, so a loaded host cannot decide the outcome. The wait is on the CONDITION
/// every time, and all the deadline is for is that the wait TERMINATES.
const WAIT: Duration = Duration::from_secs(120);
/// See [`WAIT`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the estate deploys: it reads the declaration it is being asked about out of the
/// invocation request — `requestData.targetModel.resourceProperties`, which is where a Lambda
/// Hook's handler finds the target's model — records ONE message per invocation into the
/// counter queue with the AWS SDK its runtime supplies, under its execution role, and answers
/// the `hookStatus` its own policy reaches.
const JUDGING_HANDLER: &str = r#"
import os

import boto3

QUEUES = boto3.client("sqs")


def handler(event, context):
    declared = event["requestData"]["targetModel"]["resourceProperties"]
    name = declared.get("QueueName", "")
    QUEUES.send_message(QueueUrl=os.environ["COUNTER_QUEUE_URL"], MessageBody=name)
    if name.startswith("deny-"):
        return {
            "hookStatus": "FAILED",
            "errorCode": "NonCompliant",
            "message": "queue name " + name + " is not compliant",
        }
    return {"hookStatus": "SUCCESS", "message": "queue name " + name + " is compliant"}
"#;

/// What the handler reports about `queue_name`, computed here the way the handler computes it,
/// so the expected `HookStatusReason` of a row is derived from what that row declares.
fn reported_sentence(queue_name: &str) -> String {
    match queue_name.starts_with(REFUSED_PREFIX) {
        true => format!("queue name {queue_name} is not compliant"),
        false => format!("queue name {queue_name} is compliant"),
    }
}

/// One row: the stack deployed, the queue name it declares, and what the rule says becomes of
/// both.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue_name: &'static str,
    /// The `HookType` the invocation against the queue is recorded under, or `None` for a stack
    /// no activated Hook's `StackFilters` admit — which is judged by nothing at all.
    hook_type: Option<&'static str>,
    /// The `HookStatus` sequence the queue's own events carry for that Hook.
    hook_statuses: &'static [&'static str],
    /// The `HookFailureMode` those events carry.
    failure_mode: Option<&'static str>,
    /// The status the create settles in, and whether the queue exists in Amazon SQS afterwards.
    stack_status: &'static str,
    queue_exists: bool,
}

/// Every row: the two verdicts under a `FAIL`-mode Hook, a refusal under a `WARN`-mode one, and
/// a stack outside every Hook's stack filters.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a compliant resource under a FAIL-mode Hook",
            stack: "xsvc-hook-allow",
            queue_name: "allow-xsvc-hook-queue",
            hook_type: Some(VETO_HOOK_TYPE),
            hook_statuses: &[HOOK_IN_PROGRESS, HOOK_COMPLETE_SUCCEEDED],
            failure_mode: Some(FAIL),
            stack_status: CREATE_COMPLETE,
            queue_exists: true,
        },
        Row {
            case: "a non-compliant resource under a FAIL-mode Hook",
            stack: "xsvc-hook-deny",
            queue_name: "deny-xsvc-hook-queue",
            hook_type: Some(VETO_HOOK_TYPE),
            hook_statuses: &[HOOK_IN_PROGRESS, HOOK_COMPLETE_FAILED],
            failure_mode: Some(FAIL),
            stack_status: ROLLBACK_COMPLETE,
            queue_exists: false,
        },
        Row {
            case: "a non-compliant resource under a WARN-mode Hook",
            stack: "xsvc-hook-warn",
            queue_name: "deny-xsvc-hook-warned-queue",
            hook_type: Some(WARNING_HOOK_TYPE),
            hook_statuses: &[HOOK_IN_PROGRESS, HOOK_COMPLETE_FAILED],
            failure_mode: Some(WARN),
            stack_status: CREATE_COMPLETE,
            queue_exists: true,
        },
        Row {
            case: "a stack no Hook's StackFilters admit",
            stack: "xsvc-hook-unfiltered",
            queue_name: "deny-xsvc-hook-unjudged-queue",
            hook_type: None,
            hook_statuses: &[],
            failure_mode: None,
            stack_status: CREATE_COMPLETE,
            queue_exists: true,
        },
    ]
}

/// The trust policy a Lambda execution role needs, for the principal `service`.
fn trust_policy(service: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": service},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// The ONE Hook declaration of the estate: the handler whose answer is its verdict, the role it
/// is invoked under, what a refusal does to the operation, and the filters that decide which
/// resource action of which stack it runs for.
fn hook(alias: &str, failure_mode: &str, stacks: &[&str]) -> Value {
    json!({
        "Type": "AWS::CloudFormation::LambdaHook",
        "Properties": {
            "Alias": alias,
            "LambdaFunction": {"Fn::GetAtt": [HANDLER_FUNCTION, "Arn"]},
            "ExecutionRole": {"Fn::GetAtt": [HOOK_ROLE, "Arn"]},
            "FailureMode": failure_mode,
            "HookStatus": "ENABLED",
            "TargetOperations": ["RESOURCE"],
            "TargetFilters": {
                "Actions": ["CREATE"],
                "InvocationPoints": [PRE_PROVISION],
                "TargetNames": [QUEUE_TYPE],
            },
            "StackFilters": {
                "FilteringCriteria": "ALL",
                "StackNames": {"Include": stacks},
            },
        },
    })
}

/// The Hook estate: the handler, the two roles it needs, and the two Hooks — one `FAIL`-mode
/// over the two stacks it judges and one `WARN`-mode over the stack whose refusal must not stop
/// anything.
fn estate_template(vetoed: &[&str], warned: &[&str]) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            COUNTER_QUEUE: {"Type": QUEUE_TYPE},
            HANDLER_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust_policy("lambda.amazonaws.com"),
                    "ManagedPolicyArns": [BASIC_EXECUTION_POLICY],
                    "Policies": [{
                        "PolicyName": "record-each-invocation",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": "sqs:SendMessage",
                                "Resource": {"Fn::GetAtt": [COUNTER_QUEUE, "Arn"]},
                            }],
                        },
                    }],
                },
            },
            HANDLER_FUNCTION: {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": HANDLER_NAME,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": [HANDLER_ROLE, "Arn"]},
                    "Timeout": HANDLER_TIMEOUT,
                    "Environment": {
                        "Variables": {COUNTER_QUEUE_VARIABLE: {"Ref": COUNTER_QUEUE}},
                    },
                    "Code": {"ZipFile": JUDGING_HANDLER},
                },
            },
            HOOK_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust_policy(HOOKS_PRINCIPAL),
                    "Policies": [{
                        "PolicyName": "invoke-the-handler",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": "lambda:InvokeFunction",
                                "Resource": {"Fn::GetAtt": [HANDLER_FUNCTION, "Arn"]},
                            }],
                        },
                    }],
                },
            },
            VETO_HOOK: hook(VETO_HOOK_TYPE, FAIL, vetoed),
            WARNING_HOOK: hook(WARNING_HOOK_TYPE, WARN, warned),
        },
        "Outputs": {
            FUNCTION_NAME_OUTPUT: {"Value": {"Ref": HANDLER_FUNCTION}},
            COUNTER_QUEUE_OUTPUT: {"Value": {"Ref": COUNTER_QUEUE}},
            VETO_HOOK_ARN_OUTPUT: {"Value": {"Fn::GetAtt": [VETO_HOOK, "HookArn"]}},
            WARNING_HOOK_ARN_OUTPUT: {"Value": {"Fn::GetAtt": [WARNING_HOOK, "HookArn"]}},
        },
    })
    .to_string()
}

/// The template one row deploys: the single resource the Hooks judge.
fn target_template(queue_name: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            QUEUE: {"Type": QUEUE_TYPE, "Properties": {"QueueName": queue_name}},
        },
    })
    .to_string()
}

/// `CreateStack` for `stack`, which must be accepted.
async fn create_stack(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) {
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", body),
            // The estate declares IAM roles, which a create acknowledges before
            // CloudFormation provisions them.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack for {stack:?}, got {status} with \
         {answered}"
    );
}

/// Poll `stack` until its create has settled, in whatever status it settled in: the transitions
/// on the way — and the rollback a failed create owes — are owed on the stack's own clock, so
/// this waits for the CONDITION rather than for a span.
async fn wait_past_the_create(router: &MultiServiceRouter, stack: &str) -> (String, String) {
    let giving_up_at = Instant::now() + WAIT;
    let mut last = stack_status(router, stack).await;
    while (last.0 == CREATE_IN_PROGRESS || last.0 == ROLLBACK_IN_PROGRESS)
        && Instant::now() < giving_up_at
    {
        tokio::time::sleep(LOOK_AGAIN).await;
        last = stack_status(router, stack).await;
    }
    last
}

/// Every event `stack` has recorded, each as the `<member>` block it was serialised in, newest
/// first — paged to the end, so an event of an earlier page is not missed.
async fn stack_events(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut next: Option<String> = None;
    // One page per declared resource and then some: the walk records a bounded number of
    // events per resource, so this cannot run away.
    for _ in 0..32 {
        let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
        if let Some(token) = next.as_deref() {
            members.push(("NextToken", token));
        }
        let (status, body) = cloudformation(router, "DescribeStackEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents for {stack:?}, got \
             {status} with {body}"
        );
        collected.extend(members_of(&body).into_iter().map(ToString::to_string));
        next = opt_element(&body, "NextToken");
        if next.is_none() {
            return collected;
        }
    }
    collected
}

/// The events of `stack` that report a Hook invocation against the resource `logical_id`,
/// OLDEST first — which is the order the invocation happened in. An event carrying a `HookType`
/// is one that reports an invocation; every other event of the resource reports a transition
/// of it.
fn hook_events(events: &[String], logical_id: &str) -> Vec<String> {
    let mut selected: Vec<String> = events
        .iter()
        .filter(|event| {
            member(event, "LogicalResourceId") == logical_id
                && !member(event, "HookType").is_empty()
        })
        .cloned()
        .collect();
    selected.reverse();
    selected
}

/// One member of an event, or the empty string for an event that carries none.
fn member(event: &str, name: &str) -> String {
    elements(event, name).into_iter().next().unwrap_or_default()
}

/// Whether `value` is a `HookInvocationId`: the modelled 36-character 8-4-4-4-12 lowercase-hex
/// uuid (`HookInvocationId`, `len 36`,
/// `pattern ^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`).
fn is_invocation_id(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(length, group)| {
                group.len() == *length
                    && group.chars().all(|digit| matches!(digit, '0'..='9' | 'a'..='f'))
            })
}

/// How many times the handler has recorded an invocation about `queue_name` into the counter
/// queue: ONE message per run, written by the handler itself with the SDK its runtime supplies,
/// so this is how many times the Hook was really invoked about that resource.
///
/// Every message read is taken off the queue and tallied into `seen`, so a message is counted
/// exactly once however many reads it takes for one to arrive.
async fn record_invocations(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    seen: &mut BTreeMap<String, usize>,
) {
    let answered = sqs_ok(
        router,
        case,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
    for message in messages {
        let body = message["Body"].as_str().unwrap_or_default().to_string();
        *seen.entry(body).or_default() += 1;
        if let Some(receipt) = message["ReceiptHandle"].as_str() {
            sqs_ok(
                router,
                case,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": receipt}),
            )
            .await;
        }
    }
}

/// Read the counter queue again until the handler has recorded an invocation about `queue_name`,
/// tallying everything it recorded: the run and the message it writes are owed on the
/// invocation's own clock, so this waits for that CONDITION.
async fn awaited_invocations(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    queue_name: &str,
    seen: &mut BTreeMap<String, usize>,
) {
    let giving_up_at = Instant::now() + WAIT;
    while !seen.contains_key(queue_name) && Instant::now() < giving_up_at {
        record_invocations(router, case, url, seen).await;
        if seen.contains_key(queue_name) {
            return;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Whether Amazon SQS holds a queue under `queue_name`, as the answer to `GetQueueUrl` — the
/// one name-addressed call, and the read that says whether the resource a Hook judged was
/// really created.
///
/// A queue the account does not hold is refused in Amazon SQS's own words, which this asserts
/// through the sibling suite's readings of that refusal
/// ([`crate::sns_sqs_pipeline_absent_queue_refusal`]) rather than a second copy of them — so a
/// missing queue is never mistaken for some other failure. The call is made in the
/// query-compatible dialect, which is what reports the legacy `Error.Code` a client branches
/// on beside the modelled class.
async fn queue_exists(router: &MultiServiceRouter, case: &str, queue_name: &str) -> bool {
    let (status, headers, answered) = sqs_answer(
        router,
        "GetQueueUrl",
        &json!({"QueueName": queue_name}),
        Dialect::QueryCompatible,
    )
    .await;
    if status == 200 {
        let url = answered
            .get("QueueUrl")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            url.ends_with(queue_name),
            "case {case:?}: expected the resolved url to address {queue_name:?}, got {answered}"
        );
        return true;
    }
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS} for a queue the account does not hold, \
         got {status} with {answered}"
    );
    assert!(
        answered.to_string().contains(QUEUE_DOES_NOT_EXIST),
        "case {case:?}: expected the {QUEUE_DOES_NOT_EXIST} class, got {answered}"
    );
    assert_eq!(
        headers
            .get(QUERY_ERROR_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(NON_EXISTENT_QUEUE_REPORT),
        "case {case:?}: expected the legacy query code beside that class, got {headers:?}"
    );
    assert_eq!(
        answered.get("message").and_then(Value::as_str),
        Some(AWS_SENTENCE),
        "case {case:?}: expected Amazon SQS's own sentence {AWS_SENTENCE:?}, got {answered}"
    );
    false
}

/// RULE: an ENABLED Hook is invoked at the point its filters target for every resource action
/// of a stack its stack filters admit, its verdict decides that action per its `FailureMode`,
/// and both halves of each invocation are recorded on the targeted resource's own stack events.
#[tokio::test]
async fn an_activated_lambda_hook_judges_every_targeted_resource_action() {
    let router = emulator();
    let rows = rows();
    let vetoed: Vec<&str> = rows
        .iter()
        .filter(|row| row.hook_type == Some(VETO_HOOK_TYPE))
        .map(|row| row.stack)
        .collect();
    let warned: Vec<&str> = rows
        .iter()
        .filter(|row| row.hook_type == Some(WARNING_HOOK_TYPE))
        .map(|row| row.stack)
        .collect();

    // 1. The Hook estate itself deploys: the handler, its roles and the two Hooks.
    let estate = estate_template(&vetoed, &warned);
    create_stack(&router, "the Hook estate", ESTATE_STACK, &estate).await;
    let (settled, described) = wait_past_the_create(&router, ESTATE_STACK).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case \"the Hook estate\": expected the estate to reach {CREATE_COMPLETE}, got \
         {described} with resource reasons {:?}",
        elements(&described, "StackStatusReason")
    );
    let published = outputs_of(&described);
    let function = published
        .get(FUNCTION_NAME_OUTPUT)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        function, HANDLER_NAME,
        "case \"the Hook estate\": expected the handler to be deployed under its declared name, \
         got {published:?}"
    );
    let counter = published
        .get(COUNTER_QUEUE_OUTPUT)
        .cloned()
        .unwrap_or_default();
    assert!(
        counter.starts_with("http"),
        "case \"the Hook estate\": expected the counter queue's url, got {published:?}"
    );
    // Every invocation the handler records, tallied by the resource it was about, taken off the
    // counter queue as it arrives.
    let mut recorded: BTreeMap<String, usize> = BTreeMap::new();
    for (key, alias) in [
        (VETO_HOOK_ARN_OUTPUT, VETO_HOOK_TYPE),
        (WARNING_HOOK_ARN_OUTPUT, WARNING_HOOK_TYPE),
    ] {
        let arn = published.get(key).cloned().unwrap_or_default();
        assert!(
            arn.ends_with(&format!("type/hook/{}", alias.replace("::", "-"))),
            "case \"the Hook estate\": expected {key} to be the registry ARN of {alias}, got \
             {published:?}"
        );
    }

    for row in &rows {
        let case = row.case;

        // 2. The stack the Hooks judge is deployed, and settles in the status the verdict and
        //    the failure mode leave it in.
        create_stack(&router, case, row.stack, &target_template(row.queue_name)).await;
        let (settled, described) = wait_past_the_create(&router, row.stack).await;
        let events = stack_events(&router, case, row.stack).await;
        assert_eq!(
            settled, row.stack_status,
            "case {case:?}: expected the stack to settle in {}, got {described} with event \
             reasons {:?}",
            row.stack_status,
            events
                .iter()
                .map(|event| member(event, "ResourceStatusReason"))
                .filter(|reason| !reason.is_empty())
                .collect::<Vec<String>>()
        );

        // 3. The HOOK EVENTS of the judged resource: the sequence the invocation recorded, each
        //    carrying the Hook's own members. A stack no Hook's `StackFilters` admit is judged
        //    by nothing, which is the empty sequence.
        let invocation = hook_events(&events, QUEUE);
        let statuses: Vec<String> = invocation
            .iter()
            .map(|event| member(event, "HookStatus"))
            .collect();
        assert_eq!(
            statuses,
            row.hook_statuses
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<String>>(),
            "case {case:?}: expected the HookStatus sequence {:?} for {QUEUE}, got {statuses:?} \
             from {invocation:?}",
            row.hook_statuses
        );
        let mut invocation_ids: Vec<String> = Vec::new();
        for event in &invocation {
            let status = member(event, "HookStatus");
            // Only the Hook whose own filters admit this stack ran against the resource.
            assert_eq!(
                member(event, "HookType").as_str(),
                row.hook_type.unwrap_or_default(),
                "case {case:?}: expected the {status} event to be the admitted Hook's, got \
                 {event}"
            );
            assert_eq!(
                member(event, "HookInvocationPoint"),
                PRE_PROVISION,
                "case {case:?}: expected the {status} event at {PRE_PROVISION}, got {event}"
            );
            assert_eq!(
                member(event, "HookFailureMode"),
                row.failure_mode.unwrap_or_default(),
                "case {case:?}: expected the Hook's own failure mode on the {status} event, got \
                 {event}"
            );
            assert_eq!(
                member(event, "ResourceType"),
                QUEUE_TYPE,
                "case {case:?}: expected the {status} event to be about the judged resource, got \
                 {event}"
            );
            let invocation_id = member(event, "HookInvocationId");
            assert!(
                is_invocation_id(&invocation_id),
                "case {case:?}: expected a 36-character uuid HookInvocationId on the {status} \
                 event, got {invocation_id:?}"
            );
            invocation_ids.push(invocation_id);
        }
        assert!(
            invocation_ids.windows(2).all(|pair| pair[0] == pair[1]),
            "case {case:?}: expected both events of ONE invocation to carry one \
             HookInvocationId, got {invocation_ids:?}"
        );
        // ...and the ANSWER carries what the handler reported, which is the handler's own
        // sentence about the name it was handed.
        if let Some(answer) = invocation.last() {
            assert_eq!(
                member(answer, "HookStatusReason"),
                reported_sentence(row.queue_name),
                "case {case:?}: expected the handler's own sentence as the HookStatusReason, got \
                 {answer}"
            );
        }

        // 4. What became of the judged resource: a Hook that stopped it is NAMED on its failed
        //    event, and a resource nothing stopped is created.
        let resource_events: BTreeMap<String, String> = events
            .iter()
            .filter(|event| member(event, "LogicalResourceId") == QUEUE)
            .filter(|event| member(event, "HookType").is_empty())
            .map(|event| {
                (
                    member(event, "ResourceStatus"),
                    member(event, "ResourceStatusReason"),
                )
            })
            .collect();
        if row.queue_exists {
            assert!(
                resource_events.contains_key(RESOURCE_CREATE_COMPLETE),
                "case {case:?}: expected the resource to be created, got {resource_events:?}"
            );
        } else {
            let reason = resource_events
                .get(RESOURCE_CREATE_FAILED)
                .cloned()
                .unwrap_or_default();
            assert!(
                reason.contains(row.hook_type.unwrap_or_default()),
                "case {case:?}: expected the {RESOURCE_CREATE_FAILED} reason to name the Hook \
                 that stopped the resource, got {resource_events:?}"
            );
            assert!(
                !resource_events.contains_key(RESOURCE_CREATE_COMPLETE),
                "case {case:?}: a vetoed resource is never created, got {resource_events:?}"
            );
        }

        // 5. And the owning service agrees: the queue exists exactly where no FAIL-mode Hook
        //    refused it, which is the half of the rule only Amazon SQS can answer.
        assert_eq!(
            queue_exists(&router, case, row.queue_name).await,
            row.queue_exists,
            "case {case:?}: expected Amazon SQS to hold the queue={}",
            row.queue_exists
        );

        // 6. The Hook ran EXACTLY ONCE about that resource action, which the handler's own
        //    record of each invocation is the evidence of.
        if row.hook_type.is_some() {
            awaited_invocations(&router, case, &counter, row.queue_name, &mut recorded).await;
        } else {
            // A stack no Hook admits is judged by nothing, so there is nothing to wait for:
            // what is asserted is that the handler never ran about it at all.
            record_invocations(&router, case, &counter, &mut recorded).await;
        }
        assert_eq!(
            recorded.get(row.queue_name).copied().unwrap_or_default(),
            usize::from(row.hook_type.is_some()),
            "case {case:?}: expected one invocation per targeted resource action, got \
             {recorded:?}"
        );
    }

    // The estate's own resources were never judged by the Hooks it activates: a Hook does not
    // exist until the stack that declares it has created it, and these stacks are not among
    // the ones its StackFilters admit.
    let estate_events = stack_events(&router, "the Hook estate", ESTATE_STACK).await;
    let judged: Vec<String> = estate_events
        .iter()
        .map(|event| member(event, "HookType"))
        .filter(|hook_type| !hook_type.is_empty())
        .collect();
    assert!(
        judged.is_empty(),
        "case \"the Hook estate\": expected no Hook invocation on the estate's own resources, \
         got {judged:?}"
    );
}
