// SPDX-License-Identifier: CC0-1.0

//! Which position a `SequenceNumber` names, and which refusal it draws when it names
//! none.
//!
//! The rule pinned here: a client-supplied sequence number inside the numbering this
//! service issues from is a position to read FROM, not a claim about which shard issued
//! it. A number that sorts BELOW everything the addressed shard still retains asks for
//! the whole shard, so it positions at the oldest record the shard holds — its trim
//! horizon — for `AT_SEQUENCE_NUMBER` and `AFTER_SEQUENCE_NUMBER` alike; the
//! `StartingSequenceNumber` a shard advertises is where the shard BEGINS, not a lower
//! bound the input has to satisfy. `TrimmedDataAccessException` answers only a position
//! that has really aged out — "the operation attempted to read past the oldest stream
//! record in a shard", the 24 hour retention trim point — which a shard that has
//! trimmed NOTHING can never have. A BAD ARGUMENT (HTTP 400 `ValidationException`) is
//! left for what names no position at all: the member left out of the request, a value
//! that is not a number, a value below the numbering any stream is numbered from, and a
//! number past the end a CLOSED shard advertises.
//!
//! The distinction is what a consumer framework branches on: the trimmed refusal tells
//! a poller its checkpoint fell behind the retention window, so it restarts the shard
//! at `TRIM_HORIZON` and reprocesses everything, while a consumer resuming from a
//! checkpoint it did not mint itself — a parent or sibling shard's number, a watermark
//! deliberately set a little early — is simply placed at the start of the shard and
//! replays it.
//!
//! The rows span the class rather than one recorded number: one below each shard's own
//! advertised start and the start itself, a sibling shard's number asked across the
//! pair, the same value at the modelled minimum and maximum widths, a shard that
//! retains no record yet, each shard's own numbers across both sequence-number iterator
//! types, a number no record ever took, below the numbering and above a closed shard's
//! end, the member omitted, a value of the modelled length that is not a number at all,
//! and — on a shard that has trimmed, and on one that has trimmed everything it held —
//! a position genuinely behind the trim point.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use service_com_amazonaws_dynamodbstreams_dynamodbstreams_20120810 as streams;
use smithy_server_runtime::MultiServiceRouter;
use streams::ops::types::{AttributeValue, KeySchemaElement};
use streams::state::{
    AttributeMap, ComAmazonawsDynamodbstreamsDynamodbstreams20120810State as StreamsState,
    OperationType, RecordAppend, StreamRegistration, StreamViewType,
};

/// A SigV4 credential scope naming `dynamodb`, which is how a DynamoDB Streams request
/// is signed. Request authentication is off here, so only its routing signal matters.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/dynamodb/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=deadbeef";

const REGION: &str = "us-east-1";

/// A value of the modelled minimum length (21 characters) that is BELOW the numbering
/// every stream of this service is numbered from — numerically zero — so it names a
/// position in no shard of any stream rather than an early start point in one.
const ALL_ZEROS: &str = "000000000000000000000";

/// The same value at the modelled MAXIMUM length (40 characters): the bound is
/// `SequenceNumber` @length 21..40 and the comparison is numeric, so the width a client
/// pads to changes nothing about which value it sent.
const ALL_ZEROS_WIDEST: &str = "0000000000000000000000000000000000000000";

/// The modelled maximum length, which a client may pad a shorter number out to.
const WIDEST_SEQUENCE_NUMBER: usize = 40;

/// The lowest value the numbering every stream is numbered from can produce: the
/// smallest number of the modelled minimum length, 21 digits. `in_sequence_number_space`
/// is the service's own boundary and the rows below hold it to this value, so a client
/// can tell a start point the numbering could have issued from one it could not.
const LOWEST_ISSUABLE: &str = "100000000000000000000";

/// A sequence number of the modelled length above every number this service has
/// handed out: 21 nines.
const ALL_NINES: &str = "999999999999999999999";

