// SPDX-License-Identifier: CC0-1.0

//! A custom resource backed by a TWO-HANDLER provider: the handler CloudFormation invokes
//! starts the work and answers nothing, and a second handler — invoked later, by the first —
//! is the one that answers the request's `ResponseURL`.
//!
//! RULE under test: **CloudFormation holds a custom resource, and the stack operation behind
//! it, until an answer arrives at the request's `ResponseURL`, whoever sends it and however
//! many invocations later: the resource IS that answer, so its `PhysicalResourceId` and its
//! `Data` are the answering invocation's and not the first handler's placeholder, a `Ref` the
//! answer repeats is unchanged by an update that changes the `Data` around it, and an answer of
//! `FAILED` fails the resource with the `Reason` that answer states and rolls the stack back.**
//!
//! Three crates have to agree for that to hold — CloudFormation sends the provider request and
//! holds the resource until its `ResponseURL` is written to, AWS Lambda runs the first handler
//! and then every invocation of the chain that handler starts, and Amazon DynamoDB holds the
//! poll count the completion handler decides on — so the suite lives here. Both provider
//! functions and the table are declared by the SAME stack as the custom resource that names
//! them, which is the shape a provider built for one stack has: the resource is acted on only
//! once the service that owns its provider reports the function usable, so the request is not
//! failed on the state a function the same operation has just created is in.
//!
//! The rows differ along what the rule generalises over: how many invocations pass before the
//! completion handler reports done (three, one, two), whether it EVER reports done, which
//! request type the operation sends (`Create`, then two `Update`s), the `Data` the answer
//! carries, and how the resource's type is spelled (an author's own `Custom::<Name>` and the
//! generic `AWS::CloudFormation::CustomResource`).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire helpers every CloudFormation suite of this target needs — the answer reader, the
// credential scope that routes a request, the dispatcher, the awsQuery caller and the poll that
// waits for a stack to settle — are this target's own, written ONCE beside the suite that first
// needed them. Only the emulator this suite stands up differs, because the stacks here declare
// resources those services do not own.
use crate::cloudformation_completed_stack_output_values::{
    authorization, cloudformation, dispatch, settled_status, Answered, CREATE_COMPLETE, REGION,
};
use crate::cloudformation_failed_custom_resource_rollback_deletes::resource_events;
use crate::query_wire::{element, outputs_of};

/// The terminal statuses this suite waits for beside
/// [`crate::cloudformation_completed_stack_output_values::CREATE_COMPLETE`].
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The logical id of the custom resource every stack below declares.
const CUSTOM: &str = "Waited";

/// What the FIRST handler reports and the completion handler carries forward unchanged: the
/// placeholder a two-handler provider's first invocation leaves behind, which must not be what
/// the resource publishes.
const PLACEHOLDER: &str = "unset-by-on-event";

/// The reason the provider states when its own poll budget runs out before the work it waits on
/// reports done. The provider's own wording — this emulator words nothing here.
const TIMED_OUT_REASON: &str = "Operation timed out";

/// What the completion handler's `Data` prefixes its computed value with.
const COMPUTED_PREFIX: &str = "computed-";

/// The timeout both provider functions are created with. Nothing here tests a function's own
/// timeout, so it is given generous room: the runs share this process with every other test of
/// this target.
const FUNCTION_TIMEOUT: u64 = 120;

/// The FIRST handler — the one the custom resource's `ServiceToken` names. On a `Create` or an
/// `Update` it answers nothing at all: it hands the request on to the completion handler,
/// asynchronously, carrying its own placeholder along for the answer that handler finally
/// sends. A `Delete` has nothing to wait for, so this handler answers that one itself.
const ON_EVENT_SOURCE: &str = r#"
import json

import boto3
import urllib3

LAMBDA = boto3.client("lambda")
HTTP = urllib3.PoolManager()

PLACEHOLDER = "unset-by-on-event"


