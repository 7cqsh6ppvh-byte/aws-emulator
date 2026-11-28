// SPDX-License-Identifier: CC0-1.0

//! The control-plane READ a migration tool drives to take an already-deployed stack into an
//! app of its own: the stack record, and the template that stack carries, at either stage.
//!
//! RULE: a deployed stack's template is READABLE at every stage the read advertises as
//! available — "for stacks, the Original and Processed templates are always available", and a
//! request that names no stage takes the documented default (`Processed`) — whatever sections
//! the deployed body carries beside its resources. A client that reads a stack and then its
//! template is answered by both calls, so a tool built on that pair never waits on an answer
//! that is not coming.
//!
//! RULE: deploying that same body back onto the stack it was read from is an UPDATE of the
//! resources the stack already has: the stack reaches its terminal `UPDATE_COMPLETE`, each
//! resource keeps the physical instance it already was, and a property the redeployed body
//! states differently is applied to it in place rather than by replacement.
//!
//! The rows differ along what the rules generalise over: which stage the read asks for
//! (`Processed`, `Original`, none at all) and which sections the deployed template carries
//! beside `Resources` — the parameters, conditions, rules and metadata resource a synthesized
//! app's own body brings with it, against a body that carries only its resources.

use serde_json::{json, Value};

use crate::change_set_lifecycle::settle_the_store;
use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::dynamic_references::put_parameter;
use crate::harness::{
    call, create_stack, member, physical_resource_id, settled_stack_status, xml_text, xml_texts,
    REGION,
};
use crate::imported_resource_reconciliation::router_with_the_owning_services;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The bootstrap version parameter a synthesized app's template reads, and the version the
/// account holds for it: an `AWS::SSM::Parameter::Value<String>` parameter resolves against
/// Parameter Store, so the store has to hold it before such a template can be deployed.
const BOOTSTRAP_PARAMETER: &str = "/cdk-bootstrap/hnb659fds/version";
const BOOTSTRAP_VERSION: &str = "21";

/// A template of the shape a synthesized app deploys: the queue, the metadata resource such an
/// app declares under a condition of its own, the bootstrap-version parameter it reads, and the
/// rule that holds the deployment to a bootstrap version.
///
/// `visibility_timeout` is the one property a redeployed body states differently, which is what
/// the update applies to the queue the stack already has.
fn synthesized_template(queue: &str, visibility_timeout: u32) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "BootstrapVersion": {
                "Type": "AWS::SSM::Parameter::Value<String>",
                "Default": BOOTSTRAP_PARAMETER,
                "Description": "Version of the bootstrap stack deployed to this environment.",
            },
        },
        "Conditions": {
            "CDKMetadataAvailable": {"Fn::Equals": [{"Ref": "AWS::Region"}, REGION]},
        },
        "Resources": {
            "Queue4A7E3555": {
                "Type": "AWS::SQS::Queue",
                "Properties": {"QueueName": queue, "VisibilityTimeout": visibility_timeout},
                "UpdateReplacePolicy": "Delete",
                "DeletionPolicy": "Delete",
            },
            "CDKMetadata": {
                "Type": "AWS::CDK::Metadata",
                "Properties": {"Analytics": "v2:deflate64:H4sIAAAAAAAA"},
                "Condition": "CDKMetadataAvailable",
            },
        },
        "Rules": {
            "CheckBootstrapVersion": {
                "Assertions": [{
                    "Assert": {"Fn::Not": [{"Fn::Contains": [
                        ["1", "2", "3", "4", "5"],
                        {"Ref": "BootstrapVersion"},
                    ]}]},
                    "AssertDescription": "CDK bootstrap stack version 6 required.",
                }],
            },
        },
        "Outputs": {"QueueUrl": {"Value": {"Ref": "Queue4A7E3555"}}},
    })
    .to_string()
}

/// A template carrying nothing but the one resource, which is the other end of what a deployed
/// body can be.
fn plain_template(queue: &str, visibility_timeout: u32) -> String {
    json!({
        "Resources": {
            "Queue4A7E3555": {
                "Type": "AWS::SQS::Queue",
                "Properties": {"QueueName": queue, "VisibilityTimeout": visibility_timeout},
            },
        },
    })
    .to_string()
}

