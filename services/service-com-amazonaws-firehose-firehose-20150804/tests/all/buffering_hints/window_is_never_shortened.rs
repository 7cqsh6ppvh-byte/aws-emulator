// SPDX-License-Identifier: CC0-1.0

//! A buffering interval LONGER than any window a reader of the destination waits out: it is
//! still the whole wait the records get.
//!
//! The rule under test: the wait a destination's records get is its EFFECTIVE buffering
//! interval — the `IntervalInSeconds` the configuration states ("Buffer incoming data for the
//! specified period of time, in seconds, before delivering it to the destination"), or the
//! documented default where it states none ("The default value is 300") — counted from the
//! instant the buffer opened, and nothing shortens it but the other condition of the same
//! hints ("Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is satisfied
//! first" — `CreateDeliveryStream`). The interval is the wait WHATEVER its value: a window of
//! minutes is not quietly traded for one a consumer is more likely to be waiting on, because a
//! client that cannot tell a buffered stream from a per-record writer cannot reason about the
//! object granularity, the object count or the latency the real service gives it.
//!
//! What this child adds to its siblings: they pin the rule on windows a case can wait out
//! ([`crate::buffering_hints`], [`super::delivered_listing_entry`]) and read a longer window
//! only as "still buffering while the case runs" ([`super::hint_ceiling`],
//! [`super::interval_is_the_wait`]) — a reading every window of tens of seconds also passes.
//! Here one row's window is waited out IN FULL and is longer than the whole of any of those
//! cases, and the rows asking for a minute and more are read at the moment it has been
//! written: a window shortened to anything a reader of this suite could be waiting for has
//! already written them by then, so that reading is what tells a shortened window from an
//! honoured one.
//!
//! No case here sleeps a window out or reads the wall clock. Each destination is read right
//! after its own put, where a window still running must hold nothing; the rows that are due
//! are polled until they hold their object; and the reading that says a minutes-long window is
//! still running is taken once the longest window the case waits out HAS been written, which is
//! an event and not an instant.

use std::time::{Duration, Instant};

use super::{await_active, destination, Member, BIG_RECORD_BYTES};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "window-not-shortened-bucket";

/// The one window the case WAITS OUT, in seconds: inside the published range of
/// `IntervalInSeconds` (0..900), longer than the whole run of any sibling case that reads a
/// long window as "still buffering", and short enough that the case is not waiting on
/// [`DELIVERY_DEADLINE`].
const WAITED_OUT_INTERVAL: i64 = 35;

/// A window of a minute, in seconds: the shortest window of the rows that must still be
/// buffering at the end, and longer than [`WAITED_OUT_INTERVAL`].
const A_MINUTE: i64 = 60;

/// A window of minutes, inside the same published range.
const MINUTES: i64 = 120;

/// `BufferingHints$IntervalInSeconds` where the member is left out: "The default value is 300",
/// stated explicitly by one row and left unstated by another.
const DEFAULT_INTERVAL: i64 = 300;

/// The longest window the member admits, its published maximum.
const LONGEST_INTERVAL: i64 = 900;

/// How long a row that IS due is polled before the case fails: many times the longest window
/// the case waits out, so a loaded machine does not fail a delivery the clock would have made.
/// It bounds nothing the case measures.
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
    /// Not while the case runs: the window it configured is a minute or more away and its
    /// records are far below its size.
    StillBuffering,
}

