// SPDX-License-Identifier: CC0-1.0

//! A stack teardown whose custom resource is removed by a provider function the SAME stack
//! declares — the shape every provider framework (and `bucket.addEventNotification(...)`)
//! generates — and the resources that provider's handler administers.
//!
//! RULE under test: **a resource whose removal has only been ACCEPTED is not a resource that is
//! gone, so a stack's teardown holds back the deletion of everything it depends on, directly or
//! through another resource, until that removal is answered. For a custom resource the removal
//! is answered by its provider at the request's `ResponseURL`, so the provider function the
//! `ServiceToken` names, the resources the provider's handler acts on and everything those need
//! are deleted only AFTER that answer — whichever service owns them and however the dependency
//! is declared.**
//!
//! Four crates have to agree for that to hold — CloudFormation sends the `Delete` and holds the
//! teardown on the answer, AWS Lambda runs the provider under the execution role IAM holds for
//! it, Amazon S3 owns the bucket the handler empties (and refuses `DeleteBucket` for a bucket
//! that still holds an object), and Amazon SQS owns the queue the handler writes to — so the
//! suite lives here, over the assembled router.
//!
//! The provider REPORTS what it could reach, to a queue outside the stack, so the evidence that
//! the held-back resources were still alive when the `Delete` ran is the provider's own, read
//! after the stack is gone. The sibling suite
//! [`super::cloudformation_custom_resource_delete_holds_the_teardown`] pins what the stack and
//! the held-back resources report WHILE such a removal is outstanding, with a provider that is
//! answered by hand; what only this suite can reach is a provider that is itself one of the
//! resources the teardown has to delete.
//!
//! The held-back resources ([`HELD_BACK`], [`NOTIFICATIONS_HELD_BACK`]) are the set the rule is
//! asserted over, and they differ along what it generalises over: which service owns the
//! resource (Amazon S3, Amazon SQS, AWS Lambda and IAM) and how the custom resource comes to
//! depend on it (an intrinsic `Ref` in a property, an intrinsic nested inside a property
//! document, a declared `DependsOn`, the `Fn::GetAtt` its `ServiceToken` is written with, and a
//! dependency through another resource). The scenarios differ along the rest of it: the TEARDOWN
//! that removes the custom resource (a stack's own deletion, and the ROLLBACK of a deployment
//! that failed after the resource was created), the declared type of the custom resource, and
//! what its provider's handler administers — an object it writes into the stack's bucket and a
//! line it writes to the stack's queue, and the notification container of the bucket, which is
//! what `bucket.addEventNotification(...)` deploys.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_cdk_bucket_notifications_custom_resource::template as notifications_template;
use crate::query_wire::{element, elements, form_encode, members_of, physical_ids_of};

/// The Region every request below is signed for, and so the Region the stack belongs to.
const REGION: &str = "us-east-1";

/// The statuses this suite waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// How long an observation of work the emulator owes — a stack settling, a provider answering —
/// goes on looking before this suite calls it a hang, and how long it hands the runtime back
/// between two looks.
///
/// A generous deadline over a loop that waits for the CONDITION: the suite fails only when the
/// work did not happen at all, never because the host was busy. Nothing here asserts how long
/// anything took.
const BUDGET: Duration = Duration::from_secs(90);
/// See [`BUDGET`].
const LOOK: Duration = Duration::from_millis(100);

/// How many batches of reports one read of the provider's report queue takes off it before
/// calling the queue stuck. One stack's lifecycle writes one report per lifecycle request, and a
/// batch takes ten, so this is far above what any test here produces.
const MOST_REPORTS: usize = 64;

/// The stack this suite deploys and then takes down, and the names it declares its resources
/// with — so every read below addresses them by the name a client knows.
const STACK: &str = "custom-resource-teardown-holds-its-provider";
const BUCKET: &str = "custom-resource-teardown-bucket";
const LEDGER_QUEUE: &str = "custom-resource-teardown-ledger";
const PROVIDER_FUNCTION: &str = "custom-resource-teardown-provider";
/// The queue the provider REPORTS to, created outside the stack so it outlives the teardown.
const REPORT_QUEUE: &str = "custom-resource-teardown-report";

