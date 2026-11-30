// SPDX-License-Identifier: CC0-1.0

//! The WAIT a destination's `BufferingHints$IntervalInSeconds` buys, read the way a producer
//! reads it: by the ORDER in which destinations fed the same records at the same moment deliver
//! them.
//!
//! The rule under test: Firehose holds the records a put accepted for the interval the
//! destination's `BufferingHints` state — "buffer incoming data for the specified period of
//! time, in seconds, before delivering it to the destination" — counted from the instant that
//! buffer opened, up to the longest window this endpoint holds a buffer for
//! (`state::delivery::MAX_BUFFER_WINDOW`, the ceiling an interval longer than it is shortened
//! to, because the two hints are "treated as hints" the service may deviate from), and writes
//! them no earlier; only the other condition of the same hints can flush a buffer sooner,
//! "Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is satisfied
//! first" (`CreateDeliveryStream`).
//!
//! What this child adds to the parent suite [`crate::buffering_hints`], which pins that rule
//! one row at a time: the ORDERING between rows. Several destinations are fed the same records
//! inside the same moment and are then watched together, so the interval is seen to be the
//! thing that decides WHEN each of them is written — every window the case waits out has been
//! written once the longest of them has, a destination asking for minutes holds its records for
//! the whole case, and a destination whose records cross its `SizeInMBs` is written inside its
//! own minutes-long window because the size condition is the one it met.
//!
//! No case reads the wall clock or sleeps a window out: each destination is read right after
//! its own put, where a window still running must hold nothing; the rows whose window the case
//! waits out are polled until they hold their object; and the ordering reading is taken at the
//! moment the longest of those windows has been written, which is an event and not an instant.

use std::time::{Duration, Instant};

use super::{await_active, destination, Member, BIG_RECORD_BYTES, SHORT_INTERVAL};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "interval-wait-bucket";

/// How long the rows whose window the case waits out are polled before it fails: many times
/// the longest of those windows, so a loaded machine does not fail a case the clock would have
/// served. It bounds nothing the case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The longest window the case waits out, in seconds: inside the published range of
/// `IntervalInSeconds` (0..900), long enough to be still running at the reading taken right
/// after its own put, and short enough that the case is not waiting on [`DELIVERY_DEADLINE`].
const FEW_SECONDS: i64 = 4;

/// A minutes-long interval, in seconds, inside the same published range: past the window
/// ceiling an interval longer than it is shortened to (`state::delivery::MAX_BUFFER_WINDOW`),
/// which is itself far longer than the case runs.
const MINUTES: i64 = 120;

/// `BufferingHints$IntervalInSeconds` where the member is left out: "The default value is 300."
/// Longer than the window ceiling, so such a row is still buffering while the case runs.
const DEFAULT_INTERVAL: i64 = 300;

/// Which of the destination's two buffering conditions a row's flush is owed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fires {
    /// The configured interval, which the case waits out.
    ItsInterval,
    /// The configured `SizeInMBs`, which the records put cross — so the row is written inside
    /// the interval it configured.
    ItsSize,
    /// Neither, while the case runs: the window the row is held for is tens of seconds away and
    /// the records are far below the size.
    Neither,
}

/// One case: the hints its destination carries, what its producer puts, and which condition
/// writes it.
struct Row {
    case: &'static str,
    /// `BufferingHints` as `(SizeInMBs, IntervalInSeconds)`; `None` leaves the member out
    /// altogether, which is the documented defaults (5 MiB, 300 s).
    hints: Option<(i64, i64)>,
    /// How many records are put, one `PutRecord` each.
    records: usize,
    /// How many filler bytes each record carries beyond its own marker, which is what makes a
    /// row's buffer cross its `SizeInMBs`.
    filler: usize,
    fires: Fires,
}

