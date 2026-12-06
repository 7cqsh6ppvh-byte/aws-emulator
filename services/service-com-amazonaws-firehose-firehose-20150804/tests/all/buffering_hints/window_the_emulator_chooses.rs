// SPDX-License-Identifier: CC0-1.0

//! The one span this emulator CHOOSES in a buffer's schedule: the floor under every window, so
//! no destination is written by the put that opened its buffer.
//!
//! The rule under test: a buffer is flushed on the first of its destination's two buffering
//! conditions ("Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is
//! satisfied first" — `CreateDeliveryStream`), so a destination asking for the shortest
//! interval `IntervalInSeconds` admits — its published minimum, 0 — and a destination whose
//! records cross its `SizeInMBs` inside the longest interval that member admits are both
//! written promptly, each flushed buffer becoming ONE object. Firehose exposes no flush
//! operation, so the schedule is the service's: the span such a buffer is delivered in is this
//! emulator's own choice, and it is never zero — a zero span would hand a caller a delivery its
//! own put had not yet returned from. The interval a destination asks for ABOVE that floor is
//! the whole wait its records get, which is the sibling suite
//! [`super::long_interval_is_the_whole_wait`].
//!
//! What this child adds to its siblings: the floor, read on every destination member that
//! carries an Amazon S3 location — the plain member, the extended one and the `S3Configuration`
//! every record of an Amazon Redshift destination passes through — and under both conditions
//! that put a buffer on it.
//!
//! No case here sleeps a span out or reads the wall clock: each destination is polled until it
//! holds its object, on a deadline many times the span any row waits.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{await_active, destination, Member, BIG_RECORD_BYTES};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "chosen-span-bucket";

/// The shortest wait `IntervalInSeconds` admits, its published minimum.
const SHORTEST_INTERVAL: i64 = 0;

/// The longest it admits, its published maximum: the window a row that is flushed by its SIZE
/// condition is written inside.
const LONGEST_INTERVAL: i64 = 900;

/// How long a row is polled for its object before the case fails: many times the span this
/// emulator delivers such a buffer in, so a loaded machine does not fail a delivery the clock
/// would have made. It bounds nothing the case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One case: which member carries the destination, how its hints are spelled, and what its
/// producer puts.
struct Row {
    case: &'static str,
    member: Member,
    /// `BufferingHints` as `(SizeInMBs, IntervalInSeconds)`.
    hints: (i64, i64),
    /// How many records are put, one `PutRecord` each.
    records: usize,
    /// How many filler bytes each record carries beside its own marker, which is what makes a
    /// row's buffer cross its `SizeInMBs`.
    filler: usize,
}

/// The cases.
///
/// The rows differ along what the rule generalises over: WHICH of the two conditions puts the
/// buffer on the floor (the shortest interval the member admits, and records crossing
/// `SizeInMBs` inside the longest interval it admits), which destination member carries the
/// hints, the `SizeInMBs` beside the interval (its published minimum 1, the documented default
/// 5 and its published maximum 128), and how many records of what size one buffer holds. The
/// published ranges are `SizeInMBs` 1..128 and `IntervalInSeconds` 0..900
/// (`smithy_query(query="shape", shape="SizeInMBs,IntervalInSeconds")`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the shortest interval the extended member admits, with one tiny record",
            member: Member::ExtendedS3,
            hints: (1, SHORTEST_INTERVAL),
            records: 1,
            filler: 0,
        },
        Row {
            case: "the same interval on the plain Amazon S3 member, with two records",
            member: Member::PlainS3,
            hints: (5, SHORTEST_INTERVAL),
            records: 2,
            filler: 0,
        },
        Row {
            case: "the same interval on the S3 location of an Amazon Redshift destination",
            member: Member::RedshiftS3,
            hints: (128, SHORTEST_INTERVAL),
            records: 1,
            filler: 0,
        },
        Row {
            case: "records crossing the smallest size the extended member admits, inside the \
                   longest interval it admits",
            member: Member::ExtendedS3,
            hints: (1, LONGEST_INTERVAL),
            records: 2,
            filler: BIG_RECORD_BYTES,
        },
        Row {
            case: "records crossing that size on the plain member, inside the same interval",
            member: Member::PlainS3,
            hints: (1, LONGEST_INTERVAL),
            records: 2,
            filler: BIG_RECORD_BYTES,
        },
    ]
}

/// One row under test: its stream, where it delivers and what its producer put.
struct Leg {
    case: &'static str,
    stream: String,
    /// The `Prefix` its destination is configured with, which isolates its objects.
    prefix: String,
    /// The records put, in arrival order.
    records: Vec<Vec<u8>>,
}

#[tokio::test]
async fn a_buffer_on_its_first_condition_is_written_in_the_span_this_emulator_chooses() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("chosen-span-stream-{ordinal}");
        let prefix = format!("row-{ordinal}/");
        let mut request = json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
        });
        request[row.member.wire()] = destination(row.member, BUCKET, &prefix, Some(row.hints));
        emulator.firehose_ok("CreateDeliveryStream", request).await;
        legs.push(Leg {
            case: row.case,
            stream,
            prefix,
            records: (0..row.records)
                .map(|index| record(ordinal, index, row.filler))
                .collect(),
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    for leg in &legs {
        for data in &leg.records {
            let (status, answered) = emulator.put_record(&leg.stream, data).await;
            assert_eq!(
                status, 200,
                "case {:?}: the put must be accepted, got {answered:?}",
                leg.case
            );
        }
    }

    for leg in &legs {
        await_object(&emulator, leg).await;
    }
}

/// The bytes of one record: a marker naming where it came from, padded with `filler` bytes.
fn record(row: usize, index: usize, filler: usize) -> Vec<u8> {
    let mut data = format!("row-{row}-record-{index}-").into_bytes();
    data.extend(std::iter::repeat_n(b'x', filler));
    data
}

/// Wait until `leg`'s destination holds one object carrying every record of its buffer in
/// arrival order, or fail naming the case once [`DELIVERY_DEADLINE`] has passed.
async fn await_object(emulator: &Emulator, leg: &Leg) {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let keys = loop {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        if !keys.is_empty() {
            break keys;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the records put to be written on this destination's first \
             condition, {:?} holds nothing",
            leg.case,
            leg.prefix
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        keys.len(),
        1,
        "case {:?}: one flushed buffer is one object, got {keys:?}",
        leg.case
    );
    let body = emulator.object(BUCKET, &keys[0]).await;
    let expected = leg.records.concat();
    assert!(
        body == expected,
        "case {:?}: the object holds the buffer's {} record(s) in arrival order ({} bytes), \
         got {} bytes",
        leg.case,
        leg.records.len(),
        expected.len(),
        body.len()
    );
}
