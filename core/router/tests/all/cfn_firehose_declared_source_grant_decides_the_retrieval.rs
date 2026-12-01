// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that DECLARES a Kinesis-sourced Firehose pipeline whose source role is
//! one retrieval call short, beside a sibling that is not — and names none of its resources, so
//! every physical name is CloudFormation's own.
//!
//! The rule under test: **a request that configures a Kinesis source resolves only the
//! permissions for the call IT makes while being served — the description of the stream the
//! `KinesisStreamSourceConfiguration` names — and not the permissions for the retrieval the
//! stream makes later. A role that allows that description therefore configures a stream that is
//! CREATED and becomes `ACTIVE` even when it withholds a later retrieval call; what each
//! retrieval may do is decided by the permissions in force when it is attempted, so the stream
//! delivers nothing and reports `Kinesis.AccessDenied` through its destination's
//! `CloudWatchLoggingOptions` while they withhold it, and delivers once they allow it, with
//! nothing recreated.**
//!
//! So a stack declaring such a role deploys — it reaches `CREATE_COMPLETE` and resolves its
//! outputs — rather than failing the resource and rolling the whole estate back, and the denial
//! is observable exactly where an operator looks for it: that stream's own log stream.
//!
//! The two legs differ along the one thing the rule generalises over: whether the role the
//! declaration hands the stream carries the records read. Nothing else about them differs — one
//! source, one bucket, one log group, two prefixes — and neither leg's resources are named by the
//! template, so the pipeline is wired entirely through `Ref` and `Fn::GetAtt` over names
//! CloudFormation minted. The service-level table
//! `delivery_role_refusal::a_create_whose_source_role_may_not_read_the_stream_is_refused_and_creates_nothing`
//! spans the other half of the rule: which grant shapes the create does refuse.
//!
//! The sibling suite `cfn_deployed_firehose_under_permissioned_source_stack` asks the same
//! question of roles narrowed AFTER their streams are live; this one declares the narrow role in
//! the template, which is what a client deploying such an estate does.
//!
//! Only a cross-service suite can ask this: the flow spans CloudFormation (which deploys the
//! roles, the log destinations and the streams), IAM (which holds those roles and decides each
//! read), Amazon Kinesis Data Streams (the shared source), Firehose (which retrieves and
//! delivers), Amazon S3 (which holds the delivered objects) and CloudWatch Logs (which holds the
//! reported events), mounted on ONE engine exactly as `core/router/src/lib.rs` mounts them.
//!
//! Nothing here is asserted about how fast the host ran: every wait polls for the CONDITION under
//! a generous deadline, and what must stay empty is re-read at every one of those readings.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The request builders the cross-service CloudFormation suites share, so this suite speaks the
// same wire as the ones beside it rather than building a second encoder of its own.
use crate::cloudformation_metric_stream_exports_to_s3::{cloudformation, send};
use crate::query_wire::{element, elements, form_encode, outputs_of, physical_ids_of};

/// The one stack both legs are resources of.
pub(crate) const STACK: &str = "cfn-firehose-declared-source-grant";

/// How long the stack is given to report itself settled, and a stream to report itself usable.
pub(crate) const DEPLOY_DEADLINE: Duration = Duration::from_secs(120);

/// How long a delivery, or the report of a read that was refused, is waited for: far longer than
/// the emulator's own source poll, authorization span and buffer window together.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How long what must hold NOTHING goes on being re-read once the condition holds.
const SILENCE_WINDOW: Duration = Duration::from_secs(2);

/// How often a stack, a stream, a destination or a log stream is read while waiting.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `StackStatus` a deployment the template declares correctly settles in.
pub(crate) const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `DeliveryStreamStatus` a stream retrieves and delivers data in.
pub(crate) const ACTIVE: &str = "ACTIVE";

/// The `errorCode` a source read the stream's role may not make is reported under — fixed text.
const REFUSED_ERROR_CODE: &str = "Kinesis.AccessDenied";

/// The trust policy both roles carry: Firehose assumes the role a stream's source and destination
/// name, so the service principal has to be able to.
pub(crate) const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"#,
    r#"{"Service":"firehose.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The name of the one inline policy the template puts on each role, and the name the grant
/// re-states that policy under.
const POLICY_NAME: &str = "delivery";

/// The records read, which the denied leg's declaration is the one short of.
const RECORDS_READ: &str = "kinesis:GetRecords";

