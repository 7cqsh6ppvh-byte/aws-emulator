// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation-deployed estate of Kinesis-sourced Firehose streams whose source roles are
//! all one retrieval call short, repaired afterwards in a DIFFERENT SHAPE of grant each.
//!
//! The rule under test: **a Firehose stream reading a Kinesis data stream retrieves it under the
//! role its `KinesisStreamSourceConfiguration` names, and what that retrieval may do is decided by
//! the permissions IN FORCE on that role at the ATTEMPT — however those permissions were put in
//! force, and whichever destination member carries the Amazon S3 location. So each stream here
//! deploys and becomes `ACTIVE` while its role withholds the records read, delivers nothing and
//! reports `Kinesis.AccessDenied` through its destination's `CloudWatchLoggingOptions`, and
//! retrieves the record its source still holds as soon as the grant is in force, with nothing
//! recreated.**
//!
//! The rows differ along what the rule generalises over: the FORM the later grant takes — a second
//! inline policy embedded beside the one the template declared, a managed policy attached to the
//! role, and the declared inline policy restated with the call added — and the destination member
//! the Amazon S3 location is declared under (`ExtendedS3DestinationConfiguration` and the
//! deprecated `S3DestinationConfiguration`, which the model still accepts). Nothing else about the
//! legs differs: one source, one bucket, one log group, one record, a prefix each.
//!
//! What this adds to its siblings: the permissions in force on a role are the union of every
//! IDENTITY policy it carries, and `firehose_source_grant_is_every_policy_the_role_carries` already
//! pins the inline half of that — a second inline policy put BESIDE the role's existing one, on
//! streams a client created directly — while `cfn_firehose_declared_source_grant_decides_the
//! _retrieval`, `cfn_deployed_firehose_under_permissioned_source_stack` and
//! `cfn_deployed_firehose_source_permission_repair` ask the question of STACK-deployed streams whose
//! repair restates the role's one policy. What is new here is the rest of that union on a deployed
//! estate: a MANAGED policy of the account attached to the role decides the retrieval exactly as an
//! embedded one does, under either spelling of the Amazon S3 destination, with the two inline forms
//! beside it as the rows that say the three are one rule and not three.
//!
//! Only a cross-service suite can ask this: the flow spans CloudFormation (which deploys the roles,
//! the log destinations and the streams), IAM (which holds those roles and decides each read),
//! Amazon Kinesis Data Streams (the shared source), Firehose (which retrieves and delivers), Amazon
//! S3 (which holds the delivered objects) and CloudWatch Logs (which holds the reported events),
//! mounted on ONE engine exactly as `core/router/src/lib.rs` mounts them.
//!
//! Nothing here is asserted about how fast the host ran: every wait polls for the CONDITION under a
//! generous deadline, and what must stay empty is re-read at every one of those readings.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The request builders the cross-service CloudFormation suites share, so this suite speaks the same
// wire as the ones beside it rather than building a second encoder of its own.
use crate::cfn_firehose_declared_source_grant_decides_the_retrieval::{emulator, json_rpc};
use crate::cloudformation_metric_stream_exports_to_s3::{cloudformation, send};
use crate::query_wire::{element, elements, form_encode, outputs_of, physical_ids_of};

/// The one stack every leg below is a resource of.
const STACK: &str = "cfn-firehose-source-grant-forms";

/// How long the stack is given to report itself settled, and a stream to report itself usable.
const DEPLOY_DEADLINE: Duration = Duration::from_secs(120);

/// How long a delivery, or the report of a read that was refused, is waited for: far longer than
/// the emulator's own source poll, authorization span and buffer window together.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How long what must hold NOTHING goes on being re-read once every expected condition holds.
const SILENCE_WINDOW: Duration = Duration::from_secs(2);

/// How often a stack, a stream, a destination or a log stream is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `StackStatus` a deployment of a template like this settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `DeliveryStreamStatus` a stream retrieves and delivers data in.
const ACTIVE: &str = "ACTIVE";

/// The `errorCode` a source read the stream's role may not make is reported under — fixed text.
const REFUSED_ERROR_CODE: &str = "Kinesis.AccessDenied";

/// The trust policy every role carries: Firehose assumes the role a stream's source and destination
/// name, so the service principal has to be able to.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"#,
    r#"{"Service":"firehose.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The name of the one inline policy the template puts on each role.
const DECLARED_POLICY_NAME: &str = "delivery";

/// The records read, which every leg's declared role is the one short of.
const RECORDS_READ: &str = "kinesis:GetRecords";

