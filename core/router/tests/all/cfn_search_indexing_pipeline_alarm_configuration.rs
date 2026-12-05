// SPDX-License-Identifier: CC0-1.0

//! The search-indexing-pipeline estate deployed TWICE — the second deployment colliding with
//! the first on every name its template states — and what that collision may do to the
//! resources the FIRST stack owns.
//!
//! The RULE under test, one level above the recorded case: **a resource CloudFormation is asked
//! to CREATE under a physical name that is already taken is not created — the create is refused
//! with `Resource of type '<type>' with identifier '<id>' already exists.`, reported as
//! `<id> already exists in stack <stack-arn>` where a live stack of the same account and Region
//! manages the name, and the stack rolls back — so the resource holding that name is left
//! exactly as its own owner had it, whatever the owning service's create does when it is asked
//! for a name it already holds.** A service whose create is an UPSERT (one documented "creates
//! or updates") refuses nothing itself, so the name has to be probed before the put is sent:
//! without that probe the second stack reports a resource it merely took over, and its own
//! rollback then DELETES the resource the first stack owns.
//!
//! The recorded case is the deployment-order workflow of a search-indexing pipeline: a stack
//! for the Amazon OpenSearch Service domain, a stack for the indexing pipeline over it (the
//! execution role, the log group, the metric filter over the lines the indexer prints, the
//! alarm over the metric that filter publishes, the function, the invoke grant and the landing
//! bucket), and a third stack carrying the SAME pipeline with a read-only indexer role — which
//! states the same names, so it is refused and rolls back. The check then reads the pipeline's
//! alarm and metric filter back and drives a document through the pipeline. Against the
//! emulator the alarm had been taken over by the third stack's `PutMetricAlarm` and deleted
//! again by that stack's rollback, so `DescribeAlarms` reported no alarm at all and the reads
//! after it had nothing to grade.
//!
//! [`the_colliding_deployment_leaves_the_pipeline_intact`] is that workflow. The table in
//! [`a_create_under_a_taken_name_leaves_the_resource_its_owner_had`] is the rule itself, over
//! what it generalises over rather than the one resource the recording lost: each resource type
//! Amazon CloudWatch creates through a put documented "creates or updates" — a metric alarm, a
//! composite alarm (the other kind of alarm in the same one-name-per-Region namespace), a
//! dashboard and a metric stream — and both kinds of holder a taken name can have, another live
//! stack of the Region and a client that took the name outside CloudFormation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element, outputs_of};

/// The Region every request here is signed for, and so the Region every resource it makes
/// belongs to.
const REGION: &str = "us-east-1";

/// The emulator's canonical account id, as every ARN it emits carries.
const ACCOUNT: &str = "000000000000";

/// The engine release the deployed domain runs.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The stack statuses this suite reads: the one a completed create reports, and the one a
/// create whose resources were removed again settles in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// How long a wait on a condition the clock owes may take before it is a failure rather than a
/// hang, and how often to look again while waiting. Generous on purpose: the outcome must not
/// depend on how fast the host runs.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The namespace and metric the pipeline's filter publishes into and its alarm watches.
const NAMESPACE: &str = "SearchPipeline";
const METRIC: &str = "DocumentsIndexed";

/// The handler the pipeline deploys: for every record it is handed it reads the object the
/// event named through the AWS SDK the runtime supplies, SIGNS an index request of its own and
/// sends it to the domain endpoint its configuration carries, then prints one JSON line saying
/// what the domain answered — the line the stack's metric filter counts.
const INDEXING_HANDLER: &str = r#"
import json
import os
import urllib.error
import urllib.request

import boto3
import botocore.session
from botocore.auth import SigV4Auth
from botocore.awsrequest import AWSRequest


def _index(document_id, body):
    endpoint = os.environ["SEARCH_ENDPOINT"]
    index = os.environ["SEARCH_INDEX"]
    url = "https://" + endpoint + "/" + index + "/_doc/" + document_id
    signed = AWSRequest(
        method="PUT", url=url, data=body, headers={"Content-Type": "application/json"}
    )
    credentials = botocore.session.get_session().get_credentials()
    SigV4Auth(credentials, "es", os.environ["AWS_REGION"]).add_auth(signed)
    sending = urllib.request.Request(signed.url, data=body, method=signed.method)
    for name, value in signed.headers.items():
        sending.add_header(name, value)
    try:
        with urllib.request.urlopen(sending) as answer:
            return answer.status, answer.read().decode("utf-8")
    except urllib.error.HTTPError as refused:
        return refused.code, refused.read().decode("utf-8")


