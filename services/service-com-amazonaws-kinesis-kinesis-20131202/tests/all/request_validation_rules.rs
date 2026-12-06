// SPDX-License-Identifier: CC0-1.0

//! What this service states about a request its own MODEL refuses, and the two runtime rules
//! its tag writes apply, end to end over the wire.
//!
//! RULES, each over a SET of inputs rather than the one recorded case:
//!
//! 1. the `@pattern` a clause quotes is the expression the front door PUBLISHES for the
//!    member's target shape — reproduced as published, which for the two numeric grammars of
//!    this model (`SequenceNumber`, `HashKey`) is the model's own text with the `^`/`$` pair
//!    included, and for every expression published anchor-free is that text without the pair;
//! 2. the clauses of ONE member are stated expression-first: the expression the value has to
//!    match before that member's length bounds, whichever of them the walk found first;
//! 3. a constraint one of a MAP's VALUES broke is stated at the MAP MEMBER, quoting the map
//!    the request carried and listing the value shape's whole declared set, so one offending
//!    map is ONE validation error;
//! 4. a tag KEY outside the length `TagKey` declares is refused — the one constrained leaf no
//!    boundary walk reports — and nothing of the assignment is stored;
//! 5. a clause about a value with no TEXT rendering (a blob) and about a member this front
//!    door withholds states NO value at all, while every other member's clause echoes what
//!    was submitted IN FULL, however long it is;
//! 6. an identifier that is no ARN of any resource this service holds is refused by its
//!    FORMAT, ahead of every lookup, which is a different answer from "no such resource";
//! 7. `DescribeStream`'s `ExclusiveStartShardId` is an exclusive CURSOR into shard-id order,
//!    not a reference to a shard, so a value naming no shard of the stream is served;
//! 8. a tag assignment past the per-resource ceiling names the resource and the account.
//!
//! The recorded cases these were derived from are rows of the tables below; the other rows
//! differ along what each rule generalises over — which member carries the value, which shape
//! it targets, which operation carried it, how deep the member sits, how long the value is,
//! how many clauses one refusal holds, and how many entries of one map are at fault.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    shard_id, tag_ceiling_message, MAX_STREAM_TAGS,
};

use crate::channel_lifecycle::{dead_letter_queue, role_arn, storage_configuration};
use crate::constraint_refusal_wording::envelope;
use crate::stream_tags::{
    error_code, error_message, poll_until_active, stream_arn, Emulator, REGION,
};

/// The error code every constraint refusal of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The code a refusal of a parameter that "exceeds its restrictions, is not supported, or
/// can't be used" carries.
const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// The `@length` maximum of `TagKey`, in characters
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")` -> key `TagKey`,
/// `@length min 1 max 128`).
const TAG_KEY_MAX: usize = 128;

/// The `@length` maximum of `TagValue` (same call -> value `TagValue`, `@length min 0 max
/// 256`).
const TAG_VALUE_MAX: usize = 256;

/// The `@length` maximum of `NextToken`
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#NextToken")` -> `@length min 1
/// max 1048576`).
const NEXT_TOKEN_MAX: usize = 1_048_576;

/// The `@length` maximum of `Data`, in bytes
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#Data")` -> `@length min 0 max
/// 10485760`).
const DATA_MAX: usize = 10_485_760;

/// The `@length` maximum of `ErrorOutputPrefix`
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#ErrorOutputPrefix")` -> `@length
/// max 512`).
const ERROR_OUTPUT_PREFIX_MAX: usize = 512;

/// The expression `SequenceNumber` values have to match, as a clause of this service quotes
/// one: the model's own text, anchors included
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#SequenceNumber")`).
const SEQUENCE_NUMBER_PATTERN: &str = r"^(0|([1-9]\d{0,128}))$";

/// The expression `HashKey` values have to match, quoted the same way
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#HashKey")`).
const HASH_KEY_PATTERN: &str = r"^(0|([1-9]\d{0,38}))$";

/// The expression `StreamName`, `ShardId` and the other name shapes have to match, which this
/// front door publishes WITHOUT the whole-value pair
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#StreamName")` ->
/// `^[a-zA-Z0-9_.-]+$`).
const NAME_PATTERN: &str = "[a-zA-Z0-9_.-]+";

