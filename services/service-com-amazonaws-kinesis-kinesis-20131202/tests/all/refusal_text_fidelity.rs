// SPDX-License-Identifier: CC0-1.0

//! The TEXT of the answers this service gives a request it refuses, end to end over the wire.
//!
//! Four rules, each about what a refusal may and may not carry, and each checked over a set of
//! inputs rather than over one:
//!
//! 1. the value half of a constraint clause follows the MEMBER the clause is about, as its own
//!    input shape declares it: a member of the withheld set names itself and the requirement
//!    alone, whatever class of constraint the value broke — a value SET included — and
//!    whatever the request carried, while a member of the same name in another operation's
//!    input is a different member and may echo the value;
//! 2. the expression a `@pattern` clause quotes is the one the front door publishes for that
//!    member, reproduced as published rather than re-derived from the expression used for
//!    matching: the consumer-ARN grammar is published with the leading `^` of its whole-value
//!    match, so a client that compiles the quoted expression compiles the same one;
//! 3. a refusal whose rule names no value of the request carries FIXED text — the pairing rule
//!    between a stream's capacity mode and its record distribution strategy is one such;
//! 4. a value the modelled member it is bound to could not be read from is a SERIALIZATION
//!    fault, not a constraint violation, and the two halves of its sentence are the CLASS of
//!    value the body carried and the modelled type that class could not be read as — never the
//!    value itself; a value whose class fits the member but whose CONTENT is not the encoding
//!    the member's wire form is taken out of (the base64 text a JSON body carries a blob as)
//!    is reported by that error code alone, with no message member in the body at all.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    RECORD_DISTRIBUTION_STRATEGY_MODE_MESSAGE, STREAM_MODE_ON_DEMAND, STREAM_MODE_PROVISIONED,
};

use crate::stream_tags::{
    error_code, error_message, poll_until_active, stream_arn, Emulator, REGION,
};

/// The error code a broken input constraint is refused with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The error code a body value no member could be read from is refused with.
const SERIALIZATION_EXCEPTION: &str = "SerializationException";

/// The value set `RecordDistributionStrategy` declares, as a clause lists it. The values are
/// the model's own (`smithy_query(query="shape",
/// shape="com.amazonaws.kinesis#RecordDistributionStrategy")` -> [AUTO, USER_PARTITION_KEY]).
const STRATEGY_VALUE_SET: &str = "[AUTO, USER_PARTITION_KEY]";

/// The expression a clause quotes for a `ConsumerARN`. The model declares the member
/// `^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+$`
/// (`smithy_query(query="shape", shape="com.amazonaws.kinesis#ConsumerARN")`), and the front
/// door publishes that expression with the leading anchor of the whole-value match it is
/// written with.
const CONSUMER_ARN_EXPRESSION: &str =
    r"^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+";

