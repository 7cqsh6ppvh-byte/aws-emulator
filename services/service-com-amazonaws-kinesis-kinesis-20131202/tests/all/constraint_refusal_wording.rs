// SPDX-License-Identifier: CC0-1.0

//! How this service states a request the MODEL's own constraints refuse, end to end over the
//! wire.
//!
//! RULE: a value one of the model's constraints does not admit is refused HTTP 400
//! `ValidationException` with AWS's envelope — `<N> validation error(s) detected: ` over one
//! clause per broken constraint — and a clause names the member's dotted path, the
//! requirement it failed, and the value AS SUBMITTED: in full, with nothing elided or
//! annotated. Three parts of that sentence are the service's own: a `@pattern` is quoted as
//! the front door PUBLISHES it — which for every expression but the consumer-ARN grammar is
//! without the `^`/`$` pair a model writes a whole-value match with, and with every
//! alternative the front door admits — an enumerated type's value set is listed in the order
//! the front door walks its own hash table of those values (neither the model's declaration
//! order nor lexicographic), and the clauses of the withheld members — the channel's NAME, the
//! channel's ARN, the stream filter of a channel listing and a stream's record distribution
//! strategy — state no value at all, while every other member's clause, a `ConsumerARN`
//! included, echoes what was submitted. A
//! collection is quoted as submitted, which for a collection the request carried NO element
//! in is the empty rendering of its kind (`[]` for a list, `{}` for a map).
//!
//! The recorded cases this was derived from are rows of the tables below (a channel
//! name outside its expression, a malformed resource ARN, an out-of-set stream mode, an
//! out-of-set billing commitment status, an out-of-set shard-level metric and an
//! over-long partition key); the other rows differ along what the rule generalises over —
//! which member carries the value, which constraint class it broke, which operation carried
//! it, how deep the member sits, how wide the value set it is outside is, how long the value
//! is, and how many clauses one refusal holds.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    shard_id, STREAM_MODE_ON_DEMAND, STREAM_MODE_PROVISIONED,
};

use crate::channel_lifecycle::{role_arn, stream_configuration};
use crate::stream_tags::{
    error_code, error_message, poll_until_active, stream_arn, Emulator, REGION,
};

