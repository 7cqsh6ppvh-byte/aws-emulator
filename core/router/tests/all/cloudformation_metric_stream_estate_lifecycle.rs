// SPDX-License-Identifier: CC0-1.0

//! A metric-stream estate a client deploys with ONE `CreateStack` call settles, reads back as the
//! template declared it, and is destroyed again — every phase answering from state.
//!
//! The rule under test: **a stack whose template declares a metric-stream estate reaches a
//! terminal status from the clock alone, every resource it declares created through the service
//! that owns it, and each one is then readable from that service and removed from it when the
//! stack is deleted.** A metric stream's own half of that contract is `PutMetricStream`'s: "When
//! you use `PutMetricStream` to create a new metric stream, the stream is created in the `running`
//! state", a stream declaring one filter half reports that half and NOT the other
//! (`PutMetricStreamInput$IncludeFilters` / `$ExcludeFilters`, which are mutually exclusive), and
//! `GetMetricStream` answers `ResourceNotFoundException` — "The named resource does not exist" —
//! for a stream the destroy took away, while CloudFormation answers `ValidationError` for a stack
//! name nothing resolves to.
//!
//! Only a cross-service suite can ask this: the estate spans five services over ONE engine exactly
//! as `core/router/src/lib.rs` mounts them — CloudFormation to deploy and destroy, Amazon S3 for
//! the destination bucket and the policy it carries, IAM for the roles the delivery and each
//! export are made under, Firehose for the delivery stream, and CloudWatch for the streams, their
//! reads and their stop.
//!
//! The sibling suites drive the same rule over a CREATE change set
//! (`crate::cloudformation_monitoring_metric_streams_lifecycle`) and over the records a running
//! estate delivers (`crate::cloudformation_metric_stream_estate_is_drainable`). The rows here
//! differ from those, and from each other, along what the rule generalises over: the ONE
//! `CreateStack` call a client deploys with and the template parameters it passes the estate's
//! names as, an `AWS::S3::BucketPolicy` on the destination beside the bucket itself, IAM roles the
//! template does NOT name (so the deployment is acknowledged with `CAPABILITY_IAM` rather than
//! `CAPABILITY_NAMED_IAM`) against one it does, both spellings of the delivery stream's Amazon S3
//! destination (the deprecated `S3DestinationConfiguration` and
//! `ExtendedS3DestinationConfiguration`), a buffering interval of a whole minute against the
//! shortest the hint admits, and streams carrying a `StatisticsConfigurations` entry and an
//! explicit `IncludeLinkedAccountsMetrics`.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, outputs_of};
// The five-service router this estate spans, the one request sender and the CloudFormation wire
// are the sibling suite's (`crate::cloudformation_metric_stream_exports_to_s3`): one definition of
// each, so the suites driving this pipeline cannot drift apart. The teardown's own emptying of a
// destination is the lifecycle suite's, for the same reason.
use crate::cloudformation_metric_stream_exports_to_s3::{
    cloudformation, emulator, send, CLOUDWATCH_SIGNING_NAME, CLOUDWATCH_TARGET_PREFIX,
};
use crate::cloudformation_monitoring_metric_streams_lifecycle::quiesce;

/// Assembling the whole router costs more stack than a test thread's default, so it is assembled
/// on a thread sized like the binary's own boot thread.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How long a phase's condition is waited for before the row fails, and how often it is re-read.
/// Generous against every span these services choose: what a phase waits for is the CONDITION,
/// re-read in a loop, so a loaded host cannot fail a row the clock would have served.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The metric names one estate's exclude half narrows its namespace to, in an order no sort
/// reproduces — they are metric names of `AWS/EC2`.
const EXCLUDED_METRIC_NAMES: [&str; 5] = [
    "CPUUtilization",
    "NetworkIn",
    "NetworkOut",
    "DiskReadBytes",
    "DiskWriteBytes",
];

/// The parameters every row's template takes the estate's names as, in the order the request
/// states them.
const PARAMETERS: [&str; 4] = [
    "BucketName",
    "DeliveryStreamName",
    "IncludeStreamName",
    "ExcludeStreamName",
];

