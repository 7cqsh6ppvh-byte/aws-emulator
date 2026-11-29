// SPDX-License-Identifier: CC0-1.0

//! The identity of an INLINE POLICY resource — the one that carries the access policy of a
//! single resource — end to end over the awsQuery wire.
//!
//! RULE: a resource type whose resource is not one of the owning service's own, but the policy
//! OF one resource that service holds, declares no name and has no identifier minted for it:
//! what identifies it is the resource it belongs to, which its own declaration names, so that
//! resource's identifier is the policy's physical resource id and what its `Ref` returns. A
//! policy type that may name SEVERAL resources is identified by none of them and keeps the
//! name CloudFormation generated for it.
//!
//! The rows span both halves of that division and both services that publish the pair:
//! `AWS::SQS::QueueInlinePolicy` (identified by the `Queue` it belongs to, which is that
//! queue's url) beside `AWS::SQS::QueuePolicy` (`Queues`), and
//! `AWS::SNS::TopicInlinePolicy` (identified by its `TopicArn`) beside `AWS::SNS::TopicPolicy`
//! (`Topics`). The identifier each inline policy publishes is compared against what the
//! OWNING service answers for the resource it is on, so the id a client reads off the stack is
//! one that service really resolves.
//!
//! The policy itself is read back too — a physical id is no use if the grant never landed —
//! and the second test removes the inline policy in a stack UPDATE, which drops the policy
//! from the queue it was on.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{call, create_stack, member, settled_stack, xml_blocks, xml_text, REGION};
use crate::stack_outputs::wire_outputs;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The queue and the topic every stack below declares, and the names they carry in the
/// services that own them.
const QUEUE: &str = "inline-policy-queue";
const TOPIC: &str = "inline-policy-topic";

/// The `Sid` of the statement each declared policy carries, which is what says the document
/// really reached the resource it was declared on.
const SID: &str = "DeclaredByTheStack";

/// A router carrying CloudFormation, Amazon SQS and Amazon SNS on ONE engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// The policy document a declared policy carries: one statement allowing `action` to the
/// account itself on the resource the declaration names.
fn document(action: &str, resource: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": SID,
            "Effect": "Allow",
            "Principal": {"AWS": "*"},
            "Action": action,
            "Resource": resource,
        }],
    })
}

/// The template every case deploys: a queue and a topic, each carrying an inline policy and a
/// list-valued policy, with every reference between them an intrinsic.
///
/// `with_inline` is whether the two INLINE policies are declared at all, which is what the
/// update below drops.
fn template(with_inline: bool) -> String {
    let mut resources = json!({
        "Queue": {"Type": "AWS::SQS::Queue", "Properties": {"QueueName": QUEUE}},
        "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
        "QueuePolicy": {
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{"Ref": "Queue"}],
                "PolicyDocument": document("sqs:SendMessage", json!({"Fn::GetAtt": ["Queue", "Arn"]})),
            },
        },
        "TopicPolicy": {
            "Type": "AWS::SNS::TopicPolicy",
            "Properties": {
                "Topics": [{"Ref": "Topic"}],
                "PolicyDocument": document("sns:Publish", json!({"Ref": "Topic"})),
            },
        },
    });
    if with_inline {
        resources["QueueInlinePolicy"] = json!({
            "Type": "AWS::SQS::QueueInlinePolicy",
            "Properties": {
                "Queue": {"Ref": "Queue"},
                "PolicyDocument": document(
                    "sqs:ReceiveMessage",
                    json!({"Fn::GetAtt": ["Queue", "Arn"]}),
                ),
            },
        });
        resources["TopicInlinePolicy"] = json!({
            "Type": "AWS::SNS::TopicInlinePolicy",
            "Properties": {
                "TopicArn": {"Ref": "Topic"},
                "PolicyDocument": document("sns:Subscribe", json!({"Ref": "Topic"})),
            },
        });
    }
    let mut outputs = json!({
        "QueueRef": {"Value": {"Ref": "Queue"}},
        "TopicRef": {"Value": {"Ref": "Topic"}},
    });
    if with_inline {
        outputs["QueueInlineRef"] = json!({"Value": {"Ref": "QueueInlinePolicy"}});
        outputs["TopicInlineRef"] = json!({"Value": {"Ref": "TopicInlinePolicy"}});
    }
    json!({"Resources": resources, "Outputs": outputs}).to_string()
}

/// The physical resource id of each of the stack's resources, keyed by logical id.
async fn physical_ids(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String)> {
    let (code, body) = call(
        router,
        "DescribeStackResources",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's resources must be readable, got {code} {body}"
    );
    let mut found: Vec<(String, String)> = xml_blocks(&body, "member")
        .iter()
        .filter_map(|entry| {
            Some((
                xml_text(entry, "LogicalResourceId")?,
                xml_text(entry, "PhysicalResourceId").unwrap_or_default(),
            ))
        })
        .collect();
    found.sort();
    found
}

