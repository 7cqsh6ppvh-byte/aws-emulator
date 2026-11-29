// SPDX-License-Identifier: CC0-1.0

//! A SESv2 email event reaches EVERY rule target the bus admits it to, and only those: the
//! target of a rule whose pattern does not match the event is not invoked, and neither is a
//! target whose own resource-based policy does not admit the invocation — while the grant a
//! client adds afterwards admits the next delivery of the same event.
//!
//! The RULE pinned here: **an event published onto a bus is handed to the targets of EVERY rule
//! of that bus whose `EventPattern` matches it, and to every target of such a rule, each
//! invocation decided on its own against the documents in force over that target — "for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based
//! policies" — so one target's refusal withholds that target's invocation alone, one rule's
//! pattern not matching withholds that rule's targets alone, and a policy a client changes
//! decides the deliveries that follow it.**
//!
//! That rule is what makes the NEGATIVE half of such a deployment observable: a client that
//! wires SES telemetry through EventBridge has to be able to tell "the event was never
//! published" from "this rule did not match it" and from "this target may not be invoked", and
//! each of those is a different remedy. So the three legs are asserted TOGETHER, against one
//! published event: the admitted target runs (which is what proves the event was published and
//! routed at all), and the two withheld ones do not.
//!
//! Six crates have to agree for that to hold (SESv2 publishes the email event, EventBridge
//! matches each rule and decides each handover, Lambda decides the invocation against the
//! function's policy and runs the handler, CloudFormation deploys the queue, the functions, the
//! rules and the one grant, IAM holds the execution role the handlers' own writes are judged
//! against, and Amazon SQS holds what they wrote), so the suite lives here and runs over the
//! assembled service set. The whole setup — the router, the verified sending domain, the
//! configuration set with its EventBridge destination, the send, the execution role and the
//! wait for a function to become `Active` — is
//! `crate::ses_event_destination_reaches_an_eventbridge_rule_target`'s, which pins the POSITIVE
//! path of the same pipeline over a table of recipient reactions; what only this suite adds is
//! the fan-out across several rules and targets and the two withheld deliveries beside an
//! admitted one.
//!
//! The legs differ along what the rule generalises over: WHICH document withheld the delivery
//! (a target's missing grant, and a rule's pattern that does not match), which part of the
//! envelope the pattern disagrees with (its `detail-type`), and whether the grant was in place
//! before the event or added after it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::outputs_of;
use crate::ses_event_destination_reaches_an_eventbridge_rule_target::{
    execution_role, given_event_destination, given_verified_sender, router, send, wait_until_active,
    BUDGET, EVENTS_PRINCIPAL, INVOKE_ACTION, ROLE_NAME, SES_EVENT_SOURCE,
};
use crate::sns_lambda_subscription_permission_boundary::{
    cloudformation, drain, lambda, ACCOUNT, CREATE_COMPLETE, LOOK_INTERVAL,
};

/// The stack, and the names derived from it.
const STACK: &str = "ses-events-fan-out";

/// The recipient of every send: the simulator mailbox that accepts the message.
const RECIPIENT: &str = "success@simulator.amazonses.com";

/// The `detail-type` of the SEND event each send here produces, which the matching rule's
/// pattern names.
const SENT_DETAIL_TYPE: &str = "Email Sent";

/// A `detail-type` of the same source that NONE of these sends produces, which is what the
/// mismatched rule's pattern names: SES publishes it for a recipient's click on a tracked link
/// (`EventType` `CLICK`), which no send here asks for.
const UNPRODUCED_DETAIL_TYPE: &str = "Email Clicked";

/// How long a leg that must observe NOTHING waits before concluding nothing came. It is read
/// AFTER an admitted delivery of the same event has already been observed, so the withheld one
/// had its chance within this window.
const QUIET_BUDGET: Duration = Duration::from_secs(5);

/// The handler every function here runs: it writes what it was handed to the relay queue,
/// stamped with the marker of the TARGET that was invoked, so one queue tells the three targets
/// apart — which is what this suite reads and what the sibling suite's own relay handler, which
/// writes the envelope alone, cannot say. The queue is addressed by NAME through Amazon SQS's
/// own `GetQueueUrl`, so the source carries nothing the deployment had to compute.
const RELAY_SOURCE: &str = r#"
import json
import boto3


def lambda_handler(event, context):
    client = boto3.client("sqs")
    url = client.get_queue_url(QueueName="RELAY_QUEUE_NAME")["QueueUrl"]
    body = {"target": "TARGET_MARKER", "detail-type": event.get("detail-type")}
    client.send_message(QueueUrl=url, MessageBody=json.dumps(body))
    return {"relayed": 1}
