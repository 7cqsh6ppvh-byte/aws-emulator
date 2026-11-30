// SPDX-License-Identifier: CC0-1.0

//! An EventBridge rule's Lambda target is invoked exactly where the FUNCTION's own
//! resource-based policy admits the invocation for the invoking rule — driven against the
//! emulator a client STARTS, and observed at the handler's own side effect: a marker it
//! forwards to an Amazon SQS queue.
//!
//! RULE: **"for Lambda and Amazon SNS resources, EventBridge relies on resource-based policies"
//! (`PutTargets`), so a matched rule hands its event to its Lambda target only while that
//! function's policy allows `events.amazonaws.com` `lambda:InvokeFunction` on it for the rule
//! that matched: a function whose policy says nothing about that principal is not invoked at
//! all, and the SAME unchanged rule, target and pattern invoke it on the NEXT matching event
//! once `AddPermission` has granted it.** The handler then really runs, which is what tells a
//! client "correctly refused for lack of permission" from "nothing is ever invoked".
//!
//! The rows differ along what the rule generalises over: the FORM the grant takes when it is
//! added — unscoped, scoped by `aws:SourceArn` to the invoking rule, and scoped to ANOTHER rule
//! of the same bus, which grants this delivery nothing. Each row drives the same two legs,
//! before and after its own grant, so the "no invocation" half is read against a leg that DID
//! invoke rather than against a bare quiet window.
//!
//! What the sibling suites own and this one does not repeat: the whole table of policy shapes a
//! handover is decided by (`crate::events_lambda_target_resource_policy`), and the same gate on
//! a router assembled inside the test process
//! (`service-com-amazonaws-eventbridge-awsevents/tests/all/lambda_target_invoke_permission_gate.rs`).
//! What only this suite reaches is that gate on the emulator a client RUNS: the credentials are
//! verified, each call arrives over its own TLS connection, the invocation is dispatched by the
//! binary's own runtime through the emulator's callback, and the handler's write is made by a
//! guest the binary ran — so a chain that holds in process and not on the started emulator is a
//! failure a test reports rather than one only a client sees.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{deployed, output, Started};

/// The stack this suite deploys, and the names it declares.
const STACK: &str = "started-lambda-invoke-gate";
const SINK: &str = "started-lambda-invoke-gate-markers";

/// The `source` and `detail-type` every event this suite publishes carries, and the `state` the
/// rule's pattern admits — a custom source, so nothing but this suite's own publications can
/// match it. Each row publishes under a source of its OWN (`SOURCE`-`<row>`), so the rule a row
/// installs is the only rule in the account that admits that row's events.
const SOURCE: &str = "com.demo.started-invoke-gate";
const DETAIL_TYPE: &str = "Backup Job State Change";
const MATCHED_STATE: &str = "COMPLETED";

/// The service principal EventBridge invokes a target as, and the call it makes on a function.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The id the one statement a row adds is written under, and the id of the control grant a row
/// whose own grant admits nothing adds afterwards.
const STATEMENT_ID: &str = "AllowEventBridgeInvoke";
const CONTROL_STATEMENT_ID: &str = "AllowThisRule";

/// The rule a grant scoped to ANOTHER rule names. It need not exist: `aws:SourceArn` is a value
/// a statement is written against, not a resource the policy resolves.
const ANOTHER_RULE: &str = "started-invoke-gate-some-other-rule";

/// The managed policy the handler's execution role carries beside the grant it needs for its
/// own write, as AWS's own instructions have a client provision a handler's role.
const BASIC_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// How long the function's own provisioning window and each admitted delivery are waited for,
/// how long a queue nothing must reach is watched, and how often either is looked at. Each is
/// generous: nothing here measures how fast the host runs.
const WORK_DEADLINE: Duration = Duration::from_secs(120);
const QUIET_WINDOW: Duration = Duration::from_secs(3);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long one receive waits for a marker to show up: the LONG POLL a consumer waiting for
/// the handler's write makes (ten seconds, the value a client watching for it polls with, and
/// half the twenty `WaitTimeSeconds` publishes as its maximum), and the short one a window
/// that must stay quiet looks with, so that window is the span it says it is rather than one
/// poll long.
const LONG_POLL_SECONDS: i64 = 10;
/// See [`LONG_POLL_SECONDS`].
const SHORT_POLL_SECONDS: i64 = 1;

