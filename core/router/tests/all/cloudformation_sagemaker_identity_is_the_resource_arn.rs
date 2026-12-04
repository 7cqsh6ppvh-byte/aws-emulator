// SPDX-License-Identifier: CC0-1.0

//! The identifier a CloudFormation stack TRACKS an Amazon SageMaker AI resource by — the
//! physical resource id a client reads back, which is what that resource's `Ref` resolves to —
//! driven end to end over the real wire path (CloudFormation, SageMaker and IAM on ONE shared
//! engine, as the production router mounts every service).
//!
//! The rule under test: **a resource's physical resource id is the identifier its type's
//! documented `Ref` return value names — for every SageMaker AI type whose `Ref` returns the
//! resource's Amazon Resource Name, that ARN
//! (`arn:aws:sagemaker:<region>:<account>:<kind>/<name>`), with the resource's own NAME
//! published through the one `Fn::GetAtt` attribute that type carries for it.** So the stack
//! and the owning service agree on one identity: the id the stack reports for a resource is the
//! ARN SageMaker itself reports for it, while the name the attribute publishes is what every
//! SageMaker call that reaches the resource takes.
//!
//! Three crates have to agree for that to hold (CloudFormation publishes the identifiers,
//! SageMaker owns the resources and is the only side that can say which ARN it holds one under,
//! IAM holds the role the model and the notebook instance run as), so the suite lives here
//! rather than in any one of them.
//!
//! The rows span what the rule generalises over: the TYPE (all five SageMaker AI types a stack
//! provisions in that control plane, so no arm can be keyed to one of them), the ARN's resource
//! kind, and whether the resource's name is a literal the template states or one
//! CloudFormation generates. Every expected ARN is computed here from the name the stack
//! published, never read back out of the physical id being checked.
//!
//! The second suite is the same identity under a REVISION: a stack update that restates only
//! these resources' `Tags` is applied in place through SageMaker's own tagging calls, over that
//! ARN, so every resource keeps the identity the stack published and carries the set the
//! revision declares.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery encoder and the XML readers this suite needs already exist in the test binary's
// shared modules; they are shared rather than copied.
use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text};
use crate::query_wire::{form_encode, physical_ids_of};

/// The region every request here is signed for, and so the region the stack's resources and
/// their ARNs belong to.
const REGION: &str = "us-west-2";

/// The account id every ARN this emulator mints carries.
const ACCOUNT_ID: &str = "000000000000";

/// The image the declared model container is pulled from.
const CONTAINER_IMAGE: &str = "000000000000.dkr.ecr.us-west-2.amazonaws.com/inference:1";

/// The variant the declared configuration hosts its one model on.
const VARIANT: &str = "AllTraffic";

/// How long a case waits for a stack to reach the status the rule says it reaches.
///
/// GENEROUS on purpose: nothing here is under test but WHICH status the stack reaches, so the
/// deadline leaves room for a loaded host and the case polls for the condition rather than
/// sleeping for a span.
const STATUS_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll below waits between two reads of the stack.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: this router runs with request authentication
/// off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one SageMaker operation over its awsJson1_1 wire.
async fn sagemaker(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("api.sagemaker.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("SageMaker.{operation}"))
        .header("authorization", authorization("sagemaker"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// Read the stack until it reports `wanted`, and answer the body that did.
///
/// The CONDITION is what is waited for, never a span: a stack whose endpoint or notebook
/// instance is still coming up is read again until it rests in the status the rule says it
/// reaches or [`STATUS_DEADLINE`] passes.
async fn stack_resting_in(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    wanted: &str,
) -> String {
    let deadline = Instant::now() + STATUS_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks for {stack:?}, got {status} \
             with body {body}"
        );
        let reached = xml_text(&body, "StackStatus").unwrap_or_default();
        if reached == wanted {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack to reach {wanted:?}, got {reached:?} with body \
             {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The logical-id -> physical-id map the stack reports, which is where a client reads the
/// identifier CloudFormation tracks each resource by.
async fn physical_ids(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> BTreeMap<String, String> {
    let (status, body) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources for {stack:?}, got \
         {status} with body {body}"
    );
    physical_ids_of(&body)
}

/// The trust document the role the model and the notebook instance run as carries: SageMaker
/// assumes the role, so its own service principal is the one admitted.
fn sagemaker_trust_document() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "sagemaker.amazonaws.com" },
            "Action": "sts:AssumeRole"
        }]
    })
}