"#;

/// The three targets this suite deploys, by the marker each handler stamps its write with.
const ADMITTED: &str = "admitted";
const UNPERMITTED: &str = "unpermitted";
const MISMATCHED: &str = "mismatched";

/// One function of the deployment, declared under the marker its handler stamps its writes with.
fn function(marker: &str, relay: &str) -> Value {
    json!({
        "Type": "AWS::Lambda::Function",
        "Properties": {
            "FunctionName": function_name(marker),
            "Role": format!("arn:aws:iam::{ACCOUNT}:role/{ROLE_NAME}"),
            "Runtime": "python3.12",
            "Handler": "index.lambda_handler",
            "Timeout": 30,
            "Code": { "ZipFile": RELAY_SOURCE
                .replace("RELAY_QUEUE_NAME", relay)
                .replace("TARGET_MARKER", marker) },
        },
    })
}

/// The name the function of one marker is deployed under.
fn function_name(marker: &str) -> String {
    format!("{STACK}-{marker}")
}

/// The template the stack is deployed with: the relay queue, the three functions, the two grants
/// that admit this service's invocation, and the two rules — one whose pattern matches the event
/// with the admitted and the unpermitted functions as its targets, and one whose pattern names a
/// `detail-type` no send here produces with a function of its own.
fn template() -> String {
    let relay = format!("{STACK}-relay");
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Relay": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": relay },
            },
            "Admitted": function(ADMITTED, &relay),
            "Unpermitted": function(UNPERMITTED, &relay),
            "Mismatched": function(MISMATCHED, &relay),
            // The unpermitted function carries no grant for this service at all. The mismatched
            // one is granted, so that the ONLY thing withholding its invocation is its rule's
            // pattern.
            "InvokeAdmitted": {
                "Type": "AWS::Lambda::Permission",
                "Properties": {
                    "FunctionName": { "Fn::GetAtt": ["Admitted", "Arn"] },
                    "Action": INVOKE_ACTION,
                    "Principal": EVENTS_PRINCIPAL,
                },
            },
            "InvokeMismatched": {
                "Type": "AWS::Lambda::Permission",
                "Properties": {
                    "FunctionName": { "Fn::GetAtt": ["Mismatched", "Arn"] },
                    "Action": INVOKE_ACTION,
                    "Principal": EVENTS_PRINCIPAL,
                },
            },
            "MatchingRule": {
                "Type": "AWS::Events::Rule",
                "Properties": {
                    "Name": format!("{STACK}-matching"),
                    "EventPattern": {
                        "source": [SES_EVENT_SOURCE],
                        "detail-type": [SENT_DETAIL_TYPE],
                    },
                    "State": "ENABLED",
                    "Targets": [
                        { "Id": ADMITTED, "Arn": { "Fn::GetAtt": ["Admitted", "Arn"] } },
                        { "Id": UNPERMITTED, "Arn": { "Fn::GetAtt": ["Unpermitted", "Arn"] } },
                    ],
                },
            },
            "MismatchedRule": {
                "Type": "AWS::Events::Rule",
                "Properties": {
                    "Name": format!("{STACK}-mismatched"),
                    "EventPattern": {
                        "source": [SES_EVENT_SOURCE],
                        "detail-type": [UNPRODUCED_DETAIL_TYPE],
                    },
                    "State": "ENABLED",
                    "Targets": [
                        { "Id": MISMATCHED, "Arn": { "Fn::GetAtt": ["Mismatched", "Arn"] } },
                    ],
                },
            },
        },
        "Outputs": { "RelayUrl": { "Value": { "Ref": "Relay" } } },
    })
    .to_string()
}

/// Add every relay body waiting on the queue at `url` to `held`, parsed.
async fn collect(router: &MultiServiceRouter, url: &str, held: &mut Vec<Value>) {
    for body in drain(router, url).await {
        held.push(serde_json::from_str::<Value>(&body).unwrap_or(Value::Null));
    }
}

/// Whether any body `held` carries was written by the target `marker` names.
fn wrote(held: &[Value], marker: &str) -> bool {
    held.iter().any(|body| body["target"] == json!(marker))
}

/// Drain the relay queue until the target `marker` names has written to it, reporting every
/// body seen. The wait is on that CONDITION, never on a span.
async fn wait_for_write(router: &MultiServiceRouter, url: &str, marker: &str) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        collect(router, url, &mut held).await;
        if wrote(&held, marker) || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Keep draining the relay queue for [`QUIET_BUDGET`] and report every body seen, so a leg that
