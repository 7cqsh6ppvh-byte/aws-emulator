// SPDX-License-Identifier: CC0-1.0

//! The BODY a success of this service carries for an operation that has NO OUTPUT MEMBER, end
//! to end over the wire.
//!
//! RULE: an operation whose modelled output declares no member leaves its caller nothing to
//! read, so a success of it answers the operation's success status with a ZERO-LENGTH body —
//! not the empty JSON document a members-less structure would otherwise serialize as — and
//! states that length wherever it states one at all. The rule is keyed on the OUTPUT SHAPE
//! rather than on a list of operations, so its two boundaries are checked here beside it: an
//! output that HAS members still carries its document, and a modelled FAILURE of a void
//! operation still carries its error envelope, because that document is what names the
//! failure.
//!
//! Which operations the rule covers comes from the model: every operation whose `output` is
//! `smithy.api#Unit` (`smithy_query(query="digest")` -> `output: "Unit"`), which is what the
//! table below is drawn from. The recorded flow this was derived from deletes ONE stream and
//! reads the body its success carries, which is one row of that table; the rows differ along
//! what the rule generalises over — which void operation answers (a create, a delete, a tag
//! write, a tag removal, a retention change in either direction, a configuration change, a
//! capacity-mode change, an encryption change in either direction, a resource-policy write
//! and its removal, a shard split, a shard merge, a consumer removal), what kind of change it
//! makes to the stream, and which identifier its request addresses the resource by.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`) and reads the RAW
//! answer, so the body bytes and the length the answer states are the ones a client sees.
//!
//! The wire harness, the ARN builder, the shard readers and the policy document are the other
//! suites', reused rather than copied.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    ENCRYPTION_TYPE_KMS, RECORD_DISTRIBUTION_AUTO, STREAM_MODE_ON_DEMAND,
};

use crate::resource_policies::policy_for;
use crate::shard_scaling::{hash_key_range, is_open, shard_id, shard_map};
use crate::stream_tags::{stream_arn, Emulator, REGION};

/// The length an answer that carries nothing states for the body it does not carry.
const EMPTY_BODY_LENGTH: &str = "0";

/// A `KeyId` in one of the forms the model documents: "You can also use a master key owned by
/// Kinesis Data Streams by specifying the alias aws/kinesis"
/// (`smithy_query(query="doc",shape="StartStreamEncryptionInput",member="KeyId")`).
const SERVICE_KEY_ALIAS: &str = "alias/aws/kinesis";

/// The maximum record size the configuration row sets, inside the published range
/// (`smithy_query(query="shape",shape="MaxRecordSizeInKiB")` -> range 1024..10240).
const MAX_RECORD_SIZE_KI_B: u32 = 2048;

/// The only `ScalingType` the model declares
/// (`smithy_query(query="shape",shape="ScalingType")` -> values `UNIFORM_SCALING`).
const UNIFORM_SCALING: &str = "UNIFORM_SCALING";

/// A retention window longer than the one a stream is created with, in hours, and the shortest
/// one a stream may be taken back down to
/// (`smithy_query(query="shape",shape="RetentionPeriodHours")`, whose doc gives the 24-hour
/// minimum).
const LONGER_RETENTION_HOURS: u32 = 48;
/// See [`LONGER_RETENTION_HOURS`].
const SHORTEST_RETENTION_HOURS: u32 = 24;

/// A `CreateStream` body for a provisioned stream of `shards` shards.
fn provisioned(name: &str, shards: u32) -> Value {
    json!({ "StreamName": name, "ShardCount": shards })
}

/// A `CreateStream` body for an on-demand stream, whose shard count is the service's to
/// manage.
fn on_demand(name: &str) -> Value {
    json!({
        "StreamName": name,
        "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
    })
}

/// Bring every transition owed to the stream `name` forward in the store.
///
/// What a case that is about the ANSWER of the NEXT call does instead of waiting out a span it
/// does not test: the transitions are owed at stored instants, so moving those instants is the
/// whole of it.
fn settle(emulator: &Emulator, name: &str) {
    let state = emulator.store();
    let mut store = state.lock();
    let now = SystemTime::now();
    for stream in store.streams.values_mut() {
        if stream.region == REGION && stream.name == name {
            stream.active_at = now;
            stream.updating_until = None;
        }
    }
}