/// One metric stream a row's template declares.
struct StreamDeclaration {
    /// The logical id it is declared under, which is also the stack output publishing its name.
    logical_id: &'static str,
    /// The template parameter its `Name` is taken from.
    name_parameter: &'static str,
    /// The service principal the role it exports under trusts: CloudWatch's metric-stream
    /// principal, and the service principal itself, are both roles an estate is deployed with.
    principal: &'static str,
    /// The filter half it declares — `(member, value)` — or `None` for a stream declaring neither,
    /// which streams every namespace of the account.
    filters: Option<fn() -> (&'static str, Value)>,
    /// The additional statistic a `StatisticsConfigurations` entry asks for, where the stream
    /// declares one.
    additional_statistic: Option<&'static str>,
    /// `IncludeLinkedAccountsMetrics` as the template declares it, where it declares it.
    linked_accounts: Option<bool>,
}

impl StreamDeclaration {
    /// The filter member this declaration does NOT carry, which the read must not report.
    fn absent_member(&self) -> Option<&'static str> {
        match self.filters.map(|filters| filters().0) {
            Some("IncludeFilters") => Some("ExcludeFilters"),
            Some("ExcludeFilters") => Some("IncludeFilters"),
            _ => None,
        }
    }
}

/// One row: the estate one `CreateStack` deploys and the names it is deployed under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    bucket: &'static str,
    firehose: &'static str,
    /// The member the delivery stream declares its Amazon S3 destination under.
    destination_member: &'static str,
    /// `CompressionFormat` the destination declares.
    compression: &'static str,
    /// `BufferingHints$IntervalInSeconds` the destination declares.
    buffering_interval: u32,
    /// Whether the template NAMES the IAM roles, which decides the capability the deployment is
    /// acknowledged with.
    named_roles: bool,
    /// Whether the template declares an `AWS::S3::BucketPolicy` over the destination.
    bucket_policy: bool,
    streams: &'static [StreamDeclaration],
}

const ROWS: &[Row] = &[
    Row {
        case: "an include half and an exclude half narrowed to five metric names, over a \
               compressed destination buffering for a minute, with a bucket policy and roles \
               CloudFormation names",
        stack_name: "mstrx-estate-unnamed",
        bucket: "mstrx-estate-unnamed-metrics",
        firehose: "mstrx-estate-unnamed-firehose",
        destination_member: "S3DestinationConfiguration",
        compression: "GZIP",
        // The interval a client writing a metric-stream estate declares: the records are held for
        // it to the second ("buffer incoming data for the specified period of time, in seconds,
        // before delivering it to the destination" — `BufferingHints$IntervalInSeconds`), so no
        // phase of this row waits for a delivery.
        buffering_interval: 60,
        named_roles: false,
        bucket_policy: true,
        streams: &[
            StreamDeclaration {
                logical_id: "IncludeStream",
                name_parameter: "IncludeStreamName",
                principal: "streams.metrics.cloudwatch.amazonaws.com",
                filters: Some(|| {
                    (
                        "IncludeFilters",
                        json!([{"Namespace": "AWS/EC2"}, {"Namespace": "AWS/Lambda"}]),
                    )
                }),
                additional_statistic: Some("p95"),
                linked_accounts: None,
            },
            StreamDeclaration {
                logical_id: "ExcludeStream",
                name_parameter: "ExcludeStreamName",
                principal: "cloudwatch.amazonaws.com",
                filters: Some(|| {
                    (
                        "ExcludeFilters",
                        json!([{"Namespace": "AWS/EC2", "MetricNames": EXCLUDED_METRIC_NAMES}]),
                    )
                }),
                additional_statistic: Some("p99"),
                linked_accounts: Some(false),
            },
        ],
    },
    Row {
        case: "an unfiltered stream beside one excluding a whole namespace, over an uncompressed \
               extended destination buffering for the shortest interval, roles the template names \
               and no bucket policy",
        stack_name: "mstrx-estate-named",
        bucket: "mstrx-estate-named-metrics",
        firehose: "mstrx-estate-named-firehose",
        destination_member: "ExtendedS3DestinationConfiguration",
        compression: "UNCOMPRESSED",
        buffering_interval: 0,
        named_roles: true,
        bucket_policy: false,
        streams: &[
            StreamDeclaration {
                logical_id: "IncludeStream",
                name_parameter: "IncludeStreamName",
                principal: "streams.metrics.cloudwatch.amazonaws.com",
                filters: None,
                additional_statistic: None,
                linked_accounts: Some(true),
            },
            StreamDeclaration {
                logical_id: "ExcludeStream",
                name_parameter: "ExcludeStreamName",
                principal: "cloudwatch.amazonaws.com",
                filters: Some(|| {
                    (
                        "ExcludeFilters",
                        json!([{"Namespace": "Custom/Mstrx/Noise"}]),
                    )
                }),
                additional_statistic: None,
                linked_accounts: None,
            },
        ],
    },
];