/// One SageMaker AI resource under test: its logical id in the template, the suffix the row
/// that STATES names gives it, the `<X>Name`
/// attribute its type publishes the resource's own name through, the resource-kind segment its
/// ARN carries, and the read of the owning service that answers for it — the member that read
/// takes the resource's name as, and the member it reports the ARN it holds the resource under.
struct Subject {
    logical_id: &'static str,
    literal_suffix: &'static str,
    name_attribute: &'static str,
    arn_segment: &'static str,
    read: &'static str,
    name_member: &'static str,
    arn_member: &'static str,
}

/// Every SageMaker AI type a stack provisions in that control plane, each with the kind segment
/// its ARN carries.
///
/// SOURCE: the "Return values" section the AWS CloudFormation resource reference publishes for
/// each type (`Ref` returns the ARN, `Fn::GetAtt <X>Name` the name), read against the ARN shape
/// SageMaker's own model types the identifier with — `ModelArn`'s pattern ends `:model/`,
/// `EndpointConfigArn`'s `:endpoint-config/` and `EndpointArn`'s `:endpoint/`
/// (`smithy_query(query="shape",shape="ModelArn,EndpointConfigArn,EndpointArn")`) — and that
/// service's published `notebook-instance/` and `notebook-instance-lifecycle-config/` forms for
/// the two notebook kinds.
const SUBJECTS: &[Subject] = &[
    Subject {
        logical_id: "Inference",
        literal_suffix: "model",
        name_attribute: "ModelName",
        arn_segment: "model/",
        read: "DescribeModel",
        name_member: "ModelName",
        arn_member: "ModelArn",
    },
    Subject {
        logical_id: "Hosting",
        literal_suffix: "config",
        name_attribute: "EndpointConfigName",
        arn_segment: "endpoint-config/",
        read: "DescribeEndpointConfig",
        name_member: "EndpointConfigName",
        arn_member: "EndpointConfigArn",
    },
    Subject {
        logical_id: "Served",
        literal_suffix: "endpoint",
        name_attribute: "EndpointName",
        arn_segment: "endpoint/",
        read: "DescribeEndpoint",
        name_member: "EndpointName",
        arn_member: "EndpointArn",
    },
    Subject {
        logical_id: "Notebook",
        literal_suffix: "notebook",
        name_attribute: "NotebookInstanceName",
        arn_segment: "notebook-instance/",
        read: "DescribeNotebookInstance",
        name_member: "NotebookInstanceName",
        arn_member: "NotebookInstanceArn",
    },
    Subject {
        logical_id: "Hooks",
        literal_suffix: "hooks",
        name_attribute: "NotebookInstanceLifecycleConfigName",
        arn_segment: "notebook-instance-lifecycle-config/",
        read: "DescribeNotebookInstanceLifecycleConfig",
        name_member: "NotebookInstanceLifecycleConfigName",
        arn_member: "NotebookInstanceLifecycleConfigArn",
    },
];

/// The name the row that STATES names gives the resource `logical_id`:
/// `<stack>-<suffix>`, built from the subject's own suffix so the template and the
/// assertion cannot disagree about it.
fn stated_name(stack: &str, logical_id: &str) -> String {
    let subject = SUBJECTS
        .iter()
        .find(|subject| subject.logical_id == logical_id)
        .unwrap_or_else(|| panic!("{logical_id} is one of the subjects under test"));
    format!("{stack}-{}", subject.literal_suffix)
}