/// The second stack this suite takes down — the `Custom::S3BucketNotifications` declaration a
/// bucket's event notifications are deployed by — and the names it declares.
const NOTIFICATIONS_STACK: &str = "custom-resource-teardown-notifications";
const NOTIFICATIONS_BUCKET: &str = "custom-resource-teardown-notifications-bucket";
const NOTIFICATIONS_QUEUE: &str = "custom-resource-teardown-notifications-queue";

/// The logical id that stack declares its custom resource under.
const NOTIFICATIONS_CUSTOM: &str = "BucketNotifications";

/// The stack the ROLLBACK test deploys, and the queue name it declares that Amazon SQS cannot
/// create: "a queue name can have up to 80 characters. Valid values: alphanumeric characters,
/// hyphens (-), and underscores (_)" (`CreateQueue`), so a name carrying spaces is refused and
/// the deployment that declared it fails — which is what makes the stack roll back.
const ROLLBACK_STACK: &str = "custom-resource-teardown-rollback";
const UNCREATABLE_QUEUE_NAME: &str = "not a legal queue name";
/// The logical id that declaration is made under.
const DOOMED: &str = "Doomed";

/// The object the provider writes into the bucket on `Create` and removes on `Delete` — the
/// state that makes the ordering observable: Amazon S3 refuses `DeleteBucket` while a bucket
/// still holds an object, so the bucket is deletable only once the provider's `Delete` has run.
const PROVIDER_OBJECT: &str = "provider/marker";

/// The logical id the custom resource is declared under, and the API version each wire carries.
const CUSTOM: &str = "Keeper";
const CLOUDFORMATION_VERSION: &str = "2010-05-15";
const IAM_VERSION: &str = "2010-05-08";

/// Where AWS Lambda binds `GetFunction` (`GET /2015-03-31/functions/<name>`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The function `Timeout` the provider is declared with. Nothing here tests a function's own
/// timeout, so it is given generous room: the run shares this process with every other test of
/// this target.
const FUNCTION_TIMEOUT: u64 = 120;

/// The service that OWNS a held-back resource — what "the resource is still there" is asked of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    S3Bucket,
    SqsQueue,
    LambdaFunction,
    IamRole,
}

/// One resource the removal of the custom resource holds back: its logical id, the service that
/// owns it, and how the custom resource comes to depend on it.
struct HeldBack {
    logical_id: &'static str,
    owner: Owner,
    edge: &'static str,
}

/// The set the rule is asserted over — one entry per owning service and per form the dependency
/// takes.
const HELD_BACK: &[HeldBack] = &[
    HeldBack {
        logical_id: "Bucket",
        owner: Owner::S3Bucket,
        edge: "an intrinsic `Ref` in a property of the custom resource",
    },
    HeldBack {
        logical_id: "Ledger",
        owner: Owner::SqsQueue,
        edge: "a `DependsOn` the custom resource declares",
    },
    HeldBack {
        logical_id: "Provider",
        owner: Owner::LambdaFunction,
        edge: "the `Fn::GetAtt` the custom resource's `ServiceToken` is written with",
    },
    HeldBack {
        logical_id: "ProviderRole",
        owner: Owner::IamRole,
        edge: "the provider function's own `Role`, so a dependency through another resource",
    },
];