/// The error code every constraint refusal of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// AWS's envelope around the clauses of ONE refusal.
pub(crate) fn envelope(clauses: &[&str]) -> String {
    match clauses {
        [only] => format!("1 validation error detected: {only}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// A `CreateChannel` request that is valid apart from the `ChannelName` it carries, so a
/// refusal of it holds exactly the one clause the case is about.
fn create_channel(name: &str) -> Value {
    json!({
        "ChannelName": name,
        "ServiceExecutionRoleARN": role_arn("channel-delivery"),
        "StreamConfigurationList": [stream_configuration(
            &stream_arn(REGION, "constraint-source"),
            "JSON",
            None,
        )],
    })
}

/// The one refusal `operation` answers `body` with: its code and its message.
async fn refusal(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> String {
    let (status, response) = emulator.call(operation, body).await;
    assert_eq!(
        status, 400,
        "case {case}: expected the constraint refusal, got {status} with body {response}"
    );
    assert_eq!(
        error_code(&response),
        VALIDATION_EXCEPTION,
        "case {case}: expected {VALIDATION_EXCEPTION}, got {response}"
    );
    error_message(&response)
}

/// A `@pattern` requirement is quoted as the expression the front door publishes for that
/// member — anchor-free where it publishes one so, and with the leading anchor where it
/// publishes one anchored — and the clause's value half follows the member it is about.
#[tokio::test]
async fn a_pattern_requirement_is_quoted_as_the_front_door_publishes_it() {
    let emulator = Emulator::new();
    let malformed_resource = format!(
        "arn:aws:kinesis:{REGION}:{}:stream/",
        engine::EMULATOR_ACCOUNT_ID
    );

    // (case, operation, body, the clause the refusal must carry). The expressions are the
    // model's own, with the anchors dropped: `smithy_query(query="shape",
    // shape="com.amazonaws.kinesis#<Shape>")` for ChannelName, ResourceARN, StreamARN,
    // ChannelARN and StreamName.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            // The channel's name is the one member whose clause states no value.
            "a channel name carrying spaces",
            "CreateChannel",
            create_channel("bad channel name!!"),
            "Value at 'channelName' failed to satisfy constraint: Member must satisfy regular \
             expression pattern: [a-zA-Z0-9_.-]+"
                .to_string(),
        ),
        (
            "a channel name carrying a slash",
            "CreateChannel",
            create_channel("channels/one"),
            "Value at 'channelName' failed to satisfy constraint: Member must satisfy regular \
             expression pattern: [a-zA-Z0-9_.-]+"
                .to_string(),
        ),
        (
            // The resource-ARN expression names every resource class the front door admits,
            // the queue class included, and the clause echoes the ARN that was sent.
            "a resource ARN with no resource name",
            "TagResource",
            json!({ "ResourceARN": malformed_resource, "Tags": { "k": "v" } }),
            format!(
                "Value '{malformed_resource}' at 'resourceARN' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: \
                 arn:aws.*:kinesis:.*:\\d{{12}}:.*(stream|channel|queue)/\\S+"
            ),
        ),
        (
            "a resource ARN that is no ARN at all",
            "UntagResource",
            json!({ "ResourceARN": "not-an-arn", "TagKeys": ["k"] }),
            "Value 'not-an-arn' at 'resourceARN' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: \
             arn:aws.*:kinesis:.*:\\d{12}:.*(stream|channel|queue)/\\S+"
                .to_string(),
        ),
        (
            "a stream ARN that is no ARN at all",
            "DescribeStream",
            json!({ "StreamARN": "stream/one" }),
            "Value 'stream/one' at 'streamARN' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: arn:aws.*:kinesis:.*:\\d{12}:stream/\\S+"
                .to_string(),
        ),
        (
            // The channel's ARN is withheld the same way the channel's name is: the clause
            // names the member and the requirement, and never the submitted identifier.
            "a channel ARN that is no ARN at all",
            "DeleteChannel",
            json!({ "ChannelARN": "channel-one" }),
            "Value at 'channelARN' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: arn:aws.*:kinesis:.*:\\d{12}:channel/\\S+"
                .to_string(),
        ),
        (
            // The consumer's ARN is the contrast: an ARN member outside the withheld set is
            // echoed like any other value, and the expression the front door publishes for it
            // keeps the leading anchor of the whole-value match.
            "a consumer ARN that is no ARN at all",
            "DeregisterStreamConsumer",
            json!({ "ConsumerARN": "consumer-one" }),
            "Value 'consumer-one' at 'consumerARN' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: \
             ^(arn):aws.*:kinesis:.*:\\d{12}:.*stream\\/[a-zA-Z0-9_.-]+\\/consumer\\/\
             [a-zA-Z0-9_.-]+:[0-9]+"
                .to_string(),
        ),
        (
            "a stream name carrying a space",
            "GetShardIterator",
            json!({
                "StreamName": "bad name",
                "ShardId": shard_id(0),
                "ShardIteratorType": "TRIM_HORIZON",
            }),
            "Value 'bad name' at 'streamName' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: [a-zA-Z0-9_.-]+"
                .to_string(),
        ),
    ];

    for (case, operation, body, clause) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the clause {clause:?}"
        );
    }
}

/// One row of the value-set table: a request whose enumerated member carries a value the type
/// does not declare, and the clause it earns.
struct OutOfSet {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The member's dotted path, as a clause names it.
    path: &'static str,
    /// The value the request sent, and `None` where the member's clause states none.
    value: Option<&'static str>,
    /// The value set as a clause must list it.
    listed: &'static str,
}

