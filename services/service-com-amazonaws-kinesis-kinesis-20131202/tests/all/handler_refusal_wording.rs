// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS the refusals its handlers answer, end to end over the wire: a dry
//! run, a stream or a shard that is not there, an identifier that is no ARN of the kind the
//! member addresses, a `StreamName` / `StreamARN` pair whose halves disagree, an on-demand
//! create that names a shard count, and an `ExplicitHashKey` outside the key space.
//!
//! RULE: an error code and an error message are part of the contract, so each of these
//! refusals is worded the way the service words that error CLASS — fixed text, with every
//! variable part taken from the request and from the emulator's own state:
//!
//! * a dry run says the request would have SUCCEEDED and names the operation that judged it,
//!   and stores nothing;
//! * a stream nothing holds is `Stream <name> under account <account> not found.`; a read
//!   that asked for a SHARD is worded at the shard — `Shard <shardId> in stream <name> under
//!   account <account> does not exist`, whether the stream itself is one this account does
//!   not hold at all or one whose shard map does not carry the id; and a
//!   listing narrowed by a creation instant names that instant too;
//! * a pair of identifiers that disagree names BOTH halves, since either one may be the
//!   wrong one, and the pair is reconciled from the request before any lookup;
//! * an ARN member whose model fixes the resource KIND it addresses is refused by its FORMAT
//!   when the value is no well-formed ARN of that kind — one fixed sentence naming the kind
//!   and nothing else, answered ahead of every lookup, so a caller that built a bad ARN is
//!   never told the resource is merely gone;
//! * a shard count named beside the on-demand capacity mode is refused with one fixed
//!   sentence, as is a PROVISIONED create that names none;
//! * a hash key past the 128-bit key space is a RANGE violation of the member that carried
//!   it, which is a different fault from a key the shard map does not cover.
//!
//! The recorded cases this was derived from are one row each; the other rows differ along
//! what the rule generalises over — which operation is called, which identifier addresses
//! the stream, which shard is asked for, how far past the key space the value is, and how
//! many shards the stream has.

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::ops::get_shard_iterator::could_not_find_shard_message;
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    dry_run_succeeded_message, hash_key_out_of_range_message, shard_id,
    shard_not_found_message, stream_creation_time_not_found_message,
    stream_identifier_mismatch_message, stream_not_found_message, ON_DEMAND_SHARD_COUNT_MESSAGE,
    PROVISIONED_SHARD_COUNT_MESSAGE, SHARD_ITERATOR_TYPE_TRIM_HORIZON, STREAM_MODE_ON_DEMAND,
    STREAM_MODE_PROVISIONED,
};

use crate::channel_lifecycle::{
    description, member, on_demand_stream, role_arn, storage_configuration, stream_configuration,
};
use crate::stream_tags::{
    error_code, error_message, past_activation, poll_until_active, stream_arn, Emulator, REGION,
};

/// AWS's sentence for a `ChannelARN` that is no channel ARN: ENTIRELY fixed text, naming the
/// resource kind the member addresses and nothing else — no ARN, no channel name, no account.
const CHANNEL_ARN_FORMAT_INVALID: &str = "The format of the channel ARN is invalid.";

/// The same sentence for a `ConsumerARN` that is no consumer ARN.
const CONSUMER_ARN_FORMAT_INVALID: &str = "The format of the consumer ARN is invalid.";

/// The `@length` maximum every name a resource of this service is addressed by carries
/// (`smithy_query(query="shape",shape="ChannelName,StreamName,ConsumerName")` -> len 1..128).
const MAX_RESOURCE_NAME_LENGTH: usize = 128;

/// The `@length` maximum of the ARN members themselves (the same call for `ChannelARN` and
/// `ConsumerARN` -> len 1..2048): a value this long still satisfies the member's own
/// constraints, which is what the recorded length-bounds probes send.
const MAX_ARN_LENGTH: usize = 2048;

/// The largest hash key a stream's shard map covers: `2^128 - 1`, the last 128-bit integer.
const LAST_HASH_KEY: &str = "340282366920938463463374607431768211455";

/// One past it — the value the recorded case sends — which no shard map can cover because it
/// is not a 128-bit integer at all.
const PAST_THE_KEY_SPACE: &str = "340282366920938463463374607431768211456";

/// The code and the message `operation` refuses `body` with.
async fn refusal(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
) -> (String, String) {
    let (status, response) = emulator.call(operation, body).await;
    assert_eq!(
        status, 400,
        "case {case}: expected the modelled client refusal, got {status} with body {response}"
    );
    (error_code(&response), error_message(&response))
}

/// An `ACTIVE` provisioned stream of `shards` shards. Answers its ARN.
async fn active_stream(emulator: &Emulator, name: &str, shards: i64) -> String {
    emulator
        .ok(
            name,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": shards }),
        )
        .await;
    tokio::time::sleep(past_activation()).await;
    stream_arn(REGION, name)
}

