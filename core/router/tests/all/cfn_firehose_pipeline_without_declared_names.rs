// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that names NONE of its resources: every physical name is
//! CloudFormation's own, and each declared resource is read back from the service that owns it
//! under that name.
//!
//! The rule under test: **a declaration that states no name for its resource is deployed under a
//! name CloudFormation mints for it, and that resource then exists in the service that OWNS it —
//! so a template wiring its estate entirely through `Ref`, `Fn::GetAtt` and `Fn::Sub` over minted
//! names deploys to the same estate a template naming everything does.**
//!
//! The estate is the one the suite beside this
//! (`cfn_firehose_declared_source_grant_decides_the_retrieval`, whose template, deployment and
//! name reader this shares) deploys: a Kinesis data stream, an Amazon S3 bucket, a CloudWatch log
//! group with one log stream per leg, two IAM roles and two Kinesis-sourced Firehose streams. That
//! suite judges what the deployed pipeline DOES; this one judges that every resource it declares
//! is really there, in its own service, at the minted name — a stack reported complete over
//! resources that do not exist would pass the one and fail this.
//!
//! Each name is read where a client reads it: the stack's own Outputs and
//! `DescribeStackResources`, never written out here.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::cfn_firehose_declared_source_grant_decides_the_retrieval::{
    await_settled, deployed_names, emulator, json_rpc, template, ACTIVE, CREATE_COMPLETE,
    DEPLOY_DEADLINE, LEGS, POLL_INTERVAL, STACK,
};
use crate::cloudformation_metric_stream_exports_to_s3::{cloudformation, send};
use crate::query_wire::{element, form_encode, outputs_of};

/// The `RetentionInDays` the log group is declared with, which CloudWatch Logs must report back.
const RETENTION_IN_DAYS: i64 = 1;

/// The `StreamStatus` a Kinesis data stream takes records in.
const STREAM_ACTIVE: &str = "ACTIVE";