/// An enumerated type's value set is listed in AWS's order — the order the front door walks
/// its own hash table of those values — whatever order the model declares its members in, and
/// whichever member, operation and depth carries the value; and the clause's value half
/// follows the MEMBER, so the one enumerated member of the withheld set states none.
#[tokio::test]
async fn an_out_of_set_value_lists_the_value_set_in_aws_order() {
    let emulator = Emulator::new();
    let arn = stream_arn(REGION, "enum-order");

    // The sets the rows name are the model's own — `smithy_query(query="shape",
    // shape="com.amazonaws.kinesis#<Enum>")` declares StreamMode as [PROVISIONED, ON_DEMAND],
    // EncryptionType as [NONE, KMS], ShardIteratorType as [AT_SEQUENCE_NUMBER,
    // AFTER_SEQUENCE_NUMBER, TRIM_HORIZON, LATEST, AT_TIMESTAMP], ShardFilterType as
    // [AFTER_SHARD_ID, AT_TRIM_HORIZON, FROM_TRIM_HORIZON, AT_LATEST, AT_TIMESTAMP,
    // FROM_TIMESTAMP], MinimumThroughputBillingCommitmentInputStatus as [ENABLED, DISABLED],
    // RecordDistributionStrategy as [AUTO, USER_PARTITION_KEY] and ScalingType as
    // [UNIFORM_SCALING] — and are listed here in the one order the front door states, which
    // for two of them is the declaration's reverse and for two more is neither order.
    let rows: Vec<OutOfSet> = vec![
        OutOfSet {
            case: "a stream mode an update does not admit",
            operation: "UpdateStreamMode",
            body: json!({ "StreamARN": arn, "StreamModeDetails": { "StreamMode": "BOGUS_MODE" } }),
            path: "streamModeDetails.streamMode",
            value: Some("BOGUS_MODE"),
            listed: "[ON_DEMAND, PROVISIONED]",
        },
        OutOfSet {
            case: "a stream mode a create does not admit",
            operation: "CreateStream",
            body: json!({
                "StreamName": "enum-order",
                "StreamModeDetails": { "StreamMode": "on-demand" },
            }),
            path: "streamModeDetails.streamMode",
            value: Some("on-demand"),
            listed: "[ON_DEMAND, PROVISIONED]",
        },
        OutOfSet {
            case: "an encryption type nothing encrypts with",
            operation: "StopStreamEncryption",
            body: json!({
                "StreamARN": arn,
                "EncryptionType": "AES256",
                "KeyId": "alias/aws/kinesis",
            }),
            path: "encryptionType",
            value: Some("AES256"),
            listed: "[KMS, NONE]",
        },
        OutOfSet {
            case: "an iterator type naming no position",
            operation: "GetShardIterator",
            body: json!({
                "StreamName": "enum-order",
                "ShardId": shard_id(0),
                "ShardIteratorType": "SOMETIME",
            }),
            path: "shardIteratorType",
            value: Some("SOMETIME"),
            listed: "[AFTER_SEQUENCE_NUMBER, LATEST, AT_TIMESTAMP, AT_SEQUENCE_NUMBER, \
                     TRIM_HORIZON]",
        },
        OutOfSet {
            // A commitment status, two members deep, where the listing is the declaration's
            // reverse.
            case: "a billing commitment status nothing admits",
            operation: "UpdateAccountSettings",
            body: json!({ "MinimumThroughputBillingCommitment": { "Status": "NEGATIVE-1" } }),
            path: "minimumThroughputBillingCommitment.status",
            value: Some("NEGATIVE-1"),
            listed: "[ENABLED, DISABLED]",
        },
        OutOfSet {
            case: "a lowercased billing commitment status",
            operation: "UpdateAccountSettings",
            body: json!({ "MinimumThroughputBillingCommitment": { "Status": "enabled" } }),
            path: "minimumThroughputBillingCommitment.status",
            value: Some("enabled"),
            listed: "[ENABLED, DISABLED]",
        },
        OutOfSet {
            // The widest set a nested member of this service carries, and the one whose
            // listing two pairs of its values decide between themselves.
            case: "a shard filter naming no shard class",
            operation: "ListShards",
            body: json!({ "StreamName": "enum-order", "ShardFilter": { "Type": "AT_SOME_SHARD" } }),
            path: "shardFilter.type",
            value: Some("AT_SOME_SHARD"),
            listed: "[FROM_TIMESTAMP, AT_TIMESTAMP, AT_TRIM_HORIZON, AT_LATEST, \
                     FROM_TRIM_HORIZON, AFTER_SHARD_ID]",
        },
        OutOfSet {
            // The one enumerated member of the withheld set: the listing is the same and the
            // clause states no value.
            case: "a distribution strategy nothing distributes by",
            operation: "UpdateStreamRecordDistributionStrategy",
            body: json!({
                "StreamARN": stream_arn(REGION, "enum-order"),
                "RecordDistributionStrategy": "RANDOM",
            }),
            path: "recordDistributionStrategy",
            value: None,
            listed: "[AUTO, USER_PARTITION_KEY]",
        },
        OutOfSet {
            // A set of ONE value is listed as the one value, there being nothing to order.
            case: "a scaling type nothing scales by",
            operation: "UpdateShardCount",
            body: json!({
                "StreamName": "enum-order",
                "TargetShardCount": 2,
                "ScalingType": "NON_UNIFORM_SCALING",
            }),
            path: "scalingType",
            value: Some("NON_UNIFORM_SCALING"),
            listed: "[UNIFORM_SCALING]",
        },
    ];

    for row in rows {
        let OutOfSet {
            case,
            operation,
            body,
            path,
            value,
            listed,
        } = row;
        let message = refusal(&emulator, case, operation, &body).await;
        let subject = match value {
            Some(value) => format!("Value '{value}' at '{path}'"),
            None => format!("Value at '{path}'"),
        };
        let clause = format!(
            "{subject} failed to satisfy constraint: Member must satisfy enum value set: \
             {listed}"
        );
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the value set listed as {listed:?}"
        );
    }
}

