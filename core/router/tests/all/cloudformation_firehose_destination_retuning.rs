// SPDX-License-Identifier: CC0-1.0

//! An `UpdateStack` that RETUNES a deployed Firehose stream's Amazon S3 destination — its
//! compression, its buffering hints, its error-output prefix — and the one change to that
//! type that is not a retuning at all: the stream's own name.
//!
//! The rule under test: **a member of a Firehose stream's destination configuration is a
//! value the owning service rewrites on the stream that already exists — "Updates the
//! specified destination of the specified Firehose stream … The target Firehose stream
//! remains active while the configurations are updated", and "after the update is applied
//! successfully, the version ID is updated" (`UpdateDestination`) — so a CloudFormation
//! declaration stating ANY of those members differently is applied IN PLACE: the resource's
//! physical id (the stream's name) and its ARN do not move, its event goes
//! UPDATE_IN_PROGRESS -> UPDATE_COMPLETE with no failure of its own, the stack reaches
//! UPDATE_COMPLETE, and Firehose reports the declared configuration under a higher
//! `VersionId`. Only a declaration that states the stream's NAME differently — what that
//! stream IS, and no member of any destination — is deployed as a replacement, after which
//! the name the stack held is no longer a stream Firehose has.**
//!
//! Only a cross-service suite can ask this: the flow spans CloudFormation (which deploys the
//! change), IAM (which holds the role the destination is written under), Amazon S3 (which
//! holds the bucket it is written to) and Firehose (which applies the change and reports the
//! configuration in force), mounted on ONE engine exactly as `core/router/src/lib.rs` mounts
//! them. The sibling suite `cloudformation_firehose_destination_prefix_update` pins what a
//! moved key `Prefix` does to the objects that follow; this one pins the REST of the
//! destination document — the members no delivery has to be awaited to observe — and the
//! replacement that a changed name, alone among this type's properties, forces.
//!
//! The rows differ along what the rule generalises over: which member of the destination the
//! update moves (the compression format, both buffering hints, an error-output prefix the
//! create declared none of, and four members at once), and which member the destination
//! itself is declared under (the deprecated `S3DestinationConfiguration`, the
//! `ExtendedS3DestinationConfiguration` superset). The buffering row moves both hints from
//! the low end of their published ranges to the published maxima. Nothing is asserted about
//! how fast the host ran: every wait polls for the CONDITION under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The request builders the cross-service CloudFormation suites share, so this suite speaks
// the same wire as the ones beside it rather than building a second encoder of its own.
use crate::cloudformation_metric_stream_exports_to_s3::{cloudformation, send};
use crate::query_wire::{element, elements, members_of, physical_ids_of};

/// How long a stack is given to report itself settled, and how often it is asked. The spans
/// the services behind a stack choose take the time they take, so the bound is a generous
/// wall-clock deadline whose only job is that the wait TERMINATES.
const DEPLOY_DEADLINE: Duration = Duration::from_secs(120);

/// How often a stack, or a stream, is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The statuses a deployment settles in, and the ones a resource's own event carries.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_FAILED: &str = "UPDATE_FAILED";

/// The `DeliveryStreamStatus` a stream takes data in, which is also the one an applied
/// `UpdateDestination` leaves it in.
const ACTIVE: &str = "ACTIVE";

/// The logical id every template in this suite gives its delivery stream.
const STREAM_RESOURCE: &str = "Stream";

/// The trust policy every delivery role carries: Firehose assumes the role a destination
/// names, so the service principal has to be able to.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"#,
    r#"{"Service":"firehose.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// What that role is allowed: the object write a destination makes.
const ROLE_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Action":["s3:PutObject"],"Resource":"*"}]}"#
);

/// One deployed stream whose destination an update retunes.
struct Row {
    case: &'static str,
    /// The stack this row deploys, which every other name it uses is derived from.
    stack: &'static str,
    /// The `CreateDeliveryStream` member the template declares the destination under.
    member: &'static str,
    /// The `DeliveryStreamDescription` member Firehose reports that destination under.
    description: &'static str,
    /// The destination members the CREATE declares, as the JSON document a template carries
    /// them as, and the ones the UPDATE declares in their place.
    before: &'static str,
    after: &'static str,
}

impl Row {
    /// The bucket the template declares, which the destination writes to.
    fn bucket(&self) -> String {
        format!("{}-data", self.stack)
    }

