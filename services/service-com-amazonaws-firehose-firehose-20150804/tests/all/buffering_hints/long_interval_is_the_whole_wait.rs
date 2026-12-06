// SPDX-License-Identifier: CC0-1.0

//! A buffering interval of MINUTES: it is the whole wait its records get, and it is also what
//! the destination reads back as.
//!
//! The rule under test: the wait a destination's records get is its buffering interval — the
//! `IntervalInSeconds` the configuration states ("Buffer incoming data for the specified
//! period of time, in seconds, before delivering it to the destination"), or the documented
//! default where it states none ("The default value is 300") — counted from the instant the
//! buffer opened, and nothing shortens it but the other condition of the same hints ("Firehose
//! buffers data up to 5 MB or for 5 minutes, whichever condition is satisfied first" —
//! `CreateDeliveryStream`). So an interval of a minute, of minutes, or at the published maximum
//! is neither collapsed into the put that opened the buffer nor traded for the seconds a reader
//! of the destination happens to wait: its destination holds nothing while a sibling asking for
//! a couple of seconds has been written and read, and only a buffer that reaches its
//! `SizeInMBs` is written inside such an interval.
//!
//! What this child adds to its siblings: they pin the rule on the windows a row asks for
//! ([`crate::buffering_hints`], [`super::hint_ceiling`], [`super::delivered_listing_entry`],
//! [`super::interval_is_the_wait`]). Here the rows span the long end of the published range on
//! every destination member that carries an Amazon S3 location, and each one's configuration is
//! read back from `DescribeDeliveryStream` after its sibling's records have been written: how
//! long a buffer is held changes nothing about the hints its destination reports, so a client
//! still reads the interval it asked for (or the documented default it did not).
//!
//! No case here sleeps a window out or reads the wall clock. Each destination is read right
//! after its own put, where a window still running must hold nothing; the rows the case waits
//! out are polled until they hold their object, on a deadline many times the window they ask
//! for; and the rows asking for minutes are read again once those have been written, which is
//! an event and not an instant.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{await_active, destination, Member, BIG_RECORD_BYTES};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "long-interval-bucket";

/// A window of a couple of seconds, in seconds: inside the published range of
/// `IntervalInSeconds` (0..900), long enough that the reading taken right after the put finds
/// nothing, and the whole wait its own records get.
const A_FEW_SECONDS: i64 = 2;

/// A window of a minute, in seconds: the shortest window of the rows that outlast the case.
const A_MINUTE: i64 = 60;

/// A window of minutes, inside the same published range.
const MINUTES: i64 = 120;

/// `BufferingHints$IntervalInSeconds` where the member is left out: "The default value is 300",
/// stated explicitly by one row and left unstated by another.
const DEFAULT_INTERVAL: i64 = 300;

/// `BufferingHints$SizeInMBs` where the member is left out: "The default value is 5."
const DEFAULT_SIZE: i64 = 5;

/// The longest window the member admits, its published maximum.
const LONGEST_INTERVAL: i64 = 900;

/// How long a row the case waits out is polled for its object before the case fails: many
/// times the window such a row asks for, so a loaded machine does not fail a delivery the clock
/// would have made. It bounds nothing the case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(180);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// When a row's destination may first hold an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// Once the window it configured has elapsed, that window being a couple of seconds the
    /// case waits out.
    AfterItsWholeInterval,
    /// Inside the window it configured, because the records put cross its `SizeInMBs` and the
    /// first condition satisfied is what flushes a buffer.
    OnItsSize,
    /// Not while the case runs: the interval the row names is minutes long and its records are
    /// far below its size, so its buffer is still held once the row above has been written.
    HeldWhileItsWindowRuns,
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
/// (one of a couple of seconds the case waits out, a minute, minutes, the documented default
/// stated explicitly, the member left out so that default stands unstated, and the published
/// maximum), the `SizeInMBs` beside it (its published minimum 1, the documented default 5 and
/// its published maximum 128), which destination member carries the hints (the extended Amazon
/// S3 member, the plain one, and the `S3Configuration` every record of an Amazon Redshift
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
            hints: Some((128, A_FEW_SECONDS)),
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
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "the same window of a minute on the plain Amazon S3 member",
            member: Member::PlainS3,
            hints: Some((5, A_MINUTE)),
            records: 2,
            filler: 0,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "a window of minutes on the S3 location of an Amazon Redshift destination",
            member: Member::RedshiftS3,
            hints: Some((128, MINUTES)),
            records: 1,
            filler: 0,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "the documented default interval stated explicitly",
            member: Member::ExtendedS3,
            hints: Some((DEFAULT_SIZE, DEFAULT_INTERVAL)),
            records: 1,
            filler: 0,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "no BufferingHints member at all, so that default stands unstated",
            member: Member::ExtendedS3,
            hints: None,
            records: 3,
            filler: 0,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "the longest window the member admits, with records far below its size",
            member: Member::ExtendedS3,
            hints: Some((128, LONGEST_INTERVAL)),
            records: 2,
            filler: 0,
            due: Due::HeldWhileItsWindowRuns,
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
    member: Member,
    /// The `Prefix` its destination is configured with, which isolates its objects.
    prefix: String,
    /// The records put, in arrival order.
    records: Vec<Vec<u8>>,
    /// The hints its destination reports, which are the ones it was created with or the
    /// documented defaults where it stated none.
    reported_hints: (i64, i64),
    due: Due,
}

