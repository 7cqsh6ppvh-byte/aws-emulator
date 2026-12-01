// SPDX-License-Identifier: CC0-1.0

//! What an `UpdateStack` does to the `AWS::SNS::Subscription` a stack already has, end to end
//! over the awsQuery wire.
//!
//! The rule every case here holds the service to: **a revision that restates a property the
//! owning service can change on the resource that exists is applied in place through that
//! service's own call, and one that restates a property that service FIXES when it creates
//! the resource is deployed by creating a NEW physical resource — the stack publishing the
//! new identifier and taking the resource it replaced down, or keeping it where its
//! `UpdateReplacePolicy` says `Retain`.**
//!
//! For an Amazon SNS subscription the two halves are: every attribute
//! `SetSubscriptionAttributes` writes on a live subscription — `RawMessageDelivery`,
//! `FilterPolicy`, `FilterPolicyScope` and the other policy-valued properties — reaches the
//! subscription the stack created and leaves its ARN alone, while the topic, the protocol, the
//! endpoint and the Region are what `Subscribe` fixes (SNS publishes no call that moves a
//! subscription to another of them), so a revision restating one subscribes anew and the stack
//! publishes the ARN that `Subscribe` minted. Source of the split: the resource type's own
//! property reference, which publishes `TopicArn`, `Protocol`, `Endpoint` and `Region` with
//! "Update requires: Replacement" and every other property with "Update requires: No
//! interruption" — the same list the replacement catalogue a change set's plan reads holds for
//! this type.
//!
//! The rows differ along what the rule generalises over: which mutable attribute moves, how
//! the template writes its value (text, a JSON document), a mutable attribute the revision
//! stops declaring, which create-only property moves (the endpoint, the protocol with it, and
//! the `TopicArn` that follows the renamed topic the subscription `Ref`s), and the
//! `UpdateReplacePolicy` that decides what becomes of the subscription a replacement
//! supersedes. Every expected value is computed from what the row declares, never read back
//! out of the answer being checked.
//!
//! The same rows are put to the CHANGE SET that PLANS such a revision, because the plan a
//! client reviews before executing reads the same create-only catalogue: a create-only change
//! is planned as a `Modify` with `Replacement` `True` and that property's own
//! `RequiresRecreation` `Always`, and an attribute change as one that recreates nothing.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::settle_the_store;
use crate::dynamodb_table_resources::failure_reasons;
use crate::harness::physical_resource_id;
use crate::stack_lifecycle::{
    call, create_stack, member, router, router_with_engine, settled_stack, sns, xml_blocks,
    xml_text, xml_texts, ACCOUNT_ID, REGION,
};
use service_com_amazonaws_cloudformation_cloudformation::state::change_action;
use service_com_amazonaws_cloudformation_cloudformation::state::change_plan::{
    replacement, requires_recreation,
};

/// The logical id every row declares its subscription under.
const SUBSCRIPTION: &str = "Sub";

/// The properties of `AWS::SNS::Subscription` that are subscription ATTRIBUTES — the ones
/// `SetSubscriptionAttributes` writes on a subscription that exists, so restating one is an
/// update with no interruption.
///
/// Source: the resource type's property reference, whose entries for these carry "Update
/// requires: No interruption" (`DeliveryPolicy`, `FilterPolicy`, `FilterPolicyScope`,
/// `RawMessageDelivery`, `RedrivePolicy`, `ReplayPolicy`, `SubscriptionRoleArn`).
const ATTRIBUTE_PROPERTIES: &[&str] = &[
    "DeliveryPolicy",
    "FilterPolicy",
    "FilterPolicyScope",
    "RawMessageDelivery",
    "RedrivePolicy",
    "ReplayPolicy",
    "SubscriptionRoleArn",
];

/// What one revision of a row's template declares: the name its topic is created under, and
/// the subscription's properties beside `TopicArn` (which every row writes as `Ref Topic`).
struct Revision {
    topic_name: &'static str,
    properties: fn() -> Value,
}