/// The same set for the second stack this suite takes down — the `Custom::S3BucketNotifications`
/// declaration `bucket.addEventNotification(...)` generates
/// ([`notifications_template`]) — whose edges are written differently again: the destination
/// queue is reached by an intrinsic nested INSIDE a property document, and the provider function
/// by both a `DependsOn` and the `Fn::GetAtt` of the `ServiceToken`.
const NOTIFICATIONS_HELD_BACK: &[HeldBack] = &[
    HeldBack {
        logical_id: "Bucket",
        owner: Owner::S3Bucket,
        edge: "an intrinsic `Ref` in a property of the custom resource",
    },
    HeldBack {
        logical_id: "Queue",
        owner: Owner::SqsQueue,
        edge: "an intrinsic nested inside the notification-configuration document",
    },
    HeldBack {
        logical_id: "Handler",
        owner: Owner::LambdaFunction,
        edge: "a `DependsOn` and the `Fn::GetAtt` the `ServiceToken` is written with",
    },
    HeldBack {
        logical_id: "HandlerRole",
        owner: Owner::IamRole,
        edge: "the provider function's own `Role`, so a dependency through another resource",
    },
];

/// The provider's source, written the way AWS documents one: the lifecycle request decides what
/// it does, it does it with the AWS SDK its managed runtime supplies, and it PUTs the outcome to
/// the request's `ResponseURL` with the HTTP client of the standard library that runtime carries.
///
/// What it does is administer the two resources of its own stack the declaration names — the
/// bucket it writes the marker object into and removes it from, and the queue it writes a line
/// to — and then report to the queue OUTSIDE the stack what each of those calls answered. That
/// report is what says whether those resources were still there when the request ran.
const PROVIDER_SOURCE: &str = r#"
import json
import urllib.request

import boto3

S3 = boto3.client("s3")
SQS = boto3.client("sqs")


def handler(event, context):
    properties = event["ResourceProperties"]
    request_type = event["RequestType"]
    report = {"RequestType": request_type}
    bucket = properties["BucketName"]
    key = properties["ObjectKey"]
    try:
        if request_type == "Delete":
            S3.delete_object(Bucket=bucket, Key=key)
        else:
            S3.put_object(Bucket=bucket, Key=key, Body=b"held by the provider")
        report["Bucket"] = "ok"
    except Exception as error:
        report["Bucket"] = "error: %s" % (error,)
    try:
        SQS.send_message(
            QueueUrl=properties["LedgerQueueUrl"],
            MessageBody=json.dumps({"RequestType": request_type}),
        )
        report["Ledger"] = "ok"
    except Exception as error:
        report["Ledger"] = "error: %s" % (error,)
    SQS.send_message(
        QueueUrl=properties["ReportQueueUrl"], MessageBody=json.dumps(report)
    )
    submit_response(event, report)


def submit_response(event, report):
    answered = "SUCCESS"
    for one in ("Bucket", "Ledger"):
        if report[one] != "ok":
            answered = "FAILED"
    body = json.dumps(
        {
            "Status": answered,
            "Reason": json.dumps(report),
            "PhysicalResourceId": event.get("PhysicalResourceId")
            or event["LogicalResourceId"],
            "StackId": event["StackId"],
            "RequestId": event["RequestId"],
            "LogicalResourceId": event["LogicalResourceId"],
            "NoEcho": False,
        }
    ).encode("utf-8")
    headers = {"content-type": "", "content-length": str(len(body))}
    request = urllib.request.Request(
        url=event["ResponseURL"], headers=headers, data=body, method="PUT"
    )
    with urllib.request.urlopen(request) as served:
        served.read()
"#;

/// The emulator as it is ASSEMBLED, on one engine: the provider's own SDK calls are dispatched
/// back into this same router, so the bucket and the queues it reaches are the ones this suite
/// reads.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One awsQuery call of `service`, answered with the HTTP status and the XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One CloudFormation call.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", CLOUDFORMATION_VERSION, action, members).await
}