    /// The delivery stream the template names, which is the resource's physical id.
    fn stream(&self) -> String {
        format!("{}-stream", self.stack)
    }

    /// `members` as the document a row states: a JSON object, which is how the rows spell a
    /// nested structure (the buffering hints) as readably as a scalar.
    fn stated(&self, members: &str) -> Value {
        serde_json::from_str(members).unwrap_or_else(|failure| {
            panic!(
                "case {:?}: the row's own destination members must be a JSON object, got \
                 {members} ({failure})",
                self.case
            )
        })
    }

    /// The destination this row declares when it states `members`: the bucket and the role it
    /// always names, plus the members under test.
    fn destination(&self, members: &str) -> Value {
        let mut destination = json!({
            "BucketARN": { "Fn::GetAtt": ["Bucket", "Arn"] },
            "RoleARN": { "Fn::GetAtt": ["Role", "Arn"] },
        });
        let stated = self.stated(members);
        for (member, value) in stated.as_object().into_iter().flatten() {
            destination[member] = value.clone();
        }
        destination
    }

    /// The row's template with `members` stated as its destination: the bucket, the delivery
    /// role and the stream delivering into it. `name` is the stream's declared name, which
    /// only the replacement test states differently.
    fn template(&self, name: &str, members: &str) -> String {
        let mut stream = json!({
            "DeliveryStreamName": name,
            "DeliveryStreamType": "DirectPut",
        });
        stream[self.member] = self.destination(members);
        json!({
            "AWSTemplateFormatVersion": "2010-09-09",
            "Description": "a Firehose stream whose destination an update retunes",
            "Resources": {
                "Bucket": {
                    "Type": "AWS::S3::Bucket",
                    "Properties": { "BucketName": self.bucket() },
                },
                "Role": {
                    "Type": "AWS::IAM::Role",
                    "Properties": {
                        "RoleName": format!("{}-role", self.stack),
                        "AssumeRolePolicyDocument": TRUST_POLICY,
                        "Policies": [{
                            "PolicyName": "delivery",
                            "PolicyDocument": ROLE_POLICY,
                        }],
                    },
                },
                STREAM_RESOURCE: {
                    "Type": "AWS::KinesisFirehose::DeliveryStream",
                    "Properties": stream,
                },
            },
        })
        .to_string()
    }
}

/// The retunings under test.
///
/// The values the buffering row moves to are the published maxima of `BufferingHints`
/// (`smithy_query(query="shape",shape="BufferingHints")`: `SizeInMBs` 1..128,
/// `IntervalInSeconds` 0..900), and the compression rows name values of
/// `CompressionFormat` (`UNCOMPRESSED`, `GZIP`, `ZIP`, `Snappy`, `HADOOP_SNAPPY`) other than
/// the one each was created with.
const ROWS: &[Row] = &[
    Row {
        case: "a plain S3 destination whose compression format moves",
        stack: "cfn-firehose-retune-compression",
        member: "S3DestinationConfiguration",
        description: "S3DestinationDescription",
        before: r#"{ "Prefix": "landing/", "CompressionFormat": "UNCOMPRESSED" }"#,
        after: r#"{ "Prefix": "landing/", "CompressionFormat": "GZIP" }"#,
    },
    Row {
        case: "an extended destination whose buffering hints move to their published maxima",
        stack: "cfn-firehose-retune-buffering",
        member: "ExtendedS3DestinationConfiguration",
        description: "ExtendedS3DestinationDescription",
        before: r#"{ "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 } }"#,
        after: r#"{ "BufferingHints": { "SizeInMBs": 128, "IntervalInSeconds": 900 } }"#,
    },
    Row {
        case: "an extended destination given an error-output prefix it was created without",
        stack: "cfn-firehose-retune-error-prefix",
        member: "ExtendedS3DestinationConfiguration",
        description: "ExtendedS3DestinationDescription",
        before: r#"{ "Prefix": "raw/" }"#,
        after: r#"{ "Prefix": "raw/", "ErrorOutputPrefix": "errors/raw/" }"#,
    },
    Row {
        case: "an extended destination whose prefixes, compression and buffering all move at once",
        stack: "cfn-firehose-retune-several",
        member: "ExtendedS3DestinationConfiguration",
        description: "ExtendedS3DestinationDescription",
        before: concat!(
            r#"{ "Prefix": "before/", "ErrorOutputPrefix": "errors/before/", "#,
            r#""CompressionFormat": "UNCOMPRESSED", "#,
            r#""BufferingHints": { "SizeInMBs": 2, "IntervalInSeconds": 10 } }"#
        ),
        after: concat!(
            r#"{ "Prefix": "after/", "ErrorOutputPrefix": "errors/after/", "#,
            r#""CompressionFormat": "Snappy", "#,
            r#""BufferingHints": { "SizeInMBs": 64, "IntervalInSeconds": 300 } }"#
        ),
    },
];