/// The template every row deploys: the five SageMaker AI resources and the role they run as,
/// with each resource's name stated as a literal when `named` and left for CloudFormation to
/// generate otherwise, and `tags` declared on every one of the five.
///
/// Every cross-reference between the resources goes through the `<X>Name` attribute, which is
/// what carries the name the owning service's own members take.
fn template(stack: &str, named: bool, tags: &[(&str, &str)]) -> String {
    let mut model = json!({
        "PrimaryContainer": { "Image": CONTAINER_IMAGE },
        "ExecutionRoleArn": { "Fn::GetAtt": ["ModelRole", "Arn"] }
    });
    let mut hosting = json!({
        "ProductionVariants": [{
            "VariantName": VARIANT,
            "ModelName": { "Fn::GetAtt": ["Inference", "ModelName"] },
            "InstanceType": "ml.m5.large",
            "InitialInstanceCount": 1,
            "InitialVariantWeight": 1
        }]
    });
    let mut served = json!({
        "EndpointConfigName": { "Fn::GetAtt": ["Hosting", "EndpointConfigName"] }
    });
    let mut notebook = json!({
        "InstanceType": "ml.t3.medium",
        "RoleArn": { "Fn::GetAtt": ["ModelRole", "Arn"] },
        "LifecycleConfigName": {
            "Fn::GetAtt": ["Hooks", "NotebookInstanceLifecycleConfigName"]
        }
    });
    let mut hooks = json!({ "OnStart": [{ "Content": "ZWNobyBvbi1zdGFydA==" }] });
    let mut role = json!({ "AssumeRolePolicyDocument": sagemaker_trust_document() });
    if named {
        model["ModelName"] = json!(stated_name(stack, "Inference"));
        hosting["EndpointConfigName"] = json!(stated_name(stack, "Hosting"));
        served["EndpointName"] = json!(stated_name(stack, "Served"));
        notebook["NotebookInstanceName"] = json!(stated_name(stack, "Notebook"));
        hooks["NotebookInstanceLifecycleConfigName"] = json!(stated_name(stack, "Hooks"));
        role["RoleName"] = json!(format!("{stack}-role"));
    }
    if !tags.is_empty() {
        // Each of the five types publishes a `Tags` property, spelled as the `[{Key, Value}]`
        // list its own service's `Tag` shape takes.
        let declared = Value::Array(
            tags.iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect(),
        );
        for properties in [
            &mut model,
            &mut hosting,
            &mut served,
            &mut notebook,
            &mut hooks,
        ] {
            properties["Tags"] = declared.clone();
        }
    }
    let mut outputs = json!({});
    for subject in SUBJECTS {
        // The NAME the type publishes through its one attribute...
        outputs[format!("{}Name", subject.logical_id)] = json!({
            "Value": { "Fn::GetAtt": [subject.logical_id, subject.name_attribute] }
        });
        // ...and the identifier its `Ref` resolves to, which the rule says is the ARN.
        outputs[format!("{}Ref", subject.logical_id)] =
            json!({ "Value": { "Ref": subject.logical_id } });
    }
    json!({
        "Resources": {
            "ModelRole": { "Type": "AWS::IAM::Role", "Properties": role },
            "Inference": { "Type": "AWS::SageMaker::Model", "Properties": model },
            "Hosting": { "Type": "AWS::SageMaker::EndpointConfig", "Properties": hosting },
            "Served": { "Type": "AWS::SageMaker::Endpoint", "Properties": served },
            "Hooks": {
                "Type": "AWS::SageMaker::NotebookInstanceLifecycleConfig",
                "Properties": hooks
            },
            "Notebook": {
                "Type": "AWS::SageMaker::NotebookInstance",
                "Properties": notebook
            }
        },
        "Outputs": outputs
    })
    .to_string()
}

/// RULE: the physical resource id a stack tracks each of these SageMaker AI resources by, and
/// the identifier its `Ref` resolves to, is the resource's ARN — the one SageMaker itself
/// reports for the resource — while the resource's own name is what its `<X>Name` attribute
/// publishes.
#[tokio::test]
async fn a_stacks_sagemaker_identities_are_the_resource_arns() {
    // The rows: whether the template NAMES each resource or leaves every name for
    // CloudFormation to generate, which is the other axis the rule generalises over.
    let rows: &[(&str, bool)] = &[
        ("names the template states", true),
        ("names CloudFormation generates", false),
    ];

    for (index, (case, named)) in rows.iter().enumerate() {
        let router = build_router();
        let stack_name = format!("sm-identity-{index}");
        let body = template(&stack_name, *named, &[]);
        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", stack_name.as_str()),
                ("TemplateBody", body.as_str()),
                // The stack declares an IAM role, named in the first row.
                ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
        );

        // The endpoint is answered `Creating` and the notebook instance `Pending`, so the
        // stack's creation is still open when those creates answer: the case waits for the
        // CONDITION the rule states.
        let described = stack_resting_in(&router, case, &stack_name, "CREATE_COMPLETE").await;
        let outputs = outputs_of(&described);
        let tracked = physical_ids(&router, case, &stack_name).await;

        for subject in SUBJECTS {
            let logical = subject.logical_id;
            // The NAME the stack published for the resource, which is what the type's one
            // attribute carries.
            let name = outputs
                .get(&format!("{logical}Name"))
                .cloned()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: no {logical}Name output in {described}")
                });
            if *named {
                let stated = stated_name(&stack_name, logical);
                assert_eq!(
                    name, stated,
                    "case {case:?}: expected {logical} to carry the name the template stated, \
                     got {name:?}"
                );
            } else {
                let prefix = format!("{stack_name}-{logical}-");
                assert!(
                    name.starts_with(&prefix),
                    "case {case:?}: expected {logical} to carry a generated name starting \
                     {prefix:?}, got {name:?}"
                );
            }

            // The identity the rule states, computed from that name and the type's own ARN
            // kind.
            let expected = format!(
                "arn:aws:sagemaker:{REGION}:{ACCOUNT_ID}:{}{name}",
                subject.arn_segment
            );
            let reported = tracked.get(logical).cloned().unwrap_or_default();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the stack to track {logical} as {expected:?}, got \
                 {reported:?}"
            );
            let resolved = outputs.get(&format!("{logical}Ref")).cloned().unwrap_or_default();
            assert_eq!(
                resolved, expected,
                "case {case:?}: expected Ref {logical} to resolve to {expected:?}, got \
                 {resolved:?}"
            );

            // ...and the owning service holds the resource under that very ARN, addressed by
            // the name the attribute published: the stack and SageMaker agree on one identity.
            let (status, answered) = sagemaker(
                &router,
                subject.read,
                &json!({ subject.name_member: name }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from {} for {name:?}, got {status} with body \
                 {answered}",
                subject.read
            );
            assert_eq!(
                answered[subject.arn_member].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected SageMaker to hold {logical} under {expected:?}, got \
                 {answered}"
            );
        }
    }
}