/// A dry run of a data-plane call is refused with the error the model declares for it,
/// stating that the request WOULD have succeeded and naming the operation that judged it —
/// and the stream is left exactly as it was.
#[tokio::test]
async fn a_dry_run_says_the_request_would_have_succeeded_and_names_the_operation() {
    let emulator = Emulator::new();
    let stream = "dry-run-wording";
    active_stream(&emulator, stream, 1).await;

    // A record to read, so the dry runs below judge requests that really would have been
    // served, and an iterator to hand `GetRecords`.
    emulator
        .ok(
            "seed",
            "PutRecord",
            &json!({
                "StreamName": stream,
                "PartitionKey": "pk",
                "Data": aws_smithy_types::base64::encode("first"),
            }),
        )
        .await;
    let iterator = emulator
        .ok(
            "seed",
            "GetShardIterator",
            &json!({
                "StreamName": stream,
                "ShardId": shard_id(0),
                "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
            }),
        )
        .await["ShardIterator"]
        .as_str()
        .expect("GetShardIterator answers an iterator")
        .to_string();

    // Every operation whose input models the member, each with a request that would have
    // been served.
    let rows: Vec<(&str, Value)> = vec![
        (
            "PutRecord",
            json!({
                "StreamName": stream,
                "PartitionKey": "pk",
                "Data": aws_smithy_types::base64::encode("dry"),
                "DryRun": true,
            }),
        ),
        (
            "PutRecords",
            json!({
                "StreamName": stream,
                "Records": [{
                    "PartitionKey": "pk",
                    "Data": aws_smithy_types::base64::encode("dry"),
                }],
                "DryRun": true,
            }),
        ),
        (
            "GetShardIterator",
            json!({
                "StreamName": stream,
                "ShardId": shard_id(0),
                "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
                "DryRun": true,
            }),
        ),
        (
            "GetRecords",
            json!({ "ShardIterator": iterator.clone(), "DryRun": true }),
        ),
    ];

    for (operation, body) in rows {
        let (code, message) = refusal(&emulator, operation, operation, &body).await;
        assert_eq!(
            code, "DryRunOperationException",
            "case {operation}: expected the modelled dry-run refusal, got {code} with \
             message {message:?}"
        );
        assert_eq!(
            message,
            format!(
                "DryRunOperation validation succeeded while calling {operation} operation.: \
                 Request would have succeeded, but DryRun flag is set."
            ),
            "case {operation}: expected AWS's dry-run sentence naming the operation"
        );
        assert_eq!(
            message,
            dry_run_succeeded_message(operation),
            "case {operation}: the crate's own sentence is the one the wire carries"
        );
    }

    // Nothing the dry runs judged was stored: the shard still holds the one seeded record,
    // and the iterator the reads were refused with still answers it.
    let page = emulator
        .ok(
            "after",
            "GetRecords",
            &json!({ "ShardIterator": iterator }),
        )
        .await;
    assert_eq!(
        page["Records"].as_array().map(Vec::len),
        Some(1),
        "a dry run stores no record, so the shard still holds the one seeded record, got \
         {page}"
    );
}