/// The clause a member whose value is echoed earns.
fn echoed(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The clause a member whose value is stated NOWHERE earns.
fn valueless(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value outside its member's `@pattern` failed.
fn outside_the_expression(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// The requirement a value longer than its member's `@length` maximum failed.
fn above_the_ceiling(maximum: usize) -> String {
    format!("Member must have length less than or equal to {maximum}")
}

/// The requirement a value shorter than its member's `@length` minimum failed.
fn below_the_floor(minimum: usize) -> String {
    format!("Member must have length greater than or equal to {minimum}")
}

/// The message `operation` refuses `body` with under `code`, once the status is the 400 a
/// client error earns.
async fn refusal_under(
    emulator: &Emulator,
    case: &str,
    code: &str,
    operation: &str,
    body: &Value,
) -> String {
    let (status, response) = emulator.call(operation, body).await;
    assert_eq!(
        status, 400,
        "case {case}: expected the refusal, got {status} with body {response}"
    );
    assert_eq!(
        error_code(&response),
        code,
        "case {case}: expected {code}, got {response}"
    );
    error_message(&response)
}

/// [`refusal_under`] for the constraint envelope every modelled constraint earns.
async fn refusal(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> String {
    refusal_under(emulator, case, VALIDATION_EXCEPTION, operation, body).await
}

/// A `Data` blob of `bytes` bytes, base64 as the wire carries one.
fn data_of(bytes: usize) -> String {
    aws_smithy_types::base64::encode(&vec![b'x'; bytes][..])
}

/// A `PutRecord` body that is valid apart from the members `with` names.
fn put_record(with: &[(&str, Value)]) -> Value {
    let mut body = json!({
        "StreamName": "constraint-rules",
        "PartitionKey": "p",
        "Data": data_of(1),
    });
    for (member, value) in with {
        body[*member] = value.clone();
    }
    body
}

/// A `CreateChannel` body that is valid apart from the destination and the tags given.
fn create_channel(name: &str, dead_letter: Option<Value>, tags: Option<Value>) -> Value {
    let mut destination = json!({
        "StorageConfiguration": storage_configuration("constraint-rules-destination"),
    });
    if let Some(queue) = dead_letter {
        destination["DeadLetterQueueS3Configuration"] = queue;
    }
    let mut body = json!({
        "ChannelName": name,
        "ServiceExecutionRoleARN": role_arn("channel-delivery"),
        "StreamConfigurationList": [{
            "StreamARN": stream_arn(REGION, "constraint-rules-source"),
            "RecordConfiguration": { "RecordFormatType": "JSON" },
        }],
        "S3DestinationConfiguration": destination,
    });
    if let Some(tags) = tags {
        body["Tags"] = tags;
    }
    body
}

/// RULE 1: a clause quotes the expression the front door publishes for the member's SHAPE —
/// both anchors for the two numeric grammars, no anchors for a name — whichever member,
/// operation and depth carried the value.
#[tokio::test]
async fn an_expression_is_quoted_as_published_for_the_shape_it_belongs_to() {
    let emulator = Emulator::new();

    // (case, operation, body, the clause the refusal must carry). A value with a LEADING ZERO
    // is outside both numeric grammars and inside no other constraint, so each row holds
    // exactly the one clause its member earns.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a zero-padded starting sequence number",
            "GetShardIterator",
            json!({
                "StreamName": "constraint-rules",
                "ShardId": shard_id(0),
                "ShardIteratorType": "AT_SEQUENCE_NUMBER",
                "StartingSequenceNumber": "0491796559761131000000000000000000",
            }),
            echoed(
                "0491796559761131000000000000000000",
                "startingSequenceNumber",
                &outside_the_expression(SEQUENCE_NUMBER_PATTERN),
            ),
        ),
        (
            "a malformed sequence number for ordering",
            "PutRecord",
            put_record(&[("SequenceNumberForOrdering", json!("01"))]),
            echoed(
                "01",
                "sequenceNumberForOrdering",
                &outside_the_expression(SEQUENCE_NUMBER_PATTERN),
            ),
        ),
        (
            "an explicit hash key off the grammar",
            "PutRecord",
            put_record(&[("ExplicitHashKey", json!("0042"))]),
            echoed(
                "0042",
                "explicitHashKey",
                &outside_the_expression(HASH_KEY_PATTERN),
            ),
        ),
        (
            // Inside a BATCH, where the member sits at a position of a list: the clause names
            // the position and quotes the same expression.
            "a hexadecimal explicit hash key inside a batch",
            "PutRecords",
            json!({
                "StreamName": "constraint-rules",
                "Records": [
                    { "PartitionKey": "p", "Data": data_of(1) },
                    { "PartitionKey": "p", "Data": data_of(1), "ExplicitHashKey": "0x10" },
                ],
            }),
            echoed(
                "0x10",
                "records.2.member.explicitHashKey",
                &outside_the_expression(HASH_KEY_PATTERN),
            ),
        ),
        (
            // A member the recorded cases did not cite, targeting the same shape: the rule is
            // the SHAPE's and not one member's.
            "a zero-padded new starting hash key",
            "SplitShard",
            json!({
                "StreamName": "constraint-rules",
                "ShardToSplit": shard_id(0),
                "NewStartingHashKey": "007",
            }),
            echoed(
                "007",
                "newStartingHashKey",
                &outside_the_expression(HASH_KEY_PATTERN),
            ),
        ),
        (
            // The contrast: an expression this front door publishes anchor-free keeps the
            // model's text without the pair.
            "a stream name carrying a space",
            "DescribeStreamSummary",
            json!({ "StreamName": "bad name" }),
            echoed(
                "bad name",
                "streamName",
                &outside_the_expression(NAME_PATTERN),
            ),
        ),
    ];

    for (case, operation, body, clause) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case}: expected the clause {clause:?}, got {message:?}"
        );
    }
}

