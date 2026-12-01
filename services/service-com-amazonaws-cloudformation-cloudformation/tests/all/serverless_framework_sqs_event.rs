// SPDX-License-Identifier: CC0-1.0

//! What a Serverless Framework deploy of a function bound to `sqs` events produces, end to end
//! over the wires a client uses: the two-phase deploy that CLI makes (the deployment-bucket
//! stack first, the package uploaded into it, then the service stack over the same name), the
//! terminal statuses the deploy's own poll loop waits for, and the delivery the declared
//! mapping then really makes.
//!
//! RULE under test: **every resource of a stack operation reaches a TERMINAL status — the
//! stack's own `*_COMPLETE`/`*_FAILED` and each declared resource's — so a client polling
//! `DescribeStacks` and `DescribeStackEvents` always arrives at a verdict; and an
//! `AWS::Lambda::EventSourceMapping` a stack declares over a queue of the same stack polls that
//! queue and invokes the function it names with exactly the records its `FilterCriteria` admit,
//! leaving its source holding nothing.** A resource whose creation is held open while the
//! owning service settles it (`EventSourceMappingConfiguration$State` is `Creating` "while
//! Lambda stands the poller up") still has to settle: the hold is on the owning service's own
//! span, not on the client.
//!
//! The two tests differ along what the rule generalises over: how many `sqs` events the
//! function is bound to, whether the events carry `FilterCriteria` at all, how many patterns
//! one mapping carries, and how many messages are sent — and both drive the deploy ROUTE the
//! CLI takes (`CreateStack` of the deployment bucket, `PutObject` of the package,
//! `UpdateStack` of the whole service), so the update half of the lifecycle is under the rule
//! too.
//!
//! Every observation is one a client makes: the stack's status and events over the awsQuery
//! wire, the mapping AWS Lambda holds under the id the stack published over Lambda's restJson1
//! wire, and the queues over Amazon SQS's own. The handler forwards each record it was handed
//! to a second queue the same service declares, so what the function was invoked WITH is read
//! off a queue rather than inferred.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use smithy_server_runtime::MultiServiceRouter;

use crate::declared_topic_policy_decides_the_alarm_action::sqs;
use crate::harness::{call, member, settled_stack_status, xml_blocks, xml_text, REGION};
use crate::hotswapped_function_code::{lambda, package};
use crate::stack_lifecycle::acknowledging_iam;
use crate::stack_resource_provisioning::s3;

/// The statuses the two phases of the deploy settle on.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// Where `CreateEventSourceMapping` is bound, which is also the collection ONE mapping is
/// addressed inside.
const MAPPINGS_URI: &str = "/2015-03-31/event-source-mappings";

/// The `State` a mapping that polls its event source reports
/// (`EventSourceMappingConfiguration$State`).
const STATE_ENABLED: &str = "Enabled";

/// The stage the CLI deploys to unless told another, which is part of every name it generates.
const STAGE: &str = "dev";

/// The logical id the CLI gives the bucket it uploads a service's artifacts into, which is also
/// the resource it reads to decide whether the service is already deployed.
const DEPLOYMENT_BUCKET: &str = "ServerlessDeploymentBucket";

/// The runtime and handler the deployed service declares, and the file the package carries the
/// source as (`handler.handler` is `handler.py`).
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "handler.handler";
const SOURCE_FILE: &str = "handler.py";

/// The function `Timeout` and `MemorySize` the CLI defaults to, which is what the generated
/// template carries. The queue's own visibility timeout has to be at least this for Lambda to
/// take the mapping, and Amazon SQS's default (30 s) is.
const FUNCTION_TIMEOUT: u64 = 6;
const FUNCTION_MEMORY: u64 = 1024;

/// How long an observation of work the CLOCK owes — a stack settling, a mapping standing its
/// poller up, a delivery — keeps looking before this suite calls it a hang, and how long it
/// hands the runtime back between two looks.
///
/// A generous wall-clock deadline on a loop that waits for the CONDITION: a case fails only
/// when the work did not happen at all.
const BUDGET: Duration = Duration::from_secs(90);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the deployed package carries: it forwards every record it was handed to the
/// queue its environment names, addressed by NAME through Amazon SQS's own `GetQueueUrl`, so
/// nothing in the source is computed by the deployment.
const FORWARDING_HANDLER: &str = r#"
import json
import os