/// A refusal about something that is not there names what was missing: a stream by name and
/// account, a shard by shard id, stream and account, and a listing narrowed by a creation
/// instant by that instant too.
#[tokio::test]
async fn a_missing_resource_is_worded_at_what_was_asked_for() {
    let emulator = Emulator::new();
    let held = "missing-resource-held";
    let arn = active_stream(&emulator, held, 2).await;
    let absent = "missing-resource-absent";

    // A write names the STREAM that is not there, whichever identifier addressed it.
    let writes: Vec<(&str, &str, Value)> = vec![
        (
            "PutRecord by name",
            absent,
            json!({
                "StreamName": absent,
                "PartitionKey": "pk",
                "Data": aws_smithy_types::base64::encode("x"),
            }),
        ),
        (
            "PutRecord by ARN",
            absent,
            json!({
                "StreamARN": stream_arn(REGION, absent),
                "PartitionKey": "pk",
                "Data": aws_smithy_types::base64::encode("x"),
            }),
        ),
        (
            "PutRecords by name",
            absent,
            json!({
                "StreamName": absent,
                "Records": [{
                    "PartitionKey": "pk",
                    "Data": aws_smithy_types::base64::encode("x"),
                }],
            }),
        ),
        (
            "ListShards by name",
            absent,
            json!({ "StreamName": absent }),
        ),
    ];
    for (case, name, body) in writes {
        let operation = case.split(' ').next().expect("the case names an operation");
        let (code, message) = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            code, "ResourceNotFoundException",
            "case {case}: expected the modelled not-found, got {code} with {message:?}"
        );
        assert_eq!(
            message,
            format!(
                "Stream {name} under account {} not found.",
                engine::EMULATOR_ACCOUNT_ID
            ),
            "case {case}: expected the stream-not-found sentence"
        );
        assert_eq!(
            message,
            stream_not_found_message(name),
            "case {case}: the crate's own sentence is the one the wire carries"
        );
    }

    // A read that asked for a SHARD is worded at the shard: a stream this account and region
    // do not hold at all states that the shard does not exist — the request asked for a
    // shard, so that is what the refusal is about.
    // Each row: the case, the stream the request names (one this account does not hold), and
    // the shard it asks for.
    let shard_reads: Vec<(&str, &str, String)> = vec![
        ("a shard of a stream nothing holds", absent, shard_id(0)),
        ("another shard of that stream", absent, shard_id(7)),
    ];
    for (case, stream, shard) in shard_reads {
        let shard = shard.as_str();
        let (code, message) = refusal(
            &emulator,
            case,
            "GetShardIterator",
            &json!({
                "StreamName": stream,
                "ShardId": shard,
                "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
            }),
        )
        .await;
        assert_eq!(
            code, "ResourceNotFoundException",
            "case {case}: expected the modelled not-found, got {code} with {message:?}"
        );
        let expected = format!(
            "Shard {shard} in stream {stream} under account {} does not exist",
            engine::EMULATOR_ACCOUNT_ID
        );
        assert_eq!(
            message, expected,
            "case {case}: expected the sentence that condition is worded with"
        );
        assert_eq!(
            message,
            shard_not_found_message(shard, stream),
            "case {case}: the crate's own sentence is the one the wire carries"
        );
    }

    // And a stream that IS held whose shard map the id was looked up in and missed is worded
    // as the search that came up empty, the sentence the recorded contract carries for this
    // operation.
    let shard_searches: Vec<(&str, String)> = vec![
        ("a shard the held stream does not have", shard_id(9)),
        (
            "a shard id of no shape this service mints",
            "shard-9".to_string(),
        ),
    ];
    for (case, shard) in shard_searches {
        let shard = shard.as_str();
        let (code, message) = refusal(
            &emulator,
            case,
            "GetShardIterator",
            &json!({
                "StreamName": held,
                "ShardId": shard,
                "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
            }),
        )
        .await;
        assert_eq!(
            code, "ResourceNotFoundException",
            "case {case}: expected the modelled not-found, got {code} with {message:?}"
        );
        let expected = format!(
            "Could not find shard {shard} in stream {held} under account {}.",
            engine::EMULATOR_ACCOUNT_ID
        );
        assert_eq!(
            message, expected,
            "case {case}: expected the sentence that condition is worded with"
        );
        assert_eq!(
            message,
            could_not_find_shard_message(shard, held),
            "case {case}: the crate's own sentence is the one the wire carries"
        );
    }

    // A listing narrowed by a creation instant that is not this stream's names the instant
    // it was asked for, spelled out as the wire spells a timestamp and to whole seconds.
    let instants: Vec<(&str, f64, &str)> = vec![
        ("the epoch", 0.0, "1970-01-01T00:00:00Z"),
        ("a second past the epoch", 1.0, "1970-01-01T00:00:01Z"),
        (
            "an instant in 2026",
            1_793_406_179.0,
            "2026-10-31T00:22:59Z",
        ),
        // An instant carrying a finer fraction than a second — which is the precision a read
        // of a stream reports, so it is what a client sends back — is spelled to the second.
        (
            "an instant with milliseconds",
            1_793_406_179.588,
            "2026-10-31T00:22:59Z",
        ),
        (
            "an instant just under a second past the epoch",
            0.999,
            "1970-01-01T00:00:00Z",
        ),
    ];
    for (case, asked, spelled) in instants {
        for identifier in [json!({ "StreamName": held }), json!({ "StreamARN": arn })] {
            let mut body = identifier.clone();
            body["StreamCreationTimestamp"] = json!(asked);
            let (code, message) = refusal(&emulator, case, "ListShards", &body).await;
            assert_eq!(
                code, "ResourceNotFoundException",
                "case {case}: expected the modelled not-found, got {code} with {message:?}"
            );
            assert_eq!(
                message,
                format!(
                    "Stream {held} under account {} with creation time {spelled} not found.",
                    engine::EMULATOR_ACCOUNT_ID
                ),
                "case {case}: expected the creation instant named in the refusal"
            );
            #[allow(clippy::cast_possible_truncation)]
            let secs = asked.floor() as i64;
            assert_eq!(
                message,
                stream_creation_time_not_found_message(held, secs),
                "case {case}: the crate's own sentence is the one the wire carries"
            );
        }
    }

    // The instant the stream really was created is SERVED, so the refusal above is about the
    // instant and not about the member being there at all.
    let created = emulator
        .ok(
            "the stream's own creation instant",
            "DescribeStreamSummary",
            &json!({ "StreamName": held }),
        )
        .await["StreamDescriptionSummary"]["StreamCreationTimestamp"]
        .clone();
    let listed = emulator
        .ok(
            "the stream's own creation instant",
            "ListShards",
            &json!({ "StreamName": held, "StreamCreationTimestamp": created }),
        )
        .await;
    assert_eq!(
        listed["Shards"].as_array().map(Vec::len),
        Some(2),
        "the stream's own creation instant narrows the listing to it, got {listed}"
    );
}

