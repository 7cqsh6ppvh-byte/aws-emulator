// SPDX-License-Identifier: CC0-1.0

//! A Kinesis-sourced Firehose stream whose producer packed several user records into ONE
//! record of the source, driven over the wire to the destination.
//!
//! The rule under test: **a Firehose stream reading a Kinesis data stream as its source is a
//! CONSUMER of that stream, so a record whose producer framed several user records into it is
//! ingested as those user records — one Firehose record each, in the order they were packed —
//! and the frame itself (its magic prefix, its protobuf envelope and its trailing digest)
//! never reaches the destination. A retrieved record that does not carry that framing is
//! ingested exactly as the source held it.**
//!
//! The framing is the one every consumer of such a stream reads: the four magic bytes
//! [`MAGIC`], a protobuf message carrying the user records with the partition keys they were
//! published under in a table beside them, and the MD5 digest of those protobuf bytes. This
//! suite WRITES those bytes itself, field number by field number, so what the emulator is
//! asked to read is a producer's own frame rather than a round trip through the same code.
//!
//! The rows differ along what the rule generalises over: how many user records one record
//! packs, what those payloads are (text, bytes that are not text, bytes that themselves start
//! with the magic prefix), how many framed records the producer publishes, whether a published
//! record is framed at all, and whether a frame is one this reads as the framing — a frame
//! whose digest is not the one over its protobuf bytes is a producer's own bytes, so it is
//! delivered verbatim.
//!
//! Nothing here is asserted about how fast the host ran: every wait polls for the CONDITION
//! under a generous deadline, and what the destination holds is re-read at each of those
//! readings.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::delivery_stream_lifecycle::ROLE_ARN;
use crate::destination_delivery::{offsets, Emulator};
use crate::kinesis_source_ingestion::{
    concatenated, create_source_stream, delivered_payloads, occurrences, once, put_to_source,
    stays_delivered, POLL_INTERVAL,
};

/// The four bytes the aggregated-record framing begins with, as every producer library writes
/// them and every consumer of such a stream reads them.
const MAGIC: [u8; 4] = [0xF3, 0x89, 0x9A, 0xC2];

/// How long a stream is given to report itself usable, which is a clock-owed span of its own.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);

/// The `DeliveryStreamStatus` a stream retrieves and delivers data in.
const ACTIVE: &str = "ACTIVE";

/// One record a producer publishes to the source stream.
#[derive(Debug, Clone)]
enum Published {
    /// A frame packing these payloads: the destination holds each payload on its own, and no
    /// byte of the frame around them.
    Packed(Vec<Vec<u8>>),
    /// A record published as it stands: the destination holds exactly those bytes.
    Plain(Vec<u8>),
    /// A frame packing these payloads whose trailing digest is NOT the one over its protobuf
    /// bytes: not the framing, so the destination holds the frame verbatim.
    MisDigested(Vec<Vec<u8>>),
}

impl Published {
    /// The bytes the producer writes to the source for this record.
    fn source_record(&self) -> Vec<u8> {
        match self {
            Self::Packed(payloads) => framed(&aggregated_record(payloads), Digest::OverTheMessage),
            Self::Plain(data) => data.clone(),
            Self::MisDigested(payloads) => {
                framed(&aggregated_record(payloads), Digest::OverOtherBytes)
            }
        }
    }

    /// The pieces this record is expected to put at the destination, each exactly once: the
    /// packed payloads for a frame, and the record's own bytes for everything else.
    fn delivered_pieces(&self) -> Vec<Vec<u8>> {
        match self {
            Self::Packed(payloads) => payloads.clone(),
            Self::Plain(_) | Self::MisDigested(_) => vec![self.source_record()],
        }
    }
}

/// One case: the records a producer publishes to the source stream, in order.
struct Row {
    case: &'static str,
    published: Vec<Published>,
}

/// A payload carrying `marker`, padded with a filler byte no marker holds so a row can carry
/// payloads of several sizes without one being a window of another.
fn payload(marker: &str, filler: usize) -> Vec<u8> {
    let mut payload = marker.as_bytes().to_vec();
    payload.extend(std::iter::repeat_n(b'.', filler));
    payload
}