/// RULE 2: the clauses of one member run expression first, then its length bounds — whichever
/// of them the validating walk reached first — and the members stay where the walk found them.
#[tokio::test]
async fn the_clauses_of_one_member_state_its_expression_first() {
    let emulator = Emulator::new();
    let long_id = "9".repeat(TAG_KEY_MAX + 1);

    // (case, operation, body, the clauses the refusal must carry IN ORDER).
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            "an empty stream name, which breaks the expression and the floor",
            "AddTagsToStream",
            json!({ "StreamName": "", "Tags": { "edge": "x" } }),
            vec![
                echoed("", "streamName", &outside_the_expression(NAME_PATTERN)),
                echoed("", "streamName", &below_the_floor(1)),
            ],
        ),
        (
            "an empty exclusive start shard id",
            "DescribeStream",
            json!({ "StreamName": "constraint-rules", "ExclusiveStartShardId": "" }),
            vec![
                echoed(
                    "",
                    "exclusiveStartShardId",
                    &outside_the_expression(NAME_PATTERN),
                ),
                echoed("", "exclusiveStartShardId", &below_the_floor(1)),
            ],
        ),
        (
            "an empty shard id",
            "GetShardIterator",
            json!({
                "StreamName": "constraint-rules",
                "ShardId": "",
                "ShardIteratorType": "LATEST",
            }),
            vec![
                echoed("", "shardId", &outside_the_expression(NAME_PATTERN)),
                echoed("", "shardId", &below_the_floor(1)),
            ],
        ),
        (
            // One requirement alone: a value inside the expression and past the ceiling earns
            // the one clause, so the order rule changes nothing about it.
            "an exclusive start shard id one character past the maximum",
            "DescribeStream",
            json!({
                "StreamName": "constraint-rules",
                "ExclusiveStartShardId": long_id.clone(),
            }),
            vec![echoed(
                &long_id,
                "exclusiveStartShardId",
                &above_the_ceiling(TAG_KEY_MAX),
            )],
        ),
    ];

    for (case, operation, body, clauses) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        let expected = envelope(
            &clauses
                .iter()
                .map(String::as_str)
                .collect::<Vec<&str>>(),
        );
        assert_eq!(
            message, expected,
            "case {case}: expected {expected:?}, got {message:?}"
        );
    }
}

