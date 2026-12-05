// SPDX-License-Identifier: CC0-1.0

//! An `UpdateStack` that changes an updatable property of an `AWS::Kinesis::Stream` is applied
//! to the stream the stack already has, rather than refused — so the stack settles
//! `UPDATE_COMPLETE` and the stream keeps its identity and its data.
//!
//! The rule under test: **a property of a resource that the owning service publishes a call to
//! write on a resource that already exists is applied IN PLACE by `UpdateStack` — the resource
//! keeps the physical id and the attributes the stack published, its events for that logical id
//! are `UPDATE_IN_PROGRESS` then `UPDATE_COMPLETE` with no replacement announcement, and the
//! data it holds survives — and only a create-only property replaces the resource.** For an
//! `AWS::Kinesis::Stream` the create-only property is its `Name` (Amazon Kinesis Data Streams
//! publishes no call that renames a stream); every other property of the type is written on a
//! live stream by a call of that service's own — `IncreaseStreamRetentionPeriod` /
//! `DecreaseStreamRetentionPeriod`, `UpdateShardCount`, `UpdateStreamMode`,
//! `UpdateStreamRecordDistributionStrategy`, `StartStreamEncryption` /
//! `StopStreamEncryption`, and the tagging calls. Two crates have to agree for that to hold
//! (CloudFormation makes the calls; Kinesis decides the stream's configuration and status), so
//! the suite lives here rather than in either one.
//!
//! What this pins is what an infrastructure-as-code client sees: a `cloudformation update-stack`
//! / `cdk deploy` / `sam deploy` that tweaks a stream's retention, capacity, encryption or tags
//! deploys, instead of rolling the whole stack back and reverting the unrelated resources in it.
//!
//! The rows differ along WHICH updatable property the update moves and in which direction — the
//! class the rule generalises over, taken from the properties the type declares: the retention
//! window raised, lowered and dropped back to its documented default, the shard count raised
//! and lowered, the capacity mode switched each way, encryption turned on and off, the
//! record-distribution strategy switched, and the declared tag set re-valued. The recorded case
//! (a retention window of 24 hours taken to 48) is one row of it. Every expected value is
//! computed here from what the row declares, never read back out of the answer being checked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery CloudFormation caller, the poll that waits for a stack to FIRST report a status,
// the XML element readers and the SigV4 header builder are each written ONCE in this test
// crate: a suite that copies one drifts from the others.
use crate::cloudformation_apigatewayv2_resources::{cloudformation, REGION};
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{elements, members_of, opt_element, outputs_of, physical_ids_of};
use crate::rds_docdb_neptune_signing_name_routing::authorization;

/// The `StackStatus` values the rule is stated in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The `StreamStatus` a stream serves reads and writes in: "ACTIVE - The stream exists and is
/// ready for read and write operations or deletion".
const ACTIVE: &str = "ACTIVE";

/// The logical id every row declares its stream under.
const STREAM_LOGICAL_ID: &str = "Stream";

/// The resource statuses the rule says an in-place update reports for the logical id, in order.
const IN_PLACE_STATUSES: [&str; 2] = ["UPDATE_IN_PROGRESS", "UPDATE_COMPLETE"];

/// The retention window a stream carries when nothing asks for another one: "The default value
/// is 24" (`CreateStream`'s documented default retention period).
const DEFAULT_RETENTION_HOURS: i64 = 24;

/// The `EncryptionType` of a stream nothing has encrypted: "NONE - Do not encrypt the records
/// in the stream" (`EncryptionType`).
const ENCRYPTION_NONE: &str = "NONE";

/// The record this suite puts on every stream BEFORE the update, which the rule says an
/// in-place change leaves readable.
const PROBE: &str = "a record written before the update";

/// How long this suite goes on looking for a condition it is waiting on, and how often it looks
/// again. The wait is on the CONDITION — no fixed sleep names how many spans a deployment takes
/// — and the budget is generous enough that a loaded machine is slower than the spans these
/// services choose without the rule being different.
const PATIENCE: Duration = Duration::from_secs(30);
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation makes the calls, Kinesis serves them and
/// decides the stream's configuration and status.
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
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
    );
    router
}