/// The cases.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one record packing three text payloads",
            published: vec![Published::Packed(vec![
                payload("|one-of-three|", 0),
                payload("|two-of-three|", 0),
                payload("|three-of-three|", 0),
            ])],
        },
        Row {
            case: "a record packing a single user record",
            published: vec![Published::Packed(vec![payload("|packed-alone|", 0)])],
        },
        Row {
            case: "payloads that are not text, one of them framed-looking",
            published: vec![Published::Packed(vec![
                [MAGIC.as_slice(), b"|payload-starting-with-the-magic|"].concat(),
                [b"|bytes-that-are-not-text|".as_slice(), &[0u8, 0xFF, 0x7F]].concat(),
                payload("|padded-payload|", 4_096),
            ])],
        },
        Row {
            case: "a plain record published between two framed ones",
            published: vec![
                Published::Packed(vec![
                    payload("|first-frame-a|", 0),
                    payload("|first-frame-b|", 0),
                ]),
                Published::Plain(payload("|published-unframed|", 32)),
                Published::Packed(vec![
                    payload("|second-frame-a|", 0),
                    payload("|second-frame-b|", 0),
                    payload("|second-frame-c|", 0),
                ]),
            ],
        },
        Row {
            case: "a frame whose digest is over other bytes is delivered verbatim",
            published: vec![
                Published::MisDigested(vec![payload("|not-really-framed|", 0)]),
                Published::Plain(payload("|plain-beside-it|", 0)),
            ],
        },
    ]
}

#[tokio::test]
async fn a_source_records_packed_user_records_are_what_the_destination_holds() {
    for (ordinal, row) in rows().into_iter().enumerate() {
        let emulator = Emulator::new();
        let bucket = format!("packed-bucket-{ordinal}");
        let source = format!("packed-source-{ordinal}");
        let stream = format!("packed-stream-{ordinal}");
        emulator.create_bucket(&bucket).await;
        let source_arn = create_source_stream(&emulator, &source, 1).await;
        create_source_fed_stream(&emulator, &stream, &source_arn, &bucket).await;

        for (index, published) in row.published.iter().enumerate() {
            put_to_source(
                &emulator,
                &source,
                &format!("pk-{index}"),
                &published.source_record(),
            )
            .await;
        }

        // Every piece the records are expected to put at the destination — the packed payloads
        // of a frame, the bytes of a record left whole — each exactly once.
        let expected: Vec<Vec<u8>> = row
            .published
            .iter()
            .flat_map(Published::delivered_pieces)
            .collect();
        let bodies = delivered_payloads(&emulator, row.case, &bucket, "", &expected).await;

        // An object whose first bytes are the magic prefix begins with a PAYLOAD that carries
        // it — never with a frame this read as the framing: the envelope is not what a reader
        // of the destination finds at the head of an object.
        for (key, body) in &bodies {
            if !body.starts_with(&MAGIC) {
                continue;
            }
            assert!(
                expected
                    .iter()
                    .any(|piece| piece.starts_with(&MAGIC) && body.starts_with(piece)),
                "case {:?}: the object {key:?} begins with the frame's magic prefix rather \
                 than with a delivered payload, got {:?}",
                row.case,
                head(body)
            );
        }

        // And the magic prefix is at the destination exactly as often as the delivered pieces
        // themselves carry it — never for a frame that was read as the framing. The count is
        // read off the pieces rather than written here, so a row cannot drift from its own
        // payloads.
        let magic_in_pieces: usize = expected
            .iter()
            .map(|piece| occurrences(piece, &MAGIC))
            .sum();
        let held = concatenated(&emulator, &bucket, "").await;
        let magic_delivered = occurrences(&held, &MAGIC);
        assert_eq!(
            magic_delivered, magic_in_pieces,
            "case {:?}: the magic prefix belongs at the destination {magic_in_pieces} time(s) \
             — only where a delivered payload carries it — got {magic_delivered}",
            row.case
        );

        // Each piece stays there exactly once, and the destination holds those pieces and
        // nothing else: no envelope, no digest, and nothing delivered twice.
        stays_delivered(&emulator, row.case, &bucket, "", &once(&expected)).await;
    }
}

/// RULE, from the other end: the user records a frame carries reach the destination in the
/// order the producer packed them, however many objects the buffer was flushed into.
#[tokio::test]
async fn the_order_the_user_records_were_packed_in_is_the_order_they_are_delivered_in() {
    let emulator = Emulator::new();
    let bucket = "packed-order-bucket".to_string();
    let source = "packed-order-source".to_string();
    let stream = "packed-order-stream".to_string();
    emulator.create_bucket(&bucket).await;
    let source_arn = create_source_stream(&emulator, &source, 1).await;
    create_source_fed_stream(&emulator, &stream, &source_arn, &bucket).await;

    // Twelve payloads in one frame, each carrying its own position.
    let payloads: Vec<Vec<u8>> = (0..12)
        .map(|at| payload(&format!("|packed-{at:04}|"), 0))
        .collect();
    put_to_source(
        &emulator,
        &source,
        "pk-order",
        &Published::Packed(payloads.clone()).source_record(),
    )
    .await;

    let bodies = delivered_payloads(
        &emulator,
        "the packed order is the delivered order",
        &bucket,
        "",
        &payloads,
    )
    .await;
    // The objects are read in key order, which is the order the buffers were flushed in, so
    // the offsets of the payloads over that concatenation are their delivered order.
    let held: Vec<u8> = bodies.values().flatten().copied().collect();
    let mut at = Vec::new();
    for (index, payload) in payloads.iter().enumerate() {
        let found = offsets(&held, payload);
        assert_eq!(
            found.len(),
            1,
            "the payload packed at {index} is delivered exactly once, got {found:?}"
        );
        at.push(found[0]);
    }
    let mut sorted = at.clone();
    sorted.sort_unstable();
    assert_eq!(
        at, sorted,
        "the payloads are delivered in the order they were packed, got the offsets {at:?}"
    );
}