/// RULE 3: a constraint one of a map's VALUES broke is stated at the MAP member, quoting the
/// map the request carried and listing the value shape's whole set — one clause however many
/// entries are at fault, and whichever operation carried the map.
#[tokio::test]
async fn a_broken_tag_value_is_stated_once_at_the_map_member() {
    let emulator = Emulator::new();
    // The set a clause nests at a `TagMap` member: the value shape's bounds in the order a
    // clause states them (`TagValue` is `@length 0..256`).
    let value_set = format!(
        "Map value must satisfy constraint: [{}, {}]",
        above_the_ceiling(TAG_VALUE_MAX),
        below_the_floor(0)
    );
    let one_over = "b".repeat(TAG_VALUE_MAX + 1);
    let far_over = "c".repeat(4 * TAG_VALUE_MAX);

    // (case, operation, the tag map, the map as the clause quotes it). The rows differ along
    // how far past the bound the value is, how many entries are at fault, and which operation
    // carries the map.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "one value one character past the maximum",
            "AddTagsToStream",
            json!({ "note": one_over.clone() }),
            format!("{{note={one_over}}}"),
        ),
        (
            "one value far past it",
            "TagResource",
            json!({ "note": far_over.clone() }),
            format!("{{note={far_over}}}"),
        ),
        (
            // TWO offending entries, and a third inside the bound: still ONE validation
            // error, quoting the whole map.
            "two values past the maximum beside one inside it",
            "CreateStream",
            json!({ "a": one_over.clone(), "b": far_over.clone(), "c": "ok" }),
            format!("{{a={one_over}, b={far_over}, c=ok}}"),
        ),
        (
            "a value past the maximum on a channel's tags",
            "CreateChannel",
            json!({ "note": one_over.clone() }),
            format!("{{note={one_over}}}"),
        ),
    ];

    for (case, operation, tags, quoted) in rows {
        let body = match operation {
            "AddTagsToStream" => json!({ "StreamName": "constraint-rules", "Tags": tags }),
            "TagResource" => json!({
                "ResourceARN": stream_arn(REGION, "constraint-rules"),
                "Tags": tags,
            }),
            "CreateStream" => json!({
                "StreamName": "constraint-rules",
                "ShardCount": 1,
                "Tags": tags,
            }),
            _ => create_channel("constraint-rules-channel", None, Some(tags)),
        };
        let message = refusal(&emulator, case, operation, &body).await;
        let clause = format!("Value '{quoted}' at 'tags' failed to satisfy constraint: {value_set}");
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case}: expected the clause {clause:?}, got {message:?}"
        );
    }
}