/// The cases.
///
/// The rows differ along what the rule generalises over: the configured `IntervalInSeconds`
/// (its published minimum 0, a couple of seconds, a few seconds, minutes, and its published
/// maximum 900), the configured `SizeInMBs` beside it (its published minimum 1, the documented
/// default 5 and its published maximum 128), how the hints are spelled (stated, and the member
/// left out so the documented defaults stand), how many records of what size one buffer holds,
/// and WHICH of the two conditions the flush is owed to. The published ranges are `SizeInMBs`
/// 1..128 and `IntervalInSeconds` 0..900, and the defaults are `BufferingHints`' own ("The
/// default value is 5", "The default value is 300") — `smithy_query(query="shape",
/// shape="BufferingHints,SizeInMBs,IntervalInSeconds")`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the shortest interval the member admits",
            hints: Some((1, 0)),
            records: 1,
            filler: 0,
            fires: Fires::ItsInterval,
        },
        Row {
            case: "a couple of seconds, under the documented default size",
            hints: Some((5, SHORT_INTERVAL)),
            records: 2,
            filler: 0,
            fires: Fires::ItsInterval,
        },
        Row {
            case: "a few seconds, under the largest size the member admits",
            hints: Some((128, FEW_SECONDS)),
            records: 3,
            filler: 0,
            fires: Fires::ItsInterval,
        },
        Row {
            case: "an interval of minutes, with records far below its size",
            hints: Some((128, MINUTES)),
            records: 2,
            filler: 0,
            fires: Fires::Neither,
        },
        Row {
            case: "no BufferingHints member at all, so the documented 300 s default stands",
            hints: None,
            records: 1,
            filler: 0,
            fires: Fires::Neither,
        },
        Row {
            case: "the longest interval the member admits, with one small record",
            hints: Some((1, 900)),
            records: 1,
            filler: 0,
            fires: Fires::Neither,
        },
        Row {
            case: "records crossing the smallest size inside the longest interval",
            hints: Some((1, 900)),
            records: 2,
            filler: BIG_RECORD_BYTES,
            fires: Fires::ItsSize,
        },
    ]
}

/// One row under test: its stream, where it delivers, what its producer put and which condition
/// writes it.
struct Leg {
    case: &'static str,
    stream: String,
    /// The `Prefix` its destination is configured with, which isolates its objects.
    prefix: String,
    /// The records put, in arrival order.
    records: Vec<Vec<u8>>,
    /// The configured interval in seconds, which is what the rows are ordered by.
    interval: i64,
    fires: Fires,
}

#[tokio::test]
async fn the_configured_interval_decides_when_each_destination_is_written() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE clock-owed
    // CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("interval-wait-stream-{ordinal}");
        let prefix = format!("row-{ordinal}/");
        let mut request = serde_json::json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
        });
        request[Member::ExtendedS3.wire()] =
            destination(Member::ExtendedS3, BUCKET, &prefix, row.hints);
        emulator.firehose_ok("CreateDeliveryStream", request).await;
        legs.push(Leg {
            case: row.case,
            stream,
            prefix,
            records: (0..row.records)
                .map(|index| record(ordinal, index, row.filler))
                .collect(),
            interval: row.hints.map_or(DEFAULT_INTERVAL, |(_, interval)| interval),
            fires: row.fires,
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    // The puts, and the reading taken right after each of them: a destination whose window is
    // still running holds its records, so its own put cannot have written them.
    for leg in &legs {
        for data in &leg.records {
            let (status, answered) = emulator.put_record(&leg.stream, data).await;
            assert_eq!(
                status, 200,
                "case {:?}: the put must be accepted, got {answered:?}",
                leg.case
            );
        }
        if leg.fires != Fires::ItsSize && leg.interval > 0 {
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

    // The rows the case waits out, shortest window first: each is polled until it holds the
    // object its buffer became.
    let mut awaited: Vec<&Leg> = legs
        .iter()
        .filter(|leg| leg.fires != Fires::Neither)
        .collect();
    awaited.sort_by_key(|leg| leg.interval);
    for leg in &awaited {
        await_object(&emulator, leg).await;
    }

    // Once the longest of those windows has been written, every one of them has been: the
    // interval is what ordered them, so a row whose window is shorter cannot still be waiting.
    for leg in &awaited {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert_eq!(
            keys.len(),
            1,
            "case {:?}: one flushed buffer is one object once the longest window the case waits \
             out has been written, got {keys:?}",
            leg.case
        );
    }

    // And every row asking for minutes is still buffering: those windows were waited out beside
    // it, so the clock has run far past the point a shortened window would have written it.
    for leg in legs.iter().filter(|leg| leg.fires == Fires::Neither) {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert!(
            keys.is_empty(),
            "case {:?}: an interval of {}s is still running once the shorter windows of the \
             case have been written, got {keys:?}",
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
        "case {:?}: the object holds the buffer's {} record(s) in arrival order ({} bytes), got \
         {} bytes",
        leg.case,
        leg.records.len(),
        expected.len(),
        body.len()
    );
}
