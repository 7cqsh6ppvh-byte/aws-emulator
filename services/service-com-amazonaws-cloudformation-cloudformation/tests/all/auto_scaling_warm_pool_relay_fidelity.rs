// SPDX-License-Identifier: CC0-1.0

//! What the quoted provider message of a refused `AWS::AutoScaling::WarmPool` is MADE OF, end
//! to end over the awsQuery wire.
//!
//! RULE under test: **a resource provider built on the CloudFormation resource-provider plugin
//! re-raises a refusal it classified as that plugin's invalid-request failure through that
//! exception class, so the quoted message is the class's own fixed opener followed by the
//! owning service's message for that very call — carried through exactly as that service's own
//! API words it, and the opener stated once — while a provider that passes a refusal of the
//! same class on as it came states no opener at all.**
//!
//! Why it matters: a client (or a CI assertion) reads the failed resource's
//! `ResourceStatusReason` to classify a rolled-back deployment, and the opener is what
//! distinguishes a plugin provider's invalid-request relay from a raw service message. A relay
//! that drops it, states it twice, or rewords the service's own sentence inside it cannot be
//! told apart from the other kind of report, so every pattern keyed on the text misses.
//!
//! The rows differ along what the rule generalises over: WHICH member of the declaration the
//! owning service refused and WHY — a `PoolState` outside the set that member admits, a
//! `MinSize` below the range it admits, a `MaxGroupPreparedCapacity` below the range it admits,
//! and a group name no group of that service answers to. Each row's relayed sentence is held
//! against what that service answers for the SAME call on its own wire, so no row depends on a
//! message spelled out here.
//!
//! Nothing here waits out a span: every case waits for the CONDITION — the stack settled, the
//! event recorded — so what it observes never depends on how fast the host runs.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class, refusal,
};
use crate::stack_lifecycle::{
    autoscaling, create_stack, router, settled_stack, xml_text, REGION,
};

/// The opener the resource-provider plugin's invalid-request exception words, which is part of
/// the message such a provider reports and therefore of what CloudFormation quotes.
const INVALID_REQUEST_PROVIDED: &str = "Invalid request provided: ";

/// Where the SDK's own diagnostic of the refused call begins, after the sentence the owning
/// service worded.
const SDK_DIAGNOSTIC_OPENS: &str = " (Service: ";

/// The `HandlerErrorCode` class a refusal of the REQUEST falls in — one of the model's own
/// `HandlerErrorCode` values, and the class the opener above belongs to.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The SDK's own name for Amazon EC2 Auto Scaling, as the exception its SDK raises states it,
/// and the status that service answers a call it will not carry out with.
const AUTO_SCALING_SERVICE: &str = "AutoScaling";
const REFUSED_STATUS: u16 = 400;

/// The status a resource records for a create its provider could not carry out.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The AMI the launch template's data names, and the zone the groups are placed in.
const IMAGE_ID: &str = "ami-00000000000000001";
const ZONE: &str = "us-east-1a";

/// The logical ids of the template's group and of the warm pool declared beside it.
const GROUP_ID: &str = "Asg";
const POOL_ID: &str = "Pool";

/// The member a warm pool is addressed by, and the members a declaration states the pool's own
/// shape with — the scalar members of `PutWarmPool`'s input
/// (`smithy_query(query="operation",operation="PutWarmPool",
/// model_path="services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/\
/// smithy-model/com-amazonaws-autoscaling-autoscaling-2011-01-01.json")`:
/// `AutoScalingGroupName`, `MinSize`, `MaxGroupPreparedCapacity`, `PoolState`).
const GROUP_MEMBER: &str = "AutoScalingGroupName";
const POOL_MEMBERS: &[&str] = &["MinSize", "MaxGroupPreparedCapacity", "PoolState"];

/// One declaration the owning service refuses: the stack to deploy and the warm pool properties
/// that earn the refusal. A row that names no group addresses the group its own stack created.
struct Row {
    case: &'static str,
    stack: &'static str,
    properties: fn() -> Value,
}