/// RULE 4: a tag KEY outside the length `TagKey` declares is refused with the map-keys clause
/// at the map member, and nothing of the assignment is stored; a key AT the maximum is
/// accepted and read back.
#[tokio::test]
async fn a_tag_key_outside_its_declared_length_is_refused_and_stores_nothing() {
    let emulator = Emulator::new();
    let name = "tag-key-length";
    emulator
        .ok(
            name,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": 1 }),
        )
        .await;
    poll_until_active(&emulator, name, name).await;
    let arn = stream_arn(REGION, name);

    // (case, the key, whether it is refused). Each published bound, one past each of them, and
    // a key of multi-byte characters, which `@length` counts as the characters they are.
    let rows: Vec<(&str, String, bool)> = vec![
        ("a one-character key", "k".to_string(), false),
        ("a key at the maximum", "a".repeat(TAG_KEY_MAX), false),
        ("a key one past the maximum", "T".repeat(TAG_KEY_MAX + 1), true),
        ("an empty key", String::new(), true),
        (
            "a multi-byte key at the maximum",
            "é".repeat(TAG_KEY_MAX),
            false,
        ),
        (
            "a multi-byte key one past it",
            "é".repeat(TAG_KEY_MAX + 1),
            true,
        ),
    ];

    for (case, key, refused) in rows {
        for operation in ["AddTagsToStream", "TagResource"] {
            let case = format!("{case} through {operation}");
            let tags = json!({ key.clone(): "x" });
            let body = if operation == "AddTagsToStream" {
                json!({ "StreamName": name, "Tags": tags })
            } else {
                json!({ "ResourceARN": arn, "Tags": tags })
            };
            if refused {
                let message = refusal(&emulator, &case, operation, &body).await;
                let clause = format!(
                    "Value '{{{key}=x}}' at 'tags' failed to satisfy constraint: Map keys must \
                     satisfy constraint: [{}, {}]",
                    above_the_ceiling(TAG_KEY_MAX),
                    below_the_floor(1)
                );
                assert_eq!(
                    message,
                    envelope(&[clause.as_str()]),
                    "case {case}: expected the map-keys clause {clause:?}, got {message:?}"
                );
            } else {
                emulator.ok(&case, operation, &body).await;
            }

            // What the stream carries after the call: a refused assignment stored nothing, and
            // a served one stored its key.
            let read = emulator
                .ok(&case, "ListTagsForStream", &json!({ "StreamName": name }))
                .await;
            let stored: Vec<String> = read["Tags"]
                .as_array()
                .map(|tags| {
                    tags.iter()
                        .filter_map(|tag| tag["Key"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                stored.contains(&key),
                !refused,
                "case {case}: expected the key stored={} , got {stored:?}",
                !refused
            );
        }
    }
}

/// RULE 5: a clause states no value for a member whose value has no text rendering (a blob)
/// and for one this front door withholds, and echoes every other value IN FULL — however long
/// it is, with no prefix and no size annotation.
#[tokio::test]
async fn a_clause_states_no_value_for_a_blob_and_the_whole_value_otherwise() {
    let emulator = Emulator::new();

    // A blob ONE byte past the modelled maximum, encoded once and used by both rows below.
    let oversized = data_of(DATA_MAX + 1);
    let prefix = format!("{}/", "p".repeat(ERROR_OUTPUT_PREFIX_MAX));

    // (case, operation, body, the clause the refusal must carry).
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a record blob one byte past the maximum",
            "PutRecord",
            put_record(&[("Data", json!(oversized.clone()))]),
            valueless("data", &above_the_ceiling(DATA_MAX)),
        ),
        (
            // The same member inside a batch, where it sits at a position of a list: the
            // clause names that position and still states no value.
            "a batch blob one byte past the maximum",
            "PutRecords",
            json!({
                "StreamName": "constraint-rules",
                "Records": [{ "PartitionKey": "p", "Data": oversized.clone() }],
            }),
            valueless("records.1.member.data", &above_the_ceiling(DATA_MAX)),
        ),
        (
            // A nested configuration string this front door withholds: the clause names the
            // whole path and the bound, and nothing of the prefix.
            "a dead-letter error prefix one character past the maximum",
            "CreateChannel",
            create_channel(
                "constraint-rules-prefix",
                Some({
                    let mut queue = dead_letter_queue("constraint-rules-dlq", "errors/");
                    queue["ErrorOutputPrefix"] = json!(prefix.clone());
                    queue
                }),
                None,
            ),
            valueless(
                "s3DestinationConfiguration.deadLetterQueueS3Configuration.errorOutputPrefix",
                &above_the_ceiling(ERROR_OUTPUT_PREFIX_MAX),
            ),
        ),
    ];

    for (case, operation, body, clause) in rows {
        let message = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            message,
            envelope(&[clause.as_str()]),
            "case {case}: expected the clause {clause:?}, got {message:?}"
        );
    }
}

/// RULE 5, the other half: a value the clause ECHOES is echoed whole, whatever its length —
/// so a pagination token past its bound comes back in the message byte for byte.
#[tokio::test]
async fn an_echoed_value_is_quoted_in_full_however_long_it_is() {
    let emulator = Emulator::new();

    // One character past the bound, and far enough past it that every elision ceiling the
    // walk applies would have shortened the echo.
    for overshoot in [1usize, 1_000] {
        let token = "T".repeat(NEXT_TOKEN_MAX + overshoot);
        let case = format!("a next token of {} characters", token.len());
        let message = refusal(
            &emulator,
            &case,
            "ListShards",
            &json!({ "NextToken": token.clone() }),
        )
        .await;
        let clause = echoed("", "nextToken", &above_the_ceiling(NEXT_TOKEN_MAX));
        let expected = envelope(&[clause.replace("Value ''", &format!("Value '{token}'")).as_str()]);
        assert_eq!(
            message.len(),
            expected.len(),
            "case {case}: expected the whole token echoed ({} characters), got a message of {}",
            expected.len(),
            message.len()
        );
        assert_eq!(
            message, expected,
            "case {case}: expected the whole token echoed with no elision marker"
        );
    }
}