/// The handler the stack declares inline: it forwards the invoking event's own
/// `detail.backupJobId` to the queue the same stack declares, which is the only way this suite
/// learns the function ran at all. The queue is addressed by NAME through that service's own
/// `GetQueueUrl`, so the source is told no address.
const FORWARDING_SOURCE: &str = r#"
import json

import boto3


def lambda_handler(event, context):
    client = boto3.client("sqs")
    url = client.get_queue_url(QueueName="SINK_NAME")["QueueUrl"]
    marker = event["detail"]["backupJobId"]
    client.send_message(QueueUrl=url, MessageBody=json.dumps({"marker": marker}))
    return {"forwarded": marker}
"#;

/// One signed call dialled and addressed at the emulator's own authority — the position a
/// client configured with this emulator's `endpoint_url` is in.
fn addressed(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, String) {
    emulator
        .call_at(
            &emulator.authority(),
            signing_name,
            method,
            path,
            headers,
            body,
        )
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the emulator must answer {signing_name} {method} {path}: \
                 {error}; its log:\n{}",
                emulator.log()
            )
        })
}

/// One `X-Amz-Target` RPC call that must answer 200.
fn rpc(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let (status, text) = addressed(
        emulator,
        case,
        signing_name,
        "POST",
        "/",
        &[("content-type", content_type), ("x-amz-target", target)],
        body.to_string().into_bytes(),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {text}; the \
         emulator's log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// One EventBridge call that must answer 200.
fn events(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// A string member of a JSON answer, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// The template this suite deploys: the queue every handler forwards to, the execution role
/// that admits that write, and one function per row — each with NO invoke permission at all, so
/// what changes between a row's two legs is only the function's own policy.
fn template() -> String {
    let role = json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "AssumeRolePolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": "lambda.amazonaws.com" },
                    "Action": "sts:AssumeRole",
                }],
            },
            "ManagedPolicyArns": [BASIC_EXECUTION_POLICY],
            "Policies": [{
                "PolicyName": "forward-the-marker",
                "PolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Action": ["sqs:SendMessage", "sqs:GetQueueUrl"],
                        "Resource": { "Fn::GetAtt": ["Sink", "Arn"] },
                    }],
                },
            }],
        },
    });
    let function = |name: &str| {
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": name,
                "Role": { "Fn::GetAtt": ["HandlerRole", "Arn"] },
                "Runtime": "python3.12",
                "Handler": "index.lambda_handler",
                "Timeout": 30,
                "Code": { "ZipFile": FORWARDING_SOURCE.replace("SINK_NAME", SINK) },
            },
        })
    };
    let mut resources = json!({
        "Sink": { "Type": "AWS::SQS::Queue", "Properties": { "QueueName": SINK } },
        "HandlerRole": role,
    });
    let mut outputs = json!({ "SinkUrl": { "Value": { "Ref": "Sink" } } });
    for (index, _) in ROWS.iter().enumerate() {
        let declared = format!("Forwarder{index}");
        resources[&declared] = function(&function_name(index));
        outputs[function_arn_output(index)] =
            json!({ "Value": { "Fn::GetAtt": [&declared, "Arn"] } });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// The function row `index` drives, and the rule that targets it.
fn function_name(index: usize) -> String {
    format!("{STACK}-forwarder-{index}")
}

/// See [`function_name`].
fn rule_name(index: usize) -> String {
    format!("{STACK}-rule-{index}")
}

/// The output the stack publishes row `index`'s function ARN under, so the target is named by
/// what Lambda itself reports for the function rather than by an ARN this suite assembles.
fn function_arn_output(index: usize) -> String {
    format!("FunctionArn{index}")
}

/// Look again until Lambda reports `name` `Active` — "the function is ready to be invoked"
/// (`FunctionConfiguration$State`). The span is that service's own, so nothing here sleeps a
/// fixed span on its behalf.
fn wait_until_active(emulator: &Started, case: &str, name: &str) {
    let giving_up_at = Instant::now() + WORK_DEADLINE;
    loop {
        let (status, text) = addressed(
            emulator,
            case,
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            &[],
            Vec::new(),
        );
        let reported: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status == 200 && reported["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: Lambda never reported {name:?} Active, last read {status} {text}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Add one `lambda:InvokeFunction` statement for EventBridge to the function's policy, which
/// must be accepted.
fn add_permission(
    emulator: &Started,
    case: &str,
    function: &str,
    statement_id: &str,
    source_arn: Option<&str>,
) {
    let mut statement = json!({
        "StatementId": statement_id,
        "Action": INVOKE_ACTION,
        "Principal": EVENTS_PRINCIPAL,
    });
    if let Some(source_arn) = source_arn {
        statement["SourceArn"] = json!(source_arn);
    }
    let (status, text) = addressed(
        emulator,
        case,
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        &[("content-type", "application/json")],
        statement.to_string().into_bytes(),
    );
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission {statement_id:?} must answer 201, got {status} with \
         {text}; the emulator's log:\n{}",
        emulator.log()
    );
}

/// The `source` row `index` publishes under, which its own rule and no other admits.
fn row_source(index: usize) -> String {
    format!("{SOURCE}-{index}")
}

/// Publish one matching event carrying `marker` as its `detail.backupJobId`.
fn publish(emulator: &Started, case: &str, source: &str, marker: &str) {
    let answered = events(
        emulator,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": source,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "state": MATCHED_STATE, "backupJobId": marker }).to_string(),
            }],
        }),
    );
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents must accept the entry, got {answered}"
    );
}