/// A `StreamName` and a `StreamARN` whose halves disagree are refused naming BOTH halves —
/// the name the request sent and the name its ARN carries — and the pair is reconciled from
/// the request, before any stream is looked up.
#[tokio::test]
async fn a_disagreeing_identifier_pair_names_both_halves() {
    let emulator = Emulator::new();
    let held = "pair-held";
    active_stream(&emulator, held, 1).await;
    let other = "pair-other";
    active_stream(&emulator, other, 1).await;

    // (case, the operation, the StreamName sent, the StreamARN sent)
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "both halves name a held stream",
            "ListShards",
            held,
            stream_arn(REGION, other),
        ),
        (
            "neither half names a held stream",
            "ListShards",
            "pair-absent",
            stream_arn(REGION, "pair-absent-too"),
        ),
        (
            "the ARN belongs to another region",
            "DescribeStream",
            held,
            stream_arn("us-west-2", other),
        ),
        (
            "a write naming two streams",
            "PutRecord",
            held,
            stream_arn(REGION, other),
        ),
        (
            "a read of a shard naming two streams",
            "GetShardIterator",
            held,
            stream_arn(REGION, other),
        ),
    ];

    for (case, operation, name, arn) in rows {
        let mut body = json!({ "StreamName": name, "StreamARN": arn });
        if operation == "PutRecord" {
            body["PartitionKey"] = json!("pk");
            body["Data"] = json!(aws_smithy_types::base64::encode("x"));
        }
        if operation == "GetShardIterator" {
            body["ShardId"] = json!(shard_id(0));
            body["ShardIteratorType"] = json!(SHARD_ITERATOR_TYPE_TRIM_HORIZON);
        }
        let (code, message) = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            code, "InvalidArgumentException",
            "case {case}: expected the modelled invalid-argument, got {code} with {message:?}"
        );
        let inferred = arn
            .rsplit_once("stream/")
            .map(|(_, name)| name)
            .expect("a stream ARN names its stream");
        assert_eq!(
            message,
            format!(
                "Input stream name {name} doesn't match the inferred name in stream arn \
                 {inferred}"
            ),
            "case {case}: expected both halves of the pair named"
        );
        assert_eq!(
            message,
            stream_identifier_mismatch_message(name, &arn),
            "case {case}: the crate's own sentence is the one the wire carries"
        );
    }

    // A pair that AGREES is served, which is the other half of the rule.
    let served = emulator
        .ok(
            "an agreeing pair",
            "ListShards",
            &json!({ "StreamName": held, "StreamARN": stream_arn(REGION, held) }),
        )
        .await;
    assert_eq!(
        served["Shards"].as_array().map(Vec::len),
        Some(1),
        "a pair whose halves agree names one stream and is served, got {served}"
    );
}

/// A create that names the on-demand capacity mode and a shard count is refused with the one
/// sentence that rule has, whatever count it named.
#[tokio::test]
async fn an_on_demand_create_naming_a_shard_count_is_refused() {
    let emulator = Emulator::new();
    for count in [1, 2, 7, 500] {
        let case = format!("on-demand with ShardCount {count}");
        let (code, message) = refusal(
            &emulator,
            &case,
            "CreateStream",
            &json!({
                "StreamName": format!("on-demand-{count}"),
                "ShardCount": count,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
            }),
        )
        .await;
        assert_eq!(
            code, "InvalidArgumentException",
            "case {case}: expected the modelled invalid-argument, got {code} with {message:?}"
        );
        assert_eq!(
            message, "ShardCount cannot be set while creating stream in On-Demand StreamMode",
            "case {case}: expected the fixed sentence for that rule"
        );
        assert_eq!(
            message, ON_DEMAND_SHARD_COUNT_MESSAGE,
            "case {case}: the crate's own sentence is the one the wire carries"
        );
        // Nothing was created: the refused name is still free.
        let (status, response) = emulator
            .call(
                "DescribeStreamSummary",
                &json!({ "StreamName": format!("on-demand-{count}") }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case}: a refused create stores nothing, got {status} with {response}"
        );
    }
}