/// MetricsName's value set, as a clause nested at the list member states it. The model
/// declares it [IncomingBytes, IncomingRecords, OutgoingBytes, OutgoingRecords,
/// WriteProvisionedThroughputExceeded, ReadProvisionedThroughputExceeded,
/// IteratorAgeMilliseconds, ALL] (`smithy_query(query="shape",
/// shape="com.amazonaws.kinesis#MetricsName")`); this is that set in the order the front door
/// lists one — the widest set this service carries, and neither of the two orders a model
/// offers.
const METRICS_SET: &str = "[ALL, IteratorAgeMilliseconds, IncomingBytes, \
                           WriteProvisionedThroughputExceeded, OutgoingRecords, \
                           ReadProvisionedThroughputExceeded, IncomingRecords, OutgoingBytes]";

/// A constraint broken by an ELEMENT of a list member is stated AT THAT MEMBER: the whole
/// list the request carried as the value, the member's own unindexed path, and the ELEMENT
/// SHAPE'S WHOLE declared constraint set nested inside `Member must satisfy constraint:
/// [ … ]` — one clause however many elements offended and however many of an element's
/// constraints they broke.
///
/// The rows differ along what the rule generalises over: which list member carries the
/// elements, which operation carried it, which constraint class the elements broke, how many
/// of them offended, and where in the list they sat.
#[tokio::test]
async fn a_broken_element_is_stated_at_the_list_member_it_sat_in() {
    let emulator = Emulator::new();

    // TagKey is modelled `len 1..128` (`smithy_query(query="shape",
    // shape="com.amazonaws.kinesis#TagKeyList")` -> member TagKey), so the set nested for a
    // tag-key list is those two bounds, the maximum first.
    const TAG_KEY_SET: &str = "Member must have length less than or equal to 128, Member must \
                               have length greater than or equal to 1";
    let long_key = "k".repeat(129);
    let metrics_set = format!("Member must satisfy enum value set: {METRICS_SET}");

    // (case, operation, body, member path, the list as the clause quotes it, the nested set).
    let rows: Vec<(&str, &str, Value, &str, String, &str)> = vec![
        (
            "a metric enhanced monitoring does not report",
            "EnableEnhancedMonitoring",
            json!({ "StreamName": "element-clause", "ShardLevelMetrics": ["NotARealMetric"] }),
            "shardLevelMetrics",
            "[NotARealMetric]".to_string(),
            metrics_set.as_str(),
        ),
        (
            "a metric enhanced monitoring cannot drop",
            "DisableEnhancedMonitoring",
            json!({ "StreamName": "element-clause", "ShardLevelMetrics": ["NotARealMetric"] }),
            "shardLevelMetrics",
            "[NotARealMetric]".to_string(),
            metrics_set.as_str(),
        ),
        (
            // One offending element among accepted ones: the clause quotes the WHOLE list,
            // in the order the request carried it.
            "an unknown metric after an accepted one",
            "EnableEnhancedMonitoring",
            json!({
                "StreamName": "element-clause",
                "ShardLevelMetrics": ["IncomingBytes", "NotAMetric"],
            }),
            "shardLevelMetrics",
            "[IncomingBytes, NotAMetric]".to_string(),
            metrics_set.as_str(),
        ),
        (
            // TWO offending elements are ONE validation error about one member.
            "two unknown metrics",
            "DisableEnhancedMonitoring",
            json!({
                "StreamName": "element-clause",
                "ShardLevelMetrics": ["NotAMetric", "AlsoNotAMetric"],
            }),
            "shardLevelMetrics",
            "[NotAMetric, AlsoNotAMetric]".to_string(),
            metrics_set.as_str(),
        ),
        (
            // Another member, another operation and another constraint class: a tag key
            // outside the length its element shape declares.
            "a tag key past its length",
            "RemoveTagsFromStream",
            json!({ "StreamName": "element-clause", "TagKeys": [long_key.clone()] }),
            "tagKeys",
            format!("[{long_key}]"),
            TAG_KEY_SET,
        ),
        (
            "an empty tag key beside a good one",
            "UntagResource",
            json!({
                "ResourceARN": stream_arn(REGION, "element-clause"),
                "TagKeys": ["keep", ""],
            }),
            "tagKeys",
            "[keep, ]".to_string(),
            TAG_KEY_SET,
        ),
    ];

    for (case, operation, body, path, list, set) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        let clause = format!(
            "Value '{list}' at '{path}' failed to satisfy constraint: Member must satisfy \
             constraint: [{set}]"
        );
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the clause {clause:?}, got {message:?}"
        );
    }
}

