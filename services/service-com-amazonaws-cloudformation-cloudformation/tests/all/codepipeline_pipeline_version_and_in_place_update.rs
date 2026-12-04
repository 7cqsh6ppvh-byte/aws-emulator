// SPDX-License-Identifier: CC0-1.0

//! The VERSION an `AWS::CodePipeline::Pipeline` publishes, and what a changed declaration of
//! one does to the pipeline a stack already has.
//!
//! RULE: the `Version` attribute of a stack-provisioned pipeline is the version number
//! CodePipeline holds for that pipeline — "A new pipeline always has a version number of 1.
//! This number is incremented when a pipeline is updated" (`PipelineDeclaration$version`) — and
//! a changed declaration is applied to the LIVE pipeline through that service's own
//! `UpdatePipeline`, which takes the whole structure under the name the pipeline already
//! carries. So the pipeline keeps its name and its ARN across the update, the structure
//! CodePipeline reports is the one the template now declares, and `Fn::GetAtt
//! <Pipeline>.Version` resolves to the version in force after each deployment — never to
//! nothing, and never to a number this emulator computed instead of reading.
//!
//! The rows differ along what the rule generalises over: WHICH part of the structure the
//! update moves (a value inside an action's configuration, a whole stage added, the service
//! role the pipeline runs under), whether the declared and stack-level tag sets move with it,
//! and a deployment that changes no structure at all — where the rule says the number does not
//! move, because what it counts is updates to the pipeline rather than calls. A second case
//! walks three successive structure changes, so the increment is checked past the first one.
//!
//! No expected value is read out of the answer being checked: each version is the count of
//! structure changes the row made, each tag set is computed from what the row states, and the
//! identities the reads are taken by are the ones the stack publishes. Everything goes over the
//! wire each service speaks — awsQuery for CloudFormation, awsJson1.1 for CodePipeline —
//! through the one router `harness.rs` builds.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, router, settled_stack, xml_text, xml_texts, REGION,
};
use crate::lambda_function_stack_tags::tag_members;
use crate::stack_lifecycle::{acknowledging_iam, ACCOUNT_ID};

/// The logical ids every template here declares its resources under.
const PIPELINE_LOGICAL_ID: &str = "Pipeline";
const STORE_LOGICAL_ID: &str = "Store";
const ROLE_LOGICAL_ID: &str = "PipelineRole";
const OTHER_ROLE_LOGICAL_ID: &str = "StandbyRole";

/// The `X-Amz-Target` prefix CodePipeline's OPERATIONS.md records.
const CODEPIPELINE_TARGET_PREFIX: &str = "CodePipeline_20150709";

/// One CodePipeline request, over the awsJson1.1 wire its model declares.
async fn codepipeline(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/codepipeline/aws4_request, \
         SignedHeaders=host, Signature=0123456789abcdef"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://codepipeline.{REGION}.amazonaws.com/"))
        .header("host", format!("codepipeline.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{CODEPIPELINE_TARGET_PREFIX}.{operation}"),
        )
        .header("authorization", authorization)
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed CodePipeline request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The structure `GetPipeline` reports for the pipeline `name` names.
async fn reported_pipeline(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, read) = codepipeline(router, "GetPipeline", &json!({ "name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPipeline({name:?}) must answer 200, got {status} {read}"
    );
    read.get("pipeline").cloned().unwrap_or(Value::Null)
}

/// The ARN CodePipeline keys the pipeline `name` by: that service forms it with the bare
/// pipeline name as its resource path (`PipelineArn`'s own pattern), which is what every
/// tagging call of its takes.
fn pipeline_arn(name: &str) -> String {
    format!("arn:aws:codepipeline:{REGION}:{ACCOUNT_ID}:{name}")
}

/// The tags CodePipeline holds on the pipeline `name` names, as the map a client reads.
async fn held_tags(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> BTreeMap<String, String> {
    let arn = pipeline_arn(name);
    let (status, read) = codepipeline(
        router,
        "ListTagsForResource",
        &json!({ "resourceArn": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource({arn:?}) must answer 200, got {status} {read}"
    );
    read.get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get("key")?.as_str()?.to_string(),
                        tag.get("value")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The stack's outputs, keyed by `OutputKey`: the answer carries one `OutputValue` per key, so
/// the two parallel lists zip.
fn outputs_of(case: &str, described: &str) -> BTreeMap<String, String> {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?}"
    );
    keys.into_iter().zip(values).collect()
}

/// One output's value, or a panic naming the case and what was there.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// A declared `Tags` property as the `[{Key, Value}]` list a template writes it in.
fn declared_tags(tags: &[(&str, &str)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect(),
    )
}

/// The tag set the live pipeline must carry: the keys its own declaration states and the keys
/// the stack states.
///
/// The three `aws:cloudformation:*` records CloudFormation keeps are not among them:
/// CodePipeline's own tag rule refuses the reserved namespace, so no provisioning call carries
/// one.
fn expected_tags(
    declared: &[(&str, &str)],
    stack_tags: &[(&str, &str)],
) -> BTreeMap<String, String> {
    let mut expected = BTreeMap::new();
    for (key, value) in stack_tags.iter().chain(declared) {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    expected
}

/// A trust policy the two declared roles carry, so CodePipeline can assume either of them —
/// without which that service refuses the declaration outright.
fn trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "codepipeline.amazonaws.com" },
            "Action": "sts:AssumeRole"
        }]
    })
}