/// Create the stream `name` with `create` and settle it ([`settle`]), answering the ARN it is
/// addressed by.
async fn settled_stream(emulator: &Emulator, name: &str, create: &Value) -> String {
    emulator.ok(name, "CreateStream", create).await;
    settle(emulator, name);
    stream_arn(REGION, name)
}

/// Call `operation` and assert its success carries NOTHING: the modelled success status, a
/// zero-length body, and — where the answer states a length at all — that length.
async fn assert_void_answer(emulator: &Emulator, case: &str, operation: &str, body: &Value) {
    let (status, headers, answered) = emulator.call_raw(operation, body).await;
    let shown = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case}: expected {operation} to answer 200, got {status} with body {shown:?}"
    );
    assert!(
        answered.is_empty(),
        "case {case}: {operation} declares no output member, so its success carries a \
         zero-length body, got {} bytes: {shown:?}",
        answered.len()
    );
    if let Some(stated) = headers.get("content-length") {
        let stated = stated.to_str().unwrap_or_default();
        assert_eq!(
            stated, EMPTY_BODY_LENGTH,
            "case {case}: {operation} states the length of the body it carries, expected \
             {EMPTY_BODY_LENGTH}, got {stated:?}"
        );
    }
}

/// Call `operation` and assert its success carries the document its output members are written
/// into: a non-empty body holding a JSON object with at least one member.
async fn assert_document_answer(emulator: &Emulator, case: &str, operation: &str, body: &Value) {
    let (status, _, answered) = emulator.call_raw(operation, body).await;
    let shown = String::from_utf8_lossy(&answered).to_string();
    assert_eq!(
        status, 200,
        "case {case}: expected {operation} to answer 200, got {status} with body {shown:?}"
    );
    let parsed: Value = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    let members = parsed.as_object().map(serde_json::Map::len).unwrap_or(0);
    assert!(
        members > 0,
        "case {case}: {operation} declares output members, so its success carries the document \
         they are written into, got {shown:?}"
    );
}