/// A create that names the PROVISIONED capacity mode and NO shard count is refused with the
/// one sentence that rule has, however the request spells the mode out — and the same create
/// carrying a `ShardCount` lays down exactly that many open shards.
#[tokio::test]
async fn a_provisioned_create_without_a_shard_count_is_refused() {
    let emulator = Emulator::new();
    // The rows differ along what the rule generalises over: what else the request carries
    // beside the mode it names, and how many shards the create that DOES carry a count asks
    // for. Every row NAMES the provisioned mode: a request that names no mode at all is of the
    // mode its own `ShardCount` implies, so one carrying no count is an on-demand create and
    // is served rather than refused.
    let cases: Vec<(&str, Value, i64)> = vec![
        (
            "mode-named-and-nothing-else",
            json!({ "StreamModeDetails": { "StreamMode": STREAM_MODE_PROVISIONED } }),
            1,
        ),
        (
            "mode-named-with-tags",
            json!({
                "StreamModeDetails": { "StreamMode": STREAM_MODE_PROVISIONED },
                "Tags": { "owner": "provisioned-wording" },
            }),
            2,
        ),
    ];

    for (case, extra, shards) in &cases {
        let name = format!("provisioned-{case}");
        let mut body = extra.clone();
        body["StreamName"] = json!(name);
        let (code, message) = refusal(&emulator, case, "CreateStream", &body).await;
        assert_eq!(
            code, "InvalidArgumentException",
            "case {case}: expected the modelled invalid-argument, got {code} with {message:?}"
        );
        assert_eq!(
            message, "ShardCount cannot be null when creating stream in PROVISIONED StreamMode",
            "case {case}: expected the fixed sentence for that rule, got {message:?}"
        );
        assert_eq!(
            message, PROVISIONED_SHARD_COUNT_MESSAGE,
            "case {case}: the crate's own sentence is the one the wire carries"
        );
        // The refusal names no stream and no count: every variable part of this request is
        // absent from the sentence.
        assert!(
            !message.contains(&name) && !message.contains(&shards.to_string()),
            "case {case}: the sentence is fixed text, got {message:?}"
        );

        // Nothing was created: the refused name is still free.
        let (status, response) = emulator
            .call("DescribeStreamSummary", &json!({ "StreamName": name }))
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case}: a refused create stores nothing, got {status} with {response}"
        );
        assert_eq!(
            error_message(&response),
            stream_not_found_message(&name),
            "case {case}: expected the absent-stream wording, got {response}"
        );

        // The other half of the rule: the SAME create carrying a `ShardCount` is served and
        // opens that many shards.
        let mut served = extra.clone();
        served["StreamName"] = json!(name);
        served["ShardCount"] = json!(shards);
        emulator.ok(case, "CreateStream", &served).await;
    }

    for (case, _, shards) in &cases {
        let name = format!("provisioned-{case}");
        poll_until_active(&emulator, case, &name).await;
        let summary = emulator
            .ok(case, "DescribeStreamSummary", &json!({ "StreamName": name }))
            .await;
        assert_eq!(
            summary["StreamDescriptionSummary"]["OpenShardCount"].as_i64(),
            Some(*shards),
            "case {case}: expected {shards} open shards, got {summary}"
        );
    }
}

/// An `ExplicitHashKey` past the 128-bit key space is refused as a RANGE violation of that
/// member, naming the range and the value as sent — while the last key INSIDE the space is
/// served.
#[tokio::test]
async fn an_explicit_hash_key_past_the_key_space_is_a_range_refusal() {
    let emulator = Emulator::new();
    let stream = "hash-key-range";
    active_stream(&emulator, stream, 1).await;

    // One past the space, further past it, and the largest value the member's own
    // `@pattern` admits (`^(0|([1-9]\d{0,38}))$`, 39 digits) — every one of them outside
    // `[0, 2^128-1]`.
    let outside = [
        PAST_THE_KEY_SPACE.to_string(),
        "340282366920938463463374607431768211500".to_string(),
        "9".repeat(39),
    ];
    for value in outside {
        let case = format!("an ExplicitHashKey of {value}");
        let (code, message) = refusal(
            &emulator,
            &case,
            "PutRecord",
            &json!({
                "StreamName": stream,
                "PartitionKey": "pk",
                "ExplicitHashKey": value.clone(),
                "Data": aws_smithy_types::base64::encode("x"),
            }),
        )
        .await;
        assert_eq!(
            code, "InvalidArgumentException",
            "case {case}: expected the modelled invalid-argument, got {code} with {message:?}"
        );
        assert_eq!(
            message,
            format!(
                "Invalid ExplicitHashKey. ExplicitHashKey must be in the range: [0, 2^128-1]. \
                 Specified value was {value}"
            ),
            "case {case}: expected the range refusal naming the value"
        );
        assert_eq!(
            message,
            hash_key_out_of_range_message("ExplicitHashKey", &value),
            "case {case}: the crate's own sentence is the one the wire carries"
        );

        // The same rule inside a batch, where the refusal names the entry at fault as well.
        let (code, message) = refusal(
            &emulator,
            &case,
            "PutRecords",
            &json!({
                "StreamName": stream,
                "Records": [{
                    "PartitionKey": "pk",
                    "ExplicitHashKey": value.clone(),
                    "Data": aws_smithy_types::base64::encode("x"),
                }],
            }),
        )
        .await;
        assert_eq!(
            code, "InvalidArgumentException",
            "case {case}: expected the modelled invalid-argument in a batch, got {code}"
        );
        assert!(
            message.ends_with(&hash_key_out_of_range_message("ExplicitHashKey", &value)),
            "case {case}: expected the batch refusal to state the range violation, got \
             {message:?}"
        );
    }

    // The last key INSIDE the space is covered by the stream's one shard, so it is served:
    // the refusal above is about the range and not about the member being there at all.
    let written = emulator
        .ok(
            "the last key inside the space",
            "PutRecord",
            &json!({
                "StreamName": stream,
                "PartitionKey": "pk",
                "ExplicitHashKey": LAST_HASH_KEY,
                "Data": aws_smithy_types::base64::encode("x"),
            }),
        )
        .await;
    assert_eq!(
        written["ShardId"],
        json!(shard_id(0)),
        "the last key inside the key space lands in the shard that covers it, got {written}"
    );
}