import boto3


def handler(event, context):
    client = boto3.client("sqs")
    url = client.get_queue_url(QueueName=os.environ["MARKER_QUEUE"])["QueueUrl"]
    for record in event["Records"]:
        client.send_message(QueueUrl=url, MessageBody=json.dumps(record))
    return {"forwarded": len(event["Records"])}
"#;

/// A router carrying CloudFormation and the services the deployed estate lives in, all on ONE
/// engine — the shape `core/router/src/lib.rs` mounts every service in.
///
/// Its own router rather than the shared harness's, for the reason
/// `lambda_event_source_mapping_batch_item_failures.rs` records: mounting Amazon SQS for every
/// suite of this target would change what the accounts those suites build hold.
fn serverless_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// One `sqs` event the deployed function is bound to: the queue it reads, and the
/// `filterPatterns` the event declares (empty for an event that declares none).
struct Event {
    /// The logical id the queue carries in the service's own `resources` section.
    queue_logical: &'static str,
    /// The patterns the event's `filterPatterns` become, each one `FilterCriteria$Filters`
    /// entry's `Pattern`, written in the event-pattern language that member takes.
    patterns: &'static [&'static str],
    /// A body the patterns ADMIT, and one they reject — each decided by the body's own text, so
    /// nothing in the deployed handler is keyed to these values.
    admitted: &'static str,
    rejected: Option<&'static str>,
}

impl Event {
    /// The queue's own name, which is what the service's `resources` section declares.
    fn queue_name(&self, service: &str) -> String {
        format!("{service}-{}", self.queue_logical.to_lowercase())
    }

    /// The logical id the CLI gives the mapping of this event:
    /// `<Function>EventSourceMappingSQS<Queue>`.
    fn mapping_logical(&self) -> String {
        format!("ConsumerEventSourceMappingSQS{}", self.queue_logical)
    }
}

/// The names one deployed service carries, every one computed from the service name the way the
/// CLI computes it.
struct Names {
    service: String,
}

impl Names {
    fn of(service: &str) -> Self {
        Self {
            service: service.to_string(),
        }
    }

    /// The stack the CLI deploys the service as: `<service>-<stage>`.
    fn stack(&self) -> String {
        format!("{}-{STAGE}", self.service)
    }

    /// The function it generates for the one declared function: `<service>-<stage>-<name>`.
    fn function(&self) -> String {
        format!("{}-{STAGE}-consumer", self.service)
    }

    /// The log group the function writes to, declared in the same template.
    fn log_group(&self) -> String {
        format!("/aws/lambda/{}", self.function())
    }

    /// The role it generates: `<service>-<stage>-<region>-lambdaRole`.
    fn role(&self) -> String {
        format!("{}-{STAGE}-{REGION}-lambdaRole", self.service)
    }

    /// The queue the handler forwards every record it was handed to, declared beside the
    /// sources in the service's `resources` section.
    fn marker_queue(&self) -> String {
        format!("{}-markers", self.service)
    }
}

/// The template `serverless deploy` creates FIRST: the deployment bucket the package is uploaded
/// into, and the policy the CLI attaches to it, with the bucket's name published as an output.
fn bootstrap_template() -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "The AWS CloudFormation template for this Serverless application",
        "Resources": {
            "ServerlessDeploymentBucket": {
                "Type": "AWS::S3::Bucket",
                "Properties": {
                    "BucketEncryption": {
                        "ServerSideEncryptionConfiguration": [
                            {"ServerSideEncryptionByDefault": {"SSEAlgorithm": "AES256"}},
                        ],
                    },
                },
            },
            "ServerlessDeploymentBucketPolicy": {
                "Type": "AWS::S3::BucketPolicy",
                "Properties": {
                    "Bucket": {"Ref": "ServerlessDeploymentBucket"},
                    "PolicyDocument": {
                        "Statement": [{
                            "Action": "s3:*",
                            "Effect": "Deny",
                            "Principal": "*",
                            "Resource": [
                                {"Fn::Join": ["", [
                                    "arn:", {"Ref": "AWS::Partition"}, ":s3:::",
                                    {"Ref": "ServerlessDeploymentBucket"}, "/*",
                                ]]},
                                {"Fn::Join": ["", [
                                    "arn:", {"Ref": "AWS::Partition"}, ":s3:::",
                                    {"Ref": "ServerlessDeploymentBucket"},
                                ]]},
                            ],
                            "Condition": {"Bool": {"aws:SecureTransport": false}},
                        }],
                    },
                },
            },
        },
        "Outputs": {
            "ServerlessDeploymentBucketName": {
                "Value": {"Ref": "ServerlessDeploymentBucket"},
            },
        },
    })
    .to_string()
}