/// One Amazon SQS call (`awsJson1_0`), as its status and parsed body.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One request against S3's REST surface, path-style, as its status and body text.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One request against AWS Lambda's REST surface, as its status and body text.
async fn lambda(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, String) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("lambda"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// Whether the service that owns `held` still holds the resource `physical_id` names — asked of
/// the OWNING service's own read, never of the stack that declared it.
async fn still_there(router: &MultiServiceRouter, held: &HeldBack, physical_id: &str) -> bool {
    match held.owner {
        Owner::S3Bucket => s3(router, "HEAD", &format!("/{physical_id}")).await.0 == 200,
        // An Amazon SQS queue's physical id is its URL, which is what every read of it takes.
        Owner::SqsQueue => {
            sqs(
                router,
                "GetQueueAttributes",
                &json!({ "QueueUrl": physical_id, "AttributeNames": ["QueueArn"] }),
            )
            .await
            .0 == 200
        }
        Owner::LambdaFunction => {
            lambda(router, "GET", &format!("{FUNCTIONS_URI}/{physical_id}"))
                .await
                .0
                == 200
        }
        Owner::IamRole => {
            query(
                router,
                "iam",
                IAM_VERSION,
                "GetRole",
                &[("RoleName", physical_id)],
            )
            .await
            .0 == 200
        }
    }
}

/// The template this suite deploys: the bucket and the queue the provider's handler
/// administers, the provider function and the execution role it runs under, and the custom
/// resource that provider backs.
///
/// `uncreatable_queue` is a queue name the owning service REFUSES, declared after the custom
/// resource where a test asks for one: the deployment then fails with the custom resource
/// already created, which is what makes the stack roll back.
fn template(report_queue_url: &str, uncreatable_queue: Option<&str>) -> String {
    let mut declared = json!({
        "Bucket": {
            "Type": "AWS::S3::Bucket",
            "Properties": { "BucketName": BUCKET },
        },
        "Ledger": {
            "Type": "AWS::SQS::Queue",
            "Properties": { "QueueName": LEDGER_QUEUE },
        },
        "ProviderRole": {
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": "lambda.amazonaws.com" },
                        "Action": "sts:AssumeRole",
                    }],
                },
                "Policies": [{
                    "PolicyName": "administer-the-stacks-own-resources",
                    "PolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": ["s3:*", "sqs:*", "logs:*"],
                            "Resource": "*",
                        }],
                    },
                }],
            },
        },
        "Provider": {
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": PROVIDER_FUNCTION,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Role": { "Fn::GetAtt": ["ProviderRole", "Arn"] },
                "Timeout": FUNCTION_TIMEOUT,
                "Code": { "ZipFile": PROVIDER_SOURCE },
            },
        },
        CUSTOM: {
            "Type": "Custom::StackResourceKeeper",
            // The queue is reached by a DECLARED dependency; the bucket and the provider
            // function by the intrinsics the properties are written with.
            "DependsOn": ["Ledger"],
            "Properties": {
                "ServiceToken": { "Fn::GetAtt": ["Provider", "Arn"] },
                "BucketName": { "Ref": "Bucket" },
                "ObjectKey": PROVIDER_OBJECT,
                "LedgerQueueUrl": { "Ref": "Ledger" },
                "ReportQueueUrl": report_queue_url,
            },
        },
    });
    if let Some(name) = uncreatable_queue {
        declared[DOOMED] = json!({
            "Type": "AWS::SQS::Queue",
            "DependsOn": [CUSTOM],
            "Properties": { "QueueName": name },
        });
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a custom resource whose provider is a function of the same stack",
        "Resources": declared,
    })
    .to_string()
}