/// One row: a stack deployed twice, and what the second deployment must have done.
struct Row {
    case: &'static str,
    stack: &'static str,
    before: Revision,
    after: Revision,
    /// The `UpdateReplacePolicy` both the topic and the subscription declare, or `None` for a
    /// row that declares none and so takes the documented default (the replaced resource is
    /// deleted).
    update_replace_policy: Option<&'static str>,
    /// Whether the second deployment must have REPLACED the subscription: it restates a
    /// property `Subscribe` fixes.
    replaced: bool,
}

impl Row {
    /// Whether the subscription this row's update replaced is KEPT, which is what `Retain`
    /// asks for.
    fn retained(&self) -> bool {
        self.update_replace_policy == Some("Retain")
    }
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "raw message delivery turned off",
            stack: "sub-raw-delivery-off",
            before: Revision {
                topic_name: "sub-raw-delivery-off-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("raw-delivery-off-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            after: Revision {
                topic_name: "sub-raw-delivery-off-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("raw-delivery-off-queue"),
                        "RawMessageDelivery": "false",
                    })
                },
            },
            update_replace_policy: Some("Retain"),
            replaced: false,
        },
        Row {
            case: "a filter policy tightened, written as a JSON document",
            stack: "sub-filter-policy-tightened",
            before: Revision {
                topic_name: "sub-filter-policy-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("filtered-queue"),
                        "FilterPolicy": {"kind": ["first", "second"]},
                    })
                },
            },
            after: Revision {
                topic_name: "sub-filter-policy-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("filtered-queue"),
                        "FilterPolicy": {"kind": ["second"]},
                        "FilterPolicyScope": "MessageBody",
                    })
                },
            },
            update_replace_policy: None,
            replaced: false,
        },
        Row {
            case: "a filter policy the revision stops declaring",
            stack: "sub-filter-policy-dropped",
            before: Revision {
                topic_name: "sub-filter-policy-dropped-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("dropped-policy-queue"),
                        "FilterPolicy": {"kind": ["first"]},
                        "RawMessageDelivery": true,
                    })
                },
            },
            after: Revision {
                topic_name: "sub-filter-policy-dropped-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("dropped-policy-queue"),
                        "RawMessageDelivery": true,
                    })
                },
            },
            update_replace_policy: Some("Retain"),
            replaced: false,
        },
        Row {
            case: "the endpoint moved, the subscription it replaces retained",
            stack: "sub-endpoint-moved-retained",
            before: Revision {
                topic_name: "sub-endpoint-moved-retained-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("retained-first-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            after: Revision {
                topic_name: "sub-endpoint-moved-retained-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("retained-second-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            update_replace_policy: Some("Retain"),
            replaced: true,
        },
        Row {
            case: "the endpoint moved under the default policy, so the old one is unsubscribed",
            stack: "sub-endpoint-moved-deleted",
            before: Revision {
                topic_name: "sub-endpoint-moved-deleted-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("deleted-first-queue"),
                    })
                },
            },
            after: Revision {
                topic_name: "sub-endpoint-moved-deleted-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("deleted-second-queue"),
                    })
                },
            },
            update_replace_policy: None,
            replaced: true,
        },
        Row {
            case: "the protocol moved, and the endpoint its form requires with it",
            stack: "sub-protocol-moved",
            before: Revision {
                topic_name: "sub-protocol-moved-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("protocol-moved-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            after: Revision {
                topic_name: "sub-protocol-moved-topic",
                properties: || {
                    json!({
                        "Protocol": "lambda",
                        "Endpoint": function_arn("protocol-moved-function"),
                    })
                },
            },
            update_replace_policy: Some("Retain"),
            replaced: true,
        },
        Row {
            case: "the topic it names renamed, so its TopicArn follows the replaced topic",
            stack: "sub-topic-replaced",
            before: Revision {
                topic_name: "sub-topic-replaced-first-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("topic-replaced-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            after: Revision {
                topic_name: "sub-topic-replaced-second-topic",
                properties: || {
                    json!({
                        "Protocol": "sqs",
                        "Endpoint": queue_arn("topic-replaced-queue"),
                        "RawMessageDelivery": "true",
                    })
                },
            },
            update_replace_policy: Some("Retain"),
            replaced: true,
        },
    ]
}