const ROWS: &[Row] = &[
    Row {
        case: "a pool whose declared PoolState is outside the set the member admits",
        stack: "asg-relay-pool-state",
        properties: || json!({"MinSize": 0, "MaxGroupPreparedCapacity": 0, "PoolState": "Terminated"}),
    },
    Row {
        case: "a pool whose declared MinSize is below the range the member admits",
        stack: "asg-relay-pool-min",
        properties: || json!({"MinSize": -1, "PoolState": "Stopped"}),
    },
    Row {
        case: "a pool whose declared MaxGroupPreparedCapacity is below the range the member \
               admits",
        stack: "asg-relay-pool-prepared",
        properties: || json!({"MinSize": 0, "MaxGroupPreparedCapacity": -2}),
    },
    Row {
        case: "a pool declared on a group name no group of that service answers to",
        stack: "asg-relay-pool-absent-group",
        properties: || json!({"AutoScalingGroupName": "asg-relay-pool-absent-group-nowhere"}),
    },
];

/// A template declaring a launch template, one group, and the warm pool the case states.
///
/// The pool addresses the group the same stack created unless the case declares a group name of
/// its own, so a row that varies nothing else varies only the member it was written for. The
/// group's own name is left to CloudFormation, so stacks deployed over one router do not collide.
fn pool_template(properties: &Value) -> String {
    let mut declared = json!({GROUP_MEMBER: {"Ref": GROUP_ID}});
    for (property, value) in properties.as_object().into_iter().flatten() {
        declared[property] = value.clone();
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Lt": {
                "Type": "AWS::EC2::LaunchTemplate",
                "Properties": {
                    "LaunchTemplateData": {"ImageId": IMAGE_ID, "InstanceType": "t3.micro"},
                },
            },
            GROUP_ID: {
                "Type": "AWS::AutoScaling::AutoScalingGroup",
                "Properties": {
                    "MinSize": "0",
                    "MaxSize": "1",
                    "DesiredCapacity": "0",
                    "AvailabilityZones": [ZONE],
                    "LaunchTemplate": {
                        "LaunchTemplateId": {"Ref": "Lt"},
                        "Version": {"Fn::GetAtt": ["Lt", "LatestVersionNumber"]},
                    },
                },
            },
            POOL_ID: {
                "Type": "AWS::AutoScaling::WarmPool",
                "Properties": declared,
            },
        },
        "Outputs": {GROUP_ID: {"Value": {"Ref": GROUP_ID}}},
    })
    .to_string()
}

/// One property value as the form-encoded wire carries it: a declared string as it reads, a
/// declared number in its own notation.
fn as_sent(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The `PutWarmPool` call the row's declaration amounts to: the group it addresses — the one
/// its stack created, unless the row names a group of its own — and the pool members it states.
fn put_warm_pool_call(properties: &Value, deployed_group: &str) -> Vec<(String, String)> {
    let group = properties
        .get(GROUP_MEMBER)
        .and_then(Value::as_str)
        .unwrap_or(deployed_group);
    let mut parameters = vec![(GROUP_MEMBER.to_string(), group.to_string())];
    for member in POOL_MEMBERS {
        if let Some(value) = properties.get(*member) {
            parameters.push(((*member).to_string(), as_sent(value)));
        }
    }
    parameters
}

/// The message Amazon EC2 Auto Scaling's OWN API answers for `parameters` — the call the
/// provider made — read off that service's wire, so what the relay is held against is this
/// service's live wording rather than a sentence written down here.
async fn refused_on_its_own_wire(
    case: &str,
    router: &MultiServiceRouter,
    parameters: &[(String, String)],
) -> String {
    let sent: Vec<(&str, &str)> = parameters
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (code, body) = autoscaling(router, "PutWarmPool", &sent).await;
    assert_eq!(
        code, REFUSED_STATUS,
        "case {case:?}: PutWarmPool{parameters:?} must be refused with {REFUSED_STATUS}, got \
         {code} {body}"
    );
    let (_, message) = refusal(&body);
    assert!(
        !message.is_empty(),
        "case {case:?}: expected that service's own sentence for PutWarmPool{parameters:?}, got \
         {body}"
    );
    message
}

/// The sentence the owning service worded inside one quoted provider message: everything ahead
/// of the diagnostic its SDK appended, which is itself held to the form that SDK words.
fn service_sentence(case: &str, quoted: &str) -> String {
    assert_sdk_diagnostic_with_attempts(case, quoted, AUTO_SCALING_SERVICE, REFUSED_STATUS);
    let (sentence, _) = quoted.rsplit_once(SDK_DIAGNOSTIC_OPENS).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the SDK diagnostic after the service's own sentence, got \
             {quoted:?}"
        )
    });
    sentence.to_string()
}