/// Poll `stack` until it reports `wanted`, and answer the last status it reported together with
/// the answer it was read from.
async fn awaited_status(
    router: &MultiServiceRouter,
    stack: &str,
    wanted: &str,
) -> (String, String) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        let reported = match status {
            200 => element(&body, "StackStatus"),
            _ => format!("DescribeStacks answered {status}: {body}"),
        };
        if reported == wanted || Instant::now() >= deadline {
            return (reported, body);
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Every resource the stack reports a FAILED status for, with the reason it gave — what a client
/// reads to see why an operation did not complete, and what this suite quotes when it did not.
async fn reported_failures(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    if status != 200 {
        return vec![format!("DescribeStackEvents answered {status}: {body}")];
    }
    members_of(&body)
        .into_iter()
        .filter_map(|member| {
            let resource_status = elements(member, "ResourceStatus").into_iter().next()?;
            if !resource_status.contains("FAILED") {
                return None;
            }
            let logical = elements(member, "LogicalResourceId")
                .into_iter()
                .next()
                .unwrap_or_default();
            let reason = elements(member, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some(format!("{logical} {resource_status}: {reason}"))
        })
        .collect()
}

/// Every report the provider has written to the queue at `url` so far, keyed by the request type
/// it was answering; the read takes each message off the queue.
///
/// Bounded by the reports one stack's lifecycle can write ([`MOST_REPORTS`]), so a message the
/// read could not take off the queue ends this with a named failure rather than spinning.
async fn reports(router: &MultiServiceRouter, url: &str) -> BTreeMap<String, Value> {
    let mut found: BTreeMap<String, Value> = BTreeMap::new();
    for _ in 0..MOST_REPORTS {
        let (status, answered) = sqs(
            router,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "ReceiveMessage({url:?}) must be answered, got {status} with {answered}"
        );
        let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            return found;
        }
        for message in messages {
            let body = message["Body"].as_str().unwrap_or_default();
            let report: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let request_type = report["RequestType"].as_str().unwrap_or("").to_string();
            found.insert(request_type, report);
            if let Some(receipt) = message["ReceiptHandle"].as_str() {
                let (status, answered) = sqs(
                    router,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "DeleteMessage({url:?}) must be answered, got {status} with {answered}"
                );
            }
        }
    }
    panic!(
        "the queue {url:?} answered more than {MOST_REPORTS} batches of reports, so a message it \
         served was never taken off it: {found:?}"
    );
}

/// Wait until the provider has reported the request type `wanted`, and answer every report it
/// has written by then.
async fn awaited_report(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: &str,
) -> BTreeMap<String, Value> {
    let deadline = Instant::now() + BUDGET;
    let mut found: BTreeMap<String, Value> = BTreeMap::new();
    loop {
        found.extend(reports(router, url).await);
        if found.contains_key(wanted) || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert!(
        found.contains_key(wanted),
        "case {case:?}: the provider must have been invoked for the {wanted} and reported what it \
         could reach, got {found:?}"
    );
    found
}

/// The report the provider wrote for `request_type`, asserted to say that both resources of its
/// own stack were still there and served the call.
fn administered(case: &str, reports: &BTreeMap<String, Value>, request_type: &str) {
    let report = reports.get(request_type).unwrap_or_else(|| {
        panic!(
            "case {case:?}: the provider must have reported its {request_type}, got {reports:?}"
        )
    });
    assert_eq!(
        (report["Bucket"].as_str(), report["Ledger"].as_str()),
        (Some("ok"), Some("ok")),
        "case {case:?}: the resources the provider's {request_type} administers must still be \
         there when it runs, got {report}"
    );
}

/// The queue the provider REPORTS to, created outside any stack so it outlives a teardown: what
/// the provider could reach while the teardown was in flight is then readable after it.
async fn report_queue(router: &MultiServiceRouter, case: &str) -> String {
    let (status, created) =
        sqs(router, "CreateQueue", &json!({ "QueueName": REPORT_QUEUE })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup: CreateQueue({REPORT_QUEUE:?}) must be accepted, got {status} with \
         {created}"
    );
    created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: setup: CreateQueue must answer a QueueUrl"))
        .to_string()
}

/// Every scenario of this suite, driven ONE AT A TIME.
///
/// One test rather than three, for the reason the sibling suites' row loops are one test: each
/// scenario stands a whole estate up — a python provider function, the resources it administers
/// and the stack that declares them — and three of those running beside each other would be
/// three times the load this target already carries, while nothing here needs them concurrent.
#[tokio::test]
async fn a_teardown_removes_a_custom_resource_before_the_resources_it_depends_on() {
    a_teardown_deletes_a_custom_resources_provider_only_after_it_has_answered().await;
    a_teardown_of_a_bucket_notifications_stack_reaches_its_provider_first().await;
    a_rollback_removes_a_custom_resource_through_a_provider_it_still_holds().await;
}

/// A stack whose custom resource is backed by a provider function of its own, taken down by its
/// own deletion.
async fn a_teardown_deletes_a_custom_resources_provider_only_after_it_has_answered() {
    let case = "a custom resource whose provider function is a resource of the same stack";
    let router = build_router();

    // The queue the provider reports to, OUTSIDE the stack: it outlives the teardown, so what
    // the provider could reach while the teardown was in flight is readable after it.
    let report_queue = report_queue(&router, case).await;

    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template(&report_queue, None)),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} with {body}"
    );
    let (reported, described) = awaited_status(&router, STACK, CREATE_COMPLETE).await;
    if reported != CREATE_COMPLETE {
        let failures = reported_failures(&router, STACK).await;
        panic!(
            "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {reported:?}; the \
             failures it reported: {failures:?}"
        );
    }
    // The stack's own id, which stays addressable once the deletion has taken the stack out of
    // the live set: every read after the delete is by id for that reason.
    let stack_id = element(&described, "StackId");

    // The provider ran the `Create` and administered the resources of its own stack.
    let created_reports = awaited_report(&router, case, &report_queue, "Create").await;
    administered(case, &created_reports, "Create");
    let (status, _) = s3(&router, "HEAD", &format!("/{BUCKET}/{PROVIDER_OBJECT}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the object the provider's Create wrote must be in the bucket, got \
         {status}"
    );

    // What each held-back resource is addressed by in the service that owns it.
    let (status, resources) =
        cloudformation(&router, "DescribeStackResources", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackResources must be answered, got {status} with {resources}"
    );
    let physical = physical_ids_of(&resources);
    for held in HELD_BACK {
        let logical = held.logical_id;
        let id = physical.get(logical).unwrap_or_else(|| {
            panic!(
                "case {case:?}: the stack must report a physical id for {logical:?}, got \
                 {physical:?}"
            )
        });
        assert!(
            still_there(&router, held, id).await,
            "case {case:?}: {logical:?} ({id:?}) must have been created, so the teardown has it \
             to hold back"
        );
    }

    // ...and now the stack comes DOWN. The custom resource is removed FIRST, through its
    // provider, and the provider — and everything the custom resource depends on, in whichever
    // service owns it — is deleted only once that provider has answered.
    let (status, body) =
        cloudformation(&router, "DeleteStack", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack must be accepted, got {status} with {body}"
    );

    // The provider's own report of the `Delete`: it was invoked, and the bucket and the queue it
    // administers were both still there and served its calls. This is the observation the rule
    // is about — a teardown that deleted them while the request was in flight leaves the
    // provider either never run or refused by both services.
    let deleted_reports = awaited_report(&router, case, &report_queue, "Delete").await;
    administered(case, &deleted_reports, "Delete");

    let (reported, _) = awaited_status(&router, &stack_id, DELETE_COMPLETE).await;
    if reported != DELETE_COMPLETE {
        let failures = reported_failures(&router, &stack_id).await;
        panic!(
            "case {case:?}: the stack must reach {DELETE_COMPLETE}, got {reported:?}; the \
             failures it reported: {failures:?}"
        );
    }

    // The ORDER the teardown asked in, read off the stack's own event stream: each held-back
    // resource's deletion was STARTED only after the custom resource's removal was reported
    // complete.
    removal_preceded_the_resources_it_holds_back(&router, case, &stack_id, CUSTOM, HELD_BACK)
        .await;

    // ...and once that answer came, the teardown took every one of them down: nothing the stack
    // declared is left in the service that owned it.
    for held in HELD_BACK {
        let logical = held.logical_id;
        let edge = held.edge;
        let id = &physical[logical];
        let still = still_there(&router, held, id).await;
        assert!(
            !still,
            "case {case:?}: {logical:?} ({id:?}) is reached by {edge}, so the completed teardown \
             must have deleted it, and {id:?} is still held by its owning service"
        );
    }
}