/// The statements the CLI puts on the one inline policy of the generated role: the log group's
/// own, the queue reads each `sqs` event earns, and the send the service's own IAM statement
/// asks for so the handler can forward what it was handed.
fn role_statements(names: &Names, events: &[Event]) -> Vec<Value> {
    let mut statements = vec![
        json!({
            "Effect": "Allow",
            "Action": ["logs:CreateLogStream", "logs:CreateLogGroup", "logs:TagResource"],
            "Resource": [{"Fn::Sub": format!(
                "arn:${{AWS::Partition}}:logs:${{AWS::Region}}:${{AWS::AccountId}}:log-group:\
                 /aws/lambda/{}-{STAGE}*:*",
                names.service,
            )}],
        }),
        json!({
            "Effect": "Allow",
            "Action": ["logs:PutLogEvents"],
            "Resource": [{"Fn::Sub": format!(
                "arn:${{AWS::Partition}}:logs:${{AWS::Region}}:${{AWS::AccountId}}:log-group:\
                 /aws/lambda/{}-{STAGE}*:*:*",
                names.service,
            )}],
        }),
    ];
    for event in events {
        statements.push(json!({
            "Effect": "Allow",
            "Action": ["sqs:ReceiveMessage", "sqs:DeleteMessage", "sqs:GetQueueAttributes"],
            "Resource": [{"Fn::GetAtt": [event.queue_logical, "Arn"]}],
        }));
    }
    statements.push(json!({
        "Effect": "Allow",
        "Action": ["sqs:SendMessage", "sqs:GetQueueUrl"],
        "Resource": [{"Fn::GetAtt": ["Markers", "Arn"]}],
    }));
    statements
}