def answer(event, status, data, reason):
    body = json.dumps(
        {
            "Status": status,
            "Reason": reason,
            "PhysicalResourceId": event["ResourceProperties"]["PhysicalId"],
            "StackId": event["StackId"],
            "RequestId": event["RequestId"],
            "LogicalResourceId": event["LogicalResourceId"],
            "Data": data,
        }
    ).encode("utf-8")
    answered = HTTP.request(
        "PUT", event["ResponseURL"], headers={"content-type": ""}, body=body
    )
    return answered.status


def handler(event, context):
    if event["RequestType"] == "Delete":
        return {"answered": answer(event, "SUCCESS", {"Value": PLACEHOLDER}, "")}
    event["FromOnEvent"] = PLACEHOLDER
    LAMBDA.invoke(
        FunctionName=event["ResourceProperties"]["IsCompleteFunction"],
        InvocationType="Event",
        Payload=json.dumps(event).encode("utf-8"),
    )
    return {"waiting": True}
"#;

/// The COMPLETION handler. Each invocation counts one poll in Amazon DynamoDB, which is the
/// state that decides whether the work is done: once the count reaches the declared one it
/// answers the request's `ResponseURL` with its own computed `Data` and records what it
/// computed in the table; while it is below the count it invokes ITSELF for another poll; and
/// once its poll budget is spent with the work still not done it answers `FAILED` with its own
/// reason.
const IS_COMPLETE_SOURCE: &str = r#"
import json

import boto3
import urllib3

DDB = boto3.client("dynamodb")
LAMBDA = boto3.client("lambda")
HTTP = urllib3.PoolManager()

TIMED_OUT = "Operation timed out"


def answer(event, status, data, reason):
    body = json.dumps(
        {
            "Status": status,
            "Reason": reason,
            "PhysicalResourceId": event["ResourceProperties"]["PhysicalId"],
            "StackId": event["StackId"],
            "RequestId": event["RequestId"],
            "LogicalResourceId": event["LogicalResourceId"],
            "Data": data,
        }
    ).encode("utf-8")
    answered = HTTP.request(
        "PUT", event["ResponseURL"], headers={"content-type": ""}, body=body
    )
    return answered.status


def handler(event, context):
    properties = event["ResourceProperties"]
    table = properties["Table"]
    counted = DDB.update_item(
        TableName=table,
        Key={"Id": {"S": "polls#" + event["RequestId"]}},
        UpdateExpression="ADD Polls :one",
        ExpressionAttributeValues={":one": {"N": "1"}},
        ReturnValues="UPDATED_NEW",
    )
    polls = int(counted["Attributes"]["Polls"]["N"])
    complete_after = int(properties["CompleteAfter"])
    if complete_after > 0 and polls >= complete_after:
        value = "computed-" + properties["Seed"]
        DDB.put_item(
            TableName=table,
            Item={
                "Id": {"S": "seeded#" + event["LogicalResourceId"]},
                "Value": {"S": value},
                "Polls": {"N": str(polls)},
            },
        )
        data = {
            "Value": value,
            "Polls": str(polls),
            "FromOnEvent": event["FromOnEvent"],
        }
        return {"answered": answer(event, "SUCCESS", data, ""), "polls": polls}
    if polls >= int(properties["PollBudget"]):
        return {"answered": answer(event, "FAILED", {}, TIMED_OUT), "polls": polls}
    LAMBDA.invoke(
        FunctionName=properties["IsCompleteFunction"],
        InvocationType="Event",
        Payload=json.dumps(event).encode("utf-8"),
    )
    return {"polls": polls}
"#;

/// The emulator as it is ASSEMBLED, on one engine: the provider CloudFormation invokes is the
/// function this suite's own stack created, the function that one invokes is its sibling in the
/// same stack, the table they count in is served by the Amazon DynamoDB of this same router,
/// and the answer PUT to the `ResponseURL` is served by this router too.
///
/// The whole router rather than a named subset, which is why this one helper is the suite's own:
/// the stacks here declare a table and two functions beside the custom resource, so the services
/// that have to agree are more than the sibling suite's `emulator()` mounts.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: every call carries a credential scope so the
    // router can name the target service, and the signature itself is not under test.
    router.set_request_authentication(false);
    router
}