/// A `@length` requirement echoes the value the request carried IN FULL: however long the
/// value is, the clause quotes those bytes and nothing else — no prefix, no byte count.
#[tokio::test]
async fn a_length_requirement_echoes_the_whole_submitted_value() {
    let emulator = Emulator::new();

    // The `@length` maxima the rows break, from the model
    // (`smithy_query(query="shape", shape="com.amazonaws.kinesis#PartitionKey")` -> 1..256,
    // `StreamName` -> 1..128).
    const PARTITION_KEY_MAX: usize = 256;
    const STREAM_NAME_MAX: usize = 128;

    // One character past the bound, well past it, and far enough past it that the
    // framework's own rendering of the value would have been shortened several times over.
    let overshoots = [1usize, 2, 44, 768];
    for overshoot in overshoots {
        let key = "k".repeat(PARTITION_KEY_MAX + overshoot);
        let case = format!("a partition key of {} characters", key.len());
        let message = refusal(
            &emulator,
            &case,
            "PutRecord",
            &json!({
                "StreamName": "echoed-values",
                "PartitionKey": key.clone(),
                "Data": aws_smithy_types::base64::encode("x"),
            }),
        )
        .await;
        let clause = format!(
            "Value '{key}' at 'partitionKey' failed to satisfy constraint: Member must have \
             length less than or equal to {PARTITION_KEY_MAX}"
        );
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the whole key echoed, got {message:?}"
        );

        // The same rule inside a batch, where the member sits at a position of a list.
        let message = refusal(
            &emulator,
            &case,
            "PutRecords",
            &json!({
                "StreamName": "echoed-values",
                "Records": [{
                    "PartitionKey": key.clone(),
                    "Data": aws_smithy_types::base64::encode("x"),
                }],
            }),
        )
        .await;
        let clause = format!(
            "Value '{key}' at 'records.1.member.partitionKey' failed to satisfy constraint: \
             Member must have length less than or equal to {PARTITION_KEY_MAX}"
        );
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the whole key echoed inside the batch, got {message:?}"
        );

        // And on another member of another operation, so the rule is the service's and not
        // one member's.
        let name = "n".repeat(STREAM_NAME_MAX + overshoot);
        let case = format!("a stream name of {} characters", name.len());
        let message = refusal(
            &emulator,
            &case,
            "DescribeStreamSummary",
            &json!({ "StreamName": name.clone() }),
        )
        .await;
        let clause = format!(
            "Value '{name}' at 'streamName' failed to satisfy constraint: Member must have \
             length less than or equal to {STREAM_NAME_MAX}"
        );
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the whole name echoed, got {message:?}"
        );
    }
}

/// A request breaking TWO constraints is one refusal carrying both clauses, counted in
/// AWS's envelope.
#[tokio::test]
async fn a_request_breaking_two_constraints_states_both_clauses() {
    let emulator = Emulator::new();
    let message = refusal(
        &emulator,
        "two broken members",
        "GetShardIterator",
        &json!({
            "StreamName": "two clauses",
            "ShardId": shard_id(0),
            "ShardIteratorType": "SOMETIME",
        }),
    )
    .await;
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case two broken members: expected both clauses counted, got {message:?}"
    );
    for clause in [
        "Value 'two clauses' at 'streamName' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: [a-zA-Z0-9_.-]+",
        "Value 'SOMETIME' at 'shardIteratorType' failed to satisfy constraint: Member must \
         satisfy enum value set: [AFTER_SEQUENCE_NUMBER, LATEST, AT_TIMESTAMP, \
         AT_SEQUENCE_NUMBER, TRIM_HORIZON]",
    ] {
        assert!(
            message.contains(clause),
            "case two broken members: expected the clause {clause:?}, got {message:?}"
        );
    }
}