/// AWS's envelope around the one clause a single broken constraint is refused with.
fn one_clause(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The code and message `operation` refuses `body` with, asserting the client-error status.
async fn refusal(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    body: &Value,
) -> (String, String) {
    let (status, response) = emulator.call(operation, body).await;
    assert_eq!(
        status, 400,
        "case {case}: expected the refusal, got {status} with body {response}"
    );
    (error_code(&response), error_message(&response))
}

/// RULE 1: which half a clause states follows the MEMBER as its own input shape declares it —
/// the strategy the update SETS states no value, whatever the constraint class and whatever
/// was submitted, while the member of the same name the create declares echoes what was sent,
/// as every member outside the withheld set does.
///
/// The rows differ along what the rule generalises over: the value submitted (one no set of
/// this service holds, a declared value in the wrong case, a word, a hyphenated token) and the
/// input shape the member sits in. The contrast rows at the end are other enumerated members,
/// which quote the value as submitted, so the rows together show the choice is the member's
/// and not the constraint class's or the target shape's.
#[tokio::test]
async fn an_out_of_set_strategy_states_no_value_at_the_update_that_sets_it() {
    let emulator = Emulator::new();
    let requirement = format!(
        "failed to satisfy constraint: Member must satisfy enum value set: {STRATEGY_VALUE_SET}"
    );

    // Values no value set of this service holds, each sent at the strategy member of both
    // input shapes that declare one.
    for strategy in ["ROUND_ROBIN", "RANDOM", "auto", "user-partition-key"] {
        // (case, operation, the body that carries the strategy, the clause's subject half)
        let bodies: [(String, &str, Value, String); 2] = [
            (
                format!("an update naming {strategy:?}"),
                "UpdateStreamRecordDistributionStrategy",
                json!({
                    "StreamARN": stream_arn(REGION, "withheld-strategy"),
                    "RecordDistributionStrategy": strategy,
                }),
                "Value at 'recordDistributionStrategy'".to_string(),
            ),
            (
                format!("a create naming {strategy:?}"),
                "CreateStream",
                json!({
                    "StreamName": "withheld-strategy",
                    "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
                    "RecordDistributionStrategy": strategy,
                }),
                format!("Value '{strategy}' at 'recordDistributionStrategy'"),
            ),
        ];

        for (case, operation, body, subject) in bodies {
            let (code, message) = refusal(&emulator, &case, operation, &body).await;
            assert_eq!(
                code, VALIDATION_EXCEPTION,
                "case {case}: expected {VALIDATION_EXCEPTION}, got {code} with {message:?}"
            );
            assert_eq!(
                message,
                one_clause(&format!("{subject} {requirement}")),
                "case {case}: expected the clause to open with {subject:?}, got {message:?}"
            );
        }
    }

    // The contrast: enumerated members outside the withheld set echo the value as submitted.
    // (case, operation, body, member path, the value sent, the set as a clause lists it)
    let echoed: [(&str, &str, Value, &str, &str, &str); 2] = [
        (
            "a stream mode nothing admits",
            "CreateStream",
            json!({
                "StreamName": "echoed-mode",
                "StreamModeDetails": { "StreamMode": "ROUND_ROBIN" },
            }),
            "streamModeDetails.streamMode",
            "ROUND_ROBIN",
            "[ON_DEMAND, PROVISIONED]",
        ),
        (
            "an encryption type nothing encrypts with",
            "StopStreamEncryption",
            json!({
                "StreamARN": stream_arn(REGION, "echoed-encryption"),
                "EncryptionType": "ROUND_ROBIN",
                "KeyId": "alias/aws/kinesis",
            }),
            "encryptionType",
            "ROUND_ROBIN",
            "[KMS, NONE]",
        ),
    ];

    for (case, operation, body, path, value, listed) in echoed {
        let (code, message) = refusal(&emulator, case, operation, &body).await;
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {case}: expected {VALIDATION_EXCEPTION}, got {code} with {message:?}"
        );
        assert_eq!(
            message,
            one_clause(&format!(
                "Value '{value}' at '{path}' failed to satisfy constraint: Member must satisfy \
                 enum value set: {listed}"
            )),
            "case {case}: expected the clause to echo the value submitted, got {message:?}"
        );
    }
}

/// RULE 2: the expression a `ConsumerARN` clause quotes is the one the front door publishes —
/// with the leading anchor of its whole-value match — whichever operation carried the member
/// and however the submitted identifier broke the grammar.
///
/// The rows differ along what the rule generalises over: which part of the grammar the
/// identifier breaks (no ARN at all, no registration suffix, an account token that is not
/// twelve digits, a resource class that is not a stream) and which operation carries the
/// member. The last row breaks the member's `@length` as well, where the published expression
/// still has to be the one quoted.
#[tokio::test]
async fn a_consumer_arn_clause_quotes_the_published_expression() {
    let emulator = Emulator::new();
    let well_formed_but_unregistered = format!(
        "arn:aws:kinesis:{REGION}:{}:stream/consumer-grammar/consumer/reader",
        engine::EMULATOR_ACCOUNT_ID
    );

    // (case, the identifier, whether it breaks the member's length too)
    let identifiers: [(&str, String, bool); 5] = [
        ("no ARN at all", "consumer-one".to_string(), false),
        (
            "no registration suffix",
            well_formed_but_unregistered.clone(),
            false,
        ),
        (
            "an account token that is not twelve digits",
            format!("arn:aws:kinesis:{REGION}:00000000000000:stream/s/consumer/c:1700000000"),
            false,
        ),
        (
            "a resource class that is no stream",
            format!(
                "arn:aws:kinesis:{REGION}:{}:channel/c/consumer/reader:1700000000",
                engine::EMULATOR_ACCOUNT_ID
            ),
            false,
        ),
        (
            // Past the member's modelled `@length` ceiling of 2048 as well as outside its
            // expression, so the refusal carries more than one clause.
            "an identifier past the member's length ceiling",
            format!("arn:aws:kinesis:{REGION}:x/{}", "n".repeat(2048)),
            true,
        ),
    ];

    for (case, identifier, also_too_long) in identifiers {
        for operation in ["DeregisterStreamConsumer", "DescribeStreamConsumer"] {
            let case = format!("{case} at {operation}");
            let (code, message) = refusal(
                &emulator,
                &case,
                operation,
                &json!({ "ConsumerARN": identifier }),
            )
            .await;
            assert_eq!(
                code, VALIDATION_EXCEPTION,
                "case {case}: expected {VALIDATION_EXCEPTION}, got {code} with {message:?}"
            );
            assert!(
                message.contains(&format!(
                    "regular expression pattern: {CONSUMER_ARN_EXPRESSION}"
                )),
                "case {case}: expected the published expression \
                 {CONSUMER_ARN_EXPRESSION:?} quoted, got {message:?}"
            );
            if !also_too_long {
                assert_eq!(
                    message,
                    one_clause(&format!(
                        "Value '{identifier}' at 'consumerARN' failed to satisfy constraint: \
                         Member must satisfy regular expression pattern: \
                         {CONSUMER_ARN_EXPRESSION}"
                    )),
                    "case {case}: expected the one clause for a broken expression, got \
                     {message:?}"
                );
            }
        }
    }
}