/// Every request that addresses a channel by `ChannelARN`, each carrying the identifier `arn`
/// and, where the operation needs more, the smallest valid change beside it — so what a case
/// built around these pins is the identifier and nothing else.
fn channel_requests(arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("DeleteChannel", json!({ "ChannelARN": arn })),
        ("DescribeChannel", json!({ "ChannelARN": arn })),
        (
            "UpdateChannel",
            json!({
                "ChannelARN": arn,
                "S3DestinationConfiguration": { "DataFreshnessInSeconds": 420 },
            }),
        ),
    ]
}

/// Every request that addresses a consumer by `ConsumerARN`, the same way.
fn consumer_requests(arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("DeregisterStreamConsumer", json!({ "ConsumerARN": arn })),
        ("DescribeStreamConsumer", json!({ "ConsumerARN": arn })),
        (
            "SubscribeToShard",
            json!({
                "ConsumerARN": arn,
                "ShardId": shard_id(0),
                "StartingPosition": { "Type": SHARD_ITERATOR_TYPE_TRIM_HORIZON },
            }),
        ),
    ]
}

/// What an identifier earns: the FORMAT refusal, or the lookup miss it is still worth because
/// it is a well-formed ARN of the right kind.
enum Earns {
    /// The ARN's format is at fault, so the refusal is the fixed sentence for that kind.
    FormatRefusal,
    /// The ARN is well formed and names no resource this account and region hold, so the
    /// refusal is the lookup miss, worded at the resource.
    LookupMiss(String),
}

/// A `ChannelARN` that satisfies the member's own modelled constraints but is no well-formed
/// channel ARN is refused by its FORMAT — `ValidationException` with one fixed sentence that
/// names no channel and no account — by every operation that addresses a channel by ARN, and
/// nothing is looked up under it. A well-formed ARN this account and region hold no channel
/// under is still the lookup miss it was, and a channel they do hold is served.
#[tokio::test]
async fn a_channel_arn_that_is_no_channel_arn_is_refused_by_its_format() {
    let emulator = Emulator::new();
    let source = on_demand_stream(&emulator, "arn-format-source").await;
    let account = engine::EMULATOR_ACCOUNT_ID;

    // One channel this account really holds, so the well-formed path is driven beside every
    // malformed one. Its own ARN is read off the create's answer rather than composed here.
    let held = "held-channel";
    let created = description(
        held,
        &emulator
            .ok(
                held,
                "CreateChannel",
                &json!({
                    "ChannelName": held,
                    "ServiceExecutionRoleARN": role_arn("channel-delivery"),
                    "StreamConfigurationList": [stream_configuration(&source, "JSON", None)],
                    "S3DestinationConfiguration": {
                        "StorageConfiguration": storage_configuration("arn-format-bucket"),
                    },
                }),
            )
            .await,
    );
    let held_arn = member(held, &created, "ChannelARN");

    // A well-formed channel ARN of this account and region, which the malformed rows below
    // each vary ONE part of.
    let well_formed = format!("arn:aws:kinesis:{REGION}:{account}:channel/{held}");
    // The shape the recorded length-bounds probe sends: an identifier padded out to the
    // member's own `@length` maximum, which makes the name inside it longer than any name a
    // channel of this service is held under.
    let padded = {
        let prefix = format!("arn:aws:kinesis:{REGION}:{account}:channel/");
        let padding = MAX_ARN_LENGTH - prefix.len();
        format!("{prefix}{}", "a".repeat(padding))
    };
    let longest_name = "a".repeat(MAX_RESOURCE_NAME_LENGTH);
    let one_name_too_long = "a".repeat(MAX_RESOURCE_NAME_LENGTH + 1);
    let miss = |channel: &str| {
        Earns::LookupMiss(format!("Channel {channel} under account {account} not found."))
    };

    // (case, the identifier, what it earns). Every row satisfies the member's modelled
    // `@length` and `@pattern` (`smithy_query(query="shape",shape="ChannelARN")` -> len
    // 1..2048, pattern ^arn:aws.*:kinesis:.*:\d{12}:channel/\S+$), so what decides each one is
    // the ARN GRAMMAR and never the model. The malformed rows differ along which part of that
    // grammar they break — the resource path, the name's charset, the name's length, and the
    // region token — and the well-formed ones along which part of a held channel's ARN they
    // differ in.
    let rows: Vec<(&str, String, Earns)> = vec![
        (
            "an extra path segment",
            format!("{well_formed}/x"),
            Earns::FormatRefusal,
        ),
        (
            "two extra path segments",
            format!("{well_formed}/x/y"),
            Earns::FormatRefusal,
        ),
        (
            "a trailing separator",
            format!("{well_formed}/"),
            Earns::FormatRefusal,
        ),
        (
            "a name carrying a colon",
            format!("{well_formed}:1"),
            Earns::FormatRefusal,
        ),
        (
            "a name carrying an escaped separator",
            format!("arn:aws:kinesis:{REGION}:{account}:channel/{held}%2Fx"),
            Earns::FormatRefusal,
        ),
        (
            "a name one character past its modelled maximum",
            format!("arn:aws:kinesis:{REGION}:{account}:channel/{one_name_too_long}"),
            Earns::FormatRefusal,
        ),
        (
            "an identifier padded out to the member's length bound",
            padded,
            Earns::FormatRefusal,
        ),
        (
            "no region at all",
            format!("arn:aws:kinesis::{account}:channel/{held}"),
            Earns::FormatRefusal,
        ),
        (
            "a region that is no region token",
            format!("arn:aws:kinesis:US-EAST-1:{account}:channel/{held}"),
            Earns::FormatRefusal,
        ),
        (
            "a name nothing created",
            format!("arn:aws:kinesis:{REGION}:{account}:channel/no-such-channel"),
            miss("no-such-channel"),
        ),
        (
            "a well-formed ARN of another partition",
            format!("arn:aws-cn:kinesis:{REGION}:{account}:channel/{held}"),
            miss(held),
        ),
        (
            "a well-formed ARN of another account",
            format!("arn:aws:kinesis:{REGION}:123456789012:channel/{held}"),
            miss(held),
        ),
        (
            "a name at its modelled maximum",
            format!("arn:aws:kinesis:{REGION}:{account}:channel/{longest_name}"),
            miss(&longest_name),
        ),
    ];

    for (case, identifier, earns) in &rows {
        for (operation, body) in channel_requests(identifier) {
            let case = format!("{case} on {operation}");
            let (code, message) = refusal(&emulator, &case, operation, &body).await;
            match earns {
                Earns::FormatRefusal => assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("ValidationException", CHANNEL_ARN_FORMAT_INVALID),
                    "case {case:?}: expected the ARN's format to be refused with the fixed \
                     sentence, got {code} with {message:?}"
                ),
                Earns::LookupMiss(sentence) => assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("ResourceNotFoundException", sentence.as_str()),
                    "case {case:?}: expected a well-formed ARN to be answered as the lookup \
                     miss it is, got {code} with {message:?}"
                ),
            }
        }
    }

    // The channel this account holds is reached by its own ARN throughout: read back, then
    // removed, and only then read as gone.
    let read_back = description(
        held,
        &emulator
            .ok(held, "DescribeChannel", &json!({ "ChannelARN": held_arn }))
            .await,
    );
    assert_eq!(
        member(held, &read_back, "ChannelARN"),
        held_arn,
        "case {held:?}: expected the held channel to be read back by its own ARN, got \
         {read_back}"
    );
    emulator
        .ok(held, "DeleteChannel", &json!({ "ChannelARN": held_arn }))
        .await;
    let (code, message) = refusal(
        &emulator,
        held,
        "DescribeChannel",
        &json!({ "ChannelARN": held_arn }),
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "ResourceNotFoundException",
            // The refusal names the channel the way the request ADDRESSED it: the resource
            // segment of the ARN, which is the channel's own id.
            format!(
                "Channel {} under account {account} not found.",
                member(held, &read_back, "ChannelId")
            )
            .as_str()
        ),
        "case {held:?}: expected the removed channel to be answered as a lookup miss, got \
         {code} with {message:?}"
    );
}

