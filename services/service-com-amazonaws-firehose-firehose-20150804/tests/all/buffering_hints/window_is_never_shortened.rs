// SPDX-License-Identifier: CC0-1.0

//! A buffering interval INSIDE the window this emulator chooses: it is never shortened — not
//! collapsed into the put that opened the buffer, and not traded for a span a reader of the
//! destination happens to be waiting on.
//!
//! The rule under test: the wait a destination's records get is its EFFECTIVE buffering
//! interval — the `IntervalInSeconds` the configuration states ("Buffer incoming data for the
//! specified period of time, in seconds, before delivering it to the destination") — counted
//! from the instant the buffer opened, and nothing shortens it but the other condition of the
//! same hints ("Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is
//! satisfied first" — `CreateDeliveryStream`). So a destination asking for a window of seconds
//! holds its records at the reading taken right after its own put and delivers them as ONE
//! object once that window has elapsed: a client that cannot tell a buffered stream from a
//! per-record writer cannot reason about the object granularity or the object count the real
//! service gives it.
//!
//! What this child adds to its siblings: they pin the rule on one destination member
//! ([`crate::buffering_hints`], [`super::hint_ceiling`], [`super::delivered_listing_entry`],
//! [`super::interval_is_the_wait`]). Here every window a row asks for is waited out IN FULL, on
//! each destination member that carries an Amazon S3 location, so the window is read as an
//! elapsed wait rather than as "nothing yet". What becomes of an interval LONGER than the
//! window this emulator chooses — the hints being hints it "might choose to use different
//! values" for — is the sibling suite [`super::window_the_emulator_chooses`].
//!
//! No case here sleeps a window out or reads the wall clock. Each destination is read right
//! after its own put, where its window is still running and it must hold nothing, and is then
//! polled until it holds its object, on a deadline many times the longest window any row asks
//! for.

use std::time::{Duration, Instant};

use super::{await_active, destination, Member, BIG_RECORD_BYTES};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "window-not-shortened-bucket";

/// A window of one second: the shortest interval any row here waits out, inside the published
/// range of `IntervalInSeconds` (0..900) and long enough that the reading taken right after the
/// put finds nothing.
const ONE_SECOND: i64 = 1;

/// A window of a couple of seconds, inside the same published range.
const SECONDS: i64 = 2;

/// The longest window this emulator holds a buffer for, in seconds — its own choice, the
/// buffering parameters being hints ("these options are treated as hints, and therefore
/// Firehose might choose to use different values when it is optimal", `BufferingHints`). A row
/// asking for exactly it is the top of the range these cases cover.
const CHOSEN_WINDOW: i64 = 3;

/// How long a row is polled for its object before the case fails: many times the longest window
/// any row here asks for, so a loaded machine does not fail a delivery the clock would have
/// made. It bounds nothing the case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(180);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// When a row's destination may first hold an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// Once the window it configured has elapsed, which this case waits out in full.
    AfterItsWholeInterval,
    /// Inside the window it configured, because the records put cross its `SizeInMBs` and the
    /// first condition satisfied is what flushes a buffer.
    OnItsSize,
}

/// One case: how the destination's hints are spelled, which member carries them, what its
/// producer puts, and when its records may appear.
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
    due: Due,
}