/// The source-read calls both declarations grant: the stream's description, the summarised
/// description, the position taken in a shard and the other shard discovery. The describe is the
/// one the create itself makes, so both legs' streams are created.
const GRANTED_SOURCE_READS: &[&str] = &[
    "kinesis:DescribeStream",
    "kinesis:DescribeStreamSummary",
    "kinesis:GetShardIterator",
    "kinesis:ListShards",
];

/// The Amazon S3 writes a delivery is made of, which both legs carry.
const OBJECT_WRITES: &[&str] = &[
    "s3:AbortMultipartUpload",
    "s3:GetBucketLocation",
    "s3:GetObject",
    "s3:ListBucket",
    "s3:ListBucketMultipartUploads",
    "s3:PutObject",
];

/// The record the producer writes to the shared source, which each stream retrieves for itself.
fn marker() -> Vec<u8> {
    format!("{STACK}-marker\n").into_bytes()
}

/// One of the two streams the stack declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Leg {
    pub(crate) case: &'static str,
    /// The prefix of this leg's logical ids and of its output names.
    pub(crate) id: &'static str,
    /// The infix of this leg's key prefix, and the key each per-leg name is held under here.
    pub(crate) key: &'static str,
    /// Whether the role this leg's declaration hands the stream carries the records read.
    pub(crate) may_retrieve: bool,
}

/// The legs: the sibling whose role may make the whole retrieval, and the one whose declaration
/// withholds the records read.
pub(crate) const LEGS: &[Leg] = &[
    Leg {
        case: "a declared role that may make the whole source read",
        id: "Good",
        key: "good",
        may_retrieve: true,
    },
    Leg {
        case: "a declared role one call short of the source read",
        id: "Bad",
        key: "bad",
        may_retrieve: false,
    },
];

impl Leg {
    /// The `Prefix` this leg's destination declares, which the other leg does not share.
    pub(crate) fn prefix(self) -> String {
        format!("{}/", self.key)
    }

    /// The logical id of one of this leg's declared resources.
    pub(crate) fn logical_id(self, kind: &str) -> String {
        format!("{}{kind}", self.id)
    }

    /// The name of one of this leg's stack outputs.
    pub(crate) fn output(self, of: &str) -> String {
        format!("{}{of}", self.id)
    }
}

/// The identity policy the template puts on `leg`'s role: the object write on the stack's own
/// bucket, the log write, and the source read its row carries — every resource named by reference,
/// so the policy names the very bucket and stream this stack minted.
fn declared_policy(leg: Leg) -> Value {
    let mut reads: Vec<&str> = GRANTED_SOURCE_READS.to_vec();
    if leg.may_retrieve {
        reads.push(RECORDS_READ);
    }
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": OBJECT_WRITES,
                "Resource": [
                    { "Fn::GetAtt": ["DestBucket", "Arn"] },
                    { "Fn::Sub": "${DestBucket.Arn}/*" },
                ],
            },
            { "Effect": "Allow", "Action": ["logs:PutLogEvents"], "Resource": "*" },
            {
                "Effect": "Allow",
                "Action": reads,
                "Resource": { "Fn::GetAtt": ["SourceStream", "Arn"] },
            },
        ],
    })
}

/// The identity policy `leg`'s role is GRANTED once its stream is live: the same document the
/// template declared, with the records read added and every resource resolved to the ARN this run
/// really minted. Put under the policy name the template used, so it REPLACES that policy.
fn granted_policy(bucket_arn: &str, source_arn: &str) -> String {
    let mut reads: Vec<&str> = GRANTED_SOURCE_READS.to_vec();
    reads.push(RECORDS_READ);
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": OBJECT_WRITES,
                "Resource": [bucket_arn, format!("{bucket_arn}/*")],
            },
            { "Effect": "Allow", "Action": ["logs:PutLogEvents"], "Resource": "*" },
            { "Effect": "Allow", "Action": reads, "Resource": source_arn },
        ],
    })
    .to_string()
}