/// The four services this flow spans, on ONE shared engine.
fn emulator() -> MultiServiceRouter {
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
        service_com_amazonaws_firehose_firehose_20150804::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

#[tokio::test]
async fn a_retuned_destination_is_applied_in_place_and_keeps_the_streams_identity() {
    let router = emulator();

    // ---- Every stack is deployed before any of them is awaited, so the suite spends ONE
    // provisioning span rather than one per row. ----
    for row in ROWS {
        let template = row.template(&row.stream(), row.before);
        deploy(&router, row, "CreateStack", &template).await;
    }

    // What the create left: the physical id the resource carries, the ARN and version id
    // Firehose minted for it, and the configuration it reports.
    let mut created: Vec<(String, String)> = Vec::new();
    for row in ROWS {
        await_settled(&router, row, CREATE_COMPLETE, None).await;
        let physical = physical_id(&router, row).await;
        assert_eq!(
            physical,
            row.stream(),
            "case {:?}: expected the resource to carry the declared stream name as its \
             physical id, got {physical:?}",
            row.case
        );
        let described = await_stream_active(&router, row).await;
        assert_declared_destination(row, &described, row.before);
        created.push((version_of(row, &described), arn_of(row, &described)));
    }

    // ---- The update: the same template, with the destination stated differently. ----
    for row in ROWS {
        let template = row.template(&row.stream(), row.after);
        deploy(&router, row, "UpdateStack", &template).await;
    }
    for (row, (version_before, arn_before)) in ROWS.iter().zip(&created) {
        await_settled(&router, row, UPDATE_COMPLETE, Some(CREATE_COMPLETE)).await;

        // The resource's own events: the change was reported as being made and then as made,
        // and nothing about it failed.
        let reported = stream_resource_statuses(&router, row).await;
        assert!(
            reported.contains(&UPDATE_IN_PROGRESS.to_string())
                && reported.contains(&UPDATE_COMPLETE.to_string()),
            "case {:?}: expected the stream's events to report {UPDATE_IN_PROGRESS} and then \
             {UPDATE_COMPLETE}, got {reported:?}",
            row.case
        );
        assert!(
            !reported.contains(&UPDATE_FAILED.to_string()),
            "case {:?}: an in-place destination change must not fail the resource, got \
             {reported:?}",
            row.case
        );

        // The stream is the one the stack created: an in-place change moves no identity.
        let physical = physical_id(&router, row).await;
        assert_eq!(
            physical,
            row.stream(),
            "case {:?}: an applied destination change keeps the resource's physical id, got \
             {physical:?}",
            row.case
        );

        // ...and Firehose itself reports the declared configuration, under the same ARN and a
        // HIGHER version id.
        let described = await_stream_active(&router, row).await;
        assert_declared_destination(row, &described, row.after);
        let arn_after = arn_of(row, &described);
        assert_eq!(
            &arn_after, arn_before,
            "case {:?}: an applied destination change keeps the stream's ARN, got {arn_after:?}",
            row.case
        );
        let version_after = version_of(row, &described);
        let (parsed_before, parsed_after) = (
            as_version(row, version_before),
            as_version(row, &version_after),
        );
        assert!(
            parsed_after > parsed_before,
            "case {:?}: expected the applied update to move the version id past \
             {version_before:?}, got {version_after:?} in {described}",
            row.case
        );
    }
}

/// The one property of this type that is NOT a retuning: the stream's own name. A declaration
/// that states it differently is deployed as a REPLACEMENT — the resource's physical id moves
/// to the stream the new declaration names, which Firehose holds, and the name the stack held
/// is no longer a stream that service has.
#[tokio::test]
async fn a_renamed_stream_is_replaced_and_the_name_it_had_is_no_longer_held() {
    let router = emulator();
    // The destination is declared identically either side of the update, so the ONE thing
    // this stack states differently is the stream's name.
    let row = &Row {
        case: "a stream whose declared name moves",
        stack: "cfn-firehose-renamed-stream",
        member: "ExtendedS3DestinationConfiguration",
        description: "ExtendedS3DestinationDescription",
        before: r#"{ "Prefix": "kept/", "CompressionFormat": "GZIP" }"#,
        after: r#"{ "Prefix": "kept/", "CompressionFormat": "GZIP" }"#,
    };
    let first = row.stream();
    let second = format!("{}-renamed", row.stream());

    let template = row.template(&first, row.before);
    deploy(&router, row, "CreateStack", &template).await;
    await_settled(&router, row, CREATE_COMPLETE, None).await;
    let created = await_stream_named(&router, row, &first).await;
    let arn_before = arn_of(row, &created);

    let template = row.template(&second, row.after);
    deploy(&router, row, "UpdateStack", &template).await;
    await_settled(&router, row, UPDATE_COMPLETE, Some(CREATE_COMPLETE)).await;

    // The physical id is the stream the NEW declaration names, and that stream is one
    // Firehose holds, with the declared destination and an ARN of its own.
    let physical = physical_id(&router, row).await;
    assert_eq!(
        physical, second,
        "case {:?}: expected the replacement to carry the newly declared name as its physical \
         id, got {physical:?}",
        row.case
    );
    let replacement = await_stream_named(&router, row, &second).await;
    assert_declared_destination(row, &replacement, row.after);
    let arn_after = arn_of(row, &replacement);
    assert_ne!(
        arn_after, arn_before,
        "case {:?}: expected the replacement to be a stream of its own, got the ARN \
         {arn_after:?} the replaced stream had",
        row.case
    );

    // And the name the stack held is no longer a stream Firehose has: the replaced one was
    // taken down. The wait is on that CONDITION.
    let gone = await_stream_gone(&router, row, &first).await;
    let reported = gone["__type"].as_str().unwrap_or_default();
    assert!(
        reported.contains("ResourceNotFoundException"),
        "case {:?}: expected the replaced stream's name to resolve to no stream, got {gone}",
        row.case
    );
}

/// Deploy `template` with `action` (`CreateStack` or `UpdateStack`).
async fn deploy(router: &MultiServiceRouter, row: &Row, action: &str, template: &str) {
    let (status, body) = cloudformation(
        router,
        action,
        &[
            ("StackName", row.stack),
            ("TemplateBody", template),
            // Every template declares the IAM role its destination is written under, by name.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from {action}, got {status} with body {body}",
        row.case
    );
}

/// Poll `row`'s stack until it reports a settled status this deployment could have left, and
/// require that status to be `expected` — naming, where it is not, the resource reasons that
/// say which resource the deployment failed on.
///
/// `superseded` is the status the stack settled in BEFORE the deployment now under way, where
/// there is one: a read taken before the new deployment is recorded still reports it, and that
/// is no answer about this one, so the wait goes on rather than comparing it.
async fn await_settled(
    router: &MultiServiceRouter,
    row: &Row,
    expected: &str,
    superseded: Option<&str>,
) {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}",
            row.case
        );
        let reported = element(&body, "StackStatus");
        let settled = reported.ends_with("_COMPLETE") || reported.ends_with("_FAILED");
        if settled && Some(reported.as_str()) != superseded {
            if reported != expected {
                // Which resource the deployment failed on, and what it reported, is on the
                // resources' own events and not in the stack's status.
                let (_, events) =
                    cloudformation(router, "DescribeStackEvents", &[("StackName", row.stack)])
                        .await;
                let reasons = elements(&events, "ResourceStatusReason");
                panic!(
                    "case {:?}: expected the stack to settle in {expected}, got {reported} with \
                     resource reasons {reasons:?}",
                    row.case
                );
            }
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the stack to settle in {expected}, last saw {reported:?} in \
             {body}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The physical id `row`'s stack reports for its delivery stream.
async fn physical_id(router: &MultiServiceRouter, row: &Row) -> String {
    let (status, body) =
        cloudformation(router, "DescribeStackResources", &[("StackName", row.stack)]).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from DescribeStackResources, got {status} with body {body}",
        row.case
    );
    physical_ids_of(&body)
        .get(STREAM_RESOURCE)
        .cloned()
        .unwrap_or_default()
}

/// Every `ResourceStatus` `row`'s stack reported for the delivery stream itself.
async fn stream_resource_statuses(router: &MultiServiceRouter, row: &Row) -> Vec<String> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", row.stack)]).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body {body}",
        row.case
    );
    members_of(&body)
        .into_iter()
        .filter(|event| element(event, "LogicalResourceId") == STREAM_RESOURCE)
        .map(|event| element(event, "ResourceStatus"))
        .collect()
}