/// A clause about a COLLECTION the request carried no element in QUOTES that collection — the
/// empty rendering `[]` for a list, `{}` for a map — because which half a clause states follows
/// the MEMBER, and the only members of this service whose clause withholds a value are the
/// channel's name, the channel's ARN and a channel listing's stream filter, whatever the
/// constraint class or the kind of shape.
///
/// The rows differ along what the rule generalises over: whether the collection is a list or a
/// map, what its elements are (structures, strings, enumerated values), which member carries
/// it, which operation carried it, where the member sits in the request, and whether that
/// member is one of the withheld ones. The contrast at the end is a collection WITH elements
/// breaking the same `@length` class, which is quoted from the elements it holds.
#[tokio::test]
async fn an_empty_collection_is_quoted_unless_its_member_withholds_its_value() {
    let emulator = Emulator::new();
    let resource = stream_arn(REGION, "empty-collection");

    // Every collection below is modelled with a `@length` minimum of 1
    // (`smithy_query(query="shape",shape="com.amazonaws.kinesis#<Shape>")` for
    // StreamFilterList, QueueStreamFilterList, TagKeyList, PutRecordsRequestEntryList,
    // MetricsNameList and TagMap).
    const MINIMUM: &str = "Member must have length greater than or equal to 1";

    // (case, operation, body, the member path the clause names, the value half it states).
    let rows: Vec<(&str, &str, Value, &str, &str)> = vec![
        (
            // `streamFilter` is one of the members this front door withholds the value of, so
            // its clause names the member and the requirement alone.
            "an empty channel-listing stream filter",
            "ListChannels",
            json!({ "StreamFilter": [] }),
            "streamFilter",
            "Value at",
        ),
        (
            "an empty queue-listing stream filter",
            "ListQueues",
            json!({ "StreamFilter": [] }),
            "streamFilter",
            "Value at",
        ),
        (
            "an empty tag-key list",
            "RemoveTagsFromStream",
            json!({ "StreamName": "empty-collection", "TagKeys": [] }),
            "tagKeys",
            "Value '[]' at",
        ),
        (
            "an empty tag-key list on the resource family",
            "UntagResource",
            json!({ "ResourceARN": resource.clone(), "TagKeys": [] }),
            "tagKeys",
            "Value '[]' at",
        ),
        (
            "an empty batch of records",
            "PutRecords",
            json!({ "StreamName": "empty-collection", "Records": [] }),
            "records",
            "Value '[]' at",
        ),
        (
            "an empty metric list",
            "EnableEnhancedMonitoring",
            json!({ "StreamName": "empty-collection", "ShardLevelMetrics": [] }),
            "shardLevelMetrics",
            "Value '[]' at",
        ),
        (
            "an empty metric list on the drop",
            "DisableEnhancedMonitoring",
            json!({ "StreamName": "empty-collection", "ShardLevelMetrics": [] }),
            "shardLevelMetrics",
            "Value '[]' at",
        ),
        (
            // A MAP rather than a list: the same rule over the other kind of collection,
            // whose empty rendering is `{}`.
            "an empty tag map",
            "AddTagsToStream",
            json!({ "StreamName": "empty-collection", "Tags": {} }),
            "tags",
            "Value '{}' at",
        ),
        (
            "an empty tag map on the resource family",
            "TagResource",
            json!({ "ResourceARN": resource.clone(), "Tags": {} }),
            "tags",
            "Value '{}' at",
        ),
    ];

    for (case, operation, body, path, value) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        let clause = format!("{value} '{path}' failed to satisfy constraint: {MINIMUM}");
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case:?}: expected the clause {clause:?}, got {message:?}"
        );
    }

    // The contrast: a list WITH elements that breaks the same class of `@length` IS quoted,
    // in the order the request carried it. `TagKeyList` is modelled `len 1..50`.
    const TAG_KEYS_MAX: usize = 50;
    let keys: Vec<String> = (0..=TAG_KEYS_MAX).map(|index| format!("k{index}")).collect();
    let case = "a tag-key list one past its maximum";
    let message = refusal(
        &emulator,
        case,
        "RemoveTagsFromStream",
        &json!({ "StreamName": "empty-collection", "TagKeys": keys.clone() }),
    )
    .await;
    let clause = format!(
        "Value '[{}]' at 'tagKeys' failed to satisfy constraint: Member must have length less \
         than or equal to {TAG_KEYS_MAX}",
        keys.join(", ")
    );
    assert_eq!(
        message,
        envelope(&[clause.as_str()]),
        "case {case:?}: expected the list quoted whole, got {message:?}"
    );
}