/// Call one Amazon Kinesis Data Streams operation over its own awsJson1_1 wire.
async fn kinesis(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kinesis.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Kinesis_20131202.{operation}"))
        .header("authorization", authorization("kinesis"))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// One Kinesis call that has to be served, with the answer it gave.
async fn kinesis_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, answered) = kinesis(router, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// The `StreamDescriptionSummary` Kinesis reports for `name`, with the HTTP status it answered.
async fn stream_summary(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    let (status, body) = kinesis(
        router,
        "DescribeStreamSummary",
        &json!({ "StreamName": name }),
    )
    .await;
    let summary = body
        .get("StreamDescriptionSummary")
        .cloned()
        .unwrap_or(body);
    (status, summary)
}

/// The ARN Kinesis keys a stream of `name` in this Region and account by — the value
/// `Fn::GetAtt Arn` publishes, computed here rather than read back out of the answer.
fn stream_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{}:stream/{name}",
        engine::emulator_account_id()
    )
}

/// The template a row deploys: one `AWS::Kinesis::Stream` under [`STREAM_LOGICAL_ID`], declared
/// with `properties` beside the name the row gives it, publishing its ARN as an output.
///
/// `UpdateReplacePolicy: Retain` is on the resource because the rule is about what an update
/// does NOT do: a replacement would leave the old stream behind rather than delete it, so a row
/// that was replaced instead of changed in place is tellable apart from one that was changed.
fn template(stream_name: &str, properties: &Value) -> String {
    let mut declared = json!({ "Name": stream_name });
    let object = declared
        .as_object_mut()
        .expect("the declaration is an object");
    for (property, value) in properties
        .as_object()
        .expect("a row's properties are an object")
    {
        object.insert(property.clone(), value.clone());
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            STREAM_LOGICAL_ID: {
                "Type": "AWS::Kinesis::Stream",
                "UpdateReplacePolicy": "Retain",
                "Properties": declared,
            }
        },
        "Outputs": {
            "StreamArn": { "Value": { "Fn::GetAtt": [STREAM_LOGICAL_ID, "Arn"] } }
        }
    })
    .to_string()
}

/// The physical id the stack publishes for its stream — the name a client calls Kinesis with.
async fn published_stream_name(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (status, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with body \
         {resources}"
    );
    physical_ids_of(&resources)
        .remove(STREAM_LOGICAL_ID)
        .unwrap_or_else(|| panic!("case {case:?}: no physical id for the stream in {resources}"))
}

/// One event `DescribeStackEvents` reports: the logical id it is about, the status it reports
/// and the physical id and reason it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reported {
    logical_id: String,
    status: String,
    physical_id: String,
    reason: String,
}