/// The cases.
///
/// The rows differ along what the rule generalises over: the configured `IntervalInSeconds`
/// (one second, a couple of seconds, and the longest window this emulator holds a buffer for),
/// the `SizeInMBs` beside it (its published minimum 1, the documented default 5 and its
/// published maximum 128), which destination member carries the hints (the extended Amazon S3
/// member, the plain one, and the `S3Configuration` every record of an Amazon Redshift
/// destination passes through), how many records one buffer holds and how big each is, and
/// WHICH of the two conditions the flush is owed to. The published ranges are `SizeInMBs`
/// 1..128 and `IntervalInSeconds` 0..900, and the defaults are `BufferingHints`' own ("The
/// default value is 5", "The default value is 300") —
/// `smithy_query(query="shape", shape="BufferingHints,SizeInMBs,IntervalInSeconds")`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a window of a couple of seconds, waited out in full",
            member: Member::ExtendedS3,
            hints: (128, SECONDS),
            records: 2,
            filler: 0,
            due: Due::AfterItsWholeInterval,
        },
        Row {
            case: "a window of one second on the plain Amazon S3 member",
            member: Member::PlainS3,
            hints: (5, ONE_SECOND),
            records: 2,
            filler: 0,
            due: Due::AfterItsWholeInterval,
        },
        Row {
            case: "the longest window this emulator holds a buffer for, on the S3 location of \
                   an Amazon Redshift destination",
            member: Member::RedshiftS3,
            hints: (128, CHOSEN_WINDOW),
            records: 1,
            filler: 0,
            due: Due::AfterItsWholeInterval,
        },
        Row {
            case: "the same window on the extended member, with records far below its size",
            member: Member::ExtendedS3,
            hints: (128, CHOSEN_WINDOW),
            records: 3,
            filler: 0,
            due: Due::AfterItsWholeInterval,
        },
        Row {
            case: "records crossing the smallest size inside a window of seconds",
            member: Member::ExtendedS3,
            hints: (1, CHOSEN_WINDOW),
            records: 2,
            filler: BIG_RECORD_BYTES,
            due: Due::OnItsSize,
        },
    ]
}

/// One row under test: its stream, where it delivers, what its producer put and when it is due.
struct Leg {
    case: &'static str,
    stream: String,
    /// The `Prefix` its destination is configured with, which isolates its objects.
    prefix: String,
    /// The records put, in arrival order.
    records: Vec<Vec<u8>>,
    /// The interval its hints ask for in seconds, which every assertion names.
    interval: i64,
    due: Due,
}

#[tokio::test]
async fn an_interval_inside_the_chosen_window_is_the_whole_wait_its_records_get() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("window-not-shortened-stream-{ordinal}");
        let prefix = format!("row-{ordinal}/");
        let mut request = serde_json::json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
        });
        request[row.member.wire()] =
            destination(row.member, BUCKET, &prefix, Some(row.hints));
        emulator.firehose_ok("CreateDeliveryStream", request).await;
        legs.push(Leg {
            case: row.case,
            stream,
            prefix,
            records: (0..row.records)
                .map(|index| record(ordinal, index, row.filler))
                .collect(),
            interval: row.hints.1,
            due: row.due,
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    // The puts. Each row is read right after its OWN put, where its window is still running, so
    // what that reading says does not depend on how long the other rows took.
    for leg in &legs {
        put(&emulator, leg).await;
    }

    // The row whose records cross its `SizeInMBs` is written inside the window it configured,
    // because the first condition satisfied is what flushes a buffer.
    for leg in legs.iter().filter(|leg| leg.due == Due::OnItsSize) {
        await_object(&emulator, leg).await;
    }

    // And every window a row asked for is written once it has elapsed, in full.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterItsWholeInterval)
    {
        await_object(&emulator, leg).await;
    }
}

/// Put every record of `leg`, one `PutRecord` each, and read its destination right after: a
/// window still running cannot have been collapsed into the put that opened it.
async fn put(emulator: &Emulator, leg: &Leg) {
    for data in &leg.records {
        let (status, answered) = emulator.put_record(&leg.stream, data).await;
        assert_eq!(
            status, 200,
            "case {:?}: the put must be accepted, got {answered:?}",
            leg.case
        );
    }
    if leg.due != Due::OnItsSize {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert!(
            keys.is_empty(),
            "case {:?}: an interval of {}s is not collapsed into the put that opened the \
             buffer, got {keys:?}",
            leg.case,
            leg.interval
        );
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
            "case {:?}: expected the records put to be written once its {}s window elapsed, \
             {:?} holds nothing",
            leg.case,
            leg.interval,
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