/// Create the `KinesisStreamAsSource` stream `name` reading `source_arn` into `bucket`, and
/// wait for it to report itself usable.
///
/// `IntervalInSeconds` 0 with the smallest `SizeInMBs`, the shortest window the member admits:
/// these cases are about WHAT reaches the destination, not about a window they would wait out.
async fn create_source_fed_stream(
    emulator: &Emulator,
    name: &str,
    source_arn: &str,
    bucket: &str,
) {
    emulator
        .firehose_ok(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": name,
                "DeliveryStreamType": "KinesisStreamAsSource",
                "KinesisStreamSourceConfiguration": {
                    "KinesisStreamARN": source_arn,
                    "RoleARN": ROLE_ARN,
                },
                "ExtendedS3DestinationConfiguration": {
                    "RoleARN": ROLE_ARN,
                    "BucketARN": format!("arn:aws:s3:::{bucket}"),
                    "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
                },
            }),
        )
        .await;
    let deadline = Instant::now() + ACTIVE_DEADLINE;
    loop {
        let described = emulator
            .firehose_ok(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": name }),
            )
            .await;
        if described["DeliveryStreamDescription"]["DeliveryStreamStatus"] == json!(ACTIVE) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the stream {name} must reach {ACTIVE}, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Which bytes the digest of a frame is taken over.
enum Digest {
    /// The protobuf bytes the frame carries — what a producer writes, and the only digest a
    /// consumer reads the frame as the framing on.
    OverTheMessage,
    /// Other bytes, so the frame is not one: a record a consumer passes through whole.
    OverOtherBytes,
}

/// The frame around `message`: the magic prefix, those bytes, and the MD5 digest `over` names.
fn framed(message: &[u8], over: Digest) -> Vec<u8> {
    use ::md5::Digest as _;

    let digested: &[u8] = match over {
        Digest::OverTheMessage => message,
        Digest::OverOtherBytes => b"bytes the frame does not carry",
    };
    let mut record = MAGIC.to_vec();
    record.extend_from_slice(message);
    record.extend_from_slice(::md5::Md5::digest(digested).as_slice());
    record
}

/// The protobuf message of a frame packing `payloads`, written field by field: the partition
/// key table (field 1) and one record (field 3) per payload, each naming its key by index
/// (field 1) and carrying its payload (field 3).
///
/// Written here rather than encoded through the crate's own message declarations, so the bytes
/// the emulator reads are a PRODUCER's and a frame it cannot read would fail this suite.
fn aggregated_record(payloads: &[Vec<u8>]) -> Vec<u8> {
    let mut message = Vec::new();
    for at in 0..payloads.len() {
        length_delimited(1, format!("pk-{at}").as_bytes(), &mut message);
    }
    for (at, payload) in payloads.iter().enumerate() {
        let mut record = Vec::new();
        varint_field(1, u64::try_from(at).expect("a payload index fits in a varint"), &mut record);
        length_delimited(3, payload, &mut record);
        length_delimited(3, &record, &mut message);
    }
    message
}

/// Append the protobuf field `field` carrying `bytes`, length-delimited (wire type 2).
fn length_delimited(field: u64, bytes: &[u8], out: &mut Vec<u8>) {
    varint((field << 3) | 2, out);
    varint(
        u64::try_from(bytes.len()).expect("a field length fits in a varint"),
        out,
    );
    out.extend_from_slice(bytes);
}

/// Append the protobuf field `field` carrying the integer `value` as a varint (wire type 0).
fn varint_field(field: u64, value: u64, out: &mut Vec<u8>) {
    varint(field << 3, out);
    varint(value, out);
}

/// Append `value` in protobuf's base-128 varint encoding: seven bits a byte, little end first,
/// with the top bit set on every byte but the last.
fn varint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let seven = u8::try_from(value & 0x7F).expect("seven bits fit in a byte");
        value >>= 7;
        if value == 0 {
            out.push(seven);
            return;
        }
        out.push(seven | 0x80);
    }
}

/// The head of a record, for an assertion message about bytes that can run to kibibytes.
fn head(bytes: &[u8]) -> String {
    let shown = bytes.len().min(48);
    let mut head = format!("{:?}", &bytes[..shown]);
    if shown < bytes.len() {
        head.push_str("...");
    }
    head
}