/// The value set of `MetricsName`, in the order the model declares it
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#MetricsName")`): the seven
/// shard-level metrics a stream can enhance, then the catch-all standing for all of them.
const METRICS_NAME_VALUES: [&str; 8] = [
    "IncomingBytes",
    "IncomingRecords",
    "OutgoingBytes",
    "OutgoingRecords",
    "WriteProvisionedThroughputExceeded",
    "ReadProvisionedThroughputExceeded",
    "IteratorAgeMilliseconds",
    "ALL",
];

/// The `@length` minimum `MetricsNameList` declares
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#MetricsNameList")` -> len 1..7).
const METRICS_LIST_MIN: usize = 1;

/// The `@length` maximum of that same list, which is one short of the value set above: a
/// request may name every metric individually, or the catch-all, but not both.
const METRICS_LIST_MAX: usize = 7;

/// The metrics a response member carries, sorted, so two reports of one set compare whatever
/// order each states it in. The list itself is read by the suite that owns that reading
/// ([`crate::enhanced_monitoring::metric_list`]).
fn sorted_metrics(case: &str, response: &Value, member: &str) -> Vec<String> {
    let mut metrics = crate::enhanced_monitoring::metric_list(case, response, member);
    metrics.sort();
    metrics
}

/// The enhanced set a read of `stream` reports, sorted, through that same suite's reader.
async fn stored_metrics(emulator: &Emulator, case: &str, stream: &str) -> Vec<String> {
    let mut metrics = crate::enhanced_monitoring::summarised_metrics(emulator, case, stream).await;
    metrics.sort();
    metrics
}