/// The ARN of the topic called `name`, as this emulator mints one.
fn topic_arn(name: &str) -> String {
    format!("arn:aws:sns:{REGION}:{ACCOUNT_ID}:{name}")
}

/// The ARN of the queue called `name` — the form `Subscribe` requires of an `sqs`
/// subscription's endpoint ("for the sqs protocol, the endpoint is the ARN of an Amazon SQS
/// queue").
fn queue_arn(name: &str) -> String {
    format!("arn:aws:sqs:{REGION}:{ACCOUNT_ID}:{name}")
}

/// The ARN of the function called `name` — the form an endpoint takes under the `lambda`
/// protocol ("for the lambda protocol, the endpoint is the ARN of an Lambda function").
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT_ID}:function:{name}")
}

/// The template one revision of a row declares: the topic, and the subscription on it, both
/// carrying the row's `UpdateReplacePolicy` where it states one.
fn template_of(row: &Row, revision: &Revision) -> String {
    let mut properties = Map::new();
    properties.insert("TopicArn".to_string(), json!({"Ref": "Topic"}));
    for (name, value) in (revision.properties)()
        .as_object()
        .expect("a row declares its properties as an object")
    {
        properties.insert(name.clone(), value.clone());
    }
    let mut topic = json!({
        "Type": "AWS::SNS::Topic",
        "Properties": {"TopicName": revision.topic_name},
    });
    let mut subscription = json!({
        "Type": "AWS::SNS::Subscription",
        "Properties": Value::Object(properties),
    });
    if let Some(policy) = row.update_replace_policy {
        topic["UpdateReplacePolicy"] = json!(policy);
        subscription["UpdateReplacePolicy"] = json!(policy);
    }
    let mut resources = Map::new();
    resources.insert("Topic".to_string(), topic);
    resources.insert(SUBSCRIPTION.to_string(), subscription);
    json!({"Resources": Value::Object(resources)}).to_string()
}

/// One value as an attribute map carries it: a string stays itself, every other JSON value is
/// its own compact JSON — which is what a template declaring a policy as a document asks for.
fn attribute_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The attributes Amazon SNS must report for the subscription one revision declares, computed
/// from the revision itself: what it IS, every attribute property it declares, and the
/// documented default for raw delivery where it declares none ("RawMessageDelivery – When set
/// to true, enables raw message delivery"; a subscription whose owner set none takes the
/// envelope).
fn expected_attributes(revision: &Revision) -> Vec<(String, String)> {
    let declared = (revision.properties)();
    let mut expected = vec![
        ("TopicArn".to_string(), topic_arn(revision.topic_name)),
        (
            "Protocol".to_string(),
            attribute_text(&declared["Protocol"]),
        ),
        (
            "Endpoint".to_string(),
            attribute_text(&declared["Endpoint"]),
        ),
    ];
    for property in ATTRIBUTE_PROPERTIES {
        if let Some(value) = declared.get(*property) {
            expected.push(((*property).to_string(), attribute_text(value)));
        }
    }
    if declared.get("RawMessageDelivery").is_none() {
        expected.push(("RawMessageDelivery".to_string(), "false".to_string()));
    }
    // ...and the scope a filter policy is matched under is reported with the policy it governs,
    // at the documented default where the declaration names none ("FilterPolicyScope …
    // MessageAttributes (default)").
    if declared.get("FilterPolicy").is_some() && declared.get("FilterPolicyScope").is_none() {
        expected.push((
            "FilterPolicyScope".to_string(),
            "MessageAttributes".to_string(),
        ));
    }
    expected
}

/// The attribute properties a revision does NOT declare, which the subscription must therefore
/// report no value for. Raw delivery is not among them: SNS reports it whether or not it was
/// set, which is what [`expected_attributes`] pins instead — and neither is the filter scope of
/// a revision that declares a policy, which is reported beside the policy at its default.
fn absent_attributes(revision: &Revision) -> Vec<&'static str> {
    let declared = (revision.properties)();
    let reported_anyway: &[&str] = if declared.get("FilterPolicy").is_some() {
        &["RawMessageDelivery", "FilterPolicyScope"]
    } else {
        &["RawMessageDelivery"]
    };
    ATTRIBUTE_PROPERTIES
        .iter()
        .copied()
        .filter(|property| {
            !reported_anyway.contains(property) && declared.get(property).is_none()
        })
        .collect()
}