/// One structure a row declares for its pipeline: what the deployment is to make of it.
struct Shape {
    /// The `ObjectKey` the deploy action writes — one value inside an action's own
    /// `Configuration` map.
    object_key: &'static str,
    /// Whether a FURTHER deploy stage is declared, which is a change to the stage list rather
    /// than to a value inside one.
    extra_stage: bool,
    /// Which of the two declared roles the pipeline runs under, by logical id — the structure's
    /// `RoleArn`, which is no part of any stage.
    role: &'static str,
    /// The pipeline declaration's own `Tags`.
    tags: &'static [(&'static str, &'static str)],
}

/// One row of the table: a stack deployed at `before`, then updated to `after`.
struct Row {
    case: &'static str,
    stack: &'static str,
    pipeline: &'static str,
    before: Shape,
    after: Shape,
    /// The stack-level `Tags` the create supplies, and the ones the update supplies.
    stack_tags_before: &'static [(&'static str, &'static str)],
    stack_tags_after: &'static [(&'static str, &'static str)],
    /// The version the pipeline must publish once the update has landed: the create's 1 plus
    /// one per structure change, so a row that moves no structure stays at 1.
    version_after: i64,
}

const ROWS: &[Row] = &[
    Row {
        case: "a value inside an action's configuration changed",
        stack: "cp-version-configuration",
        pipeline: "cp-version-configuration-flow",
        before: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("app", "orders")],
        },
        after: Shape {
            object_key: "shipped-v2.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("app", "orders")],
        },
        stack_tags_before: &[("owner-team", "platform")],
        stack_tags_after: &[("owner-team", "platform")],
        version_after: 2,
    },
    Row {
        case: "a whole stage added to the structure, with a declared tag re-valued",
        stack: "cp-version-stage-added",
        pipeline: "cp-version-stage-added-flow",
        before: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("tier", "silver")],
        },
        after: Shape {
            object_key: "shipped.zip",
            extra_stage: true,
            role: ROLE_LOGICAL_ID,
            tags: &[("tier", "gold")],
        },
        stack_tags_before: &[("owner-team", "platform")],
        stack_tags_after: &[("owner-team", "platform")],
        version_after: 2,
    },
    Row {
        case: "the service role the pipeline runs under re-pointed, with a key dropped",
        stack: "cp-version-role-moved",
        pipeline: "cp-version-role-moved-flow",
        before: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("tier", "gold"), ("app", "notes")],
        },
        after: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: OTHER_ROLE_LOGICAL_ID,
            tags: &[("app", "notes")],
        },
        stack_tags_before: &[("environment", "test")],
        stack_tags_after: &[("environment", "production")],
        version_after: 2,
    },
    Row {
        case: "no structure moved at all, only the stack's own tags",
        stack: "cp-version-tags-only",
        pipeline: "cp-version-tags-only-flow",
        before: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("app", "orders")],
        },
        after: Shape {
            object_key: "shipped.zip",
            extra_stage: false,
            role: ROLE_LOGICAL_ID,
            tags: &[("app", "orders")],
        },
        stack_tags_before: &[("environment", "test"), ("retired-key", "yes")],
        stack_tags_after: &[("environment", "test")],
        version_after: 1,
    },
];