/// One case: how the destination's hints are spelled, which member carries them, what its
/// producer puts, and when its records may appear.
struct Row {
    case: &'static str,
    member: Member,
    /// `BufferingHints` as `(SizeInMBs, IntervalInSeconds)`; `None` leaves the member out
    /// altogether, which is the documented defaults.
    hints: Option<(i64, i64)>,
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
/// (tens of seconds, a minute, minutes, the documented default stated explicitly, the member
/// left out so that default stands unstated, and the published maximum), the `SizeInMBs` beside
/// it (its published minimum 1, the documented default 5 and its published maximum 128), which
/// destination member carries the hints (the extended Amazon S3 member, the plain one, and the
/// `S3Configuration` every record of an Amazon Redshift destination passes through), how many
/// records one buffer holds and how big each is, and WHICH of the two conditions the flush is
/// owed to. The published ranges are `SizeInMBs` 1..128 and `IntervalInSeconds` 0..900, and the
/// defaults are `BufferingHints`' own ("The default value is 5", "The default value is 300") —
/// `smithy_query(query="shape", shape="BufferingHints,SizeInMBs,IntervalInSeconds")`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a window of tens of seconds, waited out in full",
            member: Member::ExtendedS3,
            hints: Some((128, WAITED_OUT_INTERVAL)),
            records: 2,
            filler: 0,
            due: Due::AfterItsWholeInterval,
        },
        Row {
            case: "a window of a minute under the smallest size the member admits",
            member: Member::ExtendedS3,
            hints: Some((1, A_MINUTE)),
            records: 1,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "the same window of a minute on the plain Amazon S3 member",
            member: Member::PlainS3,
            hints: Some((5, A_MINUTE)),
            records: 2,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "a window of minutes on the S3 location of an Amazon Redshift destination",
            member: Member::RedshiftS3,
            hints: Some((128, MINUTES)),
            records: 1,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "the documented default interval stated explicitly",
            member: Member::ExtendedS3,
            hints: Some((5, DEFAULT_INTERVAL)),
            records: 1,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "no BufferingHints member at all, so that default stands unstated",
            member: Member::ExtendedS3,
            hints: None,
            records: 3,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "the longest window the member admits, with records far below its size",
            member: Member::ExtendedS3,
            hints: Some((128, LONGEST_INTERVAL)),
            records: 2,
            filler: 0,
            due: Due::StillBuffering,
        },
        Row {
            case: "records crossing the smallest size inside that longest window",
            member: Member::ExtendedS3,
            hints: Some((1, LONGEST_INTERVAL)),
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
async fn an_interval_longer_than_any_window_a_reader_waits_out_is_still_the_whole_wait() {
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
        request[row.member.wire()] = destination(row.member, BUCKET, &prefix, row.hints);
        emulator.firehose_ok("CreateDeliveryStream", request).await;
        legs.push(Leg {
            case: row.case,
            stream,
            prefix,
            records: (0..row.records)
                .map(|index| record(ordinal, index, row.filler))
                .collect(),
            interval: row.hints.map_or(DEFAULT_INTERVAL, |(_, interval)| interval),
            due: row.due,
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    // The rows that must still be buffering at the end are put FIRST, so their windows open
    // before the window this case waits out: a window shortened to a span shorter than the one
    // waited out has written them by the time that one is written, whichever order the rows are
    // read in.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::StillBuffering)
    {
        put(&emulator, leg).await;
    }
    for leg in legs
        .iter()
        .filter(|leg| leg.due != Due::StillBuffering)
    {
        put(&emulator, leg).await;
    }

    // The row whose records cross its `SizeInMBs` is written inside the window it configured,
    // because the first condition satisfied is what flushes a buffer.
    for leg in legs.iter().filter(|leg| leg.due == Due::OnItsSize) {
        await_object(&emulator, leg).await;
    }

    // And the one window this case waits out is written once it has elapsed, in full.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterItsWholeInterval)
    {
        await_object(&emulator, leg).await;
    }

    // Now the reading the rule turns on: a window of a minute or more is STILL running, having
    // been opened before a window of tens of seconds that has since been waited out in full.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::StillBuffering)
    {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert!(
            keys.is_empty(),
            "case {:?}: an interval of {}s is the whole wait its records get, so nothing may \
             be written once a {WAITED_OUT_INTERVAL}s window opened beside it has been, got \
             {keys:?}",
            leg.case,
            leg.interval
        );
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