/// The visibility timeout the stack is created with, and the one the body deployed back onto it
/// states instead.
const FIRST_TIMEOUT: u32 = 30;
const REDEPLOYED_TIMEOUT: u32 = 90;

/// The stages a read may ask for: the two the model names, and the request that names none.
const STAGES: &[(&str, Option<&str>)] = &[
    ("the processed stage, named", Some("Processed")),
    ("the original stage, named", Some("Original")),
    ("no stage at all, which takes the documented default", None),
];

#[tokio::test]
async fn a_deployed_stacks_template_reads_back_at_every_stage() {
    // (case, the stack, the queue it declares, its body as a function of the queue's name and
    // the visibility timeout the deployment states).
    type Row = (&'static str, &'static str, &'static str, fn(&str, u32) -> String);
    let rows: &[Row] = &[
        (
            "a synthesized app's own body",
            "migrated-read-synthesized",
            "migrated-read-synthesized-queue",
            synthesized_template,
        ),
        (
            "a body carrying only its resources",
            "migrated-read-plain",
            "migrated-read-plain-queue",
            plain_template,
        ),
    ];
    for (case, stack, queue, body) in rows {
        let (router, engine) = router_with_the_owning_services();
        put_parameter(&router, case, BOOTSTRAP_PARAMETER, "String", BOOTSTRAP_VERSION).await;
        let template = body(queue, FIRST_TIMEOUT);
        let (code, created) = create_stack(&router, stack, &template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );
        settle_the_store(&router, &engine).await;
        let reached = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            reached, status::CREATE_COMPLETE,
            "case {case:?}: expected the stack to complete, got {reached}"
        );

        for (stage_case, stage) in STAGES {
            let mut members = vec![member("StackName", stack)];
            if let Some(stage) = stage {
                members.push(member("TemplateStage", stage));
            }
            let (code, answered) = call(&router, "GetTemplate", &members).await;
            assert_eq!(
                code, 200,
                "case {case:?}/{stage_case:?}: GetTemplate must answer 200, got {code} {answered}"
            );
            // Both stages are advertised as available, and the body served is the deployed
            // template: a tool that reads it gets the document it has to turn into an app.
            let stages = xml_texts(&answered, "member");
            assert!(
                stages.contains(&"Original".to_string())
                    && stages.contains(&"Processed".to_string()),
                "case {case:?}/{stage_case:?}: expected both stages available, got {stages:?}"
            );
            let served = xml_text(&answered, "TemplateBody").unwrap_or_default();
            let served: Value = serde_json::from_str(&served).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}/{stage_case:?}: expected the served body to parse, got \
                     {error} for {served:?}"
                )
            });
            let declared = served
                .pointer("/Resources/Queue4A7E3555/Type")
                .and_then(Value::as_str);
            assert_eq!(
                declared,
                Some("AWS::SQS::Queue"),
                "case {case:?}/{stage_case:?}: expected the served body to declare the stack's \
                 queue, got {served}"
            );
        }

        // ...and the body read back off the stack DEPLOYS back onto it: the update reaches its
        // terminal status, the queue is the physical instance the stack already had, and the
        // one property the redeployed body states differently was applied to it in place.
        let before = physical_resource_id(&router, case, stack, "Queue4A7E3555").await;
        let (code, answered) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &body(queue, REDEPLOYED_TIMEOUT)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: UpdateStack must answer 200, got {code} {answered}"
        );
        settle_the_store(&router, &engine).await;
        let reached = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            reached, status::UPDATE_COMPLETE,
            "case {case:?}: expected the redeployed body to reach a terminal update status, got \
             {reached}"
        );
        let after = physical_resource_id(&router, case, stack, "Queue4A7E3555").await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the queue to keep the physical instance it already was, \
             got {after:?} where it was {before:?}"
        );
        let (code, held) = sqs(
            &router,
            "GetQueueAttributes",
            &json!({"QueueUrl": after, "AttributeNames": ["All"]}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: Amazon SQS must still hold the queue, got {code} {held}"
        );
        let reported = held
            .pointer("/Attributes/VisibilityTimeout")
            .and_then(Value::as_str);
        assert_eq!(
            reported,
            Some(REDEPLOYED_TIMEOUT.to_string().as_str()),
            "case {case:?}: expected the in-place update to apply the redeployed timeout, got \
             {reported:?}"
        );
    }
}