/// RULE 3: a create that names a record distribution strategy for a stream whose capacity the
/// caller provisions is refused with the one FIXED sentence that rule has — nothing of the
/// request in it — and stores nothing; the same create of an ON-DEMAND stream is served and the
/// stream reports the strategy it named.
///
/// The rows differ along what the rule generalises over: how the request names the provisioned
/// mode (by its own shard count, or by naming the mode beside one), how many shards it asks
/// for, and which value of the strategy it carries.
#[tokio::test]
async fn a_provisioned_create_naming_a_strategy_is_refused_with_fixed_text() {
    let emulator = Emulator::new();

    // (case, the body apart from the strategy)
    let provisioned: [(&str, Value); 3] = [
        (
            "a count alone, which implies the provisioned mode",
            json!({ "ShardCount": 1 }),
        ),
        (
            "the mode named beside a count",
            json!({
                "ShardCount": 2,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_PROVISIONED },
            }),
        ),
        (
            "the mode named beside a wider shard map",
            json!({
                "ShardCount": 8,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_PROVISIONED },
            }),
        ),
    ];

    for (index, (case, body)) in provisioned.into_iter().enumerate() {
        for strategy in ["AUTO", "USER_PARTITION_KEY"] {
            let case = format!("{case} with {strategy}");
            let name = format!("provisioned-strategy-{index}-{strategy}");
            let mut body = body.clone();
            body["StreamName"] = json!(name);
            body["RecordDistributionStrategy"] = json!(strategy);

            let (code, message) = refusal(&emulator, &case, "CreateStream", &body).await;
            assert_eq!(
                code, "InvalidArgumentException",
                "case {case}: expected the modelled invalid-argument, got {code} with \
                 {message:?}"
            );
            assert_eq!(
                message, "RecordDistributionStrategy can only be set for On-Demand streams",
                "case {case}: expected the fixed sentence for that rule, got {message:?}"
            );
            assert_eq!(
                message, RECORD_DISTRIBUTION_STRATEGY_MODE_MESSAGE,
                "case {case}: the crate's own sentence is the one the wire carries"
            );
            assert!(
                !message.contains(strategy) && !message.contains(&name),
                "case {case}: expected no part of the request in the sentence, got {message:?}"
            );

            // Nothing was created: the refused name still names no stream.
            let (status, response) = emulator
                .call("DescribeStreamSummary", &json!({ "StreamName": name }))
                .await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case}: a refused create stores nothing, got {status} with {response}"
            );
        }
    }

    // The other half of the rule: an ON-DEMAND create naming a strategy is served, and the
    // stream reports exactly the strategy its create named.
    let served = "on-demand-strategy";
    emulator
        .ok(
            served,
            "CreateStream",
            &json!({
                "StreamName": served,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
                "RecordDistributionStrategy": "AUTO",
            }),
        )
        .await;
    poll_until_active(&emulator, served, served).await;
    let summary = emulator
        .ok(
            served,
            "DescribeStreamSummary",
            &json!({ "StreamName": served }),
        )
        .await;
    assert_eq!(
        summary["StreamDescriptionSummary"]["RecordDistributionStrategy"].as_str(),
        Some("AUTO"),
        "case {served}: expected the strategy the create named reported back, got {summary}"
    );
}