#[tokio::test]
async fn every_resource_a_stack_declares_without_naming_it_exists_at_its_minted_name() {
    let router = emulator();

    let body = template();
    let (status, answered) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &body),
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
    assert_eq!(
        reported, CREATE_COMPLETE,
        "expected the stack to reach {CREATE_COMPLETE}, got {reported} in {described}"
    );

    let outputs = outputs_of(&described);
    let deployed = deployed_names(&router, &outputs).await;

    // Every minted name is a name: non-empty, and no two resources share one.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut minted = vec![
        ("the bucket", deployed.bucket.clone()),
        ("the source stream", deployed.source_stream.clone()),
        ("the log group", deployed.log_group.clone()),
    ];
    for leg in LEGS {
        for (of, name) in [
            ("the role", deployed.roles[leg.key].clone()),
            ("the log stream", deployed.log_streams[leg.key].clone()),
            ("the delivery stream", deployed.streams[leg.key].clone()),
        ] {
            minted.push((of, name));
        }
    }
    for (of, name) in &minted {
        assert!(
            !name.is_empty(),
            "case {of:?}: expected a minted physical name, got an empty one"
        );
        assert!(
            seen.insert(name.clone()),
            "case {of:?}: expected {name:?} to name one resource, it names two"
        );
    }

    // ---- Amazon S3 holds the bucket, which is what a listing of it answers at all. ----
    let (status, listed) = send(
        &router,
        "s3",
        "GET",
        &format!("/{}?list-type=2", deployed.bucket),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "expected Amazon S3 to hold the bucket {:?}, got {status} with {}",
        deployed.bucket,
        String::from_utf8_lossy(&listed)
    );

    // ---- Amazon Kinesis Data Streams holds the source stream, ACTIVE. ----
    let (status, summary) = json_rpc(
        &router,
        "kinesis",
        "Kinesis_20131202.DescribeStreamSummary",
        &json!({ "StreamName": deployed.source_stream }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected Kinesis Data Streams to hold the stream {:?}, got {status} with {summary}",
        deployed.source_stream
    );
    assert_eq!(
        summary["StreamDescriptionSummary"]["StreamStatus"],
        json!(STREAM_ACTIVE),
        "expected the source stream to be {STREAM_ACTIVE}, got {summary}"
    );

    // ---- CloudWatch Logs holds the group, with the retention the template declared, and both
    // of the log streams declared inside it. ----
    let (status, groups) = json_rpc(
        &router,
        "logs",
        "Logs_20140328.DescribeLogGroups",
        &json!({ "logGroupNamePrefix": deployed.log_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DescribeLogGroups, got {status} with {groups}"
    );
    let group = groups["logGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|group| group["logGroupName"] == json!(deployed.log_group))
        .unwrap_or_else(|| {
            panic!(
                "expected CloudWatch Logs to hold the group {:?}, got {groups}",
                deployed.log_group
            )
        });
    assert_eq!(
        group["retentionInDays"],
        json!(RETENTION_IN_DAYS),
        "expected the declared retention on the group, got {group}"
    );
    let (status, streams) = json_rpc(
        &router,
        "logs",
        "Logs_20140328.DescribeLogStreams",
        &json!({ "logGroupName": deployed.log_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from DescribeLogStreams, got {status} with {streams}"
    );
    let held: Vec<String> = streams["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect();
    for leg in LEGS {
        let name = &deployed.log_streams[leg.key];
        assert!(
            held.contains(name),
            "case {:?}: expected the group to hold the log stream {name:?}, got {held:?}",
            leg.case
        );
    }

    // ---- IAM holds both roles, at the names it minted. ----
    for leg in LEGS {
        let role = &deployed.roles[leg.key];
        let (status, answered) = iam(&router, "GetRole", &[("RoleName", role)]).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected IAM to hold the role {role:?}, got {status} with {answered}",
            leg.case
        );
        let reported = element(&answered, "RoleName");
        assert_eq!(
            reported, *role,
            "case {:?}: expected the role to be reported at its own name, got {answered}",
            leg.case
        );
    }

    // ---- And Firehose holds both delivery streams, each reporting the source, the destination
    // and the logging the template wired to it by reference. ----
    for leg in LEGS {
        let name = &deployed.streams[leg.key];
        let description = await_stream_described(&router, name, leg.case).await;
        let source = &description["Source"]["KinesisStreamSourceDescription"];
        assert!(
            source["KinesisStreamARN"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!("stream/{}", deployed.source_stream))),
            "case {:?}: expected the stream to read the minted source, got {description}",
            leg.case
        );
        assert!(
            source["RoleARN"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!("role/{}", deployed.roles[leg.key]))),
            "case {:?}: expected the stream to read under the minted role, got {description}",
            leg.case
        );
        let destination = &description["Destinations"][0];
        let s3 = if destination["S3DestinationDescription"].is_object() {
            &destination["S3DestinationDescription"]
        } else {
            &destination["ExtendedS3DestinationDescription"]
        };
        assert!(
            s3["BucketARN"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&deployed.bucket)),
            "case {:?}: expected the destination to write the minted bucket, got {destination}",
            leg.case
        );
        assert_eq!(
            s3["Prefix"],
            json!(leg.prefix()),
            "case {:?}: expected the declared prefix, got {destination}",
            leg.case
        );
        let logging = &s3["CloudWatchLoggingOptions"];
        assert_eq!(
            logging["LogGroupName"],
            json!(deployed.log_group),
            "case {:?}: expected the logging to name the minted group, got {destination}",
            leg.case
        );
        assert_eq!(
            logging["LogStreamName"],
            json!(deployed.log_streams[leg.key]),
            "case {:?}: expected the logging to name the minted log stream, got {destination}",
            leg.case
        );
    }
}

/// Poll Firehose until it reports `name` `ACTIVE`, and answer that stream's description.
async fn await_stream_described(
    router: &MultiServiceRouter,
    name: &str,
    case: &str,
) -> serde_json::Value {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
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
            "case {case:?}: expected Firehose to hold the stream {name:?}, got {status} with {body}"
        );
        let description = body["DeliveryStreamDescription"].clone();
        if description["DeliveryStreamStatus"] == json!(ACTIVE) {
            return description;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream to be {ACTIVE}, got {description}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One IAM action over its `awsQuery` wire, answering its status and body text.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in members {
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
    (status, String::from_utf8_lossy(&answered).to_string())
}