/// The tag key CloudFormation records the NAME of the stack a resource belongs to under, on the
/// resource itself — one of the three records it keeps about every resource it provisions.
const STACK_NAME_TAG: &str = "aws:cloudformation:stack-name";

/// The tags SageMaker holds the resource `arn` under, as the key-to-value map a client reads
/// `ListTags` as — the tag operations' own view of the resource, addressed by the ARN the stack
/// publishes for it.
async fn held_tags(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, answered) = sagemaker(router, "ListTags", &json!({ "ResourceArn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListTags for {arn:?}, got {status} with body \
         {answered}"
    );
    answered["Tags"]
        .as_array()
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag["Key"].as_str()?.to_string(),
                        tag["Value"].as_str().unwrap_or_default().to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: a revision that restates only the `Tags` of these resources is applied IN PLACE —
/// SageMaker changes a resource's tags through its own tagging calls, over the ARN that is the
/// resource's identity — so every resource keeps the identity the stack published and ends up
/// carrying exactly the set the revision declares, CloudFormation's own records included.
#[tokio::test]
async fn a_tag_only_revision_keeps_each_identity_and_rewrites_the_tags() {
    let case = "a revision restating only the tags";
    let router = build_router();
    let stack_name = "sm-identity-tags";

    // What the create declares, and what the revision then declares: one value changed, one
    // key added, and one key dropped — the three things a tag reconciliation has to do.
    let created_with: &[(&str, &str)] = &[("owner", "first"), ("retired", "yes")];
    let revised_with: &[(&str, &str)] = &[("owner", "second"), ("tier", "gold")];

    let body = template(stack_name, true, created_with);
    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", body.as_str()),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
    );
    stack_resting_in(&router, case, stack_name, "CREATE_COMPLETE").await;
    let before = physical_ids(&router, case, stack_name).await;

    let revision = template(stack_name, true, revised_with);
    let (status, updated) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", revision.as_str()),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {updated}"
    );
    stack_resting_in(&router, case, stack_name, "UPDATE_COMPLETE").await;
    let after = physical_ids(&router, case, stack_name).await;

    for subject in SUBJECTS {
        let logical = subject.logical_id;
        let identity = before.get(logical).cloned().unwrap_or_default();
        assert!(
            !identity.is_empty(),
            "case {case:?}: expected the stack to track {logical}, got {before:?}"
        );
        // NOTHING was replaced: each resource keeps the identity every reference to it
        // resolved to before the revision.
        assert_eq!(
            after.get(logical).cloned().unwrap_or_default(),
            identity,
            "case {case:?}: expected {logical} to keep its identity {identity:?}, got {after:?}"
        );

        // ...and the tag set the owning service holds it under is the one the revision
        // declares: the changed value written, the added key written, the dropped key gone,
        // and CloudFormation's own record of the stack still there.
        let held = held_tags(&router, case, &identity).await;
        for (key, value) in revised_with {
            assert_eq!(
                held.get(*key).map(String::as_str),
                Some(*value),
                "case {case:?}: expected {logical} to carry {key}={value}, got {held:?}"
            );
        }
        for (key, _) in created_with {
            assert!(
                revised_with.iter().any(|(wanted, _)| wanted == key)
                    || !held.contains_key(*key),
                "case {case:?}: expected {logical} to have dropped {key}, got {held:?}"
            );
        }
        assert_eq!(
            held.get(STACK_NAME_TAG).map(String::as_str),
            Some(stack_name),
            "case {case:?}: expected {logical} to keep CloudFormation's own record of the \
             stack, got {held:?}"
        );
    }
}