/// One Amazon DynamoDB call (`awsJson1_0`, `DynamoDB_20120810.<Operation>`).
async fn dynamodb(router: &MultiServiceRouter, operation: &str, body: Value) -> Answered {
    dispatch(
        router,
        "POST",
        &format!("dynamodb.{REGION}.amazonaws.com"),
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            ("authorization", &authorization("dynamodb")),
            ("x-amz-target", &format!("DynamoDB_20120810.{operation}")),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One deployment of a stack: what the custom resource declares for this leg, and what the
/// operation that deploys it must come to.
struct Leg {
    case: &'static str,
    /// The `RequestType` this deployment sends, and so the action that sends it.
    request_type: &'static str,
    /// How many invocations of the completion handler pass before it reports done; `0` for a
    /// handler that never does.
    complete_after: u32,
    /// How many invocations it may make at all before it answers `FAILED` with its own reason.
    poll_budget: u32,
    /// The seed its computed `Data` is derived from.
    seed: &'static str,
    /// The terminal status the stack must reach.
    status: &'static str,
}

/// The template one leg deploys: the execution role, the table the completion handler counts
/// in, the two provider functions, and the custom resource the first of them backs — all in ONE
/// stack, so the provider is created by the same operation that acts on the resource naming it.
fn template(resource_type: &str, physical_id: &str, leg: &Leg) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Role": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "count-the-polls-and-carry-the-chain",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
                                    "dynamodb:UpdateItem",
                                    "dynamodb:PutItem",
                                    "dynamodb:GetItem",
                                    "lambda:InvokeFunction",
                                ],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Table": {
                "Type": "AWS::DynamoDB::Table",
                "Properties": {
                    "AttributeDefinitions": [
                        {"AttributeName": "Id", "AttributeType": "S"},
                    ],
                    "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
                    "BillingMode": "PAY_PER_REQUEST",
                },
            },
            "IsComplete": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Code": {"ZipFile": IS_COMPLETE_SOURCE},
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["Role", "Arn"]},
                    "Runtime": "python3.12",
                    "Timeout": FUNCTION_TIMEOUT,
                },
            },
            "OnEvent": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "Code": {"ZipFile": ON_EVENT_SOURCE},
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["Role", "Arn"]},
                    "Runtime": "python3.12",
                    "Timeout": FUNCTION_TIMEOUT,
                },
            },
            CUSTOM: {
                "Type": resource_type,
                "Properties": {
                    "ServiceToken": {"Fn::GetAtt": ["OnEvent", "Arn"]},
                    "IsCompleteFunction": {"Ref": "IsComplete"},
                    "Table": {"Ref": "Table"},
                    "PhysicalId": physical_id,
                    "CompleteAfter": leg.complete_after,
                    "PollBudget": leg.poll_budget,
                    "Seed": leg.seed,
                },
            },
        },
        "Outputs": {
            "ResourceRef": {"Value": {"Ref": CUSTOM}},
            "Value": {"Value": {"Fn::GetAtt": [CUSTOM, "Value"]}},
            "Polls": {"Value": {"Fn::GetAtt": [CUSTOM, "Polls"]}},
            "FromOnEvent": {"Value": {"Fn::GetAtt": [CUSTOM, "FromOnEvent"]}},
            "TableName": {"Value": {"Ref": "Table"}},
        },
    })
    .to_string()
}

/// Deploy one leg and answer the status the stack settled at with the answer it was read from.
async fn deploy(
    router: &MultiServiceRouter,
    stack: &str,
    resource_type: &str,
    physical_id: &str,
    leg: &Leg,
) -> (String, String) {
    let body = template(resource_type, physical_id, leg);
    let action = if leg.request_type == "Create" {
        "CreateStack"
    } else {
        "UpdateStack"
    };
    let answered = cloudformation(
        router,
        action,
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {:?}: {action} must be accepted, got {} with {}",
        leg.case,
        answered.status,
        answered.text()
    );
    settled_status(router, stack).await
}