/// `GetSubscriptionAttributes` for `arn`: the HTTP status and the attribute map it answered.
async fn subscription_attributes(
    router: &MultiServiceRouter,
    arn: &str,
) -> (u16, Vec<(String, String)>) {
    let (status, body) = sns(
        router,
        "GetSubscriptionAttributes",
        &[("SubscriptionArn", arn)],
    )
    .await;
    let attributes = xml_blocks(&body, "entry")
        .iter()
        .filter_map(|entry| {
            Some((
                xml_text(entry, "key")?,
                xml_text(entry, "value").unwrap_or_default(),
            ))
        })
        .collect();
    (status, attributes)
}

/// Assert that Amazon SNS reports exactly what `revision` declares for the subscription `arn`
/// names.
async fn assert_reports_the_revision(
    router: &MultiServiceRouter,
    case: &str,
    when: &str,
    arn: &str,
    revision: &Revision,
) {
    let (status, held) = subscription_attributes(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSubscriptionAttributes({arn}) must answer 200 {when}, got {status} \
         with {held:?}"
    );
    for (name, value) in expected_attributes(revision) {
        let reported = held
            .iter()
            .find(|(held, _)| *held == name)
            .map(|(_, value)| value.clone());
        assert_eq!(
            reported.as_deref(),
            Some(value.as_str()),
            "case {case:?}: {when}, {name} must be {value:?}, got {reported:?} in {held:?}"
        );
    }
    for property in absent_attributes(revision) {
        let reported = held.iter().find(|(held, _)| held == property);
        assert!(
            reported.is_none(),
            "case {case:?}: {when}, the revision declares no {property}, so none must be \
             reported, got {reported:?}"
        );
    }
}