/// The stack's whole event stream as `(LogicalResourceId, ResourceStatus)` pairs, OLDEST FIRST
/// — the order the operation did things in, which is what makes a teardown's order observable
/// to a client. `DescribeStackEvents` answers "events ... sorted by time, with the most recent
/// event first", so the answer is reversed here.
async fn stack_events(router: &MultiServiceRouter, stack: &str) -> Vec<(String, String)> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "DescribeStackEvents({stack:?}) must be answered, got {status} with {body}"
    );
    let mut found: Vec<(String, String)> = members_of(&body)
        .into_iter()
        .filter_map(|member| {
            Some((
                elements(member, "LogicalResourceId").into_iter().next()?,
                elements(member, "ResourceStatus").into_iter().next()?,
            ))
        })
        .collect();
    found.reverse();
    found
}

/// Where `(logical, status)` stands in an event stream, or `None` where the stream never
/// reported it.
fn event_at(events: &[(String, String)], logical: &str, status: &str) -> Option<usize> {
    events
        .iter()
        .position(|(id, reported)| id == logical && reported == status)
}

/// Assert the ORDER the teardown asked in: each held-back resource's deletion was not even
/// STARTED until the custom resource's removal had been reported complete, which is the answer
/// its provider PUT to the request's `ResponseURL`.
async fn removal_preceded_the_resources_it_holds_back(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    custom: &str,
    held_back: &[HeldBack],
) {
    let events = stack_events(router, stack).await;
    let answered = event_at(&events, custom, "DELETE_COMPLETE").unwrap_or_else(|| {
        panic!(
            "case {case:?}: {custom:?} must report a completed removal, which only its provider's \
             answer gives it, got {events:?}"
        )
    });
    for held in held_back {
        let logical = held.logical_id;
        let edge = held.edge;
        let started = event_at(&events, logical, "DELETE_IN_PROGRESS").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the teardown must report starting the deletion of {logical:?}, \
                 got {events:?}"
            )
        });
        assert!(
            started > answered,
            "case {case:?}: {logical:?} is reached by {edge}, so its deletion must start only \
             after {custom:?} reported its removal complete (at {answered}), and it started at \
             {started}: {events:?}"
        );
    }
}