/// The item the table holds at `id`, as the attribute map Amazon DynamoDB answers, or `None`
/// when it holds no item there.
async fn held_item(router: &MultiServiceRouter, table: &str, id: &str) -> Option<Value> {
    let answered = dynamodb(
        router,
        "GetItem",
        json!({
            "TableName": table,
            "Key": {"Id": {"S": id}},
            "ConsistentRead": true,
        }),
    )
    .await;
    if answered.status != 200 {
        return None;
    }
    answered.json().get("Item").cloned()
}

/// The legs of the stack whose provider does report done: the create and two updates, each
/// reporting done after a different number of polls, each with a seed of its own, and all three
/// repeating one `PhysicalResourceId`.
const ANSWERED_LEGS: &[Leg] = &[
    Leg {
        case: "the create, whose completion handler reports done on its third poll",
        request_type: "Create",
        complete_after: 3,
        poll_budget: 8,
        seed: "alpha",
        status: CREATE_COMPLETE,
    },
    Leg {
        case: "an update whose completion handler reports done on its first poll",
        request_type: "Update",
        complete_after: 1,
        poll_budget: 8,
        seed: "beta",
        status: UPDATE_COMPLETE,
    },
    Leg {
        case: "an update whose completion handler reports done on its second poll",
        request_type: "Update",
        complete_after: 2,
        poll_budget: 8,
        seed: "gamma",
        status: UPDATE_COMPLETE,
    },
];

/// The physical id every leg's answer repeats, which is what makes `Ref` stability observable
/// across an update that changes the `Data` around it.
const ANSWERED_PHYSICAL_ID: &str = "waited-physical-id";

#[tokio::test]
async fn the_completion_handlers_answer_is_what_the_custom_resource_publishes() {
    let router = emulator();
    let stack = "two-handler-provider-answered";
    let resource_type = "Custom::Waited";
    let mut table = String::new();

    for leg in ANSWERED_LEGS {
        let case = leg.case;
        let (settled, described) =
            deploy(&router, stack, resource_type, ANSWERED_PHYSICAL_ID, leg).await;

        // 1. The operation settles at its own terminal status: the resource was held until the
        // completion handler answered, and the provider's own service never refused the request
        // on the state the function it had just created was in.
        if settled != leg.status {
            let events = resource_events(&router, stack, CUSTOM).await;
            panic!(
                "case {case:?}: expected the stack to settle at {}, got {settled:?}; the \
                 resource's own events: {events:?}; last answer {described}",
                leg.status
            );
        }
        let events = resource_events(&router, stack, CUSTOM).await;
        assert!(
            !events.iter().any(|(status, _)| status.contains("FAILED")),
            "case {case:?}: expected no failure event for {CUSTOM}, got {events:?}"
        );

        let outputs = outputs_of(&described);
        if table.is_empty() {
            table = outputs.get("TableName").cloned().unwrap_or_default();
            assert!(
                !table.is_empty(),
                "case {case:?}: expected the stack to publish its table's name, got {outputs:?}"
            );
        }

        // 2. The resource IS the answer: the id that answer repeated is what `Ref` resolves to,
        // unchanged by an update that changed everything around it.
        assert_eq!(
            outputs.get("ResourceRef").map(String::as_str),
            Some(ANSWERED_PHYSICAL_ID),
            "case {case:?}: expected Ref to resolve to the id the answer carried, got {outputs:?}"
        );

        // 3. And the `Data` is the ANSWERING invocation's, not the first handler's placeholder:
        // the value the completion handler computed, and the number of polls it took to get
        // there. The placeholder is readable only where that handler put it — the member it
        // carried forward — which is what tells the two handlers' outputs apart.
        let expected_value = format!("{COMPUTED_PREFIX}{}", leg.seed);
        let expected_polls = leg.complete_after.to_string();
        for (output, expected) in [
            ("Value", expected_value.as_str()),
            ("Polls", expected_polls.as_str()),
            ("FromOnEvent", PLACEHOLDER),
        ] {
            assert_eq!(
                outputs.get(output).map(String::as_str),
                Some(expected),
                "case {case:?}: expected Fn::GetAtt {output} to be {expected:?}, got {outputs:?}"
            );
        }

        // 4. What the answering run did in the service that owns it is readable there: the
        // table holds the value it computed and the poll count it answered on.
        let item = held_item(&router, &table, &format!("seeded#{CUSTOM}")).await;
        assert_eq!(
            item.as_ref()
                .and_then(|item| item["Value"]["S"].as_str()),
            Some(expected_value.as_str()),
            "case {case:?}: expected the table to hold the value the completion handler wrote, \
             got {item:?}"
        );
        assert_eq!(
            item.as_ref()
                .and_then(|item| item["Polls"]["N"].as_str()),
            Some(expected_polls.as_str()),
            "case {case:?}: expected the table to hold the poll count it answered on, got \
             {item:?}"
        );
    }

    // The stack's own record of the resource is that same answer.
    let resources =
        cloudformation(&router, "DescribeStackResources", &[("StackName", stack)]).await;
    let described = resources.text();
    assert_eq!(
        resources.status, 200,
        "DescribeStackResources must be answered, got {} with {described}",
        resources.status
    );
    assert!(
        described.contains(ANSWERED_PHYSICAL_ID),
        "expected the stack to hold the physical id the answer carried, got {described}"
    );
}