/// Every event `DescribeStackEvents` reports for one stack, oldest first — the operation answers
/// "the most recent events first", so the list is reversed into the order the stack made them.
/// Each member is read INSIDE its own block, so no event takes another's value.
async fn reported_events(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<Reported> {
    const PAGE_BUDGET: usize = 32;
    let mut events: Vec<Reported> = Vec::new();
    let mut token = String::new();
    for _ in 0..PAGE_BUDGET {
        let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
        if !token.is_empty() {
            members.push(("NextToken", token.as_str()));
        }
        let (status, page) = cloudformation(router, "DescribeStackEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with {page}"
        );
        let member =
            |event: &str, name: &str| elements(event, name).first().cloned().unwrap_or_default();
        events.extend(members_of(&page).into_iter().map(|event| Reported {
            logical_id: member(event, "LogicalResourceId"),
            status: member(event, "ResourceStatus"),
            physical_id: member(event, "PhysicalResourceId"),
            reason: member(event, "ResourceStatusReason"),
        }));
        match opt_element(&page, "NextToken") {
            Some(next) if !next.is_empty() => token = next,
            _ => {
                events.reverse();
                return events;
            }
        }
    }
    panic!("case {case:?}: the stack's events did not end within {PAGE_BUDGET} pages")
}

/// Put [`PROBE`] on the stream, so the rows below can read it back after the update.
async fn put_probe(router: &MultiServiceRouter, case: &str, name: &str) {
    kinesis_ok(
        router,
        case,
        "PutRecord",
        &json!({
            "StreamName": name,
            "Data": ::aws_smithy_types::base64::encode(PROBE.as_bytes()),
            "PartitionKey": "probe",
        }),
    )
    .await;
}

/// Whether [`PROBE`] is still readable from the stream: every shard the stream's map holds is
/// read from its trim horizon, the closed ones included — a change that re-tiles the map leaves
/// the records in the shards it closed, which is what "the data survives" means for a stream
/// whose shard count moved.
async fn probe_is_readable(router: &MultiServiceRouter, case: &str, name: &str) -> bool {
    let listed = kinesis_ok(router, case, "ListShards", &json!({ "StreamName": name })).await;
    let shards: Vec<String> = listed["Shards"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Shards list, got {listed}"))
        .iter()
        .filter_map(|shard| shard["ShardId"].as_str().map(str::to_string))
        .collect();
    for shard_id in shards {
        let handed = kinesis_ok(
            router,
            case,
            "GetShardIterator",
            &json!({
                "StreamName": name,
                "ShardId": shard_id,
                "ShardIteratorType": "TRIM_HORIZON",
            }),
        )
        .await;
        let Some(iterator) = handed["ShardIterator"].as_str() else {
            continue;
        };
        let read = kinesis_ok(
            router,
            case,
            "GetRecords",
            &json!({ "ShardIterator": iterator }),
        )
        .await;
        let found = read["Records"]
            .as_array()
            .map(|records| {
                records.iter().any(|record| {
                    record["Data"]
                        .as_str()
                        .and_then(|data| ::aws_smithy_types::base64::decode(data).ok())
                        .is_some_and(|bytes| bytes == PROBE.as_bytes())
                })
            })
            .unwrap_or(false);
        if found {
            return true;
        }
    }
    false
}

/// Every tag Kinesis reports for the stream, by the ARN the stack published.
async fn reported_tags(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> BTreeMap<String, String> {
    let listed = kinesis_ok(
        router,
        case,
        "ListTagsForResource",
        &json!({ "ResourceARN": stream_arn(name) }),
    )
    .await;
    listed["Tags"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a Tags list, got {listed}"))
        .iter()
        .filter_map(|tag| {
            Some((
                tag["Key"].as_str()?.to_string(),
                tag["Value"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect()
}

/// Wait until Kinesis reports the stream out of the transient status a change leaves it in, and
/// answer the summary it reports then. Polled rather than slept for: how long that service takes
/// to settle a stream is its own to decide.
async fn settled_summary(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let giving_up_at = Instant::now() + PATIENCE;
    loop {
        let (status, summary) = stream_summary(router, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Kinesis to resolve the stream the stack published \
             ({name:?}), got {status} with {summary}"
        );
        let reported = summary["StreamStatus"].as_str().unwrap_or_default();
        if reported != "CREATING" && reported != "UPDATING" {
            return summary;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the stream {name:?} did not leave {reported:?} within {PATIENCE:?}, \
             read as {summary}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row of the table: what the stack declares, what the in-place update then declares, and
/// what the stream has to report once the update completes.
struct Row {
    case: &'static str,
    /// The stream name both of this row's templates declare. Distinct per row: every row deploys
    /// into the one account and Region this suite's engine holds.
    stream: &'static str,
    /// The properties the create declares beside the name.
    create: fn() -> Value,
    /// The properties the update declares beside the SAME name, so the change is an in-place one
    /// rather than a replacement.
    update: fn() -> Value,
    /// JSON pointers into the settled `StreamDescriptionSummary`, each with the value the
    /// updated declaration puts there.
    in_force: Vec<(&'static str, Value)>,
    /// The tags the stream has to carry once the update completes, beside the stack's own.
    declared_tags: &'static [(&'static str, &'static str)],
}

/// A provisioned stream of `shards` shards, the capacity mode stated explicitly so no row's
/// update moves it by accident.
fn provisioned(shards: i64) -> Value {
    json!({
        "ShardCount": shards,
        "StreamModeDetails": { "StreamMode": "PROVISIONED" },
    })
}

/// `properties` with one more property stated on it.
fn with(mut properties: Value, property: &str, value: Value) -> Value {
    properties
        .as_object_mut()
        .expect("the properties are an object")
        .insert(property.to_string(), value);
    properties
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded case: the only property that changes is the retention window, taken
            // from the default to twice it.
            case: "the retention window raised",
            stream: "cfn-kinesis-retention-raised",
            create: || with(provisioned(1), "RetentionPeriodHours", json!(24)),
            update: || with(provisioned(1), "RetentionPeriodHours", json!(48)),
            in_force: vec![
                ("/RetentionPeriodHours", json!(48)),
                ("/StreamModeDetails/StreamMode", json!("PROVISIONED")),
                ("/OpenShardCount", json!(1)),
                ("/EncryptionType", json!(ENCRYPTION_NONE)),
            ],
            declared_tags: &[],
        },
        Row {
            // The other direction, which is the sibling call: `DecreaseStreamRetentionPeriod`.
            case: "the retention window lowered",
            stream: "cfn-kinesis-retention-lowered",
            create: || with(provisioned(1), "RetentionPeriodHours", json!(72)),
            update: || with(provisioned(1), "RetentionPeriodHours", json!(48)),
            in_force: vec![("/RetentionPeriodHours", json!(48))],
            declared_tags: &[],
        },
        Row {
            // A revision that stops declaring the window asks for the one a stream carries when
            // nothing asks for another, rather than for the window being silently kept.
            case: "the retention window no longer declared",
            stream: "cfn-kinesis-retention-dropped",
            create: || with(provisioned(1), "RetentionPeriodHours", json!(72)),
            update: || provisioned(1),
            in_force: vec![("/RetentionPeriodHours", json!(DEFAULT_RETENTION_HOURS))],
            declared_tags: &[],
        },
        Row {
            case: "the shard count raised",
            stream: "cfn-kinesis-shards-raised",
            create: || provisioned(1),
            update: || provisioned(2),
            in_force: vec![
                ("/OpenShardCount", json!(2)),
                ("/RetentionPeriodHours", json!(DEFAULT_RETENTION_HOURS)),
            ],
            declared_tags: &[],
        },
        Row {
            // Scaling down, which that service bounds at half the live count per call — so the
            // row halves it.
            case: "the shard count lowered",
            stream: "cfn-kinesis-shards-lowered",
            create: || provisioned(4),
            update: || provisioned(2),
            in_force: vec![("/OpenShardCount", json!(2))],
            declared_tags: &[],
        },
        Row {
            // The capacity mode, whose own call is `UpdateStreamMode`: a declaration that leaves
            // the shards to the service is an on-demand one.
            case: "the capacity mode switched to on-demand",
            stream: "cfn-kinesis-mode-on-demand",
            create: || provisioned(2),
            update: || json!({ "StreamModeDetails": { "StreamMode": "ON_DEMAND" } }),
            in_force: vec![("/StreamModeDetails/StreamMode", json!("ON_DEMAND"))],
            declared_tags: &[],
        },
        Row {
            // ...and back the other way, where the declared shard count is provisioned onto the
            // shards the on-demand stream was opened with.
            case: "the capacity mode switched to provisioned",
            stream: "cfn-kinesis-mode-provisioned",
            create: || json!({ "StreamModeDetails": { "StreamMode": "ON_DEMAND" } }),
            update: || provisioned(2),
            in_force: vec![
                ("/StreamModeDetails/StreamMode", json!("PROVISIONED")),
                ("/OpenShardCount", json!(2)),
            ],
            declared_tags: &[],
        },
        Row {
            case: "server-side encryption turned on",
            stream: "cfn-kinesis-encryption-on",
            create: || provisioned(1),
            update: || {
                with(
                    provisioned(1),
                    "StreamEncryption",
                    json!({ "EncryptionType": "KMS", "KeyId": "alias/aws/kinesis" }),
                )
            },
            in_force: vec![
                ("/EncryptionType", json!("KMS")),
                ("/KeyId", json!("alias/aws/kinesis")),
            ],
            declared_tags: &[],
        },
        Row {
            // A revision that stops asking for encryption asks the stream back into the state a
            // stream nothing encrypted is in.
            case: "server-side encryption turned off",
            stream: "cfn-kinesis-encryption-off",
            create: || {
                with(
                    provisioned(1),
                    "StreamEncryption",
                    json!({ "EncryptionType": "KMS", "KeyId": "alias/aws/kinesis" }),
                )
            },
            update: || provisioned(1),
            in_force: vec![("/EncryptionType", json!(ENCRYPTION_NONE))],
            declared_tags: &[],
        },
        Row {
            // The record-distribution strategy, which only an on-demand stream carries.
            case: "the record-distribution strategy switched",
            stream: "cfn-kinesis-distribution",
            create: || json!({ "StreamModeDetails": { "StreamMode": "ON_DEMAND" } }),
            update: || {
                json!({
                    "StreamModeDetails": { "StreamMode": "ON_DEMAND" },
                    "RecordDistributionStrategy": "AUTO",
                })
            },
            in_force: vec![("/RecordDistributionStrategy", json!("AUTO"))],
            declared_tags: &[],
        },
        Row {
            // The tag set, which reaches that service through its own tagging calls: the stream
            // ends up carrying the value the new revision declares and no other.
            case: "a declared tag re-valued",
            stream: "cfn-kinesis-tags",
            create: || {
                with(
                    provisioned(1),
                    "Tags",
                    json!([{ "Key": "Owner", "Value": "orders" }]),
                )
            },
            update: || {
                with(
                    provisioned(1),
                    "Tags",
                    json!([{ "Key": "Owner", "Value": "payments" }]),
                )
            },
            in_force: vec![("/RetentionPeriodHours", json!(DEFAULT_RETENTION_HOURS))],
            declared_tags: &[("Owner", "payments")],
        },
    ]
}

/// Every row: the stack reaches `UPDATE_COMPLETE`, the stream's events for the logical id are
/// exactly `UPDATE_IN_PROGRESS` then `UPDATE_COMPLETE` on the UNCHANGED physical id with no
/// replacement announced, and the stream Kinesis holds under that id reports the updated
/// declaration in force — under the same ARN, `ACTIVE`, with the record put before the update
/// still readable.
#[tokio::test]
async fn an_in_place_stream_update_is_applied_rather_than_refused() {
    for (index, row) in rows().into_iter().enumerate() {
        let router = build_router();
        let case = row.case;
        let stack_name = format!("kinesis-in-place-update-{index}");
        let arn = stream_arn(row.stream);

        // ---- The create the update is deployed against. ----
        let (status, body) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", &stack_name),
                ("TemplateBody", &template(row.stream, &(row.create)())),
                ("Tags.member.1.Key", "Stack"),
                ("Tags.member.1.Value", "kinesis-in-place-suite"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let (stack_status, described) =
            wait_for_stack_status(&router, &stack_name, CREATE_COMPLETE).await;
        assert_eq!(
            stack_status, CREATE_COMPLETE,
            "case {case:?}: expected the stack to reach {CREATE_COMPLETE} before the update, got \
             {described}"
        );
        let created_name = published_stream_name(&router, case, &stack_name).await;
        assert_eq!(
            created_name, row.stream,
            "case {case:?}: expected the create to publish the declared stream name {:?}, got \
             {created_name:?}",
            row.stream
        );

        // A record written BEFORE the change, which an in-place update leaves readable.
        put_probe(&router, case, &created_name).await;

        // The events the create made, so the rule below is stated about the ones the UPDATE adds.
        let before = reported_events(&router, case, &stack_name).await.len();

        // ---- The in-place update. ----
        let (status, body) = cloudformation(
            &router,
            "UpdateStack",
            &[
                ("StackName", &stack_name),
                ("TemplateBody", &template(row.stream, &(row.update)())),
                ("Tags.member.1.Key", "Stack"),
                ("Tags.member.1.Value", "kinesis-in-place-suite"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        let (stack_status, described) =
            wait_for_stack_status(&router, &stack_name, UPDATE_COMPLETE).await;
        let events = reported_events(&router, case, &stack_name).await;
        let added: Vec<&Reported> = events.iter().skip(before).collect();
        assert_eq!(
            stack_status, UPDATE_COMPLETE,
            "case {case:?}: expected the stack to reach {UPDATE_COMPLETE}, got {described} with \
             the events the update added: {added:?}"
        );

        // ---- What the update reported about the resource. ----
        let for_stream: Vec<(&str, &str)> = added
            .iter()
            .filter(|event| event.logical_id == STREAM_LOGICAL_ID)
            .map(|event| (event.status.as_str(), event.physical_id.as_str()))
            .collect();
        let statuses: Vec<&str> = for_stream.iter().map(|(status, _)| *status).collect();
        assert_eq!(
            statuses,
            IN_PLACE_STATUSES.to_vec(),
            "case {case:?}: expected the update's events for {STREAM_LOGICAL_ID:?} to be \
             {IN_PLACE_STATUSES:?}, got {for_stream:?}"
        );
        for (status, physical_id) in &for_stream {
            assert_eq!(
                *physical_id, row.stream,
                "case {case:?}: expected the {status} event to carry the unchanged physical id \
                 {:?}, got {physical_id:?}",
                row.stream
            );
        }
        // No replacement was announced: a replacement says so in the resource's own reason.
        for event in &added {
            assert!(
                !event.reason.contains("new physical resource"),
                "case {case:?}: expected no replacement announcement on an in-place update, got \
                 {event:?}"
            );
        }

        // ---- The stream, as Kinesis reports it once the update completed. ----
        let updated_name = published_stream_name(&router, case, &stack_name).await;
        assert_eq!(
            updated_name, row.stream,
            "case {case:?}: an in-place update keeps the stream's identity, expected {:?}, got \
             {updated_name:?}",
            row.stream
        );
        let summary = settled_summary(&router, case, &updated_name).await;
        assert_eq!(
            summary["StreamStatus"],
            json!(ACTIVE),
            "case {case:?}: expected the stream to settle {ACTIVE} after the update, got {summary}"
        );
        assert_eq!(
            summary["StreamARN"],
            json!(arn.clone()),
            "case {case:?}: expected the stream's ARN to survive an in-place update ({arn:?}), \
             got {summary}"
        );
        for (pointer, expected) in &row.in_force {
            assert_eq!(
                summary.pointer(pointer),
                Some(expected),
                "case {case:?}: expected the settled stream to report {pointer} as {expected}, \
                 got {summary}"
            );
        }

        // The ARN the stack publishes still resolves to that stream...
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get("StreamArn").map(String::as_str),
            Some(arn.as_str()),
            "case {case:?}: expected the stack to go on publishing {arn:?}, got {outputs:?}"
        );

        // ...the tags it is to carry are the ones the new revision declares, beside the stack's...
        let tags = reported_tags(&router, case, &updated_name).await;
        for (key, value) in row.declared_tags {
            assert_eq!(
                tags.get(*key).map(String::as_str),
                Some(*value),
                "case {case:?}: expected tag {key:?} to be {value:?} after the update, got {tags:?}"
            );
        }
        assert_eq!(
            tags.get("Stack").map(String::as_str),
            Some("kinesis-in-place-suite"),
            "case {case:?}: expected the stack's own tag to survive the update, got {tags:?}"
        );

        // ...and the record put before the change is still in the stream.
        assert!(
            probe_is_readable(&router, case, &updated_name).await,
            "case {case:?}: expected the record put before the update to still be readable from \
             the stream"
        );

        // A settled stream takes the next control-plane change of it, which is what a stream
        // left UPDATING refuses.
        let (status, second) = kinesis(
            &router,
            "AddTagsToStream",
            &json!({ "StreamName": updated_name, "Tags": { "After": "the-update" } }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a further call on the settled stream to be served, got \
             {status} with {second}"
        );
    }
}