/// The whole service template the CLI submits once the package is uploaded: the deployment
/// bucket it already created, the function's log group, the generated role, the function whose
/// code is the uploaded object, the version that code earns, the queues the service declares and
/// one `AWS::Lambda::EventSourceMapping` per `sqs` event.
fn service_template(names: &Names, code_key: &str, code_sha256: &str, events: &[Event]) -> String {
    let mut document: Value = serde_json::from_str(&bootstrap_template())
        .expect("the bootstrap template is a JSON document");
    let resources = document["Resources"]
        .as_object_mut()
        .expect("the template's resources");
    resources.insert(
        "ConsumerLogGroup".to_string(),
        json!({
            "Type": "AWS::Logs::LogGroup",
            "Properties": {"LogGroupName": names.log_group()},
        }),
    );
    resources.insert(
        "IamRoleLambdaExecution".to_string(),
        json!({
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {"Service": ["lambda.amazonaws.com"]},
                        "Action": ["sts:AssumeRole"],
                    }],
                },
                "Policies": [{
                    "PolicyName": {"Fn::Join": ["-", [&names.service, STAGE, "lambda"]]},
                    "PolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": role_statements(names, events),
                    },
                }],
                "Path": "/",
                "RoleName": {"Fn::Join": [
                    "-", [&names.service, STAGE, {"Ref": "AWS::Region"}, "lambdaRole"],
                ]},
            },
        }),
    );
    resources.insert(
        "ConsumerLambdaFunction".to_string(),
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "Code": {
                    "S3Bucket": {"Ref": "ServerlessDeploymentBucket"},
                    "S3Key": code_key,
                },
                "Handler": HANDLER,
                "Runtime": RUNTIME,
                "FunctionName": names.function(),
                "MemorySize": FUNCTION_MEMORY,
                "Timeout": FUNCTION_TIMEOUT,
                "Environment": {"Variables": {"MARKER_QUEUE": names.marker_queue()}},
                "Role": {"Fn::GetAtt": ["IamRoleLambdaExecution", "Arn"]},
            },
            "DependsOn": ["ConsumerLogGroup", "IamRoleLambdaExecution"],
        }),
    );
    resources.insert(
        version_logical(code_sha256),
        json!({
            "Type": "AWS::Lambda::Version",
            "DeletionPolicy": "Retain",
            "Properties": {
                "FunctionName": {"Ref": "ConsumerLambdaFunction"},
                "CodeSha256": code_sha256,
            },
        }),
    );
    resources.insert(
        "Markers".to_string(),
        json!({
            "Type": "AWS::SQS::Queue",
            "Properties": {"QueueName": names.marker_queue()},
        }),
    );
    for event in events {
        resources.insert(
            event.queue_logical.to_string(),
            json!({
                "Type": "AWS::SQS::Queue",
                "Properties": {"QueueName": event.queue_name(&names.service)},
            }),
        );
        let mut properties = json!({
            "BatchSize": 10,
            "EventSourceArn": {"Fn::GetAtt": [event.queue_logical, "Arn"]},
            "FunctionName": {"Fn::GetAtt": ["ConsumerLambdaFunction", "Arn"]},
            "Enabled": true,
        });
        if !event.patterns.is_empty() {
            let filters: Vec<Value> = event
                .patterns
                .iter()
                .map(|pattern| json!({"Pattern": pattern}))
                .collect();
            properties["FilterCriteria"] = json!({"Filters": filters});
        }
        resources.insert(
            event.mapping_logical(),
            json!({
                "Type": "AWS::Lambda::EventSourceMapping",
                "DependsOn": ["IamRoleLambdaExecution"],
                "Properties": properties,
            }),
        );
    }
    document["Outputs"]["ConsumerLambdaFunctionQualifiedArn"] = json!({
        "Description": "Current Lambda function version",
        "Value": {"Ref": version_logical(code_sha256)},
    });
    document.to_string()
}

/// The logical id the CLI gives the version resource: `<Function>LambdaVersion<digest>`, with
/// the digest reduced to the characters a logical id admits.
fn version_logical(code_sha256: &str) -> String {
    let digest: String = code_sha256
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    format!("ConsumerLambdaVersion{digest}")
}

/// The `CodeSha256` of the uploaded package, which is what the version resource declares: the
/// base64 of the archive's SHA-256, as AWS Lambda reports it.
fn code_sha256(zip: &[u8]) -> String {
    aws_smithy_types::base64::encode(Sha256::digest(zip).as_slice())
}

/// The key the CLI uploads the package under:
/// `serverless/<service>/<stage>/<timestamp>-<iso>/<service>.zip`.
fn code_key(names: &Names) -> String {
    format!(
        "serverless/{}/{STAGE}/1762790000000-2026-11-10T16:57:32.000Z/{}.zip",
        names.service, names.service
    )
}

/// The `OutputValue` the stack reports under `key`, read INSIDE the `Outputs` block.
fn output(xml: &str, key: &str) -> Option<String> {
    let block = xml_blocks(xml, "Outputs").into_iter().next()?;
    xml_blocks(&block, "member")
        .into_iter()
        .find(|entry| xml_text(entry, "OutputKey").as_deref() == Some(key))
        .and_then(|entry| xml_text(&entry, "OutputValue"))
}

/// Every `(LogicalResourceId, ResourceStatus)` the stack reports for its resources.
async fn reported_resources(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String)> {
    let (status, body) = call(
        router,
        "DescribeStackResources",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with {body}"
    );
    let block = xml_blocks(&body, "StackResources")
        .into_iter()
        .next()
        .unwrap_or_default();
    xml_blocks(&block, "member")
        .into_iter()
        .map(|entry| {
            (
                xml_text(&entry, "LogicalResourceId").unwrap_or_default(),
                xml_text(&entry, "ResourceStatus").unwrap_or_default(),
            )
        })
        .collect()
}

/// The reasons the stack recorded, for a failure message that says WHY a deploy did not settle
/// the way the case expected.
async fn recorded_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    crate::harness::xml_texts(&body, "ResourceStatusReason")
}