/// The whole refusal a sequence number that names no position in the addressed shard
/// draws.
const INVALID_FOR_SHARD: &str = "Invalid SequenceNumber for the shard";

/// The whole refusal a sequence-number iterator type with no `SequenceNumber` draws.
const SEQUENCE_NUMBER_NULL: &str =
    "One or more parameter values were invalid: SequenceNumber cannot be null";

fn build() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(streams::EmulatedService::new(Arc::clone(&engine)));
    (engine, router)
}

async fn call(
    router: &MultiServiceRouter,
    operation: &str,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("http://localhost/")
        .header("authorization", AUTHORIZATION)
        .header(
            "x-amz-target",
            format!("DynamoDBStreams_20120810.{operation}"),
        )
        .header("content-type", "application/x-amz-json-1.0")
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null);
    (status, parsed)
}

/// A whole-second instant `seconds` before now.
fn seconds_ago(seconds: u64) -> SystemTime {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_secs();
    UNIX_EPOCH + Duration::from_secs(now - seconds)
}

fn register(engine: &engine::InMemoryEngine, table_name: &str, at: SystemTime) -> String {
    engine
        .state::<StreamsState>()
        .lock()
        .register_stream(
            &StreamRegistration {
                table_name: table_name.to_string(),
                stream_view_type: StreamViewType::NewImage,
                key_schema: vec![KeySchemaElement {
                    attribute_name: "Id".to_string(),
                    key_type: "HASH".to_string(),
                }],
                region: REGION.to_string(),
            },
            at,
        )
        .expect("the registry accepts the registration")
}

fn keys_of(id: &str) -> AttributeMap {
    HashMap::from([("Id".to_string(), AttributeValue::S(id.to_string()))])
}

/// Publish one `INSERT` onto `stream_arn` — the seam DynamoDB's item writes call —
/// and return the sequence number it was given.
fn append(
    engine: &engine::InMemoryEngine,
    stream_arn: &str,
    id: &str,
    at: SystemTime,
) -> String {
    engine
        .state::<StreamsState>()
        .lock()
        .append_record(
            stream_arn,
            &RecordAppend {
                event_name: OperationType::Insert,
                keys: keys_of(id),
                new_image: Some(keys_of(id)),
                old_image: None,
            },
            at,
        )
        .unwrap_or_else(|rejected| panic!("the registry must take the record, got {rejected}"))
}