/// Deploy one stack and answer the body `DescribeStacks` settled it with.
async fn deployed(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) -> String {
    let (code, created) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    settled_stack(router, case, stack).await
}

#[tokio::test]
async fn the_relayed_refusal_is_the_plugins_opener_then_the_services_own_message() {
    let router = router();

    // One group the owning service really holds, so a row's own call is refused for the member
    // it varies rather than for a group that is not there.
    let control = "asg-relay-pool-control";
    let described = deployed(
        &router,
        control,
        control,
        &pool_template(&json!({"MinSize": 0, "PoolState": "Stopped"})),
    )
    .await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {control:?}: expected the control stack to deploy, got {described}"
    );
    let deployed_group = xml_text(&described, "OutputValue")
        .unwrap_or_else(|| panic!("case {control:?}: expected the group's name, got {described}"));

    for row in ROWS {
        let case = row.case;
        let properties = (row.properties)();
        let described =
            deployed(&router, case, row.stack, &pool_template(&properties)).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused create to roll back, got {described}"
        );

        let reason =
            failed_resource_reason(case, &router, REGION, row.stack, POOL_ID, CREATE_FAILED).await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );
        let relayed = quoted.strip_prefix(INVALID_REQUEST_PROVIDED).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the quoted message to open with \
                 {INVALID_REQUEST_PROVIDED:?}, got {quoted:?}"
            )
        });
        // The class words its opener ONCE: the relay re-raises the refusal, it does not wrap a
        // message that already carries the wording.
        assert!(
            !relayed.contains(INVALID_REQUEST_PROVIDED),
            "case {case:?}: expected {INVALID_REQUEST_PROVIDED:?} stated once, got {quoted:?}"
        );

        // ...and what follows it is the owning service's message for that very call, carried
        // through exactly as that service's own API words it.
        let parameters = put_warm_pool_call(&properties, &deployed_group);
        let own_sentence = refused_on_its_own_wire(case, &router, &parameters).await;
        assert_eq!(
            service_sentence(case, relayed),
            own_sentence,
            "case {case:?}: expected the sentence that service answers for \
             PutWarmPool{parameters:?}, got {quoted:?}"
        );
    }
}

#[tokio::test]
async fn a_provider_that_passes_a_refusal_on_states_no_opener() {
    // The GROUP's own provider is not built on that plugin: a refusal of the same class reaches
    // the reason as the owning service worded it, which is what makes the opener say WHICH kind
    // of report a client is reading.
    let case = "a group whose declared DeletionProtection is outside the set the member admits";
    let stack = "asg-relay-group-protection";
    let router = router();
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Lt": {
                "Type": "AWS::EC2::LaunchTemplate",
                "Properties": {
                    "LaunchTemplateData": {"ImageId": IMAGE_ID, "InstanceType": "t3.micro"},
                },
            },
            GROUP_ID: {
                "Type": "AWS::AutoScaling::AutoScalingGroup",
                "Properties": {
                    "MinSize": "0",
                    "MaxSize": "1",
                    "AvailabilityZones": [ZONE],
                    "DeletionProtection": "prevent-every-deletion",
                    "LaunchTemplate": {
                        "LaunchTemplateId": {"Ref": "Lt"},
                        "Version": {"Fn::GetAtt": ["Lt", "LatestVersionNumber"]},
                    },
                },
            },
        },
    })
    .to_string();
    let described = deployed(&router, case, stack, &template).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(status::ROLLBACK_COMPLETE),
        "case {case:?}: expected the refused create to roll back, got {described}"
    );

    let reason =
        failed_resource_reason(case, &router, REGION, stack, GROUP_ID, CREATE_FAILED).await;
    let (quoted, class) = quoted_and_class(case, &reason);
    assert_eq!(
        class, INVALID_REQUEST,
        "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
    );
    assert!(
        !quoted.contains(INVALID_REQUEST_PROVIDED),
        "case {case:?}: expected no {INVALID_REQUEST_PROVIDED:?} from a provider that passes the \
         refusal on, got {quoted:?}"
    );
    assert!(
        !service_sentence(case, &quoted).is_empty(),
        "case {case:?}: expected the owning service's own sentence, got {quoted:?}"
    );
}