/// The stack's template: the one source, the one bucket, the one log group, and — per leg — a
/// role, the log stream its destination reports into, and the Kinesis-sourced stream itself.
///
/// NOTHING is named: no `Name`, `BucketName`, `LogGroupName`, `LogStreamName`, `RoleName` or
/// `DeliveryStreamName`, so every physical name is CloudFormation's own and every reference
/// between the resources goes through `Ref`, `Fn::GetAtt` or `Fn::Sub`.
pub(crate) fn template() -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "SourceStream".to_string(),
        json!({ "Type": "AWS::Kinesis::Stream", "Properties": { "ShardCount": 1 } }),
    );
    resources.insert(
        "DestBucket".to_string(),
        json!({ "Type": "AWS::S3::Bucket" }),
    );
    resources.insert(
        "LogGroup".to_string(),
        json!({
            "Type": "AWS::Logs::LogGroup",
            "Properties": { "RetentionInDays": 1 },
        }),
    );
    let mut outputs = serde_json::Map::new();
    outputs.insert(
        "BucketName".to_string(),
        json!({ "Value": { "Ref": "DestBucket" } }),
    );
    outputs.insert(
        "StreamName".to_string(),
        json!({ "Value": { "Ref": "SourceStream" } }),
    );
    outputs.insert(
        "LogGroupName".to_string(),
        json!({ "Value": { "Ref": "LogGroup" } }),
    );
    for leg in LEGS {
        resources.insert(
            leg.logical_id("LogStream"),
            json!({
                "Type": "AWS::Logs::LogStream",
                // By reference, so the group holding the stream is created first.
                "Properties": { "LogGroupName": { "Ref": "LogGroup" } },
            }),
        );
        resources.insert(
            leg.logical_id("Role"),
            json!({
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": TRUST_POLICY,
                    "Policies": [{
                        "PolicyName": POLICY_NAME,
                        "PolicyDocument": declared_policy(*leg),
                    }],
                },
            }),
        );
        resources.insert(
            leg.logical_id("DeliveryStream"),
            json!({
                "Type": "AWS::KinesisFirehose::DeliveryStream",
                "Properties": {
                    "DeliveryStreamType": "KinesisStreamAsSource",
                    "KinesisStreamSourceConfiguration": {
                        "KinesisStreamARN": { "Fn::GetAtt": ["SourceStream", "Arn"] },
                        "RoleARN": { "Fn::GetAtt": [leg.logical_id("Role"), "Arn"] },
                    },
                    // The deprecated spelling of an Amazon S3 destination, which the model still
                    // accepts.
                    "S3DestinationConfiguration": {
                        "BucketARN": { "Fn::GetAtt": ["DestBucket", "Arn"] },
                        "RoleARN": { "Fn::GetAtt": [leg.logical_id("Role"), "Arn"] },
                        "Prefix": leg.prefix(),
                        // The shortest wait `IntervalInSeconds` admits (published range 0..900)
                        // with the smallest `SizeInMBs` (1..128): the legs are about WHETHER a
                        // record is retrieved, not about a window they would wait out.
                        "BufferingHints": { "IntervalInSeconds": 0, "SizeInMBs": 1 },
                        "CloudWatchLoggingOptions": {
                            "Enabled": true,
                            "LogGroupName": { "Ref": "LogGroup" },
                            "LogStreamName": { "Ref": leg.logical_id("LogStream") },
                        },
                    },
                },
                // The destination reports into that log stream, so the channel exists before the
                // stream writing into it does.
                "DependsOn": [leg.logical_id("LogStream")],
            }),
        );
        outputs.insert(
            leg.output("LogStreamName"),
            json!({ "Value": { "Ref": leg.logical_id("LogStream") } }),
        );
        outputs.insert(
            leg.output("RoleName"),
            json!({ "Value": { "Ref": leg.logical_id("Role") } }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "Kinesis-sourced Firehose streams whose declared source roles differ",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// The six services this flow spans, on ONE shared engine.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's concern, not any of these services'.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_firehose_firehose_20150804::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// Every physical name this run minted, read off the stack rather than written out here.
#[derive(Debug, Clone)]
pub(crate) struct Deployed {
    pub(crate) bucket: String,
    pub(crate) source_stream: String,
    pub(crate) log_group: String,
    /// Per leg: the role, the log stream its destination reports into, and the stream itself.
    pub(crate) roles: BTreeMap<&'static str, String>,
    pub(crate) log_streams: BTreeMap<&'static str, String>,
    pub(crate) streams: BTreeMap<&'static str, String>,
}

#[tokio::test]
async fn a_declared_source_role_short_of_the_records_read_deploys_and_decides_each_retrieval() {
    let router = emulator();

    // ---- The stack: one source, one bucket, one log group, and per leg a role, a log stream and
    // a Kinesis-sourced delivery stream. ----
    let body = template();
    let (status, answered) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
            // The template declares the IAM roles its streams read and write under.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
            ("Capabilities.member.2", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreateStack, got {status} with body {answered}"
    );

    // The stack settles in CREATE_COMPLETE: a stream whose role may not make the LATER retrieval
    // is still a resource that creates and stabilizes, so nothing here is rolled back.
    let described = await_settled(&router).await;
    let reported = element(&described, "StackStatus");
    if reported != CREATE_COMPLETE {
        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
        let failures: Vec<String> = elements(&events, "ResourceStatusReason");
        panic!(
            "expected the stack to reach {CREATE_COMPLETE}, got {reported} with resource \
             failures {failures:?}"
        );
    }

    // And its Outputs are there to be read, which a rolled-back stack has none of. Every one of
    // them is a name CloudFormation minted, so what is asserted is that it resolved at all.
    let outputs = outputs_of(&described);
    let mut expected_outputs = vec![
        "BucketName".to_string(),
        "StreamName".to_string(),
        "LogGroupName".to_string(),
    ];
    for leg in LEGS {
        expected_outputs.push(leg.output("LogStreamName"));
        expected_outputs.push(leg.output("RoleName"));
    }
    for key in &expected_outputs {
        assert!(
            outputs.get(key).is_some_and(|value| !value.is_empty()),
            "expected the output {key:?} to resolve to a name, got {outputs:?}"
        );
    }

    let deployed = deployed_names(&router, &outputs).await;

    // Every leg's stream is usable and reports the source and the role the template handed it —
    // the under-permissioned leg's too.
    for leg in LEGS {
        await_stream_active(&router, *leg, &deployed).await;
    }

    // ---- One record on the shared source, which each deployed stream retrieves for itself — if
    // its role lets it. ----
    let (status, answered) = json_rpc(
        &router,
        "kinesis",
        "Kinesis_20131202.PutRecord",
        &json!({
            "StreamName": deployed.source_stream,
            "PartitionKey": "pk-marker",
            "Data": ::aws_smithy_types::base64::encode(marker()),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the source to accept the record, got {status} with {answered}"
    );

    let permitted = LEGS
        .iter()
        .copied()
        .find(|leg| leg.may_retrieve)
        .expect("one leg's declared role may make the whole read");
    let denied = LEGS
        .iter()
        .copied()
        .find(|leg| !leg.may_retrieve)
        .expect("one leg's declared role is one call short");

    // ---- The leg whose declared role may read delivers the record. ----
    let keys = await_delivered(&router, permitted, &deployed).await;
    assert_eq!(
        keys.len(),
        1,
        "case {:?}: one retrieved record is one delivered object under {:?}, got {keys:?}",
        permitted.case,
        permitted.prefix()
    );
    let held = object(&router, &deployed, &keys[0]).await;
    assert!(
        held == marker(),
        "case {:?}: expected the object to hold the record the source carried ({:?}), got {:?}",
        permitted.case,
        String::from_utf8_lossy(&marker()),
        String::from_utf8_lossy(&held)
    );

    // ---- The leg whose declared role withholds the records read reports the refusal where its
    // destination's logging says, under the one error code that condition carries, naming the
    // withheld call, the source stream and the role. ----
    let document = await_reported(&router, denied, &deployed).await;
    assert_eq!(
        document["errorCode"],
        json!(REFUSED_ERROR_CODE),
        "case {:?}: expected the reported errorCode {REFUSED_ERROR_CODE:?}, got {document}",
        denied.case
    );
    let stream_arn = document["deliveryStreamARN"].as_str().unwrap_or_default();
    let denied_stream = deployed.streams[denied.key].clone();
    assert!(
        stream_arn.starts_with("arn:aws:firehose:")
            && stream_arn.ends_with(&format!(":deliverystream/{denied_stream}")),
        "case {:?}: expected the event to name its own stream, got {document}",
        denied.case
    );
    let message = document["message"].as_str().unwrap_or_default().to_string();
    for named in [
        RECORDS_READ,
        deployed.source_stream.as_str(),
        deployed.roles[denied.key].as_str(),
    ] {
        assert!(
            message.contains(named),
            "case {:?}: expected the message to name {named:?}, got {message:?}",
            denied.case
        );
    }

    // ---- And it delivers nothing, while the leg that did retrieve reports nothing at all, at
    // every reading over one more window. ----
    let until = Instant::now() + SILENCE_WINDOW;
    while Instant::now() < until {
        let keys = keys_under(&router, &deployed, &denied.prefix()).await;
        assert!(
            keys.is_empty(),
            "case {:?}: a refused retrieval delivers nothing, got {keys:?}",
            denied.case
        );
        let reported = reported_events(&router, permitted, &deployed).await;
        assert!(
            reported.is_empty(),
            "case {:?}: a retrieval that was made reports nothing, got {reported:?}",
            permitted.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // ---- The missing permission is granted IN PLACE, on the role the stack deployed, and the
    // next retrieval of the SAME stream is authorized: the record still in the source is
    // delivered under that leg's own prefix, with nothing recreated. ----
    let source_arn = source_stream_arn(&router, &deployed).await;
    let bucket_arn = format!("arn:aws:s3:::{}", deployed.bucket);
    given_role_policy(
        &router,
        &deployed.roles[denied.key],
        &granted_policy(&bucket_arn, &source_arn),
    )
    .await;
    let keys = await_delivered(&router, denied, &deployed).await;
    assert!(
        !keys.is_empty(),
        "case {:?}: expected the grant to restore delivery under {:?}, got {keys:?}",
        denied.case,
        denied.prefix()
    );
    let held = object(&router, &deployed, &keys[0]).await;
    assert!(
        held == marker(),
        "case {:?}: expected the restored delivery to hold the record the source carried ({:?}), \
         got {:?}",
        denied.case,
        String::from_utf8_lossy(&marker()),
        String::from_utf8_lossy(&held)
    );
}

/// Every physical name the stack minted: the shared ones off its Outputs, and the per-leg ones off
/// `DescribeStackResources`, which pairs each logical id with the name CloudFormation gave it.
pub(crate) async fn deployed_names(
    router: &MultiServiceRouter,
    outputs: &BTreeMap<String, String>,
) -> Deployed {
    let (status, body) =
        cloudformation(router, "DescribeStackResources", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DescribeStackResources, got {status} with {body}"
    );
    let physical = physical_ids_of(&body);
    let named = |of: &str, logical: String| -> String {
        physical
            .get(&logical)
            .cloned()
            .unwrap_or_else(|| panic!("expected a physical name for {of} {logical:?}, got {physical:?}"))
    };
    let mut roles = BTreeMap::new();
    let mut log_streams = BTreeMap::new();
    let mut streams = BTreeMap::new();
    for leg in LEGS {
        roles.insert(leg.key, named("the role", leg.logical_id("Role")));
        log_streams.insert(
            leg.key,
            named("the log stream", leg.logical_id("LogStream")),
        );
        streams.insert(
            leg.key,
            named("the delivery stream", leg.logical_id("DeliveryStream")),
        );
    }
    let output = |key: &str| -> String {
        outputs
            .get(key)
            .cloned()
            .unwrap_or_else(|| panic!("expected the output {key:?}, got {outputs:?}"))
    };
    Deployed {
        bucket: output("BucketName"),
        source_stream: output("StreamName"),
        log_group: output("LogGroupName"),
        roles,
        log_streams,
        streams,
    }
}

/// Poll the stack until it first reports a settled status, and answer the `DescribeStacks` body
/// that status was read from.
pub(crate) async fn await_settled(router: &MultiServiceRouter) -> String {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reported = element(&body, "StackStatus");
        if reported.ends_with("_COMPLETE") || reported.ends_with("_FAILED") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "expected the stack to settle in {CREATE_COMPLETE}, last saw {reported:?} in {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll Firehose until it reports `leg`'s stream `ACTIVE`, reading the source and the role the
/// template handed it.
async fn await_stream_active(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    let name = &deployed.streams[leg.key];
    loop {
        let (status, body) = json_rpc(
            router,
            "firehose",
            "Firehose_20150804.DescribeDeliveryStream",
            &json!({ "DeliveryStreamName": name }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from DescribeDeliveryStream, got {status} with {body}",
            leg.case
        );
        let description = &body["DeliveryStreamDescription"];
        if description["DeliveryStreamStatus"] == json!(ACTIVE) {
            let source = &description["Source"]["KinesisStreamSourceDescription"];
            assert!(
                source["KinesisStreamARN"].as_str().is_some_and(|arn| arn
                    .ends_with(&format!("stream/{}", deployed.source_stream))),
                "case {:?}: expected the stream to report the source it reads, got {description}",
                leg.case
            );
            assert!(
                source["RoleARN"]
                    .as_str()
                    .is_some_and(|arn| arn.ends_with(&format!("role/{}", deployed.roles[leg.key]))),
                "case {:?}: expected the stream to report the role it reads under, got \
                 {description}",
                leg.case
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the stream to be {ACTIVE}, got {description}",
            leg.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `StreamARN` Amazon Kinesis Data Streams reports for the shared source — the value the
/// granted policy states its source grant against, read from that service rather than written out
/// here.
async fn source_stream_arn(router: &MultiServiceRouter, deployed: &Deployed) -> String {
    let (status, body) = json_rpc(
        router,
        "kinesis",
        "Kinesis_20131202.DescribeStreamSummary",
        &json!({ "StreamName": deployed.source_stream }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DescribeStreamSummary, got {status} with {body}"
    );
    body["StreamDescriptionSummary"]["StreamARN"]
        .as_str()
        .unwrap_or_else(|| panic!("the source reports its ARN, got {body}"))
        .to_string()
}

/// Replace the inline policy the template put on `role` with `document`, under the same policy
/// name — IAM's own `PutRolePolicy`, which is how an operator grants a live role.
async fn given_role_policy(router: &MultiServiceRouter, role: &str, document: &str) {
    let mut body = "Action=PutRolePolicy&Version=2010-05-08".to_string();
    for (key, value) in [
        ("RoleName", role),
        ("PolicyName", POLICY_NAME),
        ("PolicyDocument", document),
    ] {
        body.push('&');
        body.push_str(key);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = send(
        router,
        "iam",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "the granted policy must be put on {role:?}, got {status} with {}",
        String::from_utf8_lossy(&answered)
    );
}

/// Wait until `leg`'s destination holds at least one object, and answer its keys.
async fn await_delivered(
    router: &MultiServiceRouter,
    leg: Leg,
    deployed: &Deployed,
) -> Vec<String> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let keys = keys_under(router, deployed, &leg.prefix()).await;
        if !keys.is_empty() {
            return keys;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected a delivered object under {:?} within {DELIVERY_DEADLINE:?}",
            leg.case,
            leg.prefix()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Wait until `leg`'s log stream carries its first reported event, and answer that document.
async fn await_reported(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) -> Value {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        if let Some(document) = reported_events(router, leg, deployed)
            .await
            .into_iter()
            .next()
        {
            return document;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected a reported event in {:?} / {:?} within {DELIVERY_DEADLINE:?}",
            leg.case,
            deployed.log_group,
            deployed.log_streams[leg.key]
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every document `leg`'s log stream holds, read through CloudWatch Logs' own `GetLogEvents`.
async fn reported_events(
    router: &MultiServiceRouter,
    leg: Leg,
    deployed: &Deployed,
) -> Vec<Value> {
    let (status, body) = json_rpc(
        router,
        "logs",
        "Logs_20140328.GetLogEvents",
        &json!({
            "logGroupName": deployed.log_group,
            "logStreamName": deployed.log_streams[leg.key],
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str())
        .filter_map(|message| serde_json::from_str::<Value>(message).ok())
        .collect()
}

/// Every key the shared bucket holds under `prefix`, read through Amazon S3's own `ListObjectsV2`.
/// Each leg delivers at most one object, so one page holds them all.
async fn keys_under(
    router: &MultiServiceRouter,
    deployed: &Deployed,
    prefix: &str,
) -> Vec<String> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!(
            "/{}?list-type=2&prefix={}",
            deployed.bucket,
            form_encode(prefix)
        ),
        &[],
        Vec::new(),
    )
    .await;
    let text = String::from_utf8_lossy(&body).to_string();
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListObjectsV2 on {} under {prefix:?}, got {status} with {text}",
        deployed.bucket
    );
    let mut keys = elements(&text, "Key");
    keys.sort();
    keys
}

/// The bytes one delivered object holds, read through `GetObject`.
async fn object(router: &MultiServiceRouter, deployed: &Deployed, key: &str) -> Vec<u8> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{}/{key}", deployed.bucket),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "expected HTTP 200 from GetObject for {key:?}, got {status} with {}",
        String::from_utf8_lossy(&body)
    );
    body
}

/// One `awsJson1_1` operation of `signing_name`, answering its status and parsed body.
pub(crate) async fn json_rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    request: &Value,
) -> (u16, Value) {
    let (status, body) = send(
        router,
        signing_name,
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", target),
        ],
        request.to_string().into_bytes(),
    )
    .await;
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    (status, parsed)
}