/// The wire error code of a refusal, as an SDK client matches it.
fn error_code(body: &serde_json::Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The message a refusal carries, under either of the casings a client reads it by.
fn message(body: &serde_json::Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Every shard the stream serves, as `DescribeStream` reports it (creation order).
async fn shards(router: &MultiServiceRouter, stream_arn: &str) -> Vec<serde_json::Value> {
    let (status, body) =
        call(router, "DescribeStream", serde_json::json!({"StreamArn": stream_arn})).await;
    assert_eq!(status, 200, "DescribeStream answered {status} with {body}");
    body["StreamDescription"]["Shards"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn shard_id(shard: &serde_json::Value) -> String {
    shard["ShardId"]
        .as_str()
        .unwrap_or_else(|| panic!("no ShardId in {shard}"))
        .to_string()
}

/// The `StartingSequenceNumber` the shard itself advertises.
fn starting_sequence_number(shard: &serde_json::Value) -> String {
    shard["SequenceNumberRange"]["StartingSequenceNumber"]
        .as_str()
        .unwrap_or_else(|| panic!("no StartingSequenceNumber in {shard}"))
        .to_string()
}

/// One below `sequence_number`, zero-padded to the width it came in: the start point a
/// consumer resuming "a little earlier than my last position" sends.
fn one_below(sequence_number: &str) -> String {
    let value: u128 = sequence_number
        .parse()
        .unwrap_or_else(|error| panic!("{sequence_number} is a decimal number: {error}"));
    let width = sequence_number.len();
    format!("{:0width$}", value - 1, width = width)
}

/// The same value zero-padded out to `width` characters: leading zeros are not part of
/// a decimal number, so the padded form names the same position.
fn widened(sequence_number: &str, width: usize) -> String {
    format!("{sequence_number:0>width$}")
}

/// What one row expects: either the sequence numbers the minted iterator delivers, or
/// the error code the request is refused with — together with the whole message where
/// the wording is itself a requirement.
type Outcome = Result<Vec<String>, (&'static str, Option<&'static str>)>;

/// Ask for an iterator and, where the row expects one, read one page through it.
async fn check_row(
    router: &MultiServiceRouter,
    case: &str,
    stream_arn: &str,
    shard: &str,
    iterator_type: &str,
    sequence_number: Option<&str>,
    expected: &Outcome,
) {
    let mut body = serde_json::json!({
        "StreamArn": stream_arn,
        "ShardId": shard,
        "ShardIteratorType": iterator_type,
    });
    if let (Some(target), Some(number)) = (body.as_object_mut(), sequence_number) {
        target.insert(
            "SequenceNumber".to_string(),
            serde_json::Value::String(number.to_string()),
        );
    }
    let (status, minted) = call(router, "GetShardIterator", body).await;

    let delivered = match expected {
        Err((code, text)) => {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with {minted}"
            );
            assert_eq!(
                error_code(&minted),
                *code,
                "case {case:?}: expected error code {code}, got {minted}"
            );
            if let Some(text) = text {
                assert_eq!(
                    message(&minted),
                    *text,
                    "case {case:?}: expected the message {text:?}, got {}",
                    message(&minted)
                );
            }
            return;
        }
        Ok(delivered) => delivered,
    };

    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {minted}"
    );
    let iterator = minted["ShardIterator"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ShardIterator in {minted}"));
    let (status, page) = call(
        router,
        "GetRecords",
        serde_json::json!({ "ShardIterator": iterator }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetRecords answered {status} with {page}"
    );
    let read: Vec<String> = page["Records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|record| {
            record["dynamodb"]["SequenceNumber"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(
        &read, delivered,
        "case {case:?}: expected the iterator to deliver {delivered:?}, got {read:?}"
    );
}

/// A stream that has ROLLED: the closed parent shard and the open child it rolled
/// into, two records each, with nothing trimmed. Two shards is what lets a number be
/// foreign to the shard it is asked on while still being a number this stream really
/// handed out — the parent advertises an end, the child does not.
struct Rolled {
    stream_arn: String,
    parent: String,
    child: String,
    parent_records: Vec<String>,
    child_records: Vec<String>,
    /// The shards as `DescribeStream` reports them, in creation order: the bounds the
    /// rows are judged against are the ones the service itself advertises.
    listed: Vec<serde_json::Value>,
}

async fn rolled_stream(engine: &engine::InMemoryEngine, router: &MultiServiceRouter) -> Rolled {
    let base = seconds_ago(600);
    let stream_arn = register(engine, "ledger", base);
    let parent_records = vec![
        append(engine, &stream_arn, "a-0", base),
        append(engine, &stream_arn, "a-1", base + Duration::from_secs(1)),
    ];
    engine
        .state::<StreamsState>()
        .lock()
        .roll_shard(&stream_arn, base + Duration::from_secs(2))
        .expect("the stream has an open shard to roll");
    let child_records = vec![
        append(engine, &stream_arn, "b-0", base + Duration::from_secs(3)),
        append(engine, &stream_arn, "b-1", base + Duration::from_secs(4)),
    ];

    let listed = shards(router, &stream_arn).await;
    assert_eq!(
        listed.len(),
        2,
        "the rolled stream must serve the parent and the child, got {listed:?}"
    );
    assert_eq!(
        listed[0]["SequenceNumberRange"]["EndingSequenceNumber"].as_str(),
        Some(parent_records[1].as_str()),
        "a closed shard advertises where it ends, got {}",
        listed[0]
    );
    assert_eq!(
        listed[1]["SequenceNumberRange"].get("EndingSequenceNumber"),
        None,
        "an open shard advertises no end, got {}",
        listed[1]
    );
    Rolled {
        parent: shard_id(&listed[0]),
        child: shard_id(&listed[1]),
        stream_arn,
        parent_records,
        child_records,
        listed,
    }
}

#[tokio::test]
async fn a_sequence_number_below_an_untrimmed_shards_start_reads_from_its_first_record() {
    let (engine, router) = build();
    let stream = rolled_stream(&engine, &router).await;
    let parent_start = starting_sequence_number(&stream.listed[0]);
    let child_start = starting_sequence_number(&stream.listed[1]);
    // Nothing has aged out, so every record each shard ever took is still there: that
    // is what makes a start point below the shard's own start an EARLY start point
    // rather than a position whose records are gone.
    for (shard, expected) in [
        (&stream.parent, &stream.parent_records),
        (&stream.child, &stream.child_records),
    ] {
        check_row(
            &router,
            &format!("TRIM_HORIZON on {shard} retains everything"),
            &stream.stream_arn,
            shard,
            "TRIM_HORIZON",
            None,
            &Ok(expected.clone()),
        )
        .await;
    }

    let below_parent = one_below(&parent_start);
    let below_child = one_below(&child_start);
    // The numbering keeps room BELOW the first number it issues, which is what makes
    // a step back from the very first shard's start a number the numbering could have
    // produced rather than one outside it: both shards open strictly above the floor,
    // and so does one below each of their starts.
    for (case, value) in [
        ("the parent's own start", parent_start.as_str()),
        ("the child's own start", child_start.as_str()),
        ("one below the parent's start", below_parent.as_str()),
        ("one below the child's start", below_child.as_str()),
    ] {
        assert_eq!(
            streams::state::compare_sequence_numbers(value, LOWEST_ISSUABLE),
            std::cmp::Ordering::Greater,
            "case {case:?}: expected a value above the numbering's floor \
             {LOWEST_ISSUABLE}, got {value}"
        );
        assert!(
            streams::state::in_sequence_number_space(value),
            "case {case:?}: expected {value} to be a number the numbering can produce"
        );
    }
    assert!(
        !streams::state::in_sequence_number_space(ALL_ZEROS),
        "case the zero value: expected {ALL_ZEROS} to fall below the numbering"
    );

    let rows: Vec<(String, &str, &str, String, Vec<String>)> = vec![
        (
            "one below the open child's own StartingSequenceNumber, AT".to_string(),
            stream.child.as_str(),
            "AT_SEQUENCE_NUMBER",
            below_child.clone(),
            stream.child_records.clone(),
        ),
        (
            "one below the open child's own StartingSequenceNumber, AFTER".to_string(),
            stream.child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            below_child.clone(),
            stream.child_records.clone(),
        ),
        (
            "one below the closed parent's StartingSequenceNumber, AT".to_string(),
            stream.parent.as_str(),
            "AT_SEQUENCE_NUMBER",
            below_parent.clone(),
            stream.parent_records.clone(),
        ),
        (
            "one below the closed parent's StartingSequenceNumber, AFTER".to_string(),
            stream.parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            below_parent.clone(),
            stream.parent_records.clone(),
        ),
        // The shard OPENS at its StartingSequenceNumber, before its first record takes
        // a number of its own, so the advertised bound itself names no record: both
        // types start at the first record.
        (
            "the child's own StartingSequenceNumber, AT".to_string(),
            stream.child.as_str(),
            "AT_SEQUENCE_NUMBER",
            child_start.clone(),
            stream.child_records.clone(),
        ),
        (
            "the child's own StartingSequenceNumber, AFTER".to_string(),
            stream.child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            child_start.clone(),
            stream.child_records.clone(),
        ),
        // The sibling checkpoint: a number the PARENT handed out, asked on the child
        // that succeeded it.
        (
            "the parent's last number asked on the child, AT".to_string(),
            stream.child.as_str(),
            "AT_SEQUENCE_NUMBER",
            stream.parent_records[1].clone(),
            stream.child_records.clone(),
        ),
        (
            "the parent's last number asked on the child, AFTER".to_string(),
            stream.child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            stream.parent_records[1].clone(),
            stream.child_records.clone(),
        ),
        // The width a client pads to is not part of the value: the same early start
        // point at the modelled minimum and maximum lengths lands in the same place.
        (
            "one below the child's start at the modelled maximum width, AT".to_string(),
            stream.child.as_str(),
            "AT_SEQUENCE_NUMBER",
            widened(&below_child, WIDEST_SEQUENCE_NUMBER),
            stream.child_records.clone(),
        ),
        (
            "one below the child's start at the modelled maximum width, AFTER".to_string(),
            stream.child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            widened(&below_child, WIDEST_SEQUENCE_NUMBER),
            stream.child_records.clone(),
        ),
        // The lowest number the numbering can produce, asked on a shard that starts
        // well above it: still a start point, still the whole shard.
        (
            "the floor of the numbering on the closed parent, AFTER".to_string(),
            stream.parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            LOWEST_ISSUABLE.to_string(),
            stream.parent_records.clone(),
        ),
        // The neighbouring boundary the clamp must not swallow: AT a record's own
        // number includes that record, AFTER it skips it.
        (
            "the child's first record's own number, AT".to_string(),
            stream.child.as_str(),
            "AT_SEQUENCE_NUMBER",
            stream.child_records[0].clone(),
            stream.child_records.clone(),
        ),
        (
            "the child's first record's own number, AFTER".to_string(),
            stream.child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            stream.child_records[0].clone(),
            stream.child_records[1..].to_vec(),
        ),
    ];

    for (case, shard, iterator_type, sequence_number, delivered) in rows {
        check_row(
            &router,
            &case,
            &stream.stream_arn,
            shard,
            iterator_type,
            Some(sequence_number.as_str()),
            &Ok(delivered),
        )
        .await;
    }

    // The record the clamped iterator lands on is the shard's first one WHOLE, not just
    // its number: a consumer replaying the shard from the beginning reads the change
    // itself.
    for iterator_type in ["AT_SEQUENCE_NUMBER", "AFTER_SEQUENCE_NUMBER"] {
        let case = format!("one below the child's start, {iterator_type}");
        let (status, minted) = call(
            &router,
            "GetShardIterator",
            serde_json::json!({
                "StreamArn": stream.stream_arn,
                "ShardId": stream.child,
                "ShardIteratorType": iterator_type,
                "SequenceNumber": below_child,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {minted}"
        );
        let (status, page) = call(
            &router,
            "GetRecords",
            serde_json::json!({ "ShardIterator": minted["ShardIterator"] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetRecords answered {status} with {page}"
        );
        let first = &page["Records"][0];
        for (member, pointer, expected) in [
            ("eventName", "/eventName", "INSERT"),
            ("Keys", "/dynamodb/Keys/Id/S", "b-0"),
            ("NewImage", "/dynamodb/NewImage/Id/S", "b-0"),
            (
                "SequenceNumber",
                "/dynamodb/SequenceNumber",
                stream.child_records[0].as_str(),
            ),
        ] {
            let read = first.pointer(pointer).and_then(serde_json::Value::as_str);
            assert_eq!(
                read,
                Some(expected),
                "case {case:?}: expected {member} {expected:?}, got {read:?} in {first}"
            );
        }
    }

    // The limit of the same rule: a shard that retains no record YET has trimmed
    // nothing either, so an early start point is placed where its first record will
    // land and reads an empty page rather than being refused.
    engine
        .state::<StreamsState>()
        .lock()
        .roll_shard(&stream.stream_arn, SystemTime::now())
        .expect("the stream has an open shard to roll");
    let listed = shards(&router, &stream.stream_arn).await;
    let empty = shard_id(
        listed
            .last()
            .expect("the second roll opened a third shard"),
    );
    for iterator_type in ["AT_SEQUENCE_NUMBER", "AFTER_SEQUENCE_NUMBER"] {
        check_row(
            &router,
            &format!("the numbering's floor on a shard with no records yet, {iterator_type}"),
            &stream.stream_arn,
            &empty,
            iterator_type,
            Some(LOWEST_ISSUABLE),
            &Ok(Vec::new()),
        )
        .await;
    }
}

/// The refusals left: a value that names no position in the addressed shard, and a
/// request that cannot be read as a position at all.
///
/// Below the numbering every stream is numbered from, and past the end a CLOSED shard
/// advertises, are the two ends of "no position in this shard"; they share one message,
/// which is fixed text and echoes nothing the request carried.
#[tokio::test]
async fn a_sequence_number_that_names_no_position_in_the_shard_is_a_bad_argument() {
    let (engine, router) = build();
    let stream = rolled_stream(&engine, &router).await;
    let parent = stream.parent.clone();
    let child = stream.child.clone();
    let parent_records = stream.parent_records.clone();
    let child_records = stream.child_records.clone();
    let stream_arn = stream.stream_arn.clone();

    let rows: Vec<(String, &str, &str, Option<&str>, Outcome)> = vec![
        // Below the numbering: numerically zero at the modelled minimum and maximum
        // widths, which no shard of any stream can hold a position for.
        (
            "all zeros on the open child".to_string(),
            child.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some(ALL_ZEROS),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
        (
            "all zeros on the closed parent".to_string(),
            parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            Some(ALL_ZEROS),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
        (
            "all zeros at the modelled maximum width on the open child".to_string(),
            child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            Some(ALL_ZEROS_WIDEST),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
        // Past the end the closed parent advertises.
        (
            "the child's first number asked on the closed parent".to_string(),
            parent.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some(child_records[0].as_str()),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
        (
            "all nines on the closed parent".to_string(),
            parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            Some(ALL_NINES),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
        (
            "a value of the modelled length that is not a number".to_string(),
            child.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some("not-a-sequence-number"),
            Err((
                "ValidationException",
                Some("SequenceNumber must contain numeric characters only"),
            )),
        ),
        (
            "AT_SEQUENCE_NUMBER with no SequenceNumber".to_string(),
            child.as_str(),
            "AT_SEQUENCE_NUMBER",
            None,
            Err(("ValidationException", Some(SEQUENCE_NUMBER_NULL))),
        ),
        (
            "AFTER_SEQUENCE_NUMBER with no SequenceNumber".to_string(),
            parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            None,
            Err(("ValidationException", Some(SEQUENCE_NUMBER_NULL))),
        ),
        // The controls: a number a record of this shard really took positions the
        // iterator at it, and an open shard advertises no upper end, so a number past
        // its newest record reads from where the next append will land.
        (
            "the child's own first number, AT".to_string(),
            child.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some(child_records[0].as_str()),
            Ok(child_records.clone()),
        ),
        (
            "the child's own first number, AFTER".to_string(),
            child.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            Some(child_records[0].as_str()),
            Ok(child_records[1..].to_vec()),
        ),
        (
            "the parent's own first number, AT".to_string(),
            parent.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some(parent_records[0].as_str()),
            Ok(parent_records.clone()),
        ),
        (
            "the parent's own last number, AFTER".to_string(),
            parent.as_str(),
            "AFTER_SEQUENCE_NUMBER",
            Some(parent_records[1].as_str()),
            Ok(Vec::new()),
        ),
        (
            "all nines on the open shard".to_string(),
            child.as_str(),
            "AT_SEQUENCE_NUMBER",
            Some(ALL_NINES),
            Ok(Vec::new()),
        ),
    ];

    for (case, shard, iterator_type, sequence_number, expected) in rows {
        check_row(
            &router,
            &case,
            &stream_arn,
            shard,
            iterator_type,
            sequence_number,
            &expected,
        )
        .await;
    }
}

#[tokio::test]
async fn only_a_position_behind_the_trim_point_is_a_trimmed_data_error() {
    // One shard holding a record older than the documented 24 hour retention limit and
    // one inside it. The old record's position is one this shard has TRIMMED, which is
    // exactly what the trimmed refusal is for — and so is every earlier start point
    // inside the numbering, because a shard that has trimmed retains nothing older than
    // its oldest remaining record. A value BELOW the numbering is still the bad
    // argument it is everywhere else: nothing about this shard makes it a position.
    let (engine, router) = build();
    let stream_arn = register(&engine, "ledger", seconds_ago(30 * 60 * 60));
    let trimmed = append(&engine, &stream_arn, "old", seconds_ago(26 * 60 * 60));
    let retained = append(&engine, &stream_arn, "fresh", seconds_ago(60));

    let listed = shards(&router, &stream_arn).await;
    let shard = shard_id(&listed[0]);
    let before_the_trimmed_record = one_below(&trimmed);

    let rows: Vec<(&str, &str, Option<&str>, Outcome)> = vec![
        (
            "the trimmed record's own number",
            "AT_SEQUENCE_NUMBER",
            Some(trimmed.as_str()),
            // The code is the requirement here; the wording of this refusal is the
            // emulator's own, unlike the validation messages above.
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "the retained record's own number",
            "AT_SEQUENCE_NUMBER",
            Some(retained.as_str()),
            Ok(vec![retained.clone()]),
        ),
        (
            "one below the trimmed record, inside the numbering",
            "AT_SEQUENCE_NUMBER",
            Some(before_the_trimmed_record.as_str()),
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "the floor of the numbering on the same shard",
            "AFTER_SEQUENCE_NUMBER",
            Some(LOWEST_ISSUABLE),
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "all zeros, below the numbering, on the same shard",
            "AT_SEQUENCE_NUMBER",
            Some(ALL_ZEROS),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
    ];

    for (case, iterator_type, sequence_number, expected) in rows {
        check_row(
            &router,
            case,
            &stream_arn,
            &shard,
            iterator_type,
            sequence_number,
            &expected,
        )
        .await;
    }
}

#[tokio::test]
async fn a_shard_that_retains_nothing_answers_every_number_as_trimmed() {
    // The limit case of the same rule: once a shard has trimmed everything it held it
    // retains no number to compare against, so it cannot tell a number it issued and
    // trimmed from one above it that it never issued — and both are positions whose
    // records are gone, which is what the trimmed refusal says. A start point inside
    // the numbering but below everything it ever held is gone the same way, while a
    // value below the numbering names no position here either.
    let (engine, router) = build();
    let stream_arn = register(&engine, "ledger", seconds_ago(40 * 60 * 60));
    let trimmed = append(&engine, &stream_arn, "only", seconds_ago(26 * 60 * 60));

    let listed = shards(&router, &stream_arn).await;
    let shard = shard_id(&listed[0]);
    // The trim has already happened by the time the shard is described: nothing is
    // retained, and the rows below are judged against that.
    let rows: Vec<(&str, Option<&str>, Outcome)> = vec![
        (
            "its own trimmed number",
            Some(trimmed.as_str()),
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "a higher number it never issued",
            Some(ALL_NINES),
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "the floor of the numbering, below everything it ever held",
            Some(LOWEST_ISSUABLE),
            Err(("TrimmedDataAccessException", None)),
        ),
        (
            "all zeros, below the numbering altogether",
            Some(ALL_ZEROS),
            Err(("ValidationException", Some(INVALID_FOR_SHARD))),
        ),
    ];

    for (case, sequence_number, expected) in rows {
        check_row(
            &router,
            case,
            &stream_arn,
            &shard,
            "AT_SEQUENCE_NUMBER",
            sequence_number,
            &expected,
        )
        .await;
    }
}