def handler(event, context):
    s3 = boto3.client("s3")
    for record in event["Records"]:
        bucket = record["s3"]["bucket"]["name"]
        key = record["s3"]["object"]["key"]
        body = s3.get_object(Bucket=bucket, Key=key)["Body"].read()
        document_id = key.replace("/", "_")
        status, detail = _index(document_id, body)
        print(json.dumps({
            "event": "document.indexed" if status < 300 else "document.rejected",
            "index": os.environ["SEARCH_INDEX"],
            "key": key,
            "status": status,
            "detail": detail,
        }))
    return {"records": len(event["Records"])}
"#;

/// The emulator as it is ASSEMBLED, on one engine: the services that own the declared types
/// answer the stack's own in-process calls, and the handler's calls come back to this router.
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

/// One CloudFormation call over its awsQuery wire, answered with the status and the XML body.
async fn cfn(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> (u16, String) {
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
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One `X-Amz-Target` RPC call of the service whose signing name is `signing_name`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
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

/// One Amazon CloudWatch call (`awsJson1_0`, signing name `monitoring`).
async fn cw(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        router,
        "monitoring",
        "GraniteServiceVersion20100801",
        operation,
        body,
    )
    .await
}

/// One Amazon CloudWatch Logs call (`awsJson1_1` target prefix `Logs_20140328`).
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(router, "logs", "Logs_20140328", operation, body).await
}