/// The one leg of the stack whose completion handler never reports done: it spends its poll
/// budget and answers `FAILED` with its own reason.
const UNANSWERED_LEG: Leg = Leg {
    case: "a completion handler that never reports done, spending its own poll budget",
    request_type: "Create",
    complete_after: 0,
    poll_budget: 3,
    seed: "delta",
    status: ROLLBACK_COMPLETE,
};

#[tokio::test]
async fn a_provider_that_never_reports_done_fails_the_create_with_its_own_reason() {
    let router = emulator();
    let stack = "two-handler-provider-unanswered";
    // The generic resource type, which the rule holds for exactly as it does for an author's
    // own spelling above.
    let resource_type = "AWS::CloudFormation::CustomResource";
    let leg = &UNANSWERED_LEG;
    let case = leg.case;

    let (settled, described) = deploy(&router, stack, resource_type, "never-done-id", leg).await;

    // 1. The create fails and the stack rolls back: the `FAILED` answer ends the wait rather
    // than leaving the operation in flight for ever.
    let events = resource_events(&router, stack, CUSTOM).await;
    assert_eq!(
        settled, ROLLBACK_COMPLETE,
        "case {case:?}: expected the stack to settle at {ROLLBACK_COMPLETE}, got {settled:?}; \
         the resource's own events: {events:?}; last answer {described}"
    );

    // 2. The resource's own event carries the reason THAT answer stated.
    let failed: Vec<&(String, String)> = events
        .iter()
        .filter(|(status, _)| status == CREATE_FAILED)
        .collect();
    assert!(
        !failed.is_empty(),
        "case {case:?}: expected a {CREATE_FAILED} event for {CUSTOM}, got {events:?}"
    );
    assert!(
        failed
            .iter()
            .any(|(_, reason)| reason.contains(TIMED_OUT_REASON)),
        "case {case:?}: expected the {CREATE_FAILED} reason to carry the provider's own reason \
         {TIMED_OUT_REASON:?}, got {failed:?}"
    );

    // 3. And the resource was never reported created: the answer that failed it is the only
    // thing the wait came to, so no invocation of either handler left a success behind.
    assert!(
        !events
            .iter()
            .any(|(status, _)| status == "CREATE_COMPLETE"),
        "case {case:?}: expected no CREATE_COMPLETE event for {CUSTOM}, got {events:?}"
    );
    let described = cloudformation(&router, "DescribeStacks", &[("StackName", stack)]).await;
    let body = described.text();
    assert_eq!(
        element(&body, "StackStatus"),
        ROLLBACK_COMPLETE,
        "case {case:?}: expected the rolled-back stack to report {ROLLBACK_COMPLETE}, got {body}"
    );
}
