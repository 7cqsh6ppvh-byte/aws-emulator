// SPDX-License-Identifier: CC0-1.0

//! What a constraint refusal says about an ACCOUNT IDENTIFIER the request carried.
//!
//! RULE: a clause of this service's `ValidationException` names the member's dotted path and
//! the requirement it failed, and for a member whose value is an Amazon Web Services account
//! identifier — "the Amazon Web Services account ID of the expected owner of the destination
//! bucket" (`S3StorageConfiguration$ExpectedBucketOwner`, a string the model bounds
//! `@length(12, 12)` and `@pattern("^\\d{12}$")`) — it states NO value at all: the refusal
//! carries the member, the bound and the expression, all from the model, and never the account
//! id the caller sent. Which half a clause states follows the MEMBER, so every member that
//! carries that account id is withheld the same way, whichever configuration of whichever
//! destination holds it, while a sibling member of the same structure is echoed as submitted.
//!
//! The recorded case this was derived from is one row below (an 11-character
//! `ExpectedBucketOwner` of a general purpose destination's storage configuration). The other
//! rows differ along what the rule generalises over: which constraint class the value broke
//! (below the length floor, above the ceiling, outside the expression), how many clauses the
//! refusal therefore holds, and which of the three member paths this model reaches that
//! account id through carried it.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use serde_json::{json, Value};

use crate::channel_lifecycle::{
    dead_letter_queue, role_arn, storage_configuration, stream_configuration, table_bucket_arn,
};
use crate::constraint_refusal_wording::envelope;
use crate::stream_tags::{error_code, error_message, stream_arn, Emulator, REGION};

/// The error code every constraint refusal of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The length both bounds of `ExpectedBucketOwner` state
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#ExpectedBucketOwner")` ->
/// `@length(min: 12, max: 12)`).
const OWNER_LENGTH: usize = 12;

/// The expression that member's values have to match, as a clause quotes one: the model's
/// `^\d{12}$` without the anchors a whole-value match is written with.
const OWNER_PATTERN: &str = r"\d{12}";