/// The name each of a row's parameters is passed as: the estate's own names, so one row's
/// resources are not another's.
fn parameter_values(row: &Row) -> Vec<(&'static str, String)> {
    PARAMETERS
        .iter()
        .map(|parameter| {
            let value = match *parameter {
                "BucketName" => row.bucket.to_string(),
                "DeliveryStreamName" => row.firehose.to_string(),
                name => format!("{}-{}", row.stack_name, name.to_lowercase()),
            };
            (*parameter, value)
        })
        .collect()
}

/// The value a row passed for `parameter`.
fn parameter_value(row: &Row, parameter: &str) -> String {
    parameter_values(row)
        .into_iter()
        .find(|(name, _)| *name == parameter)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("case {:?}: no {parameter} parameter", row.case))
}

/// The role one stream exports under, or the delivery role: the trust policy a template declares
/// as a document rather than as text.
fn role(row: &Row, logical_id: &str, principal: &str, actions: Value) -> Value {
    let mut properties = json!({
        "AssumeRolePolicyDocument": {
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": principal},
                "Action": "sts:AssumeRole",
            }],
        },
        "Policies": [{
            "PolicyName": "estate",
            "PolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{"Effect": "Allow", "Action": actions, "Resource": "*"}],
            },
        }],
    });
    if row.named_roles {
        properties["RoleName"] = json!(format!("{}-{}", row.stack_name, logical_id.to_lowercase()));
    }
    json!({"Type": "AWS::IAM::Role", "Properties": properties})
}