/// The template a row deploys at one of its two shapes: the artifact store, the two roles the
/// pipeline may run under, and the pipeline wired to both through `Ref`/`Fn::GetAtt`.
fn template(stack: &str, pipeline: &str, shape: &Shape) -> String {
    let mut stages = vec![
        json!({
            "Name": "Source",
            "Actions": [{
                "Name": "Fetch",
                "ActionTypeId": {
                    "Category": "Source", "Owner": "AWS", "Provider": "S3", "Version": "1"
                },
                "Configuration": {
                    "S3Bucket": { "Ref": STORE_LOGICAL_ID },
                    "S3ObjectKey": "source.zip",
                    "PollForSourceChanges": "false"
                },
                "OutputArtifacts": [{ "Name": "SourceOut" }],
                "RunOrder": 1
            }]
        }),
        json!({
            "Name": "Deploy",
            "Actions": [{
                "Name": "Ship",
                "ActionTypeId": {
                    "Category": "Deploy", "Owner": "AWS", "Provider": "S3", "Version": "1"
                },
                "Configuration": {
                    "BucketName": { "Ref": STORE_LOGICAL_ID },
                    "ObjectKey": shape.object_key,
                    "Extract": "false"
                },
                "InputArtifacts": [{ "Name": "SourceOut" }],
                "RunOrder": 1
            }]
        }),
    ];
    if shape.extra_stage {
        stages.push(json!({
            "Name": "Archive",
            "Actions": [{
                "Name": "Keep",
                "ActionTypeId": {
                    "Category": "Deploy", "Owner": "AWS", "Provider": "S3", "Version": "1"
                },
                "Configuration": {
                    "BucketName": { "Ref": STORE_LOGICAL_ID },
                    "ObjectKey": "archived.zip",
                    "Extract": "false"
                },
                "InputArtifacts": [{ "Name": "SourceOut" }],
                "RunOrder": 1
            }]
        }));
    }
    let mut properties = json!({
        "Name": pipeline,
        "RoleArn": { "Fn::GetAtt": [shape.role, "Arn"] },
        "ArtifactStore": { "Type": "S3", "Location": { "Ref": STORE_LOGICAL_ID } },
        "Stages": stages
    });
    if !shape.tags.is_empty() {
        properties["Tags"] = declared_tags(shape.tags);
    }
    json!({
        "Resources": {
            STORE_LOGICAL_ID: {
                "Type": "AWS::S3::Bucket",
                "Properties": {
                    "BucketName": format!("{stack}-store"),
                    "VersioningConfiguration": { "Status": "Enabled" }
                }
            },
            ROLE_LOGICAL_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{stack}-role"),
                    "AssumeRolePolicyDocument": trust_policy()
                }
            },
            OTHER_ROLE_LOGICAL_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{stack}-standby-role"),
                    "AssumeRolePolicyDocument": trust_policy()
                }
            },
            PIPELINE_LOGICAL_ID: {
                "Type": "AWS::CodePipeline::Pipeline",
                "Properties": properties
            }
        },
        "Outputs": {
            "PipelineRef": { "Value": { "Ref": PIPELINE_LOGICAL_ID } },
            "PipelineArn": { "Value": { "Fn::GetAtt": [PIPELINE_LOGICAL_ID, "Arn"] } },
            "PipelineVersion": { "Value": { "Fn::GetAtt": [PIPELINE_LOGICAL_ID, "Version"] } },
            "RoleArn": { "Value": { "Fn::GetAtt": [ROLE_LOGICAL_ID, "Arn"] } },
            "StandbyRoleArn": { "Value": { "Fn::GetAtt": [OTHER_ROLE_LOGICAL_ID, "Arn"] } }
        }
    })
    .to_string()
}