/// The clause a member whose value is WITHHELD earns: the path and the requirement alone.
fn withheld(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// The clause every other member earns: the value as submitted, then the path and the
/// requirement.
fn echoed(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value shorter than the member's `@length` floor failed.
fn below_the_floor() -> String {
    format!("Member must have length greater than or equal to {OWNER_LENGTH}")
}

/// The requirement a value longer than its ceiling failed.
fn above_the_ceiling() -> String {
    format!("Member must have length less than or equal to {OWNER_LENGTH}")
}

/// The requirement a value outside the member's `@pattern` failed.
fn outside_the_expression(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// A `CreateChannel` request delivering to a general purpose bucket whose storage
/// configuration is valid apart from the members `with` replaces.
fn create_to_bucket(with: &[(&str, Value)]) -> Value {
    let mut storage = storage_configuration("channel-destination");
    for (member, value) in with {
        storage[*member] = value.clone();
    }
    create_channel(json!({
        "S3DestinationConfiguration": { "StorageConfiguration": storage },
    }))
}

/// A `CreateChannel` request whose general purpose destination names the dead-letter queue
/// given.
fn create_with_dead_letter_queue(queue: Value) -> Value {
    create_channel(json!({
        "S3DestinationConfiguration": {
            "StorageConfiguration": storage_configuration("channel-destination"),
            "DeadLetterQueueS3Configuration": queue,
        },
    }))
}

/// A `CreateChannel` request whose streaming table destination names the dead-letter queue
/// given — the member that destination makes required.
fn create_to_tables(queue: Value) -> Value {
    create_channel(json!({
        "S3TablesDestinationConfiguration": {
            "DeadLetterQueueS3Configuration": queue,
            "S3TablesConfigurationList": [{
                "TableBucketARN": table_bucket_arn("channel-tables"),
                "Namespace": "records",
                "TableName": "deliveries",
                "CompressionType": "ZSTD",
            }],
        },
    }))
}

/// A `CreateChannel` request that is valid apart from the destination handed in, so a refusal
/// of it holds exactly the clauses the case is about.
fn create_channel(destination: Value) -> Value {
    let mut body = json!({
        "ChannelName": "owner-withholding",
        "ServiceExecutionRoleARN": role_arn("channel-delivery"),
        "StreamConfigurationList": [stream_configuration(
            &stream_arn(REGION, "owner-withholding-source"),
            "JSON",
            None,
        )],
    });
    if let (Some(members), Some(named)) = (body.as_object_mut(), destination.as_object()) {
        for (member, value) in named {
            members.insert(member.clone(), value.clone());
        }
    }
    body
}

/// A dead-letter queue configuration whose expected owner is the value given.
fn queue_owned_by(owner: &str) -> Value {
    let mut queue = dead_letter_queue("channel-dlq", "errors/");
    queue["ExpectedBucketOwner"] = json!(owner);
    queue
}

/// The one refusal `CreateChannel` answers `body` with: its message, once its status and code
/// are the ones a constraint failure earns.
async fn refusal(emulator: &Emulator, case: &str, body: &Value) -> String {
    let (status, response) = emulator.call("CreateChannel", body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the constraint refusal, got {status} with body {response}"
    );
    assert_eq!(
        error_code(&response),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {response}"
    );
    error_message(&response)
}

/// The clause of a member carrying an account identifier states no value, whichever
/// constraint it broke and whichever path reached it — and a sibling member of the same
/// structure is echoed as submitted.
#[tokio::test]
async fn an_account_identifier_is_never_echoed_into_a_refusal() {
    let emulator = Emulator::new();

    // The three member paths this model reaches `ExpectedBucketOwner` through, as the
    // validating walk spells them.
    let storage_owner = "s3DestinationConfiguration.storageConfiguration.expectedBucketOwner";
    let bucket_queue_owner =
        "s3DestinationConfiguration.deadLetterQueueS3Configuration.expectedBucketOwner";
    let tables_queue_owner =
        "s3TablesDestinationConfiguration.deadLetterQueueS3Configuration.expectedBucketOwner";

    // (case, the request, the clauses the refusal must carry in order — the EXPRESSION the
    // member's value has to match before that member's other requirements).
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "an owner one character short of the length both bounds state",
            create_to_bucket(&[("ExpectedBucketOwner", json!("1".repeat(OWNER_LENGTH - 1)))]),
            vec![
                withheld(storage_owner, &outside_the_expression(OWNER_PATTERN)),
                withheld(storage_owner, &below_the_floor()),
            ],
        ),
        (
            "an owner one character past it",
            create_to_bucket(&[("ExpectedBucketOwner", json!("1".repeat(OWNER_LENGTH + 1)))]),
            vec![
                withheld(storage_owner, &outside_the_expression(OWNER_PATTERN)),
                withheld(storage_owner, &above_the_ceiling()),
            ],
        ),
        (
            "an owner of no characters at all",
            create_to_bucket(&[("ExpectedBucketOwner", json!(""))]),
            vec![
                withheld(storage_owner, &outside_the_expression(OWNER_PATTERN)),
                withheld(storage_owner, &below_the_floor()),
            ],
        ),
        (
            "an owner of the stated length that is not all digits",
            create_to_bucket(&[(
                "ExpectedBucketOwner",
                json!(format!("{}x", "1".repeat(OWNER_LENGTH - 1))),
            )]),
            vec![withheld(
                storage_owner,
                &outside_the_expression(OWNER_PATTERN),
            )],
        ),
        (
            "the expected owner of a general purpose destination's dead-letter queue",
            create_with_dead_letter_queue(queue_owned_by(&"2".repeat(OWNER_LENGTH - 1))),
            vec![
                withheld(bucket_queue_owner, &outside_the_expression(OWNER_PATTERN)),
                withheld(bucket_queue_owner, &below_the_floor()),
            ],
        ),
        (
            "the expected owner of a streaming table destination's dead-letter queue",
            create_to_tables(queue_owned_by(&"3".repeat(OWNER_LENGTH + 1))),
            vec![
                withheld(tables_queue_owner, &outside_the_expression(OWNER_PATTERN)),
                withheld(tables_queue_owner, &above_the_ceiling()),
            ],
        ),
        (
            // The contrast: the member beside the account id in the SAME structure is quoted
            // with what was submitted, so what a clause withholds follows the member and not
            // the structure, the operation or the constraint class.
            "the bucket ARN beside that owner, which is echoed",
            create_to_bucket(&[("BucketARN", json!("not-a-bucket-arn"))]),
            vec![echoed(
                "not-a-bucket-arn",
                "s3DestinationConfiguration.storageConfiguration.bucketARN",
                // The model's own expression without its anchors
                // (`smithy_query(query="shape",shape="com.amazonaws.kinesis#S3StorageConfiguration")`
                // -> `BucketARN`).
                &outside_the_expression(r"arn:aws[-a-z0-9]*:s3:::[a-z0-9._-]{3,63}"),
            )],
        ),
    ];

    for (case, body, clauses) in rows {
        let stated = refusal(&emulator, case, &body).await;
        let expected = envelope(
            &clauses
                .iter()
                .map(String::as_str)
                .collect::<Vec<&str>>(),
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// No refusal of a request carrying an account identifier holds that identifier anywhere in
/// its message — not in a clause, not in the envelope, whatever else the request got wrong.
#[tokio::test]
async fn no_part_of_a_refusal_holds_the_submitted_account_id() {
    let emulator = Emulator::new();
    // Values of each class the member can break, every one of them a recognisable account-id
    // shaped string that must not come back.
    let owners = [
        "1".repeat(OWNER_LENGTH - 1),
        "2".repeat(OWNER_LENGTH + 1),
        format!("{}z", "3".repeat(OWNER_LENGTH - 1)),
    ];
    for owner in owners {
        let case = format!("an owner {owner:?} beside a channel name that is also refused");
        // A second broken member, so the refusal carries clauses about both and still echoes
        // nothing of the account id.
        let mut body = create_to_bucket(&[("ExpectedBucketOwner", json!(owner))]);
        body["ChannelName"] = json!("not a channel name!!");
        let stated = refusal(&emulator, &case, &body).await;
        assert!(
            !stated.contains(&owner),
            "case {case:?}: no part of the refusal states the account id, got {stated:?}"
        );
        assert!(
            stated.contains("expectedBucketOwner"),
            "case {case:?}: the refusal still names the member at fault, got {stated:?}"
        );
    }
}