/// The template one row deploys: the destination bucket (and its policy, where the row declares
/// one), the delivery role, a role per stream, the delivery stream writing into the bucket, and
/// the row's metric streams over that one delivery stream.
fn template(row: &Row) -> String {
    let mut parameters = serde_json::Map::new();
    for parameter in PARAMETERS {
        parameters.insert(parameter.to_string(), json!({"Type": "String"}));
    }

    let destination = json!({
        "BucketARN": {"Fn::GetAtt": ["MetricsBucket", "Arn"]},
        "RoleARN": {"Fn::GetAtt": ["DeliveryRole", "Arn"]},
        "CompressionFormat": row.compression,
        "BufferingHints": {"IntervalInSeconds": row.buffering_interval, "SizeInMBs": 1},
        "Prefix": "metrics/",
    });
    let mut resources = json!({
        "MetricsBucket": {
            "Type": "AWS::S3::Bucket",
            "Properties": {"BucketName": {"Ref": "BucketName"}},
        },
        "DeliveryRole": role(
            row,
            "DeliveryRole",
            "firehose.amazonaws.com",
            json!(["s3:AbortMultipartUpload", "s3:PutObject"]),
        ),
        "DeliveryStream": {
            "Type": "AWS::KinesisFirehose::DeliveryStream",
            "Properties": {
                "DeliveryStreamName": {"Ref": "DeliveryStreamName"},
                "DeliveryStreamType": "DirectPut",
                row.destination_member: destination,
            },
        },
    });
    if row.bucket_policy {
        resources["MetricsBucketPolicy"] = json!({
            "Type": "AWS::S3::BucketPolicy",
            "Properties": {
                "Bucket": {"Ref": "MetricsBucket"},
                "PolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {"Service": "firehose.amazonaws.com"},
                        "Action": ["s3:AbortMultipartUpload", "s3:PutObject"],
                        "Resource": [
                            {"Fn::GetAtt": ["MetricsBucket", "Arn"]},
                            {"Fn::Join": ["", [{"Fn::GetAtt": ["MetricsBucket", "Arn"]}, "/*"]]},
                        ],
                    }],
                },
            },
        });
    }
    let mut outputs = json!({
        "BucketName": {"Value": {"Ref": "MetricsBucket"}},
        "DeliveryStreamArn": {"Value": {"Fn::GetAtt": ["DeliveryStream", "Arn"]}},
    });
    for stream in row.streams {
        let role_id = format!("{}Role", stream.logical_id);
        resources[&role_id] = role(
            row,
            &role_id,
            stream.principal,
            json!(["firehose:PutRecord", "firehose:PutRecordBatch"]),
        );
        let mut properties = json!({
            "Name": {"Ref": stream.name_parameter},
            "FirehoseArn": {"Fn::GetAtt": ["DeliveryStream", "Arn"]},
            "RoleArn": {"Fn::GetAtt": [role_id, "Arn"]},
            "OutputFormat": "json",
        });
        if let Some(filters) = stream.filters {
            let (member, declared) = filters();
            properties[member] = declared;
        }
        if let Some(statistic) = stream.additional_statistic {
            properties["StatisticsConfigurations"] = json!([{
                "AdditionalStatistics": [statistic],
                "IncludeMetrics": [{"Namespace": "AWS/EC2", "MetricName": "CPUUtilization"}],
            }]);
        }
        if let Some(linked) = stream.linked_accounts {
            properties["IncludeLinkedAccountsMetrics"] = json!(linked);
        }
        resources[stream.logical_id] = json!({
            "Type": "AWS::CloudWatch::MetricStream",
            "Properties": properties,
        });
        // "Ref returns the name of the metric stream", which is the handle every CloudWatch call
        // about it takes.
        outputs[stream.logical_id] = json!({"Value": {"Ref": stream.logical_id}});
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a metric-stream estate over one Firehose destination",
        "Parameters": Value::Object(parameters),
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// One CloudWatch operation over its awsJson1_0 wire, as its status and its parsed body.
async fn cloudwatch(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let (status, answered) = send(
        router,
        CLOUDWATCH_SIGNING_NAME,
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.0"),
            (
                "x-amz-target",
                &format!("{CLOUDWATCH_TARGET_PREFIX}.{operation}"),
            ),
        ],
        serde_json::to_vec(request).expect("the request serializes"),
    )
    .await;
    let parsed = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// The wire error code of a CloudWatch refusal: awsJson1_0 carries it as the body's `__type`.
fn cloudwatch_error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// Deploy the row's estate with the ONE `CreateStack` call a client deploys with, and answer the
/// `DescribeStacks` body of its first settled observation.
async fn deploy(router: &MultiServiceRouter, row: &Row) -> String {
    let body = template(row);
    let mut members: Vec<(String, String)> = vec![
        ("StackName".to_string(), row.stack_name.to_string()),
        ("TemplateBody".to_string(), body),
        (
            "Capabilities.member.1".to_string(),
            // The capability the deployment is acknowledged with is the one the template's IAM
            // resources ask for: a named role needs `CAPABILITY_NAMED_IAM`, one CloudFormation
            // names needs `CAPABILITY_IAM`.
            if row.named_roles {
                "CAPABILITY_NAMED_IAM".to_string()
            } else {
                "CAPABILITY_IAM".to_string()
            },
        ),
    ];
    for (index, (parameter, value)) in parameter_values(row).into_iter().enumerate() {
        let position = index + 1;
        members.push((
            format!("Parameters.member.{position}.ParameterKey"),
            parameter.to_string(),
        ));
        members.push((
            format!("Parameters.member.{position}.ParameterValue"),
            value,
        ));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (status, created) = cloudformation(router, "CreateStack", &borrowed).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from CreateStack, got {status} with {created}",
        row.case
    );

    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", row.stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}",
            row.case
        );
        let reported = element(&described, "StackStatus");
        if reported.ends_with("_COMPLETE") || reported.ends_with("_FAILED") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the deployment never settled, last status {reported:?}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every stream `ListMetricStreams` reports, walked a page at a time with `page_size` as the
/// `MaxResults` each request asks for.
async fn walk_metric_streams(
    router: &MultiServiceRouter,
    row: &Row,
    page_size: Option<u32>,
) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = BTreeSet::new();
    let mut token: Option<String> = None;
    let pages = row.streams.len() + 8;
    for _ in 0..pages {
        let mut request = Value::Object(serde_json::Map::new());
        if let Some(size) = page_size {
            request["MaxResults"] = json!(size);
        }
        if let Some(next) = &token {
            request["NextToken"] = json!(next);
        }
        let (status, listed) = cloudwatch(router, "ListMetricStreams", &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from ListMetricStreams, got {status} with {listed}",
            row.case
        );
        for entry in listed
            .get("Entries")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = entry.get("Name").and_then(Value::as_str).unwrap_or_default();
            assert!(
                found.insert(name.to_string()),
                "case {:?}: expected each page to report a stream once, got {name:?} twice",
                row.case
            );
        }
        match listed.get("NextToken").and_then(Value::as_str) {
            Some(next) if !next.is_empty() => token = Some(next.to_string()),
            _ => return found,
        }
    }
    panic!(
        "case {:?}: the listing kept handing back a token after {pages} pages; it reported \
         {found:?}",
        row.case
    );
}