/// RULE 6: an identifier that is no ARN of any resource this service holds is refused by its
/// FORMAT ahead of every lookup, whichever operation took it — while a WELL-FORMED ARN naming
/// nothing is the lookup miss, which is the other error class entirely.
#[tokio::test]
async fn a_resource_arn_that_names_no_resource_is_refused_by_its_format() {
    let emulator = Emulator::new();
    let held = "resource-arn-format";
    emulator
        .ok(
            held,
            "CreateStream",
            &json!({ "StreamName": held, "ShardCount": 1 }),
        )
        .await;
    poll_until_active(&emulator, held, held).await;
    let held_arn = stream_arn(REGION, held);

    // (case, the ARN, whether its FORMAT is at fault). Every row satisfies the member's own
    // `@length 1..2048` and `@pattern`, so the walk admits each of them.
    let rows: Vec<(&str, String, bool)> = vec![
        ("the ARN of a stream this region holds", held_arn.clone(), false),
        (
            // The recorded case: a stream segment longer than a stream name may be, padded
            // out towards the member's own maximum.
            "a stream name one past the name maximum",
            stream_arn(REGION, &"q".repeat(TAG_KEY_MAX + 1)),
            true,
        ),
        (
            "a stream name padded towards the member's maximum",
            stream_arn(REGION, &"q".repeat(1_900)),
            true,
        ),
        (
            "an extra path segment after the stream",
            format!("{held_arn}/x"),
            true,
        ),
        (
            // An extra segment AHEAD of the resource type, which the member's `.*` admits and
            // no resource of this service is addressed by.
            "a segment ahead of the resource type",
            held_arn.replacen(":stream/", ":legacy-stream/", 1),
            true,
        ),
        (
            "a consumer whose registration instant is not digits",
            format!("{held_arn}/consumer/a-consumer:later"),
            true,
        ),
        (
            // Well formed, naming nothing: the lookup miss rather than a format fault.
            "a stream name nothing created",
            stream_arn(REGION, "never-created"),
            false,
        ),
        (
            "a channel name nothing created",
            format!(
                "arn:aws:kinesis:{REGION}:{}:channel/0123456789abcdef",
                engine::EMULATOR_ACCOUNT_ID
            ),
            false,
        ),
    ];

    for (case, arn, malformed) in rows {
        for operation in ["ListTagsForResource", "TagResource", "UntagResource"] {
            let case = format!("{case} through {operation}");
            let body = match operation {
                "ListTagsForResource" => json!({ "ResourceARN": arn }),
                "TagResource" => json!({ "ResourceARN": arn, "Tags": { "k": "v" } }),
                _ => json!({ "ResourceARN": arn, "TagKeys": ["k"] }),
            };
            if malformed {
                let message =
                    refusal_under(&emulator, &case, INVALID_ARGUMENT, operation, &body).await;
                assert_eq!(
                    message, "The format of the resource ARN is invalid.",
                    "case {case}: expected the ARN-format refusal, got {message:?}"
                );
                continue;
            }
            let (status, response) = emulator.call(operation, &body).await;
            if arn == held_arn {
                assert_eq!(
                    status, 200,
                    "case {case}: a well-formed ARN of a held resource is served, got \
                     {status} with body {response}"
                );
                continue;
            }
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case}: a well-formed ARN naming nothing is the lookup miss, got \
                 {status} with body {response}"
            );
        }
    }
}