/// The SAME rule over the declaration `bucket.addEventNotification(...)` generates: a
/// `Custom::S3BucketNotifications` whose provider function configures the bucket's notification
/// container, so the `Delete` that empties that container has to reach the provider while the
/// function, the bucket and the destination queue are all still there.
async fn a_teardown_of_a_bucket_notifications_stack_reaches_its_provider_first() {
    let case = "the Custom::S3BucketNotifications declaration a bucket's notifications deploy";
    let router = build_router();

    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", NOTIFICATIONS_STACK),
            (
                "TemplateBody",
                &notifications_template(NOTIFICATIONS_BUCKET, NOTIFICATIONS_QUEUE).to_string(),
            ),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} with {body}"
    );
    let (reported, described) = awaited_status(&router, NOTIFICATIONS_STACK, CREATE_COMPLETE).await;
    if reported != CREATE_COMPLETE {
        let failures = reported_failures(&router, NOTIFICATIONS_STACK).await;
        panic!(
            "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {reported:?}; the \
             failures it reported: {failures:?}"
        );
    }
    let stack_id = element(&described, "StackId");

    // The provider's `Create` ran: the bucket carries the configuration it put, read through
    // Amazon S3's own API.
    let (status, document) =
        s3(&router, "GET", &format!("/{NOTIFICATIONS_BUCKET}?notification")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetBucketNotificationConfiguration must answer 200, got {status}: \
         {document}"
    );
    assert!(
        document.contains(NOTIFICATIONS_QUEUE),
        "case {case:?}: the provider's Create must have put the queue destination on the bucket, \
         got {document}"
    );

    let (status, resources) =
        cloudformation(&router, "DescribeStackResources", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackResources must be answered, got {status} with {resources}"
    );
    let physical = physical_ids_of(&resources);

    let (status, body) =
        cloudformation(&router, "DeleteStack", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack must be accepted, got {status} with {body}"
    );
    let (reported, _) = awaited_status(&router, &stack_id, DELETE_COMPLETE).await;
    if reported != DELETE_COMPLETE {
        let failures = reported_failures(&router, &stack_id).await;
        panic!(
            "case {case:?}: the stack must reach {DELETE_COMPLETE}, got {reported:?}; the \
             failures it reported: {failures:?}"
        );
    }

    // The ORDER the teardown asked in: nothing the custom resource depends on had its deletion
    // started until that resource's own removal was reported complete, which is the answer its
    // provider PUT to the request's `ResponseURL`.
    removal_preceded_the_resources_it_holds_back(
        &router,
        case,
        &stack_id,
        NOTIFICATIONS_CUSTOM,
        NOTIFICATIONS_HELD_BACK,
    )
    .await;

    for held in NOTIFICATIONS_HELD_BACK {
        let logical = held.logical_id;
        let edge = held.edge;
        let id = physical.get(logical).unwrap_or_else(|| {
            panic!(
                "case {case:?}: the stack must report a physical id for {logical:?}, got \
                 {physical:?}"
            )
        });
        let still = still_there(&router, held, id).await;
        assert!(
            !still,
            "case {case:?}: {logical:?} ({id:?}) is reached by {edge}, so the completed teardown \
             must have deleted it, and {id:?} is still held by its owning service"
        );
    }
}