/// The physical id the stack published for one of its logical resources.
async fn physical_id(router: &MultiServiceRouter, case: &str, stack: &str, logical: &str) -> String {
    let (status, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResource for {logical}, got {status} \
         with {body}"
    );
    xml_text(&body, "PhysicalResourceId")
        .unwrap_or_else(|| panic!("case {case:?}: no PhysicalResourceId for {logical} in {body}"))
}

/// Deploy one service the way `serverless deploy` deploys it, and answer the deployment bucket
/// it created the package in.
///
/// The route is the CLI's own: the deployment-bucket stack first, the package uploaded into the
/// bucket it published, then the whole service over the same stack name as an UPDATE. Each phase
/// waits for the stack to SETTLE — the condition the CLI's own poll loop waits for — and fails
/// the case with what the stack recorded if it settled on anything else.
async fn deploy(router: &MultiServiceRouter, case: &str, names: &Names, events: &[Event]) {
    let stack = names.stack();

    // 0. The read the CLI decides CREATE-or-UPDATE by: the deployment bucket of a stack that is
    //    not there. A stack this account holds no record of is REFUSED, and the refusal says the
    //    stack does not exist — which is what tells the caller to create it rather than update.
    let (status, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", &stack),
            member("LogicalResourceId", DEPLOYMENT_BUCKET),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the deployment bucket of an undeployed stack to be refused, got \
         {status} with {body}"
    );
    let message = xml_text(&body, "Message").unwrap_or_default();
    assert!(
        message.contains(&stack) && message.contains("does not exist"),
        "case {case:?}: expected the refusal to say the stack does not exist, got {message:?}"
    );

    // 1. The deployment-bucket stack, which is what the CLI creates before it uploads anything.
    let (status, body) = call(
        router,
        "CreateStack",
        &acknowledging_iam(&[
            member("StackName", &stack),
            member("TemplateBody", &bootstrap_template()),
        ]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
    );
    let settled = settled_stack_status(case, router, REGION, &stack).await;
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the deployment-bucket stack to settle on {CREATE_COMPLETE}, got \
         {settled:?} because {:?}",
        recorded_reasons(router, &stack).await
    );
    let (_, described) = call(router, "DescribeStacks", &[member("StackName", &stack)]).await;
    let published = output(&described, "ServerlessDeploymentBucketName").unwrap_or_else(|| {
        panic!("case {case:?}: the deployment-bucket stack published no bucket: {described}")
    });
    // The CLI reads the bucket it uploads into off the RESOURCE, so both readings of it have to
    // name the same bucket.
    let bucket = physical_id(router, case, &stack, DEPLOYMENT_BUCKET).await;
    assert_eq!(
        bucket, published,
        "case {case:?}: expected the deployment bucket's physical id and the output that \
         publishes it to be the same bucket, got {bucket:?} and {published:?}"
    );

    // 2. The artifacts, uploaded into that bucket exactly as the CLI uploads them — after the
    //    listing it takes of what the prefix already holds.
    let prefix = format!("serverless/{}/{STAGE}", names.service);
    let listed = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        b"",
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: expected the deployment bucket to be listable under {prefix}, got {} {}",
        listed.status, listed.body
    );
    let archive = package(SOURCE_FILE, FORWARDING_HANDLER);
    let key = code_key(names);
    let uploaded = s3(router, "PUT", &format!("/{bucket}/{key}"), &archive).await;
    assert!(
        (200..300).contains(&uploaded.status),
        "case {case:?}: expected the package to be uploaded to {bucket}/{key}, got {} {}",
        uploaded.status,
        uploaded.body
    );
    let template = service_template(names, &key, &code_sha256(&archive), events);
    let staged_template = s3(
        router,
        "PUT",
        &format!(
            "/{bucket}/{}/compiled-cloudformation-template.json",
            key.rsplit_once('/').map(|(head, _)| head).unwrap_or(&key)
        ),
        template.as_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&staged_template.status),
        "case {case:?}: expected the compiled template to be uploaded beside the package, got {} \
         {}",
        staged_template.status,
        staged_template.body
    );

    // 3. The whole service, submitted over the same stack as an update.
    let (status, body) = call(
        router,
        "UpdateStack",
        &acknowledging_iam(&[
            member("StackName", &stack),
            member("TemplateBody", &template),
        ]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with {body}"
    );
    let settled = settled_stack_status(case, router, REGION, &stack).await;
    assert_eq!(
        settled, UPDATE_COMPLETE,
        "case {case:?}: expected the service stack to settle on {UPDATE_COMPLETE}, got \
         {settled:?} because {:?}",
        recorded_reasons(router, &stack).await
    );

    // 4. Every resource of it reports a terminal status of its own — the mapping included, which
    //    is what a client reading the deployment's resources arrives at a verdict from.
    let role = physical_id(router, case, &stack, "IamRoleLambdaExecution").await;
    assert_eq!(
        role,
        names.role(),
        "case {case:?}: expected the stack to publish the role name the template generated, got \
         {role:?}"
    );
    let reported = reported_resources(router, case, &stack).await;
    let unsettled: Vec<&(String, String)> = reported
        .iter()
        .filter(|(_, status)| !status.ends_with("_COMPLETE") && !status.ends_with("_FAILED"))
        .collect();
    assert!(
        unsettled.is_empty(),
        "case {case:?}: expected every resource of the deploy to reach a terminal status, got \
         {unsettled:?} of {reported:?}"
    );
    let declared: BTreeSet<String> = events
        .iter()
        .map(|event| event.mapping_logical())
        .chain(["ConsumerLambdaFunction".to_string()])
        .collect();
    let settled_ids: BTreeSet<String> = reported
        .iter()
        .filter(|(_, status)| status.ends_with("_COMPLETE"))
        .map(|(logical, _)| logical.clone())
        .collect();
    assert!(
        declared.is_subset(&settled_ids),
        "case {case:?}: expected {declared:?} among the resources the deploy completed, got \
         {reported:?}"
    );

    // 5. And the stack's own events carry BOTH ends of each phase, oldest first: the
    //    `*_IN_PROGRESS` a poll loop takes as the start of the operation it is watching and the
    //    terminal status it returns on.
    let own = crate::harness::stack_own_events(router, case, &stack).await;
    let statuses: Vec<String> = own
        .iter()
        .map(|event| event.resource_status.clone())
        .collect();
    assert_eq!(
        statuses,
        vec![
            "CREATE_IN_PROGRESS",
            CREATE_COMPLETE,
            "UPDATE_IN_PROGRESS",
            // The cleanup phase an update's completion goes through before it is complete,
            // which CloudFormation reports as a status of the stack's own.
            "UPDATE_COMPLETE_CLEANUP_IN_PROGRESS",
            UPDATE_COMPLETE,
        ],
        "case {case:?}: expected the stack's own events to carry both ends of each phase, got \
         {statuses:?}"
    );
    let (_, events) = call(router, "DescribeStackEvents", &[member("StackName", &stack)]).await;
    for entry in xml_blocks(&events, "member") {
        let stamped = xml_text(&entry, "EventId").is_some() && xml_text(&entry, "Timestamp").is_some();
        assert!(
            stamped,
            "case {case:?}: expected every recorded event to carry an id and a timestamp, got \
             {entry}"
        );
    }
}