/// RULE 7: `ExclusiveStartShardId` is an exclusive CURSOR into shard-id order — a value no
/// shard of the stream carries resumes the page after it rather than being refused.
#[tokio::test]
async fn describe_stream_pages_from_an_exclusive_cursor() {
    let emulator = Emulator::new();
    let name = "exclusive-start-cursor";
    emulator
        .ok(
            name,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": 2 }),
        )
        .await;
    poll_until_active(&emulator, name, name).await;

    let shards = |page: &Value| -> Vec<String> {
        page["StreamDescription"]["Shards"]
            .as_array()
            .map(|shards| {
                shards
                    .iter()
                    .filter_map(|shard| shard["ShardId"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let first = shard_id(0);
    let second = shard_id(1);

    // (case, the cursor, the shard ids the page must carry). The rows differ along where the
    // cursor sorts relative to the stream's own shard ids: before all of them, at one of
    // them, between two of them, and after all of them.
    let rows: Vec<(&str, Option<String>, Vec<String>)> = vec![
        ("no cursor at all", None, vec![first.clone(), second.clone()]),
        (
            "a cursor sorting before every shard id",
            Some("0".to_string()),
            vec![first.clone(), second.clone()],
        ),
        (
            "the first shard's own id",
            Some(first.clone()),
            vec![second.clone()],
        ),
        (
            "a cursor between the two shard ids",
            Some(format!("{first}0")),
            vec![second.clone()],
        ),
        (
            "a cursor sorting after every shard id",
            Some("z".repeat(TAG_KEY_MAX)),
            Vec::new(),
        ),
        (
            "a cursor naming no shard of this stream",
            Some(shard_id(999_999_999)),
            Vec::new(),
        ),
    ];

    for (case, cursor, expected) in rows {
        let mut body = json!({ "StreamName": name });
        if let Some(cursor) = &cursor {
            body["ExclusiveStartShardId"] = json!(cursor);
        }
        let page = emulator.ok(case, "DescribeStream", &body).await;
        assert_eq!(
            shards(&page),
            expected,
            "case {case}: expected the page {expected:?}, got {page}"
        );
        assert_eq!(
            page["StreamDescription"]["HasMoreShards"].as_bool(),
            Some(false),
            "case {case}: the whole remainder fits one page, got {page}"
        );
    }
}

/// RULE 8: a tag assignment past the per-resource ceiling names the resource it addressed and
/// the account that resource lives under, whichever operation made the assignment.
#[tokio::test]
async fn a_tag_assignment_past_the_ceiling_names_the_resource_and_the_account() {
    let emulator = Emulator::new();
    let tags = |count: usize| -> Value {
        let mut map = serde_json::Map::new();
        for index in 0..count {
            map.insert(format!("key-{index:03}"), json!("v"));
        }
        Value::Object(map)
    };

    // A create naming one tag more than a resource may carry.
    let created = "tag-ceiling-create";
    let message = refusal_under(
        &emulator,
        "a create past the ceiling",
        INVALID_ARGUMENT,
        "CreateStream",
        &json!({
            "StreamName": created,
            "ShardCount": 1,
            "Tags": tags(MAX_STREAM_TAGS + 1),
        }),
    )
    .await;
    assert_eq!(
        message,
        tag_ceiling_message(&stream_arn(REGION, created), MAX_STREAM_TAGS),
        "case a create past the ceiling: expected the ceiling stated over the stream and the \
         account, got {message:?}"
    );
    // Nothing was created: the refusal was taken before the stream was stored.
    let (status, response) = emulator
        .call("DescribeStreamSummary", &json!({ "StreamName": created }))
        .await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ResourceNotFoundException"),
        "case a create past the ceiling: the refused create stored no stream, got {status} \
         with body {response}"
    );

    // The two assignments onto an existing stream's one stored tag set.
    let held = "tag-ceiling-assign";
    emulator
        .ok(
            held,
            "CreateStream",
            &json!({ "StreamName": held, "ShardCount": 1, "Tags": tags(MAX_STREAM_TAGS) }),
        )
        .await;
    poll_until_active(&emulator, held, held).await;
    let arn = stream_arn(REGION, held);

    for (case, operation, body) in [
        (
            "an assignment by name past the ceiling",
            "AddTagsToStream",
            json!({ "StreamName": held, "Tags": { "one-too-many": "x" } }),
        ),
        (
            "an assignment by ARN past the ceiling",
            "TagResource",
            json!({ "ResourceARN": arn, "Tags": { "one-too-many": "x" } }),
        ),
    ] {
        let message = refusal_under(&emulator, case, INVALID_ARGUMENT, operation, &body).await;
        assert_eq!(
            message,
            tag_ceiling_message(&arn, MAX_STREAM_TAGS),
            "case {case}: expected the ceiling stated over the resource and the account, got \
             {message:?}"
        );
    }
}