/// Every void operation that acts on a stream, each on a stream of its own so that what the
/// answer carries is decided by the operation alone and not by a change an earlier row left in
/// flight.
#[tokio::test]
async fn every_void_operation_answers_its_success_with_no_body_at_all() {
    let emulator = Emulator::new();

    // A create is itself void: the stream it accepts is reported by `DescribeStreamSummary`,
    // not by the create's answer.
    assert_void_answer(
        &emulator,
        "a provisioned create",
        "CreateStream",
        &provisioned("void-created-provisioned", 1),
    )
    .await;
    assert_void_answer(
        &emulator,
        "an on-demand create",
        "CreateStream",
        &on_demand("void-created-on-demand"),
    )
    .await;

    // The tag writers, addressed by the stream's name and by its ARN in turn.
    let tagged = "void-tags";
    let tagged_arn = settled_stream(&emulator, tagged, &provisioned(tagged, 1)).await;
    assert_void_answer(
        &emulator,
        "a tag assignment by stream name",
        "AddTagsToStream",
        &json!({ "StreamName": tagged, "Tags": { "owner": "data" } }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a tag removal by stream name",
        "RemoveTagsFromStream",
        &json!({ "StreamName": tagged, "TagKeys": ["owner"] }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a tag assignment by resource ARN",
        "TagResource",
        &json!({ "ResourceARN": tagged_arn, "Tags": { "team": "ingest" } }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a tag removal by resource ARN",
        "UntagResource",
        &json!({ "ResourceARN": tagged_arn, "TagKeys": ["team"] }),
    )
    .await;

    // The retention window, lengthened and then taken back down.
    let retained = "void-retention";
    settled_stream(&emulator, retained, &provisioned(retained, 1)).await;
    assert_void_answer(
        &emulator,
        "a lengthened retention window",
        "IncreaseStreamRetentionPeriod",
        &json!({
            "StreamName": retained,
            "RetentionPeriodHours": LONGER_RETENTION_HOURS,
        }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a shortened retention window",
        "DecreaseStreamRetentionPeriod",
        &json!({
            "StreamName": retained,
            "RetentionPeriodHours": SHORTEST_RETENTION_HOURS,
        }),
    )
    .await;

    // The stream's configuration, and then its capacity mode — the mode change arms a
    // transition, so it comes last on this stream.
    let configured = "void-configuration";
    let configured_arn = settled_stream(&emulator, configured, &provisioned(configured, 1)).await;
    assert_void_answer(
        &emulator,
        "a maximum record size",
        "UpdateMaxRecordSize",
        &json!({
            "StreamARN": configured_arn,
            "MaxRecordSizeInKiB": MAX_RECORD_SIZE_KI_B,
        }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a capacity-mode change",
        "UpdateStreamMode",
        &json!({
            "StreamARN": configured_arn,
            "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
        }),
    )
    .await;

    // The record distribution strategy, which an on-demand stream carries.
    let distributing = "void-distribution";
    let distributing_arn = settled_stream(&emulator, distributing, &on_demand(distributing)).await;
    assert_void_answer(
        &emulator,
        "a record distribution strategy",
        "UpdateStreamRecordDistributionStrategy",
        &json!({
            "StreamARN": distributing_arn,
            "RecordDistributionStrategy": RECORD_DISTRIBUTION_AUTO,
        }),
    )
    .await;

    // Encryption, switched on and — once the change it armed has been brought forward — off
    // again.
    let encrypted = "void-encryption";
    settled_stream(&emulator, encrypted, &provisioned(encrypted, 1)).await;
    let encryption = json!({
        "StreamName": encrypted,
        "EncryptionType": ENCRYPTION_TYPE_KMS,
        "KeyId": SERVICE_KEY_ALIAS,
    });
    assert_void_answer(
        &emulator,
        "encryption switched on",
        "StartStreamEncryption",
        &encryption,
    )
    .await;
    settle(&emulator, encrypted);
    assert_void_answer(
        &emulator,
        "encryption switched off",
        "StopStreamEncryption",
        &encryption,
    )
    .await;

    // A resource policy, attached and then detached.
    let governed = "void-policy";
    let governed_arn = settled_stream(&emulator, governed, &provisioned(governed, 1)).await;
    assert_void_answer(
        &emulator,
        "a policy attachment",
        "PutResourcePolicy",
        &json!({
            "ResourceARN": governed_arn,
            "Policy": policy_for(&governed_arn, "void-answers", "kinesis:GetRecords"),
        }),
    )
    .await;
    assert_void_answer(
        &emulator,
        "a policy removal",
        "DeleteResourcePolicy",
        &json!({ "ResourceARN": governed_arn }),
    )
    .await;

    // A consumer's removal: the registration that precedes it carries output members, so it is
    // a row of the contrast table rather than of this one.
    let fanned = "void-consumer";
    let fanned_arn = settled_stream(&emulator, fanned, &provisioned(fanned, 1)).await;
    let consumer = "void-answers-consumer";
    emulator
        .ok(
            fanned,
            "RegisterStreamConsumer",
            &json!({ "StreamARN": fanned_arn, "ConsumerName": consumer }),
        )
        .await;
    assert_void_answer(
        &emulator,
        "a consumer removal",
        "DeregisterStreamConsumer",
        &json!({ "StreamARN": fanned_arn, "ConsumerName": consumer }),
    )
    .await;

    // The two shard mutations, each on its own two-shard stream: a split of one shard, and a
    // merge of the two adjacent ones.
    let split = "void-split";
    settled_stream(&emulator, split, &provisioned(split, 2)).await;
    let open = open_shards(&emulator, split).await;
    let (starting, ending) = hash_key_range(split, &open[0]);
    assert_void_answer(
        &emulator,
        "a shard split",
        "SplitShard",
        &json!({
            "StreamName": split,
            "ShardToSplit": shard_id(split, &open[0]),
            "NewStartingHashKey": (starting + (ending - starting) / 2).to_string(),
        }),
    )
    .await;

    let merged = "void-merge";
    settled_stream(&emulator, merged, &provisioned(merged, 2)).await;
    let open = open_shards(&emulator, merged).await;
    assert_void_answer(
        &emulator,
        "a shard merge",
        "MergeShards",
        &json!({
            "StreamName": merged,
            "ShardToMerge": shard_id(merged, &open[0]),
            "AdjacentShardToMerge": shard_id(merged, &open[1]),
        }),
    )
    .await;

    // And the removal the recorded flow is of.
    let removed = "void-removed";
    settled_stream(&emulator, removed, &provisioned(removed, 1)).await;
    assert_void_answer(
        &emulator,
        "a stream removal",
        "DeleteStream",
        &json!({ "StreamName": removed }),
    )
    .await;
}

/// The stream's open shards, in map order.
async fn open_shards(emulator: &Emulator, name: &str) -> Vec<Value> {
    let open: Vec<Value> = shard_map(emulator, name, name)
        .await
        .into_iter()
        .filter(|shard| is_open(name, shard))
        .collect();
    assert!(
        open.len() >= 2,
        "case {name}: the two shards the create asked for must both be open, got {}",
        open.len()
    );
    open
}

/// The other side of the rule: an operation whose output DECLARES members answers the very same
/// status carrying the document those members are written into, so what decides the body is the
/// output shape and not the status or the protocol.
#[tokio::test]
async fn an_operation_with_output_members_still_answers_its_document() {
    let emulator = Emulator::new();
    let name = "document-answers";
    let arn = settled_stream(&emulator, name, &provisioned(name, 2)).await;

    // (the case, the operation, its request body) — every one of these operations has an
    // output shape of its own rather than `Unit` (`smithy_query(query="digest")`). A row that
    // arms a transition comes after the rows that need the stream ready.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a stream summary",
            "DescribeStreamSummary",
            json!({ "StreamName": name }),
        ),
        (
            "a stream description",
            "DescribeStream",
            json!({ "StreamName": name }),
        ),
        ("a shard listing", "ListShards", json!({ "StreamName": name })),
        ("a stream listing", "ListStreams", json!({})),
        (
            "a tag listing of a stream carrying none",
            "ListTagsForStream",
            json!({ "StreamName": name }),
        ),
        ("the account's limits", "DescribeLimits", json!({})),
        (
            "a single write",
            "PutRecord",
            json!({ "StreamName": name, "Data": "aGVsbG8=", "PartitionKey": "a-key" }),
        ),
        (
            "a consumer registration",
            "RegisterStreamConsumer",
            json!({ "StreamARN": arn, "ConsumerName": "document-answers-consumer" }),
        ),
        (
            "a shard-count change",
            "UpdateShardCount",
            json!({
                "StreamName": name,
                "TargetShardCount": 4,
                "ScalingType": UNIFORM_SCALING,
            }),
        ),
    ];
    for (case, operation, body) in &rows {
        assert_document_answer(&emulator, case, operation, body).await;
    }
}

/// And the third side: a void operation's modelled FAILURE carries its own document, because
/// that envelope is what names the failure — only the SUCCESS of such an operation has nothing
/// to say.
#[tokio::test]
async fn a_modelled_failure_of_a_void_operation_still_carries_its_envelope() {
    let emulator = Emulator::new();
    // No stream is created under this name, so every call below names a resource this account
    // and region do not hold.
    let absent = "void-absent-stream";
    let absent_arn = stream_arn(REGION, absent);

    // (the case, the operation, its request body)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a removal of an absent stream",
            "DeleteStream",
            json!({ "StreamName": absent }),
        ),
        (
            "a tag assignment on an absent stream",
            "AddTagsToStream",
            json!({ "StreamName": absent, "Tags": { "owner": "data" } }),
        ),
        (
            "a retention change on an absent stream",
            "IncreaseStreamRetentionPeriod",
            json!({
                "StreamName": absent,
                "RetentionPeriodHours": LONGER_RETENTION_HOURS,
            }),
        ),
        (
            "a tag assignment on an absent resource ARN",
            "TagResource",
            json!({ "ResourceARN": absent_arn, "Tags": { "owner": "data" } }),
        ),
        (
            "a policy attachment on an absent resource ARN",
            "PutResourcePolicy",
            json!({
                "ResourceARN": absent_arn,
                "Policy": policy_for(&absent_arn, "void-answers", "kinesis:GetRecords"),
            }),
        ),
    ];
    for (case, operation, body) in &rows {
        let (status, _, answered) = emulator.call_raw(operation, body).await;
        let shown = String::from_utf8_lossy(&answered).to_string();
        assert_eq!(
            status, 400,
            "case {case}: expected the modelled refusal of {operation}, got {status} with body \
             {shown:?}"
        );
        let parsed: Value = serde_json::from_slice(&answered).unwrap_or(Value::Null);
        assert!(
            parsed.get("__type").and_then(Value::as_str).is_some(),
            "case {case}: a refusal of {operation} names the failure in its envelope, got \
             {shown:?}"
        );
        let message = parsed
            .get("message")
            .or_else(|| parsed.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !message.is_empty(),
            "case {case}: a refusal of {operation} states why, got {shown:?}"
        );
    }
}