/// A collection member's own `@length` decides between a SERVED call and a refusal at each of
/// its published bounds, and a refusal states the collection the request CARRIED — its
/// elements between brackets, `[]` for the one that carried no element — at the member's own
/// wire path, beside the bound the model declares.
///
/// The rows walk the shard-level metric list over both published bounds of its `@length` and
/// one size past each, on the operation that adds metrics and the one that drops them: a size
/// inside the bounds is served and written — reported as the set it replaced beside the set it
/// left behind, and read back through `DescribeStreamSummary` — and each size outside them is
/// refused with the value-bearing clause, whichever bound it broke. The empty list is restated
/// here, where the preceding rows have left a set behind, so the refusal is also shown to
/// change nothing. Which HALF a clause states
/// follows the member rather than the constraint class, the size or the kind of shape, and the
/// members whose clause withholds the value are the contrast rows of
/// [`an_empty_collection_is_quoted_unless_its_member_withholds_its_value`].
#[tokio::test]
async fn each_published_bound_of_the_metric_list_decides_and_a_refusal_quotes_the_list() {
    let emulator = Emulator::new();

    // One stream per operation, so the served rows of one do not read what the other wrote.
    // Both creates are issued before either is waited on, so the two run their activation
    // together.
    const ADDS: &str = "metric-bounds-enable";
    const DROPS: &str = "metric-bounds-disable";
    let streams = [
        ("EnableEnhancedMonitoring", ADDS),
        ("DisableEnhancedMonitoring", DROPS),
    ];
    for (_, stream) in streams {
        emulator
            .ok(
                stream,
                "CreateStream",
                &json!({ "StreamName": stream, "ShardCount": 1 }),
            )
            .await;
    }
    for (_, stream) in streams {
        poll_until_active(&emulator, stream, stream).await;
    }

    let at_minimum = &METRICS_NAME_VALUES[..METRICS_LIST_MIN];
    let at_maximum = &METRICS_NAME_VALUES[..METRICS_LIST_MAX];
    let past_maximum = &METRICS_NAME_VALUES[..METRICS_LIST_MAX + 1];

    for (operation, stream) in streams {
        // What the stream carries as the rows are applied: the adding call stores the union of
        // what it named with what was there, and the dropping call leaves what it did not
        // name. A freshly created stream enhances no metric, so the dropping rows are given
        // something to drop first — through the adding operation, over the wire — and each of
        // them is then observed as a removal rather than as a no-op on an empty set.
        let adds = operation == "EnableEnhancedMonitoring";
        let mut enhanced: BTreeSet<String> = BTreeSet::new();
        if !adds {
            let case = format!("the set {operation} is given to drop");
            emulator
                .ok(
                    &case,
                    "EnableEnhancedMonitoring",
                    &json!({ "StreamName": stream, "ShardLevelMetrics": at_maximum }),
                )
                .await;
            enhanced.extend(at_maximum.iter().map(|metric| (*metric).to_string()));
            assert_eq!(
                stored_metrics(&emulator, &case, stream).await,
                enhanced.iter().cloned().collect::<Vec<String>>(),
                "case {case}: expected the seeded set to be stored"
            );
        }

        // Each published bound is served: the list is inside the member's `@length`, so the
        // call reaches the handler, reports the set it replaced beside the set it stored, and
        // persists the latter.
        for metrics in [at_minimum, at_maximum] {
            let case = format!("{operation} naming {} metrics", metrics.len());
            let replaced: Vec<String> = enhanced.iter().cloned().collect();
            let served = emulator
                .ok(
                    &case,
                    operation,
                    &json!({ "StreamName": stream, "ShardLevelMetrics": metrics }),
                )
                .await;
            assert_eq!(
                sorted_metrics(&case, &served, "CurrentShardLevelMetrics"),
                replaced,
                "case {case}: expected the set the call replaced, got {served}"
            );
            for metric in metrics {
                if adds {
                    enhanced.insert((*metric).to_string());
                } else {
                    enhanced.remove(*metric);
                }
            }
            let stored: Vec<String> = enhanced.iter().cloned().collect();
            assert_eq!(
                sorted_metrics(&case, &served, "DesiredShardLevelMetrics"),
                stored,
                "case {case}: expected the set the call left behind, got {served}"
            );
            // And that is what a read of the stream reports, after THIS row rather than only
            // at the end of the walk: the row that drops one metric of a seeded set is
            // observed on the six it leaves standing.
            assert_eq!(
                stored_metrics(&emulator, &case, stream).await,
                stored,
                "case {case}: expected the stream to report the set the call stored"
            );
        }

        // One size past each bound is refused, quoting the list the request carried whole.
        let outside: [(&[&str], String); 2] = [
            (
                &[],
                format!(
                    "Member must have length greater than or equal to {METRICS_LIST_MIN}"
                ),
            ),
            (
                past_maximum,
                format!("Member must have length less than or equal to {METRICS_LIST_MAX}"),
            ),
        ];
        for (metrics, requirement) in outside {
            let case = format!("{operation} naming {} metrics", metrics.len());
            let message = refusal(
                &emulator,
                &case,
                operation,
                &json!({ "StreamName": stream, "ShardLevelMetrics": metrics }),
            )
            .await;
            let clause = format!(
                "Value '[{}]' at 'shardLevelMetrics' failed to satisfy constraint: {requirement}",
                metrics.join(", ")
            );
            assert_eq!(
                message,
                envelope(&[clause.as_str()]),
                "case {case}: expected the clause {clause:?}, got {message:?}"
            );
        }

        // And the refusals wrote nothing: the stream still reports what the served rows left
        // behind, which is what every later read of it answers.
        let case = format!("the enhanced set {operation} left behind");
        let stored: Vec<String> = enhanced.iter().cloned().collect();
        assert_eq!(
            stored_metrics(&emulator, &case, stream).await,
            stored,
            "case {case}: expected the metrics the served calls stored"
        );
    }
}

/// A request every constraint admits is SERVED: the wrapper that words a refusal refuses
/// nothing the model's own walk accepts.
#[tokio::test]
async fn a_request_inside_every_constraint_is_served() {
    let emulator = Emulator::new();
    for (case, mode) in [
        ("provisioned", STREAM_MODE_PROVISIONED),
        ("on-demand", STREAM_MODE_ON_DEMAND),
    ] {
        let name = format!("served-{case}");
        let mut body = json!({
            "StreamName": name.clone(),
            "StreamModeDetails": { "StreamMode": mode },
        });
        if mode == STREAM_MODE_PROVISIONED {
            body["ShardCount"] = json!(1);
        }
        emulator.ok(case, "CreateStream", &body).await;
        let summary = emulator
            .ok(case, "DescribeStreamSummary", &json!({ "StreamName": name }))
            .await;
        assert_eq!(
            summary["StreamDescriptionSummary"]["StreamModeDetails"]["StreamMode"],
            json!(mode),
            "case {case}: expected the create to be served and read back, got {summary}"
        );
    }
}