/// A `ConsumerARN` that satisfies the member's own modelled constraints but is no well-formed
/// consumer ARN is refused by its FORMAT by every operation that addresses a consumer by ARN.
/// The code is `InvalidArgumentException`, because none of those operations models
/// `ValidationException` at all (`smithy_query(query="digest")`), and the sentence names the
/// resource kind alone — no slice of the submitted value is reported as a consumer name. A
/// well-formed ARN no consumer answers to is still the lookup miss it was.
#[tokio::test]
async fn a_consumer_arn_that_is_no_consumer_arn_is_refused_by_its_format() {
    let emulator = Emulator::new();
    let stream = "consumer-arn-format";
    emulator
        .ok(
            stream,
            "CreateStream",
            &json!({ "StreamName": stream, "ShardCount": 1 }),
        )
        .await;
    poll_until_active(&emulator, stream, stream).await;
    let stream_identifier = stream_arn(REGION, stream);
    let account = engine::EMULATOR_ACCOUNT_ID;

    // One consumer this stream really carries, read off the registration's answer.
    let reader = "reader";
    let registered = emulator
        .ok(
            reader,
            "RegisterStreamConsumer",
            &json!({ "StreamARN": stream_identifier, "ConsumerName": reader }),
        )
        .await;
    let held_arn = registered["Consumer"]["ConsumerARN"]
        .as_str()
        .unwrap_or_else(|| panic!("the registration answers a ConsumerARN, got {registered}"))
        .to_string();

    // A registration instant, as the last segment of a consumer's ARN carries one: whole
    // seconds since the epoch.
    let registered_at = "1700000000";
    let padded = {
        let unpadded = format!("{stream_identifier}/consumer/c:{registered_at}");
        let padding = MAX_ARN_LENGTH - unpadded.len();
        format!(
            "{stream_identifier}/consumer/c{}:{registered_at}",
            "a".repeat(padding)
        )
    };
    let longest_name = "a".repeat(MAX_RESOURCE_NAME_LENGTH);
    let one_name_too_long = "a".repeat(MAX_RESOURCE_NAME_LENGTH + 1);
    let miss = |consumer: &str| {
        Earns::LookupMiss(format!(
            "Consumer {consumer} with creation timestamp {registered_at} under stream: \
             {stream}, account {account} not found."
        ))
    };

    // (case, the identifier, what it earns). Every row satisfies the member's modelled
    // `@length` and `@pattern` (`smithy_query(query="shape",shape="ConsumerARN")` -> len
    // 1..2048, pattern
    // ^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+$),
    // whose leading `.*` admits anything ahead of the resource type, so what decides each row
    // is the ARN grammar. They differ along which part of it they break: what precedes the
    // stream resource, the names' lengths, and the region token.
    let rows: Vec<(&str, String, Earns)> = vec![
        (
            "a segment ahead of the stream resource",
            format!("arn:aws:kinesis:{REGION}:{account}:x/stream/{stream}/consumer/{reader}:{registered_at}"),
            Earns::FormatRefusal,
        ),
        (
            "another resource kind ahead of the stream resource",
            format!("arn:aws:kinesis:{REGION}:{account}:channel/stream/{stream}/consumer/{reader}:{registered_at}"),
            Earns::FormatRefusal,
        ),
        (
            "a consumer name one character past its modelled maximum",
            format!("{stream_identifier}/consumer/{one_name_too_long}:{registered_at}"),
            Earns::FormatRefusal,
        ),
        (
            "a stream name one character past its modelled maximum",
            format!(
                "arn:aws:kinesis:{REGION}:{account}:stream/{one_name_too_long}/consumer/\
                 {reader}:{registered_at}"
            ),
            Earns::FormatRefusal,
        ),
        (
            "an identifier padded out to the member's length bound",
            padded,
            Earns::FormatRefusal,
        ),
        (
            "no region at all",
            format!("arn:aws:kinesis::{account}:stream/{stream}/consumer/{reader}:{registered_at}"),
            Earns::FormatRefusal,
        ),
        (
            "a region that is no region token",
            format!(
                "arn:aws:kinesis:US-EAST-1:{account}:stream/{stream}/consumer/\
                 {reader}:{registered_at}"
            ),
            Earns::FormatRefusal,
        ),
        (
            "a consumer nothing registered",
            format!("{stream_identifier}/consumer/never-registered:{registered_at}"),
            miss("never-registered"),
        ),
        (
            // A consumer's ARN is resolved as the stream it extends plus the consumer
            // registered with it, so an ARN naming a stream no endpoint of this account holds
            // is answered as the missing STREAM and never as a missing consumer.
            "a well-formed ARN of another partition",
            format!(
                "arn:aws-cn:kinesis:{REGION}:{account}:stream/{stream}/consumer/\
                 {reader}:{registered_at}"
            ),
            Earns::LookupMiss(format!(
                "Stream {stream} under account {account} not found."
            )),
        ),
        (
            "a consumer name at its modelled maximum",
            format!("{stream_identifier}/consumer/{longest_name}:{registered_at}"),
            miss(&longest_name),
        ),
    ];

    for (case, identifier, earns) in &rows {
        for (operation, body) in consumer_requests(identifier) {
            let case = format!("{case} on {operation}");
            let (code, message) = refusal(&emulator, &case, operation, &body).await;
            match earns {
                Earns::FormatRefusal => assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("InvalidArgumentException", CONSUMER_ARN_FORMAT_INVALID),
                    "case {case:?}: expected the ARN's format to be refused with the fixed \
                     sentence, got {code} with {message:?}"
                ),
                Earns::LookupMiss(sentence) => {
                    assert_eq!(
                        (code.as_str(), message.as_str()),
                        ("ResourceNotFoundException", sentence.as_str()),
                        "case {case:?}: expected a well-formed ARN to be answered as the lookup \
                         miss it is, worded at the resource that is missing, got {code} with \
                         {message:?}"
                    );
                }
            }
        }
    }

    // The consumer the stream really carries is reached by its own ARN throughout: read back,
    // then deregistered, and only then read as gone.
    let read_back = emulator
        .ok(
            reader,
            "DescribeStreamConsumer",
            &json!({ "ConsumerARN": held_arn }),
        )
        .await;
    assert_eq!(
        read_back["ConsumerDescription"]["ConsumerARN"],
        json!(held_arn),
        "case {reader:?}: expected the registered consumer to be read back by its own ARN, got \
         {read_back}"
    );
    emulator
        .ok(
            reader,
            "DeregisterStreamConsumer",
            &json!({ "ConsumerARN": held_arn }),
        )
        .await;
    let (code, message) = refusal(
        &emulator,
        reader,
        "DescribeStreamConsumer",
        &json!({ "ConsumerARN": held_arn }),
    )
    .await;
    assert_eq!(
        code, "ResourceNotFoundException",
        "case {reader:?}: expected the deregistered consumer to be answered as a lookup miss, \
         got {code} with {message:?}"
    );
}