/// The stack's outputs as `(OutputKey, OutputValue)`, in key order — read through the ONE
/// reader of a `DescribeStacks` `Outputs` block this target has
/// ([`crate::stack_outputs::wire_outputs`]).
fn outputs(described: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = wire_outputs(described)
        .into_iter()
        .map(|output| {
            (
                output.key.unwrap_or_default(),
                output.value.unwrap_or_default(),
            )
        })
        .collect();
    found.sort();
    found
}

/// The `Policy` attribute Amazon SQS reports for the queue at `url`, as the text it holds.
async fn queue_policy(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let (code, reported) = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["All"]}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes must answer 200, got {code} {reported}"
    );
    reported
        .pointer("/Attributes/Policy")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The url Amazon SQS serves the declared queue at — the identifier that service resolves,
/// which is what the stack's own identifiers are compared against.
async fn queue_url(router: &MultiServiceRouter, case: &str) -> String {
    let (code, located) = sqs(router, "GetQueueUrl", &json!({"QueueName": QUEUE})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the deployed queue must be readable, got {code} {located}"
    );
    located
        .get("QueueUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// An inline policy's physical id — and so its `Ref` — is the identifier of the resource it
/// belongs to, while a policy over a LIST of resources keeps the name CloudFormation
/// generated for it; and the documents really reached the resources they were declared on.
#[tokio::test]
async fn an_inline_policy_is_identified_by_the_resource_it_belongs_to() {
    let case = "a stack declaring both policy shapes of both services";
    let stack = "inline-policy-identity";
    let router = router();

    let (code, created) = create_stack(&router, stack, &template(true), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to settle {}, got {settled:?} ({described})",
        status::CREATE_COMPLETE
    );

    let url = queue_url(&router, case).await;
    let published = outputs(&described);
    let topic_arn = published
        .iter()
        .find(|(key, _)| key == "TopicRef")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();

    // The identifier each inline policy publishes IS the resource it is on, as the owning
    // service resolves it: the queue's url, and the topic's ARN.
    let ids = physical_ids(&router, case, stack).await;
    let identified = |logical_id: &str| {
        ids.iter()
            .find(|(held, _)| held == logical_id)
            .map(|(_, id)| id.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        identified("QueueInlinePolicy"),
        url,
        "case {case:?}: expected the inline policy to be identified by the queue's url, got \
         {ids:?}"
    );
    assert_eq!(
        identified("TopicInlinePolicy"),
        topic_arn,
        "case {case:?}: expected the inline policy to be identified by the topic's ARN, got \
         {ids:?}"
    );
    // ...and the stack's own `Ref` to each of them resolves to the same identifier.
    let wanted = vec![
        ("QueueInlineRef".to_string(), url.clone()),
        ("QueueRef".to_string(), url.clone()),
        ("TopicInlineRef".to_string(), topic_arn.clone()),
        ("TopicRef".to_string(), topic_arn.clone()),
    ];
    assert_eq!(
        published, wanted,
        "case {case:?}: expected every Ref to resolve to the owning service's identifier, got \
         {published:?}"
    );

    // The policy over a LIST of resources is identified by none of them: it keeps the name
    // CloudFormation generated, which names the stack and the logical id.
    for logical_id in ["QueuePolicy", "TopicPolicy"] {
        let generated = identified(logical_id);
        assert!(
            generated.contains(logical_id) && generated != url && generated != topic_arn,
            "case {case:?}: expected {logical_id} to keep its generated name, got \
             {generated:?} in {ids:?}"
        );
    }

    // ...and the grant really landed: the queue carries the document the stack declared.
    let policy = queue_policy(&router, case, &url).await;
    assert!(
        policy.contains(SID),
        "case {case:?}: expected the declared policy on the queue, got {policy:?}"
    );
}

/// Removing the inline policy in a stack UPDATE drops the policy from the queue it was on:
/// the resource is gone from the stack and the queue no longer carries a document.
#[tokio::test]
async fn removing_an_inline_policy_in_an_update_drops_the_policy() {
    let case = "an update whose template no longer declares the inline policy";
    let stack = "inline-policy-removed";
    let router = router();

    let (code, created) = create_stack(&router, stack, &template(true), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let settled = xml_text(
        &settled_stack(case, &router, REGION, stack).await,
        "StackStatus",
    )
    .unwrap_or_default();
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the create to complete, got {settled:?}"
    );
    let url = queue_url(&router, case).await;
    assert!(
        queue_policy(&router, case, &url).await.contains(SID),
        "case {case:?}: expected the declared policy on the queue before the update"
    );

    let (code, updated) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &template(false)),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must answer 200, got {code} {updated}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    let settled = xml_text(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the update to complete, got {settled:?} ({described})"
    );

    let ids = physical_ids(&router, case, stack).await;
    assert!(
        !ids.iter().any(|(logical_id, _)| logical_id == "QueueInlinePolicy"),
        "case {case:?}: expected the removed inline policy to be gone from the stack, got \
         {ids:?}"
    );
    // The policy the removed resource had written is gone with it: the remaining list-valued
    // policy is the only document left, so the statement the inline policy declared is not
    // what the queue carries.
    let policy = queue_policy(&router, case, &url).await;
    assert!(
        !policy.contains("sqs:ReceiveMessage"),
        "case {case:?}: expected the removed inline policy's grant to be gone, got {policy:?}"
    );
}