/// Poll Firehose until it reports `row`'s stream `ACTIVE`, and answer the
/// `DeliveryStreamDescription` it reported.
async fn await_stream_active(router: &MultiServiceRouter, row: &Row) -> Value {
    await_stream_named(router, row, &row.stream()).await
}

/// Poll Firehose until it reports the stream `name` `ACTIVE`, and answer the
/// `DeliveryStreamDescription` it reported.
async fn await_stream_named(router: &MultiServiceRouter, row: &Row, name: &str) -> Value {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    loop {
        let (status, body) = firehose(
            router,
            "DescribeDeliveryStream",
            &json!({ "DeliveryStreamName": name }),
        )
        .await;
        let description = body["DeliveryStreamDescription"].clone();
        if status == 200 && description["DeliveryStreamStatus"] == json!(ACTIVE) {
            return description;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected {name:?} to report itself {ACTIVE}, got {status} with {body}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll Firehose until it no longer has the stream `name`, and answer the refusal it answered
/// the last read with.
async fn await_stream_gone(router: &MultiServiceRouter, row: &Row, name: &str) -> Value {
    let deadline = Instant::now() + DEPLOY_DEADLINE;
    loop {
        let (status, body) = firehose(
            router,
            "DescribeDeliveryStream",
            &json!({ "DeliveryStreamName": name }),
        )
        .await;
        if status != 200 {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected {name:?} to be a stream Firehose no longer has, got {body}",
            row.case
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `VersionId` a description reports.
fn version_of(row: &Row, description: &Value) -> String {
    description["VersionId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the stream to report a VersionId, got {description}",
                row.case
            )
        })
        .to_string()
}

/// One reported `VersionId` as the number it is: "each time the destination is updated for the
/// delivery stream, there is a new version id" (`DeliveryStreamDescription$VersionId`), and the
/// rows compare two of them, so a value that is no number is the row's failure and not a zero.
fn as_version(row: &Row, version: &str) -> u64 {
    version.parse::<u64>().unwrap_or_else(|failure| {
        panic!(
            "case {:?}: expected the reported VersionId to be a number, got {version:?} \
             ({failure})",
            row.case
        )
    })
}

/// The `DeliveryStreamARN` a description reports.
fn arn_of(row: &Row, description: &Value) -> String {
    description["DeliveryStreamARN"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the stream to report a DeliveryStreamARN, got {description}",
                row.case
            )
        })
        .to_string()
}

/// Require the one destination Firehose reports for `row`'s stream to carry every member the
/// declaration `members` states.
fn assert_declared_destination(row: &Row, description: &Value, members: &str) {
    let destination = &description["Destinations"][0];
    let reported = &destination[row.description];
    let stated = row.stated(members);
    for (member, expected) in stated.as_object().into_iter().flatten() {
        assert_reported(row.case, member, expected, &reported[member], description);
    }
    assert!(
        destination["DestinationId"].as_str().is_some(),
        "case {:?}: expected the destination to carry the id Firehose gave it, got {description}",
        row.case
    );
}

/// Require `reported` to carry what `expected` states, member by member where it states a
/// structure — so a value the service reports BESIDE the declared ones is no failure, while
/// every declared one has to be in force.
fn assert_reported(case: &str, path: &str, expected: &Value, reported: &Value, whole: &Value) {
    if let Some(members) = expected.as_object() {
        for (member, value) in members {
            assert_reported(case, &format!("{path}.{member}"), value, &reported[member], whole);
        }
        return;
    }
    assert_eq!(
        expected, reported,
        "case {case:?}: expected {path} to be reported as {expected}, got {reported} in {whole}"
    );
}

/// One Firehose operation over its `awsJson1_1` wire, answering its status and parsed body.
async fn firehose(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let (status, body) = send(
        router,
        "firehose",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            (
                "x-amz-target",
                &format!("Firehose_20150804.{operation}"),
            ),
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