/// `PUT /<bucket>/<key>` — `PutObject` against S3's REST surface, path-style.
async fn put_object(router: &MultiServiceRouter, bucket: &str, key: &str, body: &str) -> u16 {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("https://{host}/{bucket}/{key}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// One signed request to the address the domain PUBLISHES, dialled the way a client dials it.
async fn at_address(
    router: &MultiServiceRouter,
    address: &str,
    method: &str,
    path: &str,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{address}{path}"))
        .header("host", address.to_string())
        .header("authorization", authorization("es"))
        .header("content-type", "application/json")
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, body)
}

/// The search domain, as its own stack: the first leg of the deployment order.
fn domain_template(domain: &str) -> Value {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "SearchDomain": {
                "Type": "AWS::OpenSearchService::Domain",
                "Properties": {
                    "DomainName": domain,
                    "EngineVersion": ENGINE_VERSION,
                    "ClusterConfig": {"InstanceType": "t3.small.search", "InstanceCount": 1},
                    "EBSOptions": {"EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10},
                    "AccessPolicies": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
                            "Action": "es:ESHttp*",
                            "Resource": format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{domain}/*"),
                        }],
                    },
                },
            },
        },
        "Outputs": {
            "DomainEndpoint": {"Value": {"Fn::GetAtt": ["SearchDomain", "DomainEndpoint"]}},
            "DomainArn": {"Value": {"Fn::GetAtt": ["SearchDomain", "Arn"]}},
            "DomainName": {"Value": {"Ref": "SearchDomain"}},
        },
    })
}

/// The indexing pipeline over that domain, as the second (and, with another action list, the
/// third) leg deploys it: the execution role, the log group, the metric filter over the lines
/// the indexer prints, the alarm over the metric that filter publishes, the function, the
/// invoke grant and the landing bucket whose notification names it.
///
/// Every name it STATES is the same in both deployments — it is the same pipeline with another
/// action list — which is what makes the second deployment a collision.
fn pipeline_template(
    function: &str,
    bucket: &str,
    index: &str,
    alarm: &str,
    endpoint: &str,
    domain_arn: &str,
    actions: &[&str],
) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "IndexerRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "index-the-object",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [
                                {"Effect": "Allow", "Action": ["s3:GetObject"], "Resource": "*"},
                                {
                                    "Effect": "Allow",
                                    "Action": actions,
                                    "Resource": format!("{domain_arn}/*"),
                                },
                                {
                                    "Effect": "Allow",
                                    "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
                                    "Resource": "*",
                                },
                            ],
                        },
                    }],
                },
            },
            "IndexerLogGroup": {
                "Type": "AWS::Logs::LogGroup",
                "Properties": {
                    "LogGroupName": format!("/aws/lambda/{function}"),
                    "RetentionInDays": 7,
                },
            },
            "IndexedDocuments": {
                "Type": "AWS::Logs::MetricFilter",
                "Properties": {
                    "LogGroupName": {"Ref": "IndexerLogGroup"},
                    "FilterPattern": "{ $.event = \"document.indexed\" }",
                    "MetricTransformations": [{
                        "MetricNamespace": NAMESPACE,
                        "MetricName": METRIC,
                        "MetricValue": "1",
                        "DefaultValue": 0,
                    }],
                },
            },
            "IndexingAlarm": {
                "Type": "AWS::CloudWatch::Alarm",
                "Properties": {
                    "AlarmName": alarm,
                    "AlarmDescription": "documents indexed by the pipeline",
                    "Namespace": NAMESPACE,
                    "MetricName": METRIC,
                    "Statistic": "Sum",
                    "Period": 60,
                    "EvaluationPeriods": 1,
                    "Threshold": 0,
                    "ComparisonOperator": "GreaterThanThreshold",
                    "TreatMissingData": "missing",
                    "ActionsEnabled": false,
                },
            },
            "Indexer": {
                "Type": "AWS::Lambda::Function",
                "DependsOn": "IndexerLogGroup",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["IndexerRole", "Arn"]},
                    "Timeout": 30,
                    "Environment": {
                        "Variables": {
                            "SEARCH_ENDPOINT": endpoint,
                            "SEARCH_INDEX": index,
                        },
                    },
                    "Code": {"ZipFile": INDEXING_HANDLER},
                },
            },
            "InvokePermission": {
                "Type": "AWS::Lambda::Permission",
                "Properties": {
                    "FunctionName": {"Fn::GetAtt": ["Indexer", "Arn"]},
                    "Action": "lambda:InvokeFunction",
                    "Principal": "s3.amazonaws.com",
                    "SourceArn": format!("arn:aws:s3:::{bucket}"),
                },
            },
            "LandingBucket": {
                "Type": "AWS::S3::Bucket",
                "DependsOn": "InvokePermission",
                "Properties": {
                    "BucketName": bucket,
                    "NotificationConfiguration": {
                        "LambdaConfigurations": [{
                            "Event": "s3:ObjectCreated:*",
                            "Function": {"Fn::GetAtt": ["Indexer", "Arn"]},
                            "Filter": {"S3Key": {"Rules": [{"Name": "suffix", "Value": ".json"}]}},
                        }],
                    },
                },
            },
        },
        "Outputs": {
            "FunctionName": {"Value": {"Ref": "Indexer"}},
            "LogGroupName": {"Value": {"Ref": "IndexerLogGroup"}},
            "AlarmName": {"Value": {"Ref": "IndexingAlarm"}},
            "BucketName": {"Value": {"Ref": "LandingBucket"}},
        },
    })
    .to_string()
}

/// `CreateStack` for `stack`, polled to the first TERMINAL status it reports; answers that
/// status with the stack's own `StackId` and its outputs.
///
/// The wait is on the CONDITION — a status that is not `…_IN_PROGRESS` — looked at again until
/// it holds or [`DEADLINE`] passes, so nothing is waited out.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> (String, String, BTreeMap<String, String>) {
    let (status, body) = cfn(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack({stack:?}) must be accepted, got {status} with {body}"
    );
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, answer) = cfn(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack:?}) must answer, got {code} with {answer}"
        );
        let reported = opt_element(&answer, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            let id = opt_element(&answer, "StackId").unwrap_or_default();
            return (reported, id, outputs_of(&answer));
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: stack {stack:?} must reach a terminal status; last {reported:?} \
             with {answer}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Everything a stack's events and its own status say about why it ended where it did: the
/// resource events, the stack's own reason and the per-resource diagnosis of a PRE-DEPLOYMENT
/// validation, which the operation's own events carry ("Validation errors — Failures from
/// CloudFormation Early Validations", `DescribeEvents`). One haystack, so an assertion about a
/// refusal does not depend on WHICH record carries it.
async fn reported_reasons(router: &MultiServiceRouter, stack: &str) -> String {
    let (_, events) = cfn(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    let (_, described) = cfn(router, "DescribeStacks", &[("StackName", stack)]).await;
    let (_, operations) = cfn(router, "DescribeEvents", &[("StackName", stack)]).await;
    let mut said = elements(&events, "ResourceStatusReason");
    said.extend(elements(&described, "StackStatusReason"));
    said.extend(elements(&operations, "ValidationStatusReason"));
    said.join(" | ")
}

/// The one `MetricAlarms` entry `DescribeAlarms` reports for `name`, or `None` when CloudWatch
/// holds no alarm of that name at all.
async fn described_alarm(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, answered) = cw(router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
    assert_eq!(
        status, 200,
        "DescribeAlarms({name:?}) must answer, got {status} with {answered}"
    );
    answered["MetricAlarms"]
        .as_array()
        .and_then(|alarms| alarms.first())
        .cloned()
}

/// Look at `group` until a line carrying `needle` is there; `None` when none arrives inside
/// [`DEADLINE`].
async fn awaited_line(router: &MultiServiceRouter, group: &str, needle: &str) -> Option<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, answer) = logs(
            router,
            "FilterLogEvents",
            &json!({"logGroupName": group, "limit": 100}),
        )
        .await;
        if status == 200 {
            if let Some(found) = answer["events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|event| event["message"].as_str())
                .find(|message| message.contains(needle))
            {
                return Some(found.to_string());
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: the deployment that collides on the names a live stack already manages is refused and
/// rolls back, and the stack that OWNS those names keeps every resource it created — so the
/// pipeline's alarm is still the one it declared, its metric filter is still there, and a
/// document written into its bucket is still indexed into the domain afterwards.
#[tokio::test]
async fn the_colliding_deployment_leaves_the_pipeline_intact() {
    let case = "the read-only-role pipeline over the deployed one";
    let router = build_router();
    let index = "documents";
    let function = "search-indexer";
    let bucket = "search-indexing-landing";
    let alarm = "search-indexing-documents";

    let (domain_status, _, domain_outputs) = deploy(
        &router,
        case,
        "search-domain",
        &domain_template("search-indexing-domain").to_string(),
    )
    .await;
    assert_eq!(
        domain_status, CREATE_COMPLETE,
        "case {case:?}: the domain stack must deploy, got {domain_status:?}"
    );
    let endpoint = domain_outputs
        .get("DomainEndpoint")
        .cloned()
        .unwrap_or_default();
    let domain_arn = domain_outputs.get("DomainArn").cloned().unwrap_or_default();
    assert!(
        !endpoint.is_empty() && !domain_arn.is_empty(),
        "case {case:?}: the domain stack must publish its address and its ARN, got \
         {domain_outputs:?}"
    );

    let (pipeline_status, pipeline_id, pipeline_outputs) = deploy(
        &router,
        case,
        "search-pipeline",
        &pipeline_template(
            function,
            bucket,
            index,
            alarm,
            &endpoint,
            &domain_arn,
            &["es:ESHttpPut", "es:ESHttpPost", "es:ESHttpGet"],
        ),
    )
    .await;
    assert_eq!(
        pipeline_status, CREATE_COMPLETE,
        "case {case:?}: the pipeline stack must deploy, got {pipeline_status:?}"
    );
    let group = pipeline_outputs
        .get("LogGroupName")
        .cloned()
        .unwrap_or_default();
    let declared = described_alarm(&router, alarm)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the deployed pipeline must publish its alarm"));

    // The third leg: the same pipeline with a read-only indexer role, so every name it states
    // is one the stack above manages.
    let (readonly_status, _, _) = deploy(
        &router,
        case,
        "search-pipeline-readonly-role",
        &pipeline_template(
            function,
            bucket,
            index,
            alarm,
            &endpoint,
            &domain_arn,
            &["es:ESHttpGet"],
        ),
    )
    .await;
    assert_eq!(
        readonly_status, ROLLBACK_COMPLETE,
        "case {case:?}: a deployment colliding on every name must be refused and roll back, \
         got {readonly_status:?}"
    );
    let said = reported_reasons(&router, "search-pipeline-readonly-role").await;
    assert!(
        said.contains(&format!("already exists in stack {pipeline_id}")),
        "case {case:?}: the failure must name the stack that manages the name, got {said:?}"
    );
    // Nothing of the colliding stack may be reported created under a name it does not own: the
    // alarm's put is an upsert, so an unprobed create would report exactly that.
    let created: Vec<(String, String)> = {
        let (_, events) = cfn(
            &router,
            "DescribeStackEvents",
            &[("StackName", "search-pipeline-readonly-role")],
        )
        .await;
        elements(&events, "LogicalResourceId")
            .into_iter()
            .zip(elements(&events, "ResourceStatus"))
            .filter(|(_, status)| status == "CREATE_COMPLETE")
            .collect()
    };
    assert!(
        !created.iter().any(|(logical, _)| logical == "IndexingAlarm"),
        "case {case:?}: the colliding stack must never report the alarm created, got {created:?}"
    );

    // ...and the pipeline that owns the names is untouched: the alarm it declared is still the
    // one CloudWatch holds, with the configuration the template stated.
    let held = described_alarm(&router, alarm).await.unwrap_or_else(|| {
        panic!(
            "case {case:?}: the alarm the pipeline declared must still be held after the \
             colliding deployment rolled back"
        )
    });
    for member in [
        "Namespace",
        "MetricName",
        "Statistic",
        "Period",
        "EvaluationPeriods",
        "Threshold",
        "ComparisonOperator",
        "TreatMissingData",
        "ActionsEnabled",
        "AlarmDescription",
    ] {
        assert_eq!(
            held[member], declared[member],
            "case {case:?}: the alarm's {member} must be the one the pipeline declared, got \
             {:?} where it was {:?}",
            held[member], declared[member]
        );
    }
    let (filter_status, filters) =
        logs(&router, "DescribeMetricFilters", &json!({"logGroupName": group})).await;
    assert_eq!(
        filter_status, 200,
        "case {case:?}: DescribeMetricFilters must answer, got {filter_status} with {filters}"
    );
    let reported = filters["metricFilters"]
        .as_array()
        .and_then(|found| found.first())
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        reported["filterPattern"], json!("{ $.event = \"document.indexed\" }"),
        "case {case:?}: the metric filter the pipeline declared must still be there, got \
         {filters}"
    );
    assert_eq!(
        reported["metricTransformations"][0]["metricName"], json!(METRIC),
        "case {case:?}: the filter must still publish the declared metric, got {filters}"
    );

    // ...and the pipeline still RUNS: a document written into its bucket is indexed into the
    // domain, and the line the filter counts is written.
    let wrote = put_object(
        &router,
        bucket,
        "docs/widget-1.json",
        r#"{"id":"widget-1","title":"a widget"}"#,
    )
    .await;
    assert_eq!(
        wrote, 200,
        "case {case:?}: the write into the pipeline's bucket must succeed, got {wrote}"
    );
    let line = awaited_line(&router, &group, "docs/widget-1.json").await;
    assert!(
        line.as_deref().is_some_and(|line| line.contains("document.indexed")),
        "case {case:?}: the indexer must log the document it indexed, got {line:?}"
    );
    let (read_status, read) = at_address(
        &router,
        &endpoint,
        "GET",
        &format!("/{index}/_doc/docs_widget-1.json"),
    )
    .await;
    assert_eq!(
        read_status, 200,
        "case {case:?}: the indexed document must be readable at the domain's address, got \
         {read_status} with {read}"
    );
}

/// Which resource type a row of the table below collides on: a type whose owning service
/// creates it through a put documented "creates or updates", so the put itself refuses no name
/// that is already in use.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// `PutMetricAlarm`, "creates or updates an alarm".
    MetricAlarm,
    /// `PutCompositeAlarm`, "creates or updates a composite alarm" — the other kind of alarm
    /// in the same namespace, since an alarm's name "must be unique within the Region".
    CompositeAlarm,
    /// `PutDashboard`, "creates a dashboard if it does not already exist, or updates an
    /// existing dashboard".
    Dashboard,
    /// `PutMetricStream`, "creates or updates a metric stream".
    MetricStream,
    /// `PutMetricFilter`, "creates or updates a metric filter" — the other half of the
    /// recorded estate's monitoring, in the service that owns the log group it sits in.
    MetricFilter,
}

/// Who holds the name the colliding stack asks for.
#[derive(Debug, Clone, Copy)]
enum Holder {
    /// Another live stack of the same account and Region.
    Stack,
    /// A client that took the name outside CloudFormation.
    Client,
}

/// The metric alarm the composite rows' `AlarmRule` refers to: a composite alarm's rule names
/// the alarms it rolls up, so one has to exist for either rule to be accepted.
const RULE_CHILD: &str = "collision-probe-child";

/// The log group the metric-filter rows put their filter on — a group a CLIENT created, so the
/// collision the row is about is the filter's own name and not the group's.
const FILTER_GROUP: &str = "/collision/probe";

impl Kind {
    /// The type as a template declares it.
    fn resource_type(self) -> &'static str {
        match self {
            Self::MetricAlarm => "AWS::CloudWatch::Alarm",
            Self::CompositeAlarm => "AWS::CloudWatch::CompositeAlarm",
            Self::Dashboard => "AWS::CloudWatch::Dashboard",
            Self::MetricStream => "AWS::CloudWatch::MetricStream",
            Self::MetricFilter => "AWS::Logs::MetricFilter",
        }
    }

    /// The `Properties` a declaration — or the request a client's own put sends — carries for
    /// the resource called `name`, configured with `marker` as the one value that tells the two
    /// deployments apart.
    fn properties(self, name: &str, marker: &str) -> Value {
        match self {
            Self::MetricAlarm => json!({
                "AlarmName": name,
                "Namespace": "Collision/Probe",
                "MetricName": "Attempts",
                "Statistic": "Sum",
                "Period": 60,
                "EvaluationPeriods": 1,
                // A number, since this document is also the request a CLIENT's own put sends,
                // where the member is modelled a double; a template may spell it either way.
                "Threshold": marker.parse::<f64>().unwrap_or_default(),
                "ComparisonOperator": "GreaterThanThreshold",
            }),
            Self::CompositeAlarm => json!({
                "AlarmName": name,
                "AlarmRule": format!("{marker}(\"{RULE_CHILD}\")"),
            }),
            Self::Dashboard => json!({
                "DashboardName": name,
                "DashboardBody": json!({
                    "widgets": [{
                        "type": "text",
                        "x": 0, "y": 0, "width": 6, "height": 3,
                        "properties": {"markdown": marker},
                    }],
                })
                .to_string(),
            }),
            Self::MetricStream => json!({
                "Name": name,
                "FirehoseArn": format!(
                    "arn:aws:firehose:{REGION}:{ACCOUNT}:deliverystream/collision-probe"
                ),
                "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/collision-probe"),
                "OutputFormat": marker,
            }),
            // The template's property vocabulary; the member names a client's own put takes
            // are the same up to case ([`Self::put_directly`]).
            Self::MetricFilter => json!({
                "LogGroupName": FILTER_GROUP,
                "FilterName": name,
                "FilterPattern": marker,
                "MetricTransformations": [{
                    "MetricName": "Matches",
                    "MetricNamespace": "Collision/Probe",
                    "MetricValue": "1",
                }],
            }),
        }
    }

    /// A template declaring exactly that one resource.
    fn template(self, name: &str, marker: &str) -> String {
        json!({
            "Resources": {
                "Held": {
                    "Type": self.resource_type(),
                    "Properties": self.properties(name, marker),
                },
            },
        })
        .to_string()
    }

    /// The resource called `name` taken by a CLIENT's own call, with `marker` as its
    /// configuration: the status that call answered and its body.
    async fn put_directly(
        self,
        router: &MultiServiceRouter,
        name: &str,
        marker: &str,
    ) -> (u16, Value) {
        match self {
            Self::MetricAlarm => {
                cw(router, "PutMetricAlarm", &self.properties(name, marker)).await
            }
            Self::CompositeAlarm => {
                cw(router, "PutCompositeAlarm", &self.properties(name, marker)).await
            }
            Self::Dashboard => cw(router, "PutDashboard", &self.properties(name, marker)).await,
            Self::MetricStream => {
                cw(router, "PutMetricStream", &self.properties(name, marker)).await
            }
            // CloudWatch Logs spells its members in camelCase, so the request is written out
            // rather than taken from the template's vocabulary.
            Self::MetricFilter => {
                logs(
                    router,
                    "PutMetricFilter",
                    &json!({
                        "logGroupName": FILTER_GROUP,
                        "filterName": name,
                        "filterPattern": marker,
                        "metricTransformations": [{
                            "metricName": "Matches",
                            "metricNamespace": "Collision/Probe",
                            "metricValue": "1",
                        }],
                    }),
                )
                .await
            }
        }
    }

    /// The value CloudWatch reports for the resource called `name` right now — the member the
    /// row's markers differ in — or `None` when it holds no such resource at all.
    async fn held_marker(self, router: &MultiServiceRouter, name: &str) -> Option<String> {
        match self {
            Self::MetricAlarm | Self::CompositeAlarm => {
                let (list, member, alarm_type) = match self {
                    Self::MetricAlarm => ("MetricAlarms", "Threshold", "MetricAlarm"),
                    _ => ("CompositeAlarms", "AlarmRule", "CompositeAlarm"),
                };
                // The kind is asked for by name: "if you omit this parameter, only metric
                // alarms are returned, even if composite alarms or log alarms exist in the
                // account" (`DescribeAlarmsInput$AlarmTypes`).
                let (_, answered) = cw(
                    router,
                    "DescribeAlarms",
                    &json!({"AlarmNames": [name], "AlarmTypes": [alarm_type]}),
                )
                .await;
                answered[list]
                    .as_array()
                    .and_then(|found| found.first())
                    .map(|held| held[member].to_string())
            }
            Self::Dashboard => {
                let (status, answered) =
                    cw(router, "GetDashboard", &json!({"DashboardName": name})).await;
                (status == 200).then(|| answered["DashboardBody"].to_string())
            }
            Self::MetricStream => {
                let (status, answered) =
                    cw(router, "GetMetricStream", &json!({"Name": name})).await;
                (status == 200).then(|| answered["OutputFormat"].to_string())
            }
            Self::MetricFilter => {
                let (_, answered) = logs(
                    router,
                    "DescribeMetricFilters",
                    &json!({"logGroupName": FILTER_GROUP, "filterNamePrefix": name}),
                )
                .await;
                answered["metricFilters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|filter| filter["filterName"] == json!(name))
                    .map(|filter| filter["filterPattern"].to_string())
            }
        }
    }

    /// `(what the owner configures the resource with, what the colliding stack asks for)` — two
    /// values of the member [`Self::held_marker`] reads, so what the owner has can be told from
    /// what the collision would have put there.
    fn markers(self) -> (&'static str, &'static str) {
        match self {
            Self::MetricAlarm => ("7", "9"),
            Self::CompositeAlarm => ("ALARM", "OK"),
            Self::Dashboard => ("the owner's widget", "the collider's widget"),
            Self::MetricStream => ("opentelemetry1.0", "json"),
            Self::MetricFilter => ("ownersterm", "collidersterm"),
        }
    }
}

/// One row: the type the collision is about, and who holds the name.
struct Row {
    case: &'static str,
    kind: Kind,
    holder: Holder,
    /// The name both the holder and the colliding stack ask for.
    name: &'static str,
    /// The stack the colliding deployment is made as, and (for a row whose holder is a stack)
    /// the one that holds the name.
    colliding_stack: &'static str,
    holding_stack: &'static str,
}

/// The table: every type of this service whose create is an upsert, against both kinds of
/// holder a taken name can have.
const ROWS: &[Row] = &[
    Row {
        case: "a metric alarm another stack of the Region manages",
        kind: Kind::MetricAlarm,
        holder: Holder::Stack,
        name: "held-metric-alarm-of-a-stack",
        colliding_stack: "collider-metric-alarm-stack",
        holding_stack: "holder-metric-alarm-stack",
    },
    Row {
        case: "a metric alarm a client took outside CloudFormation",
        kind: Kind::MetricAlarm,
        holder: Holder::Client,
        name: "held-metric-alarm-of-a-client",
        colliding_stack: "collider-metric-alarm-client",
        holding_stack: "",
    },
    Row {
        case: "a composite alarm another stack of the Region manages",
        kind: Kind::CompositeAlarm,
        holder: Holder::Stack,
        name: "held-composite-alarm-of-a-stack",
        colliding_stack: "collider-composite-alarm-stack",
        holding_stack: "holder-composite-alarm-stack",
    },
    Row {
        case: "a composite alarm a client took outside CloudFormation",
        kind: Kind::CompositeAlarm,
        holder: Holder::Client,
        name: "held-composite-alarm-of-a-client",
        colliding_stack: "collider-composite-alarm-client",
        holding_stack: "",
    },
    Row {
        case: "a dashboard another stack of the Region manages",
        kind: Kind::Dashboard,
        holder: Holder::Stack,
        name: "held-dashboard-of-a-stack",
        colliding_stack: "collider-dashboard-stack",
        holding_stack: "holder-dashboard-stack",
    },
    Row {
        case: "a dashboard a client took outside CloudFormation",
        kind: Kind::Dashboard,
        holder: Holder::Client,
        name: "held-dashboard-of-a-client",
        colliding_stack: "collider-dashboard-client",
        holding_stack: "",
    },
    Row {
        case: "a metric stream another stack of the Region manages",
        kind: Kind::MetricStream,
        holder: Holder::Stack,
        name: "held-metric-stream-of-a-stack",
        colliding_stack: "collider-metric-stream-stack",
        holding_stack: "holder-metric-stream-stack",
    },
    Row {
        case: "a metric stream a client took outside CloudFormation",
        kind: Kind::MetricStream,
        holder: Holder::Client,
        name: "held-metric-stream-of-a-client",
        colliding_stack: "collider-metric-stream-client",
        holding_stack: "",
    },
    Row {
        case: "a metric filter another stack of the Region manages",
        kind: Kind::MetricFilter,
        holder: Holder::Stack,
        name: "held-metric-filter-of-a-stack",
        colliding_stack: "collider-metric-filter-stack",
        holding_stack: "holder-metric-filter-stack",
    },
    Row {
        case: "a metric filter a client took outside CloudFormation",
        kind: Kind::MetricFilter,
        holder: Holder::Client,
        name: "held-metric-filter-of-a-client",
        colliding_stack: "collider-metric-filter-client",
        holding_stack: "",
    },
];

/// RULE: a create under a name that is already taken is refused — the stack rolls back, the
/// refusal says the identifier already exists, and the resource holding the name is left
/// exactly as its owner had it.
#[tokio::test]
async fn a_create_under_a_taken_name_leaves_the_resource_its_owner_had() {
    let router = build_router();
    // The alarm a composite rule refers to, taken by a client's own call: a rule naming no
    // alarm is refused for the rule rather than for the name.
    let (status, answered) = cw(
        &router,
        "PutMetricAlarm",
        &Kind::MetricAlarm.properties(RULE_CHILD, "1"),
    )
    .await;
    assert_eq!(
        status, 200,
        "the alarm a composite rule refers to must be put, got {status} with {answered}"
    );
    // ...and the log group the metric-filter rows put their filter on, taken by a client's own
    // call so the collision each of those rows is about is the FILTER's own name.
    let (status, answered) = logs(
        &router,
        "CreateLogGroup",
        &json!({"logGroupName": FILTER_GROUP}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the group the filters sit in must be created, got {status} with {answered}"
    );

    for row in ROWS {
        let case = row.case;
        let (owner, collider) = row.kind.markers();
        // The holder takes the name.
        let holding_id = match row.holder {
            Holder::Stack => {
                let (status, id, _) = deploy(
                    &router,
                    case,
                    row.holding_stack,
                    &row.kind.template(row.name, owner),
                )
                .await;
                assert_eq!(
                    status, CREATE_COMPLETE,
                    "case {case:?}: the stack that holds the name must deploy, got {status:?} \
                     with {:?}",
                    reported_reasons(&router, row.holding_stack).await
                );
                Some(id)
            }
            Holder::Client => {
                let (status, answered) = row.kind.put_directly(&router, row.name, owner).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the client's own put must be accepted, got {status} with \
                     {answered}"
                );
                None
            }
        };
        let held = row.kind.held_marker(&router, row.name).await;
        assert!(
            held.as_deref().is_some_and(|held| held.contains(owner)),
            "case {case:?}: the holder's resource must carry {owner:?}, got {held:?}"
        );

        // ...and the colliding deployment asks for the same name with another configuration.
        let (status, _, _) = deploy(
            &router,
            case,
            row.colliding_stack,
            &row.kind.template(row.name, collider),
        )
        .await;
        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?}: a create under a taken name must be refused and the stack must roll \
             back, got {status:?}"
        );
        let said = reported_reasons(&router, row.colliding_stack).await;
        assert!(
            said.contains("already exists") && said.contains(row.name),
            "case {case:?}: the refusal must say the identifier already exists, got {said:?}"
        );
        if let Some(holding_id) = &holding_id {
            assert!(
                said.contains(&format!("already exists in stack {holding_id}")),
                "case {case:?}: a name another stack manages must be reported with that stack, \
                 got {said:?}"
            );
        }

        // ...and the resource is the one its owner had, neither reconfigured nor deleted.
        let after = row.kind.held_marker(&router, row.name).await;
        assert!(
            after.as_deref().is_some_and(|after| after.contains(owner)),
            "case {case:?}: the owner's resource must be untouched and still carry {owner:?}, \
             got {after:?}"
        );
        assert!(
            after.as_deref().is_some_and(|after| !after.contains(collider)),
            "case {case:?}: nothing of the refused declaration may have been applied, got \
             {after:?}"
        );
    }
}