/// The SAME rule where the teardown is a ROLLBACK rather than a deletion: a deployment that
/// fails after its custom resource was created removes that resource through its provider, so
/// the provider function — and the resources the provider's handler administers — are removed
/// only once the provider has answered.
async fn a_rollback_removes_a_custom_resource_through_a_provider_it_still_holds() {
    let case = "a deployment that fails after its custom resource was created";
    let router = build_router();
    let report_queue = report_queue(&router, case).await;

    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", ROLLBACK_STACK),
            (
                "TemplateBody",
                &template(&report_queue, Some(UNCREATABLE_QUEUE_NAME)),
            ),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} with {body}"
    );
    let (reported, described) = awaited_status(&router, ROLLBACK_STACK, ROLLBACK_COMPLETE).await;
    if reported != ROLLBACK_COMPLETE {
        let failures = reported_failures(&router, ROLLBACK_STACK).await;
        panic!(
            "case {case:?}: the stack must roll back to {ROLLBACK_COMPLETE}, got {reported:?}; \
             the failures it reported: {failures:?}"
        );
    }
    let stack_id = element(&described, "StackId");

    // The provider was asked BOTH lifecycle requests, and both of them found the resources of
    // its own stack still there: the `Create` because they had just been made, and the `Delete`
    // because the rollback held them back behind the removal it was waiting for.
    let found = awaited_report(&router, case, &report_queue, "Delete").await;
    administered(case, &found, "Create");
    administered(case, &found, "Delete");
    removal_preceded_the_resources_it_holds_back(&router, case, &stack_id, CUSTOM, HELD_BACK)
        .await;

    // ...and the rollback then removed them, each read through the service that owns it and
    // addressed by the name the template declared.
    let (status, body) = s3(&router, "HEAD", &format!("/{BUCKET}")).await;
    assert_ne!(
        status, 200,
        "case {case:?}: the rolled-back stack's bucket must be gone, got {status} with {body}"
    );
    let (status, body) = sqs(&router, "GetQueueUrl", &json!({ "QueueName": LEDGER_QUEUE })).await;
    assert_ne!(
        status, 200,
        "case {case:?}: the rolled-back stack's queue must be gone, got {status} with {body}"
    );
    let (status, body) = lambda(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{PROVIDER_FUNCTION}"),
    )
    .await;
    assert_ne!(
        status, 200,
        "case {case:?}: the rolled-back stack's provider function must be gone, got {status} \
         with {body}"
    );
}