/// Poll `GetEventSourceMapping` until Lambda reports the mapping `Enabled` — the state a mapping
/// that polls its source is in — and answer the body it last reported.
async fn mapping_until_enabled(router: &MultiServiceRouter, case: &str, uuid: &str) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        let answered = lambda(router, "GET", &format!("{MAPPINGS_URI}/{uuid}"), &[], &[]).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected GetEventSourceMapping to resolve the id the stack published, \
             got {} with {}",
            answered.status, answered.body
        );
        if answered.body["State"].as_str() == Some(STATE_ENABLED) {
            return answered.body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping {uuid} never reported {STATE_ENABLED}, last read {}",
            answered.body
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The url of the queue called `name`, through Amazon SQS's own `GetQueueUrl`.
async fn queue_url(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, read) = sqs(router, "GetQueueUrl", &json!({"QueueName": name})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetQueueUrl {name:?}, got {status} with {read}"
    );
    read["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetQueueUrl {name:?} reports no url: {read}"))
        .to_string()
}

/// Send one body to the queue at `url`.
async fn send(router: &MultiServiceRouter, case: &str, url: &str, body: &str) {
    let (status, sent) = sqs(
        router,
        "SendMessage",
        &json!({"QueueUrl": url, "MessageBody": body}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from SendMessage, got {status} with {sent}"
    );
}

/// How many records the queue at `url` still holds, visible or in flight.
async fn held(router: &MultiServiceRouter, case: &str, url: &str) -> u64 {
    let (status, read) = sqs(
        router,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "AttributeNames": [
                "ApproximateNumberOfMessages",
                "ApproximateNumberOfMessagesNotVisible",
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetQueueAttributes, got {status} with {read}"
    );
    [
        "ApproximateNumberOfMessages",
        "ApproximateNumberOfMessagesNotVisible",
    ]
    .iter()
    .map(|attribute| {
        read["Attributes"][attribute]
            .as_str()
            .and_then(|count| count.parse::<u64>().ok())
            .unwrap_or_default()
    })
    .sum()
}

/// Wait until every queue of `urls` holds nothing, and answer what each held when the wait
/// ended.
async fn until_drained(router: &MultiServiceRouter, case: &str, urls: &[String]) -> Vec<u64> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let mut counts = Vec::with_capacity(urls.len());
        for url in urls {
            counts.push(held(router, case, url).await);
        }
        if counts.iter().all(|count| *count == 0) || Instant::now() >= deadline {
            return counts;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Take whatever the handler has forwarded to the marker queue, deleting each message, and
/// answer the records it reported.
async fn take_markers(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let (status, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ReceiveMessage, got {status} with {received}"
    );
    let mut records = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        let text = message["Body"].as_str().unwrap_or_default().to_string();
        sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        records.push(serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a forwarded record as JSON, got {text:?} ({error})")
        }));
    }
    records
}