/// Deploy `template` as a NEW stack and answer the body `DescribeStacks` settles on.
async fn created(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    body: &str,
    stack_tags: &[(&str, &str)],
) -> String {
    let (status, answered) = create_stack(
        router,
        stack,
        body,
        &acknowledging_iam(&tag_members(stack_tags)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} {answered}"
    );
    settled_stack(case, router, REGION, stack).await
}

/// Update `stack` to `body` and answer the body `DescribeStacks` settles on.
async fn updated(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    body: &str,
    stack_tags: &[(&str, &str)],
) -> String {
    let mut members = vec![member("StackName", stack), member("TemplateBody", body)];
    members.extend(acknowledging_iam(&tag_members(stack_tags)));
    let (status, answered) = call(router, "UpdateStack", &members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateStack must be accepted, got {status} {answered}"
    );
    settled_stack(case, router, REGION, stack).await
}

/// The stage names the reported structure declares, in order.
fn stage_names(pipeline: &Value) -> Vec<String> {
    pipeline
        .get("stages")
        .and_then(Value::as_array)
        .map(|stages| {
            stages
                .iter()
                .map(|stage| {
                    stage
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `ObjectKey` the reported structure's deploy action writes.
fn deploy_object_key(pipeline: &Value) -> Option<String> {
    pipeline
        .get("stages")
        .and_then(Value::as_array)?
        .iter()
        .find(|stage| stage.get("name").and_then(Value::as_str) == Some("Deploy"))?
        .get("actions")?
        .as_array()?
        .first()?
        .get("configuration")?
        .get("ObjectKey")?
        .as_str()
        .map(str::to_string)
}

/// The stage names a shape declares, which is what the live pipeline must report for it.
fn expected_stages(shape: &Shape) -> Vec<String> {
    let mut names = vec!["Source".to_string(), "Deploy".to_string()];
    if shape.extra_stage {
        names.push("Archive".to_string());
    }
    names
}

#[tokio::test]
async fn a_pipelines_published_version_follows_the_structure_updates_a_stack_applies() {
    for row in ROWS {
        let case = row.case;
        let router = router();

        let body = template(row.stack, row.pipeline, &row.before);
        let described = created(&router, case, row.stack, &body, row.stack_tags_before).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: the stack must deploy, got {described}"
        );
        let outputs = outputs_of(case, &described);

        // THE RULE, first half: a pipeline CodePipeline has just created is at version 1, and
        // that is what the stack publishes for it.
        assert_eq!(
            output(&outputs, "PipelineVersion", case),
            "1",
            "case {case:?}: a created pipeline publishes version 1, got {outputs:?}"
        );
        assert_eq!(
            output(&outputs, "PipelineRef", case),
            row.pipeline,
            "case {case:?}: Ref must be the pipeline name, got {outputs:?}"
        );
        assert_eq!(
            output(&outputs, "PipelineArn", case),
            pipeline_arn(row.pipeline),
            "case {case:?}: expected the ARN CodePipeline keys the pipeline by, got {outputs:?}"
        );
        let reported = reported_pipeline(&router, case, row.pipeline).await;
        assert_eq!(
            reported.get("version").and_then(Value::as_i64),
            Some(1),
            "case {case:?}: CodePipeline must hold the created pipeline at version 1, got \
             {reported}"
        );
        let held = held_tags(&router, case, row.pipeline).await;
        let expected = expected_tags(row.before.tags, row.stack_tags_before);
        assert_eq!(
            held, expected,
            "case {case:?}: the created pipeline must carry {expected:?}, got {held:?}"
        );

        let body = template(row.stack, row.pipeline, &row.after);
        let described = updated(&router, case, row.stack, &body, row.stack_tags_after).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: the update must complete, got {described}"
        );
        let after = outputs_of(case, &described);

        // The change was applied IN PLACE: the pipeline kept the name it is keyed by, and with
        // it the ARN the stack published.
        for key in ["PipelineRef", "PipelineArn"] {
            assert_eq!(
                output(&after, key, case),
                output(&outputs, key, case),
                "case {case:?}: an in-place update keeps the output {key:?}, got {after:?}"
            );
        }

        // THE RULE, second half: the version the stack publishes is the one CodePipeline now
        // holds — the created 1 moved on by each structure update, and no further.
        assert_eq!(
            output(&after, "PipelineVersion", case),
            row.version_after.to_string(),
            "case {case:?}: expected the pipeline at version {}, got {after:?}",
            row.version_after
        );
        let reported = reported_pipeline(&router, case, row.pipeline).await;
        assert_eq!(
            reported.get("version").and_then(Value::as_i64),
            Some(row.version_after),
            "case {case:?}: expected CodePipeline to hold version {}, got {reported}",
            row.version_after
        );

        // ...and the structure it holds is the one the template now declares.
        assert_eq!(
            stage_names(&reported),
            expected_stages(&row.after),
            "case {case:?}: expected the declared stages {:?}, got {reported}",
            expected_stages(&row.after)
        );
        assert_eq!(
            deploy_object_key(&reported).as_deref(),
            Some(row.after.object_key),
            "case {case:?}: expected the declared ObjectKey {:?}, got {reported}",
            row.after.object_key
        );
        let role_output = if row.after.role == OTHER_ROLE_LOGICAL_ID {
            "StandbyRoleArn"
        } else {
            "RoleArn"
        };
        assert_eq!(
            reported.get("roleArn").and_then(Value::as_str),
            Some(output(&after, role_output, case).as_str()),
            "case {case:?}: expected the pipeline to run under the declared role {:?}, got \
             {reported}",
            row.after.role
        );

        // The tag set the live pipeline carries is the one the updated template and the
        // update's own stack tags state.
        let held = held_tags(&router, case, row.pipeline).await;
        let expected = expected_tags(row.after.tags, row.stack_tags_after);
        assert_eq!(
            held, expected,
            "case {case:?}: after the update the pipeline must carry {expected:?}, got {held:?}"
        );
    }
}

#[tokio::test]
async fn each_successive_structure_update_increments_the_published_version() {
    let case = "three successive structure changes";
    let stack = "cp-version-successive";
    let pipeline = "cp-version-successive-flow";
    let router = router();
    let shape_of = |object_key: &'static str, extra_stage: bool| Shape {
        object_key,
        extra_stage,
        role: ROLE_LOGICAL_ID,
        tags: &[],
    };

    let described = created(
        &router,
        case,
        stack,
        &template(stack, pipeline, &shape_of("shipped.zip", false)),
        &[],
    )
    .await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: the stack must deploy, got {described}"
    );
    assert_eq!(
        output(&outputs_of(case, &described), "PipelineVersion", case),
        "1",
        "case {case:?}: a created pipeline publishes version 1, got {described}"
    );

    // Each deployment states a structure the pipeline does not have yet, so each one moves the
    // number on by one — a value inside an action, a stage added, then that value again.
    let deployments: &[(&'static str, bool, &str)] = &[
        ("shipped-v2.zip", false, "2"),
        ("shipped-v2.zip", true, "3"),
        ("shipped-v3.zip", true, "4"),
    ];
    for &(object_key, extra_stage, expected) in deployments {
        let described = updated(
            &router,
            case,
            stack,
            &template(stack, pipeline, &shape_of(object_key, extra_stage)),
            &[],
        )
        .await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: the update to {object_key:?} must complete, got {described}"
        );
        let outputs = outputs_of(case, &described);
        assert_eq!(
            output(&outputs, "PipelineVersion", case).as_str(),
            expected,
            "case {case:?}: after deploying {object_key:?} expected version {expected:?}, got \
             {outputs:?}"
        );
        let reported = reported_pipeline(&router, case, pipeline).await;
        assert_eq!(
            reported.get("version").and_then(Value::as_i64),
            expected.parse::<i64>().ok(),
            "case {case:?}: expected CodePipeline to hold version {expected:?}, got {reported}"
        );
    }
}