/// The whole lifecycle of one row, every phase waiting for its own condition.
async fn lifecycle(row: &Row) {
    let router = emulator();
    let described = deploy(&router, row).await;
    assert_eq!(
        element(&described, "StackStatus"),
        "CREATE_COMPLETE",
        "case {:?}: expected the estate to deploy, got {described}",
        row.case
    );
    let outputs = outputs_of(&described);
    let firehose_arn = outputs
        .get("DeliveryStreamArn")
        .cloned()
        .unwrap_or_else(|| panic!("case {:?}: no DeliveryStreamArn output in {described}", row.case));
    let bucket = outputs
        .get("BucketName")
        .cloned()
        .unwrap_or_else(|| panic!("case {:?}: no BucketName output in {described}", row.case));
    assert_eq!(
        bucket, row.bucket,
        "case {:?}: expected the stack to report its destination bucket, got {outputs:?}",
        row.case
    );

    // Each stream is published under the name its parameter passed, and reads back as the
    // template declared it, over the delivery stream the same stack created, running.
    let mut names: Vec<String> = Vec::new();
    for stream in row.streams {
        let published = outputs.get(stream.logical_id).cloned().unwrap_or_else(|| {
            panic!(
                "case {:?}: no {} output in {described}",
                row.case, stream.logical_id
            )
        });
        assert_eq!(
            published,
            parameter_value(row, stream.name_parameter),
            "case {:?}: expected {} to be published under the name its parameter passed, got \
             {published:?}",
            row.case,
            stream.logical_id
        );
        names.push(published);
    }
    for (stream, name) in row.streams.iter().zip(&names) {
        let (status, reported) = cloudwatch(&router, "GetMetricStream", &json!({"Name": name})).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from GetMetricStream for {name:?}, got {status} with \
             {reported}",
            row.case
        );
        if let Some(filters) = stream.filters {
            let (member, declared) = filters();
            assert_eq!(
                reported.get(member),
                Some(&declared),
                "case {:?}: expected {name:?} to report {member} as the template declared it, got \
                 {reported}",
                row.case
            );
        }
        if let Some(absent) = stream.absent_member() {
            assert_eq!(
                reported.get(absent),
                None,
                "case {:?}: expected {name:?} to carry no {absent} member at all, got {reported}",
                row.case
            );
        }
        if let Some(statistic) = stream.additional_statistic {
            assert_eq!(
                reported.get("StatisticsConfigurations"),
                Some(&json!([{
                    "AdditionalStatistics": [statistic],
                    "IncludeMetrics": [{"Namespace": "AWS/EC2", "MetricName": "CPUUtilization"}],
                }])),
                "case {:?}: expected {name:?} to report the statistics the template declared, got \
                 {reported}",
                row.case
            );
        }
        // `IncludeLinkedAccountsMetrics` is "false if you omit this parameter"
        // (`PutMetricStreamInput$IncludeLinkedAccountsMetrics`), so a stream declaring none reads
        // back as one that is not including them.
        assert_eq!(
            reported.get("IncludeLinkedAccountsMetrics"),
            Some(&json!(stream.linked_accounts.unwrap_or(false))),
            "case {:?}: expected {name:?} to report the linked-account choice its declaration \
             leaves it with, got {reported}",
            row.case
        );
        assert_eq!(
            (
                reported.get("State").and_then(Value::as_str),
                reported.get("FirehoseArn").and_then(Value::as_str),
            ),
            (Some("running"), Some(firehose_arn.as_str())),
            "case {:?}: expected {name:?} to be running over the stack's delivery stream, got \
             {reported}",
            row.case
        );
    }

    // The listing a client walks to FIND a stream, both a page at a time and with no page size of
    // its own: either walk terminates and reports the estate.
    let declared: BTreeSet<String> = names.iter().cloned().collect();
    for page_size in [Some(1), None] {
        let walked = walk_metric_streams(&router, row, page_size).await;
        assert_eq!(
            walked, declared,
            "case {:?}: expected the walk with MaxResults {page_size:?} to report every stream of \
             the estate once, got {walked:?}",
            row.case
        );
    }

    // Stopping every stream is what quiesces the delivery into the destination.
    let (status, stopped) =
        cloudwatch(&router, "StopMetricStreams", &json!({"Names": names})).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from StopMetricStreams, got {status} with {stopped}",
        row.case
    );
    for name in &names {
        let (status, reported) = cloudwatch(&router, "GetMetricStream", &json!({"Name": name})).await;
        assert_eq!(
            (status, reported.get("State").and_then(Value::as_str)),
            (200, Some("stopped")),
            "case {:?}: expected {name:?} to be stopped, got {status} with {reported}",
            row.case
        );
    }

    // The teardown a client performs before the destroy: the destination is emptied, and stays
    // empty once every stream feeding it is stopped, so the bucket its stack declared is one the
    // destroy can remove.
    quiesce(&router, row.case, &bucket).await;

    let (status, deleted) =
        cloudformation(&router, "DeleteStack", &[("StackName", row.stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from DeleteStack, got {status} with {deleted}",
        row.case
    );
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(&router, "DescribeStacks", &[("StackName", row.stack_name)]).await;
        if status != 200 {
            break;
        }
        let reported = element(&body, "StackStatus");
        assert!(
            !reported.ends_with("DELETE_FAILED"),
            "case {:?}: expected the emptied estate to be deletable, got {body}",
            row.case
        );
        assert!(
            Instant::now() < deadline,
            "case {:?}: the destroy never finished, last status {reported:?}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // What a client reads after the destroy: each stream is gone, answering the modelled
    // not-found, and the stack is no longer resolvable by name.
    for name in &names {
        let (status, gone) = cloudwatch(&router, "GetMetricStream", &json!({"Name": name})).await;
        assert_eq!(
            (status, cloudwatch_error_code(&gone).as_str()),
            (404, "ResourceNotFoundException"),
            "case {:?}: expected {name:?} to be gone with its stack, got {status} with {gone}",
            row.case
        );
    }
    let (status, refused) = cloudformation(
        &router,
        "DescribeStackResources",
        &[("StackName", row.stack_name)],
    )
    .await;
    assert_eq!(
        (
            status,
            element(&refused, "Code"),
            element(&refused, "Message")
        ),
        (
            400,
            "ValidationError".to_string(),
            format!("Stack with id {} does not exist", row.stack_name)
        ),
        "case {:?}: expected the destroyed stack to be unresolvable by name, got {status} with \
         {refused}",
        row.case
    );
}

#[test]
fn a_metric_stream_estate_deployed_in_one_call_settles_reads_back_and_is_destroyed() {
    std::thread::Builder::new()
        .name("mstrx-estate-lifecycle".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("a runtime for the lifecycle");
            runtime.block_on(async {
                for row in ROWS {
                    lifecycle(row).await;
                }
            });
        })
        .expect("spawn the assembling thread")
        .join()
        .expect("every row's lifecycle answers");
}