/// The source-read calls every declaration grants: the stream's description, the summarised
/// description, the position taken in a shard and the other shard discovery. The describe is the
/// one the create itself makes, so every leg's stream is created.
const GRANTED_SOURCE_READS: &[&str] = &[
    "kinesis:DescribeStream",
    "kinesis:DescribeStreamSummary",
    "kinesis:GetShardIterator",
    "kinesis:ListShards",
];

/// The Amazon S3 writes a delivery is made of, which every leg carries.
const OBJECT_WRITES: &[&str] = &[
    "s3:AbortMultipartUpload",
    "s3:GetBucketLocation",
    "s3:GetObject",
    "s3:ListBucket",
    "s3:ListBucketMultipartUploads",
    "s3:PutObject",
];

/// The record the producer writes to the shared source, which each stream retrieves for itself once
/// its grant is in force.
fn marker() -> Vec<u8> {
    format!("{STACK}-marker\n").into_bytes()
}

/// How the permissions a leg's role is missing are put in force once its stream is live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrantForm {
    /// A SECOND inline policy embedded in the role beside the one the template declared, stating
    /// only the withheld call (IAM's `PutRolePolicy` under a name the role does not carry yet).
    EmbeddedBesideTheDeclared,
    /// A managed policy of the account, stating only the withheld call, ATTACHED to the role
    /// (`CreatePolicy` then `AttachRolePolicy`).
    AttachedToTheRole,
    /// The declared inline policy RESTATED with the withheld call added (`PutRolePolicy` under the
    /// name the template used), which replaces that document.
    RestatingTheDeclared,
}

/// One of the streams the stack declares.
#[derive(Debug, Clone, Copy)]
struct Leg {
    case: &'static str,
    /// The prefix of this leg's logical ids and of its output names.
    id: &'static str,
    /// The infix of this leg's key prefix, and the key each per-leg name is held under here.
    key: &'static str,
    /// The `CreateDeliveryStream` member this leg declares its Amazon S3 destination under.
    destination: &'static str,
    /// How the withheld call is granted to this leg's role once its stream is live.
    grant: GrantForm,
}

/// The legs: three roles one call short of the retrieval, repaired in three shapes.
const LEGS: &[Leg] = &[
    Leg {
        case: "the extended destination, the records read added as a second inline policy",
        id: "Beside",
        key: "beside",
        destination: "ExtendedS3DestinationConfiguration",
        grant: GrantForm::EmbeddedBesideTheDeclared,
    },
    Leg {
        case: "the legacy destination, the records read attached as a managed policy",
        id: "Attached",
        key: "attached",
        destination: "S3DestinationConfiguration",
        grant: GrantForm::AttachedToTheRole,
    },
    Leg {
        case: "the extended destination, the declared policy restated with the records read",
        id: "Restated",
        key: "restated",
        destination: "ExtendedS3DestinationConfiguration",
        grant: GrantForm::RestatingTheDeclared,
    },
];

impl Leg {
    /// The `Prefix` this leg's destination declares, which no other leg shares.
    fn prefix(self) -> String {
        format!("{}/", self.key)
    }

    /// The logical id of one of this leg's declared resources.
    fn logical_id(self, kind: &str) -> String {
        format!("{}{kind}", self.id)
    }

    /// The name of one of this leg's stack outputs.
    fn output(self, of: &str) -> String {
        format!("{}{of}", self.id)
    }
}

/// The identity policy the template puts on `leg`'s role: the object write on the stack's own
/// bucket, the log write, and the source reads SHORT OF the records read — every resource named by
/// reference, so the policy names the very bucket and stream this stack minted.
fn declared_policy() -> Value {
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
                "Action": GRANTED_SOURCE_READS,
                "Resource": { "Fn::GetAtt": ["SourceStream", "Arn"] },
            },
        ],
    })
}

/// A document stating ONLY the withheld call on `source_arn`: what the two grants that leave the
/// declared policy in place state, so what they add is exactly the one call.
fn records_read_policy(source_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [RECORDS_READ],
            "Resource": source_arn,
        }],
    })
    .to_string()
}