/// Collect forwarded records until `wanted` of them have arrived or [`BUDGET`] passes.
async fn forwarded(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        seen.extend(take_markers(router, case, url).await);
        if seen.len() >= wanted || Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The one `sqs` event a service that declares no `filterPatterns` binds its function to.
const PLAIN_EVENT: &[Event] = &[Event {
    queue_logical: "Jobs",
    patterns: &[],
    admitted: r#"{"kind":"job","id":1}"#,
    rejected: None,
}];

/// RULE: a Serverless-Framework deploy of a function bound to an `sqs` event SETTLES — the stack
/// and every resource of it reach a terminal status — and the mapping it declared then consumes
/// the message its queue is sent, leaving the queue holding nothing.
#[tokio::test]
async fn a_serverless_sqs_event_deploy_settles_and_its_mapping_drains_the_queue() {
    let case = "a function bound to one sqs event with no filter";
    let router = serverless_router();
    let names = Names::of("sls-sqs-plain");
    deploy(&router, case, &names, PLAIN_EVENT).await;

    let event = &PLAIN_EVENT[0];
    let uuid = physical_id(&router, case, &names.stack(), &event.mapping_logical()).await;
    let mapping = mapping_until_enabled(&router, case, &uuid).await;
    let source = queue_url(&router, case, &event.queue_name(&names.service)).await;
    let markers = queue_url(&router, case, &names.marker_queue()).await;
    assert_eq!(
        mapping["FunctionArn"]
            .as_str()
            .map(|arn| arn.ends_with(&format!(":{}", names.function()))),
        Some(true),
        "case {case:?}: expected the mapping to invoke the function the deploy created, got \
         {mapping}"
    );

    // The bodies a client sends, one per call, as the service's own records.
    let bodies = [event.admitted, r#"{"kind":"job","id":2}"#, "a plain body"];
    for body in bodies {
        send(&router, case, &source, body).await;
    }

    let records = forwarded(&router, case, &markers, bodies.len()).await;
    let delivered: BTreeSet<String> = records
        .iter()
        .map(|record| record["body"].as_str().unwrap_or_default().to_string())
        .collect();
    let expected: BTreeSet<String> = bodies.iter().map(|body| body.to_string()).collect();
    assert_eq!(
        delivered, expected,
        "case {case:?}: expected the declared mapping to hand every message to the function, got \
         {delivered:?}"
    );
    for record in &records {
        assert_eq!(
            record["eventSource"].as_str(),
            Some("aws:sqs"),
            "case {case:?}: expected the record to name its own event source, got {record}"
        );
    }

    let left = until_drained(&router, case, &[source]).await;
    assert_eq!(
        left,
        vec![0],
        "case {case:?}: expected the consumed queue to be left holding nothing, got {left:?}"
    );
}

/// The `sqs` events a service that declares `filterPatterns` binds its function to: one pattern
/// on a member's value, one on a numeric comparison, and two patterns on one event — each
/// written in the event-pattern language `FilterCriteria$Filters` takes.
const FILTERED_EVENTS: &[Event] = &[
    Event {
        queue_logical: "Orders",
        patterns: &[r#"{"body":{"kind":["order"]}}"#],
        admitted: r#"{"kind":"order","id":11}"#,
        rejected: Some(r#"{"kind":"refund","id":12}"#),
    },
    Event {
        queue_logical: "Amounts",
        patterns: &[r#"{"body":{"amount":[{"numeric":[">",100]}]}}"#],
        admitted: r#"{"kind":"charge","amount":500}"#,
        rejected: Some(r#"{"kind":"charge","amount":5}"#),
    },
    Event {
        queue_logical: "Signals",
        patterns: &[
            r#"{"body":{"signal":["red"]}}"#,
            r#"{"body":{"signal":["amber"]}}"#,
        ],
        admitted: r#"{"signal":"amber"}"#,
        rejected: Some(r#"{"signal":"green"}"#),
    },
];

/// RULE: the same deploy carrying `filterPatterns` settles too, and each declared mapping hands
/// its function exactly the messages its `FilterCriteria` admit — a message no pattern matches
/// reaches no invocation — while every source queue is left holding nothing.
#[tokio::test]
async fn a_serverless_sqs_event_deploy_honours_the_filter_patterns_it_declared() {
    let case = "a function bound to three sqs events, each with its own filterPatterns";
    let router = serverless_router();
    let names = Names::of("sls-sqs-filtered");
    deploy(&router, case, &names, FILTERED_EVENTS).await;

    let markers = queue_url(&router, case, &names.marker_queue()).await;
    let mut sources = Vec::new();
    for event in FILTERED_EVENTS {
        let uuid = physical_id(&router, case, &names.stack(), &event.mapping_logical()).await;
        let mapping = mapping_until_enabled(&router, case, &uuid).await;
        let patterns: Vec<String> = mapping["FilterCriteria"]["Filters"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|filter| filter["Pattern"].as_str().unwrap_or_default().to_string())
            .collect();
        let declared: Vec<String> = event.patterns.iter().map(|p| p.to_string()).collect();
        assert_eq!(
            patterns, declared,
            "case {case:?}: expected the mapping of {} to carry the patterns the event declared, \
             got {mapping}",
            event.queue_logical
        );
        let url = queue_url(&router, case, &event.queue_name(&names.service)).await;
        send(&router, case, &url, event.admitted).await;
        if let Some(rejected) = event.rejected {
            send(&router, case, &url, rejected).await;
        }
        sources.push(url);
    }

    // Exactly the admitted messages reach an invocation.
    let admitted: BTreeSet<String> = FILTERED_EVENTS
        .iter()
        .map(|event| event.admitted.to_string())
        .collect();
    let records = forwarded(&router, case, &markers, admitted.len()).await;
    let delivered: BTreeSet<String> = records
        .iter()
        .map(|record| record["body"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        delivered, admitted,
        "case {case:?}: expected the function to be invoked with exactly the messages the \
         declared patterns admit, got {delivered:?}"
    );

    // And every source queue is left holding nothing: what the criteria admitted was consumed
    // and what they rejected was dropped.
    let left = until_drained(&router, case, &sources).await;
    assert!(
        left.iter().all(|count| *count == 0),
        "case {case:?}: expected every source queue to be left holding nothing, got {left:?}"
    );

    // Nothing else was ever forwarded, which is what "a rejected message reaches no invocation"
    // means to a client: with the sources empty, this is final.
    let extra = take_markers(&router, case, &markers).await;
    assert!(
        extra.is_empty(),
        "case {case:?}: expected no record for a rejected message, got {extra:?}"
    );
}