#[tokio::test]
async fn an_interval_of_minutes_is_the_whole_wait_its_records_get() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("long-interval-stream-{ordinal}");
        let prefix = format!("row-{ordinal}/");
        let mut request = json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
        });
        request[row.member.wire()] = destination(row.member, BUCKET, &prefix, row.hints);
        emulator.firehose_ok("CreateDeliveryStream", request).await;
        legs.push(Leg {
            case: row.case,
            stream,
            member: row.member,
            prefix,
            records: (0..row.records)
                .map(|index| record(ordinal, index, row.filler))
                .collect(),
            reported_hints: row.hints.unwrap_or((DEFAULT_SIZE, DEFAULT_INTERVAL)),
            due: row.due,
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    // The puts. Each row is read right after its OWN put, so what the reading says about its
    // window does not depend on how long the other rows took.
    for leg in &legs {
        put(&emulator, leg).await;
    }

    // The row whose records cross its `SizeInMBs` is written inside the window it configured,
    // because the first condition satisfied is what flushes a buffer.
    for leg in legs.iter().filter(|leg| leg.due == Due::OnItsSize) {
        await_object(&emulator, leg).await;
    }

    // The row whose window is a couple of seconds is written once that window has elapsed, in
    // full...
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterItsWholeInterval)
    {
        await_object(&emulator, leg).await;
    }

    // ...and every row naming a longer interval is still holding its records now that it has
    // been, whichever member carries its hints and however they are spelled.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::HeldWhileItsWindowRuns)
    {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert!(
            keys.is_empty(),
            "case {:?}: an interval of {}s is still running once the shorter windows of the \
             case have been written, got {keys:?}",
            leg.case,
            leg.reported_hints.1
        );
    }

    // And the hints each destination reports are the ones it was created with, or the
    // documented defaults where it stated none: how long a buffer is held is not a value the
    // configuration reads back as.
    for leg in &legs {
        assert_reported_hints(&emulator, leg).await;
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
            leg.reported_hints.1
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
            "case {:?}: expected the records put to be written once its window elapsed, {:?} \
             holds nothing",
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

/// Require `leg`'s destination to report the buffering hints it was created with, or the
/// documented defaults where its create stated none.
async fn assert_reported_hints(emulator: &Emulator, leg: &Leg) {
    let described = emulator
        .firehose_ok(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": &leg.stream }),
        )
        .await;
    let destination = &described["DeliveryStreamDescription"]["Destinations"][0];
    let hints = reported_hints(destination, leg.member);
    let (size, interval) = leg.reported_hints;
    assert_eq!(
        (hints["SizeInMBs"].clone(), hints["IntervalInSeconds"].clone()),
        (json!(size), json!(interval)),
        "case {:?}: expected the hints it was created with, got {destination}",
        leg.case
    );
}

/// The `BufferingHints` of `destination` as the member that carries this destination reports
/// them.
fn reported_hints(destination: &Value, member: Member) -> &Value {
    match member {
        Member::PlainS3 => &destination["S3DestinationDescription"]["BufferingHints"],
        Member::ExtendedS3 => &destination["ExtendedS3DestinationDescription"]["BufferingHints"],
        // An Amazon Redshift destination buffers by the hints of the Amazon S3 location its
        // records pass through on their way to the cluster.
        Member::RedshiftS3 => {
            &destination["RedshiftDestinationDescription"]["S3DestinationDescription"]
                ["BufferingHints"]
        }
    }
}