/// Every marker the handlers have forwarded to the queue so far, taken off it. The receive
/// LONG POLLS for `wait_seconds`, as a consumer of such a queue does.
fn markers(emulator: &Started, case: &str, url: &str, wait_seconds: i64) -> Vec<String> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait_seconds,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut seen = Vec::with_capacity(messages.len());
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            );
        }
        let raw = message["Body"].as_str().unwrap_or_default();
        if let Ok(body) = serde_json::from_str::<Value>(raw) {
            if let Some(marker) = body["marker"].as_str() {
                seen.push(marker.to_string());
            }
        }
    }
    seen
}

/// Look for `marker` on the queue until it is there or `budget` has passed; answers every marker
/// seen, so an assertion can name what DID arrive. A look waits `wait_seconds` for one.
fn looked_for(
    emulator: &Started,
    case: &str,
    url: &str,
    marker: &str,
    budget: Duration,
    wait_seconds: i64,
) -> Vec<String> {
    let giving_up_at = Instant::now() + budget;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(markers(emulator, case, url, wait_seconds));
        if seen.iter().any(|found| found == marker) || Instant::now() >= giving_up_at {
            return seen;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// One row: the grant a client adds between the two legs, and whether it admits THIS rule's
/// delivery.
struct Row {
    case: &'static str,
    /// The `aws:SourceArn` the added statement is scoped by, as a function of the invoking
    /// rule's ARN; `None` for an unscoped grant.
    scope: Option<fn(&str) -> String>,
    /// Whether the function must be invoked on the leg that follows the grant.
    admits: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an unscoped grant",
        scope: None,
        admits: true,
    },
    Row {
        case: "a grant scoped to the invoking rule",
        scope: Some(|rule_arn| rule_arn.to_string()),
        admits: true,
    },
    Row {
        case: "a grant scoped to another rule of the bus",
        scope: Some(|rule_arn| {
            let (prefix, _) = rule_arn.split_once("rule/").unwrap_or((rule_arn, ""));
            format!("{prefix}rule/{ANOTHER_RULE}")
        }),
        admits: false,
    },
];

/// RULE: on the emulator a client starts, a rule's Lambda target runs only once the function's
/// own policy admits the invoking rule.
#[test]
fn a_lambda_target_runs_only_once_its_policy_admits_the_invoking_rule_on_a_started_emulator() {
    let emulator = Started::start();
    let case = "the deployed handlers and their queue";
    let outputs = deployed(&emulator, case, STACK, &template());
    let url = output(&outputs, case, "SinkUrl");

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let function = function_name(index);
        wait_until_active(&emulator, case, &function);

        // The rule and its Lambda target, installed ONCE and never touched again.
        let rule = rule_name(index);
        let source = row_source(index);
        let pattern = json!({
            "source": [&source],
            "detail-type": [DETAIL_TYPE],
            "detail": { "state": [MATCHED_STATE] },
        })
        .to_string();
        let put = events(
            &emulator,
            case,
            "PutRule",
            &json!({ "Name": &rule, "EventPattern": pattern, "State": "ENABLED" }),
        );
        let rule_arn = member(case, &put, "/RuleArn");
        let function_arn = output(&outputs, case, &function_arn_output(index));
        let wired = events(
            &emulator,
            case,
            "PutTargets",
            &json!({
                "Rule": &rule,
                "Targets": [{ "Id": "lambda-target", "Arn": &function_arn }],
            }),
        );
        assert_eq!(
            wired["FailedEntryCount"],
            json!(0),
            "case {case:?}: PutTargets must accept the target, got {wired}"
        );

        // Leg 1 — the function's policy says nothing about this service: nothing is invoked, so
        // the handler forwards nothing.
        let before = format!("before-grant-{index}");
        publish(&emulator, case, &source, &before);
        let seen = looked_for(
            &emulator,
            case,
            &url,
            &before,
            QUIET_WINDOW,
            SHORT_POLL_SECONDS,
        );
        assert!(
            seen.is_empty(),
            "case {case:?}: a function whose policy admits this service nothing must not be \
             invoked, got {seen:?}; the emulator's log:\n{}",
            emulator.log()
        );

        // The grant, in this row's own form.
        add_permission(
            &emulator,
            case,
            &function,
            STATEMENT_ID,
            row.scope.map(|scope| scope(&rule_arn)).as_deref(),
        );

        // Leg 2 — the SAME rule, target and pattern, one event later.
        let after = format!("after-grant-{index}");
        publish(&emulator, case, &source, &after);
        let (budget, wait_seconds) = if row.admits {
            (WORK_DEADLINE, LONG_POLL_SECONDS)
        } else {
            (QUIET_WINDOW, SHORT_POLL_SECONDS)
        };
        let seen = looked_for(&emulator, case, &url, &after, budget, wait_seconds);
        if row.admits {
            assert_eq!(
                seen,
                vec![after.clone()],
                "case {case:?}: the admitted delivery must invoke the function once, whose \
                 handler forwards the invoking event's own marker, got {seen:?}; the \
                 emulator's log:\n{}",
                emulator.log()
            );
            continue;
        }
        assert!(
            seen.is_empty(),
            "case {case:?}: a grant scoped to another rule admits this delivery nothing, got \
             {seen:?}"
        );
        // The control: the same function, once a grant that DOES admit this rule is added, is
        // invoked on the next event — so the quiet window above was the scope and not a target
        // that never delivers.
        add_permission(
            &emulator,
            case,
            &function,
            CONTROL_STATEMENT_ID,
            Some(&rule_arn),
        );
        let control = format!("control-{index}");
        publish(&emulator, case, &source, &control);
        let seen = looked_for(
            &emulator,
            case,
            &url,
            &control,
            WORK_DEADLINE,
            LONG_POLL_SECONDS,
        );
        assert_eq!(
            seen,
            vec![control.clone()],
            "case {case:?}: the control delivery must invoke the function once, got {seen:?}; \
             the emulator's log:\n{}",
            emulator.log()
        );
    }
}