/// must observe nothing from a target reads what did arrive if anything did.
async fn drain_for_the_quiet_window(router: &MultiServiceRouter, url: &str) -> Vec<Value> {
    let deadline = Instant::now() + QUIET_BUDGET;
    let mut held: Vec<Value> = Vec::new();
    while Instant::now() < deadline {
        collect(router, url, &mut held).await;
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// Every body of `held` the target `marker` names wrote for the `Email Sent` event, which is the
/// one each send here produces that the matching rule's pattern admits.
fn sent_writes(held: &[Value], marker: &str) -> usize {
    held.iter()
        .filter(|body| {
            body["target"] == json!(marker) && body["detail-type"] == json!(SENT_DETAIL_TYPE)
        })
        .count()
}

#[tokio::test]
async fn an_email_event_reaches_every_admitted_rule_target_and_no_other() {
    let case = "two rules over one SES email event, three targets, two grants";
    let (router, engine) = router();

    execution_role(&router).await;
    cloudformation(
        &router,
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", &template())],
    )
    .await;
    let (status, described) = wait_for_stack_status(&router, STACK, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to deploy, got {status} with {described}"
    );
    let relay_url = outputs_of(&described)
        .get("RelayUrl")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish RelayUrl, got {described}")
        });
    for marker in [ADMITTED, UNPERMITTED, MISMATCHED] {
        wait_until_active(&router, case, &function_name(marker)).await;
    }

    given_verified_sender(&router, &engine, case).await;
    given_event_destination(&router, case, STACK).await;

    // One send, so one SEND event on the bus — and the three legs are three verdicts about
    // that same event.
    send(&router, case, STACK, RECIPIENT).await;

    // 1. The admitted target of the matching rule runs, which is what proves the event was
    //    published onto the bus and routed at all.
    let mut held = wait_for_write(&router, &relay_url, ADMITTED).await;
    assert!(
        wrote(&held, ADMITTED),
        "case {case:?}: expected the matching rule's admitted target to be invoked with the \
         event, got {held:?}"
    );
    let admitted = held
        .iter()
        .find(|body| body["target"] == json!(ADMITTED))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        admitted["detail-type"],
        json!(SENT_DETAIL_TYPE),
        "case {case:?}: expected the admitted target to be handed the {SENT_DETAIL_TYPE:?} \
         event, got {admitted}"
    );

    // 2. and 3. The other two targets of the same event are not invoked: one because its own
    //    resource-based policy admits nothing, the other because its rule's pattern names a
    //    detail-type this event is not of. The window is read AFTER the admitted delivery
    //    above, so each had its chance.
    held.extend(drain_for_the_quiet_window(&router, &relay_url).await);
    // One matched event is one invocation of each admitted target, so the same window reads
    // whether the admitted one was handed it more than once.
    assert_eq!(
        sent_writes(&held, ADMITTED),
        1,
        "case {case:?}: expected the one {SENT_DETAIL_TYPE:?} event to reach the admitted target \
         exactly once, got {held:?}"
    );
    assert!(
        !wrote(&held, UNPERMITTED),
        "case {case:?}: expected the target carrying no grant for {EVENTS_PRINCIPAL} never to be \
         invoked, got {held:?}"
    );
    assert!(
        !wrote(&held, MISMATCHED),
        "case {case:?}: expected the target of the rule whose pattern names \
         {UNPRODUCED_DETAIL_TYPE:?} never to be invoked, got {held:?}"
    );

    // 4. The other half of leg 2: the grant a client adds decides the deliveries that follow
    //    it, so the SAME target is invoked by the next event once its policy admits this
    //    service — which is what tells a missing grant apart from an event that was never
    //    published.
    let (status, answered) = lambda(
        &router,
        "POST",
        &format!(
            "/2015-03-31/functions/{}/policy",
            function_name(UNPERMITTED)
        ),
        Some(json!({
            "StatementId": "events-invoke",
            "Action": INVOKE_ACTION,
            "Principal": EVENTS_PRINCIPAL,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected AddPermission to be served, got {status} with {answered}"
    );
    send(&router, case, STACK, RECIPIENT).await;
    let after = wait_for_write(&router, &relay_url, UNPERMITTED).await;
    assert!(
        wrote(&after, UNPERMITTED),
        "case {case:?}: expected the grant just added to admit the next delivery to that target, \
         got {after:?}"
    );
}