/// The declared document RESTATED with the withheld call added and every resource resolved to the
/// ARN this run really minted: what the grant that REPLACES the declared policy states.
fn restated_policy(bucket_arn: &str, source_arn: &str) -> String {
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

/// The stack's template: the one source, the one bucket, the one log group, and — per leg — a role,
/// the log stream its destination reports into, and the Kinesis-sourced stream itself.
///
/// NOTHING is named: every physical name is CloudFormation's own and every reference between the
/// resources goes through `Ref`, `Fn::GetAtt` or `Fn::Sub`.
fn template() -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "SourceStream".to_string(),
        json!({ "Type": "AWS::Kinesis::Stream", "Properties": { "ShardCount": 1 } }),
    );
    resources.insert("DestBucket".to_string(), json!({ "Type": "AWS::S3::Bucket" }));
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
                        "PolicyName": DECLARED_POLICY_NAME,
                        "PolicyDocument": declared_policy(),
                    }],
                },
            }),
        );
        let destination = json!({
            "BucketARN": { "Fn::GetAtt": ["DestBucket", "Arn"] },
            "RoleARN": { "Fn::GetAtt": [leg.logical_id("Role"), "Arn"] },
            "Prefix": leg.prefix(),
            // The shortest wait `IntervalInSeconds` admits (published range 0..900) with the
            // smallest `SizeInMBs` (1..128): the legs are about WHETHER a record is retrieved, not
            // about a window they would wait out.
            "BufferingHints": { "IntervalInSeconds": 0, "SizeInMBs": 1 },
            "CloudWatchLoggingOptions": {
                "Enabled": true,
                "LogGroupName": { "Ref": "LogGroup" },
                "LogStreamName": { "Ref": leg.logical_id("LogStream") },
            },
        });
        let mut properties = json!({
            "DeliveryStreamType": "KinesisStreamAsSource",
            "KinesisStreamSourceConfiguration": {
                "KinesisStreamARN": { "Fn::GetAtt": ["SourceStream", "Arn"] },
                "RoleARN": { "Fn::GetAtt": [leg.logical_id("Role"), "Arn"] },
            },
        });
        properties[leg.destination] = destination;
        resources.insert(
            leg.logical_id("DeliveryStream"),
            json!({
                "Type": "AWS::KinesisFirehose::DeliveryStream",
                "Properties": properties,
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
        "Description": "Kinesis-sourced Firehose streams whose source roles are repaired in \
                        different shapes",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// Every physical name this run minted, read off the stack rather than written out here.
#[derive(Debug, Clone)]
struct Deployed {
    bucket: String,
    source_stream: String,
    log_group: String,
    /// Per leg: the role, the log stream its destination reports into, and the stream itself.
    roles: BTreeMap<&'static str, String>,
    log_streams: BTreeMap<&'static str, String>,
    streams: BTreeMap<&'static str, String>,
}

#[tokio::test]
async fn every_shape_of_source_grant_decides_the_retrieval_of_the_stream_it_is_put_on() {
    let router = emulator();

    // ---- The stack: one source, one bucket, one log group, and per leg a role, a log stream and a
    // Kinesis-sourced delivery stream whose role is one retrieval call short. ----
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

    let outputs = outputs_of(&described);
    let deployed = deployed_names(&router, &outputs).await;

    // Every leg's stream is usable, under-permissioned role and all.
    for leg in LEGS {
        await_stream_active(&router, *leg, &deployed).await;
    }

    // ---- One record on the shared source, which no leg may retrieve yet. ----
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

    // ---- Each leg reports the refused retrieval where its destination's logging says, under the
    // one error code that condition carries, naming the withheld call, the source and the role. ----
    for leg in LEGS {
        let document = await_reported(&router, *leg, &deployed).await;
        assert_eq!(
            document["errorCode"],
            json!(REFUSED_ERROR_CODE),
            "case {:?}: expected the reported errorCode {REFUSED_ERROR_CODE:?}, got {document}",
            leg.case
        );
        let message = document["message"].as_str().unwrap_or_default().to_string();
        for named in [
            RECORDS_READ,
            deployed.source_stream.as_str(),
            deployed.roles[leg.key].as_str(),
        ] {
            assert!(
                message.contains(named),
                "case {:?}: expected the message to name {named:?}, got {message:?}",
                leg.case
            );
        }
    }

    // ---- And none of them delivers anything, at every reading over one more window. ----
    let until = Instant::now() + SILENCE_WINDOW;
    while Instant::now() < until {
        for leg in LEGS {
            let keys = keys_under(&router, &deployed, &leg.prefix()).await;
            assert!(
                keys.is_empty(),
                "case {:?}: a refused retrieval delivers nothing, got {keys:?}",
                leg.case
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // ---- The withheld call is put in force on each role, each leg in its own SHAPE of grant, with
    // nothing recreated. ----
    let source_arn = source_stream_arn(&router, &deployed).await;
    let bucket_arn = format!("arn:aws:s3:::{}", deployed.bucket);
    for leg in LEGS {
        grant(&router, *leg, &deployed, &bucket_arn, &source_arn).await;
    }

    // ---- And every leg retrieves the record its source has been holding all along, under its own
    // prefix, byte for byte. ----
    for leg in LEGS {
        let keys = await_delivered(&router, *leg, &deployed).await;
        assert_eq!(
            keys.len(),
            1,
            "case {:?}: one retrieved record is one delivered object under {:?}, got {keys:?}",
            leg.case,
            leg.prefix()
        );
        let held = object(&router, &deployed, &keys[0]).await;
        assert!(
            held == marker(),
            "case {:?}: expected the object to hold the record the source carried ({:?}), got {:?}",
            leg.case,
            String::from_utf8_lossy(&marker()),
            String::from_utf8_lossy(&held)
        );
    }
}

/// Put `leg`'s withheld call in force, in the shape its row states.
async fn grant(
    router: &MultiServiceRouter,
    leg: Leg,
    deployed: &Deployed,
    bucket_arn: &str,
    source_arn: &str,
) {
    let role = deployed.roles[leg.key].clone();
    match leg.grant {
        GrantForm::EmbeddedBesideTheDeclared => {
            iam_ok(
                router,
                leg.case,
                "PutRolePolicy",
                &[
                    ("RoleName", role.as_str()),
                    // A name the role does not carry yet, so the declared policy stays where it is
                    // and this document is embedded BESIDE it.
                    ("PolicyName", "records-read"),
                    ("PolicyDocument", &records_read_policy(source_arn)),
                ],
            )
            .await;
        }
        GrantForm::AttachedToTheRole => {
            let created = iam_ok(
                router,
                leg.case,
                "CreatePolicy",
                &[
                    ("PolicyName", &format!("{STACK}-{}-records-read", leg.key)),
                    ("PolicyDocument", &records_read_policy(source_arn)),
                ],
            )
            .await;
            let policy_arn = element(&created, "Arn");
            assert!(
                policy_arn.starts_with("arn:aws:iam::"),
                "case {:?}: expected CreatePolicy to answer the policy's ARN, got {created}",
                leg.case
            );
            iam_ok(
                router,
                leg.case,
                "AttachRolePolicy",
                &[("RoleName", role.as_str()), ("PolicyArn", &policy_arn)],
            )
            .await;
        }
        GrantForm::RestatingTheDeclared => {
            iam_ok(
                router,
                leg.case,
                "PutRolePolicy",
                &[
                    ("RoleName", role.as_str()),
                    // The name the template used, so this REPLACES the declared document.
                    ("PolicyName", DECLARED_POLICY_NAME),
                    ("PolicyDocument", &restated_policy(bucket_arn, source_arn)),
                ],
            )
            .await;
        }
    }
}

/// One IAM action over its awsQuery wire, requiring a 200 and answering its body.
async fn iam_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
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
    let text = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with {text}"
    );
    text
}

/// Every physical name this run minted: the shared ones off the stack's Outputs, and the per-leg
/// ones off `DescribeStackResources`, which pairs each logical id with the name CloudFormation gave
/// it.
async fn deployed_names(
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
        physical.get(&logical).cloned().unwrap_or_else(|| {
            panic!("expected a physical name for {of} {logical:?}, got {physical:?}")
        })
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
    for leg in LEGS {
        for of in ["LogStreamName", "RoleName"] {
            assert!(
                outputs
                    .get(&leg.output(of))
                    .is_some_and(|value| !value.is_empty()),
                "case {:?}: expected the output {:?} to resolve to a name, got {outputs:?}",
                leg.case,
                leg.output(of)
            );
        }
    }
    Deployed {
        bucket: output("BucketName"),
        source_stream: output("StreamName"),
        log_group: output("LogGroupName"),
        roles,
        log_streams,
        streams,
    }
}

/// Poll the stack until it first reports a settled status, and answer the `DescribeStacks` body that
/// status was read from.
async fn await_settled(router: &MultiServiceRouter) -> String {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    loop {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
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
                source["KinesisStreamARN"]
                    .as_str()
                    .is_some_and(|arn| arn.ends_with(&format!("stream/{}", deployed.source_stream))),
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

/// The `StreamARN` Amazon Kinesis Data Streams reports for the shared source — the value every
/// grant states its source permission against, read from that service rather than written out here.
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

/// Wait until `leg`'s destination holds at least one object, and answer its keys.
async fn await_delivered(router: &MultiServiceRouter, leg: Leg, deployed: &Deployed) -> Vec<String> {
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
        if let Some(document) = reported_events(router, leg, deployed).await.into_iter().next() {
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