/// RULE 4, first half: a body value whose CLASS the member it is bound to cannot be read from
/// is refused `400 SerializationException` whose capitalized `Message` names that class and the
/// modelled type it could not be read as — and never the value.
///
/// The rows differ along what the rule generalises over: the class the body carried (number,
/// flag, text, array, object), the modelled type of the member (string, integer, blob), the
/// operation, and — twice over — two DIFFERENT values of one class at one member, which state
/// the same sentence because the value is no part of it.
#[tokio::test]
async fn an_unreadable_value_names_its_class_and_the_modelled_type() {
    let emulator = Emulator::new();

    // (case, operation, body, the sentence)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a number at a string member",
            "DescribeStreamSummary",
            json!({ "StreamName": 12 }),
            "NUMBER_VALUE can not be converted to a String",
        ),
        (
            "another number at the same member",
            "DescribeStreamSummary",
            json!({ "StreamName": -7 }),
            "NUMBER_VALUE can not be converted to a String",
        ),
        (
            "a fraction at the same member",
            "DescribeStreamSummary",
            json!({ "StreamName": 1.5 }),
            "NUMBER_VALUE can not be converted to a String",
        ),
        (
            "a flag at a string member",
            "DescribeStreamSummary",
            json!({ "StreamName": true }),
            "BOOLEAN_VALUE can not be converted to a String",
        ),
        (
            "an array at a string member",
            "DescribeStreamSummary",
            json!({ "StreamName": ["orders"] }),
            "ARRAY_VALUE can not be converted to a String",
        ),
        (
            "an object at a string member",
            "DescribeStreamSummary",
            json!({ "StreamName": { "name": "orders" } }),
            "OBJECT_VALUE can not be converted to a String",
        ),
        (
            "text at an integer member",
            "CreateStream",
            json!({ "StreamName": "counted", "ShardCount": "two" }),
            "STRING_VALUE can not be converted to an Integer",
        ),
        (
            "a flag at an integer member",
            "GetRecords",
            json!({ "ShardIterator": "any", "Limit": false }),
            "BOOLEAN_VALUE can not be converted to an Integer",
        ),
        (
            "a number at a blob member",
            "PutRecord",
            json!({ "StreamName": "any", "PartitionKey": "key", "Data": 5 }),
            "NUMBER_VALUE can not be converted to a Blob",
        ),
    ];

    for (case, operation, body, sentence) in rows {
        let (status, response) = emulator.call(operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case}: expected the serialization refusal, got {status} with {response}"
        );
        assert_eq!(
            error_code(&response),
            SERIALIZATION_EXCEPTION,
            "case {case}: expected the serialization class, got {response}"
        );
        assert_eq!(
            response.get("Message").and_then(Value::as_str),
            Some(sentence),
            "case {case}: expected the capitalized Message to read {sentence:?}, got {response}"
        );
        assert!(
            response.get("message").is_none(),
            "case {case}: a protocol-level error states its prose under the capitalized \
             member alone, got {response}"
        );
    }
}

/// RULE 4, second half: a JSON body carries a blob as base64 text, so text at a blob member
/// whose content no base64 alphabet spells is a serialization fault reported by its error CODE
/// alone — no message member in the body at all — while text that IS base64 is the blob it
/// spells and the write is served.
///
/// The rows differ along what the rule generalises over: how the text fails to be base64 (a
/// character outside the alphabet, a length no encoding produces, padding in the wrong place)
/// and how long it is. The served rows at the end span the encodings of a payload, of a single
/// byte and of no bytes at all.
#[tokio::test]
async fn an_undecodable_blob_is_reported_by_its_code_alone() {
    let emulator = Emulator::new();
    let stream = "undecodable-blob";
    emulator
        .ok(
            stream,
            "CreateStream",
            &json!({
                "StreamName": stream,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
            }),
        )
        .await;
    poll_until_active(&emulator, stream, stream).await;

    // (case, the text the body carries at `Data`)
    let undecodable: [(&str, String); 5] = [
        ("a character outside the alphabet", "not base64!".to_string()),
        ("a word of punctuation", "****".to_string()),
        ("a length no base64 encoding produces", "abcde".to_string()),
        ("padding where no padding belongs", "YQ=Q".to_string()),
        (
            "a long run of characters outside the alphabet",
            "!".repeat(1024),
        ),
    ];

    for (case, data) in undecodable {
        let (status, response) = emulator
            .call(
                "PutRecord",
                &json!({ "StreamName": stream, "PartitionKey": "key", "Data": data }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected the serialization refusal, got {status} with {response}"
        );
        assert_eq!(
            error_code(&response),
            SERIALIZATION_EXCEPTION,
            "case {case}: expected the serialization class, got {response}"
        );
        assert_eq!(
            response.as_object().map(|body| body.len()),
            Some(1),
            "case {case}: expected the error code alone in the body, got {response}"
        );
        assert!(
            response.get("Message").is_none() && response.get("message").is_none(),
            "case {case}: expected no message member at all, got {response}"
        );
        assert_eq!(
            error_message(&response),
            String::new(),
            "case {case}: expected no prose for this class, got {response}"
        );
    }

    // Text that IS base64 is the blob it spells: the write is served and the record is stored.
    for payload in [b"payload".to_vec(), b"x".to_vec(), Vec::new()] {
        let case = format!("a payload of {} bytes", payload.len());
        let written = emulator
            .ok(
                &case,
                "PutRecord",
                &json!({
                    "StreamName": stream,
                    "PartitionKey": "key",
                    "Data": aws_smithy_types::base64::encode(payload.as_slice()),
                }),
            )
            .await;
        assert!(
            written["SequenceNumber"].as_str().is_some_and(|sequence| !sequence.is_empty()),
            "case {case}: expected the write served with a sequence number, got {written}"
        );
    }
}