/// The subscription ARNs the topic `arn` names reports as its subscribers.
async fn subscribers_of(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<String> {
    let (status, body) = sns(router, "ListSubscriptionsByTopic", &[("TopicArn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListSubscriptionsByTopic({arn}) must answer 200, got {status} with {body}"
    );
    xml_texts(&body, "SubscriptionArn")
}

/// Deploy a revision and poll the stack to the status it settles in, answering its
/// `DescribeStacks` body.
async fn deploy(
    router: &MultiServiceRouter,
    row: &Row,
    action: &str,
    revision: &Revision,
) -> String {
    let template = template_of(row, revision);
    let (status, body) = if action == "CreateStack" {
        create_stack(router, row.stack, &template, &[]).await
    } else {
        call(
            router,
            action,
            &[
                member("StackName", row.stack),
                member("TemplateBody", &template),
            ],
        )
        .await
    };
    assert_eq!(
        status, 200,
        "case {:?}: {action} must be accepted, got {status} with {body}",
        row.case
    );
    settled_stack(router, row.case, row.stack).await
}

#[tokio::test]
async fn a_revised_subscription_is_changed_in_place_or_replaced_as_its_declaration_asks() {
    for row in rows() {
        let router = router();
        let created = deploy(&router, &row, "CreateStack", &row.before).await;
        assert_eq!(
            xml_text(&created, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {:?}: the stack must create every resource it declares, got {:?} because {:?}",
            row.case,
            xml_text(&created, "StackStatus"),
            failure_reasons(&router, row.stack).await
        );
        let before_arn = physical_resource_id(&router, row.case, row.stack, SUBSCRIPTION).await;
        let before_topic = topic_arn(row.before.topic_name);
        assert!(
            before_arn.starts_with(&format!("{before_topic}:")),
            "case {:?}: the stack must publish the ARN Subscribe minted on its topic, got \
             {before_arn:?}",
            row.case
        );
        assert_reports_the_revision(
            &router,
            row.case,
            "as created",
            &before_arn,
            &row.before,
        )
        .await;

        let updated = deploy(&router, &row, "UpdateStack", &row.after).await;
        assert_eq!(
            xml_text(&updated, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {:?}: the revision must be deployed, got {:?} because {:?}",
            row.case,
            xml_text(&updated, "StackStatus"),
            failure_reasons(&router, row.stack).await
        );
        let after_arn = physical_resource_id(&router, row.case, row.stack, SUBSCRIPTION).await;
        let after_topic = topic_arn(row.after.topic_name);
        if row.replaced {
            assert_ne!(
                after_arn, before_arn,
                "case {:?}: a restated create-only property must be deployed as a new \
                 subscription, got the one that existed ({after_arn})",
                row.case
            );
            assert!(
                after_arn.starts_with(&format!("{after_topic}:")),
                "case {:?}: the replacement's ARN must be one Subscribe minted on the declared \
                 topic, got {after_arn:?}",
                row.case
            );
        } else {
            assert_eq!(
                after_arn, before_arn,
                "case {:?}: a restated attribute must reach the subscription that exists, which \
                 keeps its ARN, got {after_arn}",
                row.case
            );
        }
        // Whichever half of the rule the row exercises, Amazon SNS holds exactly what the
        // revision declares for the subscription the stack now publishes.
        assert_reports_the_revision(&router, row.case, "after the update", &after_arn, &row.after)
            .await;

        // ...and what became of the subscription a replacement superseded is its
        // `UpdateReplacePolicy`: `Retain` keeps it, and the default unsubscribes it.
        if row.replaced {
            let (status, held) = subscription_attributes(&router, &before_arn).await;
            if row.retained() {
                assert_eq!(
                    status, 200,
                    "case {:?}: Retain keeps the subscription the update replaced, got {status} \
                     with {held:?}",
                    row.case
                );
                assert_reports_the_revision(
                    &router,
                    row.case,
                    "as the retained subscription it replaced",
                    &before_arn,
                    &row.before,
                )
                .await;
            } else {
                assert_eq!(
                    status, 404,
                    "case {:?}: the replaced subscription must be unsubscribed, got {status} \
                     with {held:?}",
                    row.case
                );
            }
        }

        // The topic's own subscriber list is the same answer from the topic's side.
        let subscribers = subscribers_of(&router, row.case, &after_topic).await;
        assert!(
            subscribers.contains(&after_arn),
            "case {:?}: the topic must list the subscription the stack publishes, got \
             {subscribers:?}",
            row.case
        );
        let keeps_the_old = row.replaced && row.retained() && after_topic == before_topic;
        assert_eq!(
            subscribers.contains(&before_arn),
            keeps_the_old || !row.replaced,
            "case {:?}: the topic must list the subscription it replaced only while that one is \
             retained on it, got {subscribers:?}",
            row.case
        );
    }
}

/// The properties of `AWS::SNS::Subscription` that `Subscribe` FIXES — the ones the resource
/// type's property reference publishes with "Update requires: Replacement", so a revision
/// restating one asks for a different subscription.
const CREATE_ONLY_PROPERTIES: &[&str] = &["TopicArn", "Protocol", "Endpoint", "Region"];

/// What a change set PLANS for one of these revisions.
///
/// The plan is the contract a client reviews before executing, and it reads the SAME create-only
/// catalogue the deployment does: a plan that called a create-only change an in-place modify
/// would let a replacement-blocking review pass a change that recreates the subscription, and one
/// that called an attribute change a replacement would scare a client off a change that
/// interrupts nothing.
#[tokio::test]
async fn a_change_set_plans_the_create_only_half_as_a_replacement() {
    let (router, engine) = router_with_engine();
    for row in rows() {
        let before = (row.before.properties)();
        let after = (row.after.properties)();
        let created = deploy(&router, &row, "CreateStack", &row.before).await;
        assert_eq!(
            xml_text(&created, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {:?}: the stack must create every resource it declares, because {:?}",
            row.case,
            failure_reasons(&router, row.stack).await
        );

        let (code, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", row.stack),
                member("ChangeSetName", "revision"),
                member("TemplateBody", &template_of(&row, &row.after)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: CreateChangeSet must answer 200, got {code} {body}",
            row.case
        );
        settle_the_store(&router, &engine).await;
        let (code, body) = call(
            &router,
            "DescribeChangeSet",
            &[
                member("ChangeSetName", "revision"),
                member("StackName", row.stack),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: DescribeChangeSet must answer 200, got {code} {body}",
            row.case
        );

        let planned = xml_blocks(&body, "ResourceChange")
            .into_iter()
            .find(|change| {
                xml_text(change, "LogicalResourceId").as_deref() == Some(SUBSCRIPTION)
            })
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the plan must carry the subscription's own change, got {body}",
                    row.case
                )
            });
        assert_eq!(
            xml_text(&planned, "Action").as_deref(),
            Some(change_action::MODIFY),
            "case {:?}: a revision of a resource the stack has is a Modify, got {planned}",
            row.case
        );
        let expected = if row.replaced {
            replacement::TRUE
        } else {
            replacement::FALSE
        };
        assert_eq!(
            xml_text(&planned, "Replacement").as_deref(),
            Some(expected),
            "case {:?}: the plan must report Replacement {expected}, got {planned}",
            row.case
        );
        // ...and each property the revision MOVED is reported under the recreation its own
        // half of the rule gives it.
        let details: Vec<(String, String)> = xml_blocks(&planned, "Details")
            .first()
            .map(|details| {
                xml_blocks(details, "member")
                    .iter()
                    .map(|entry| {
                        (
                            xml_text(entry, "Name").unwrap_or_default(),
                            xml_text(entry, "RequiresRecreation").unwrap_or_default(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        for property in CREATE_ONLY_PROPERTIES.iter().chain(ATTRIBUTE_PROPERTIES) {
            let moved = after.get(*property).is_some() && after.get(*property) != before.get(*property);
            if !moved {
                continue;
            }
            let recreation = if CREATE_ONLY_PROPERTIES.contains(property) {
                requires_recreation::ALWAYS
            } else {
                requires_recreation::NEVER
            };
            let entry = ((*property).to_string(), recreation.to_string());
            assert!(
                details.contains(&entry),
                "case {:?}: the plan must report {property} as {recreation}, got {details:?}",
                row.case
            );
        }
    }
}

/// The refusal a read of the subscription a replacement DELETED answers with: Amazon SNS's own
/// `NotFound` for a subscription it no longer holds — the code and the sentence a client
/// handles, rather than anything CloudFormation worded.
#[tokio::test]
async fn the_subscription_a_replacement_deleted_is_gone_from_sns() {
    let rows = rows();
    let row = rows
        .iter()
        .find(|row| row.replaced && !row.retained())
        .expect("a row whose replacement takes the old subscription down");
    let router = router();
    let created = deploy(&router, row, "CreateStack", &row.before).await;
    assert_eq!(
        xml_text(&created, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {:?}: the stack must create every resource it declares, because {:?}",
        row.case,
        failure_reasons(&router, row.stack).await
    );
    let before_arn = physical_resource_id(&router, row.case, row.stack, SUBSCRIPTION).await;

    let updated = deploy(&router, row, "UpdateStack", &row.after).await;
    assert_eq!(
        xml_text(&updated, "StackStatus").as_deref(),
        Some("UPDATE_COMPLETE"),
        "case {:?}: the revision must be deployed, because {:?}",
        row.case,
        failure_reasons(&router, row.stack).await
    );

    let (status, body) = sns(
        &router,
        "GetSubscriptionAttributes",
        &[("SubscriptionArn", &before_arn)],
    )
    .await;
    assert_eq!(
        status, 404,
        "case {:?}: the deleted subscription must be gone, got {status} with {body}",
        row.case
    );
    assert_eq!(
        xml_text(&body, "Code").as_deref(),
        Some("NotFound"),
        "case {:?}: expected Amazon SNS's own NotFound code, got {body}",
        row.case
    );
    assert_eq!(
        xml_text(&body, "Message").as_deref(),
        Some("Subscription does not exist"),
        "case {:?}: expected the sentence SNS states for a subscription it has no record of, \
         got {body}",
        row.case
    );
}
