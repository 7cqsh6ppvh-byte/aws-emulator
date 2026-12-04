// SPDX-License-Identifier: CC0-1.0

//! A buffering interval LONGER than the window this emulator chooses: that window is the wait
//! the records get, and the interval is still what the destination reads back as.
//!
//! The rule under test: the wait a destination's records get is its EFFECTIVE buffering
//! interval — the `IntervalInSeconds` the configuration states ("Buffer incoming data for the
//! specified period of time, in seconds, before delivering it to the destination"), or the
//! documented default where it states none ("The default value is 300") — counted from the
//! instant the buffer opened, bounded by the window this emulator chooses, because both
//! buffering parameters are hints: "these options are treated as hints, and therefore Firehose
//! might choose to use different values when it is optimal" (`BufferingHints`). The other
//! condition of the same hints still flushes a buffer that reaches its size first ("Firehose
//! buffers data up to 5 MB or for 5 minutes, whichever condition is satisfied first" —
//! `CreateDeliveryStream`). So an interval of a minute, of minutes, or at the published maximum
//! is neither collapsed into the put that opened the buffer nor held for the minutes it names:
//! it is delivered as ONE object once the chosen window has passed, while an interval INSIDE
//! that window is the whole wait its own records get, to the second.
//!
//! What this child adds to its siblings: they pin the rule on the windows a row asks for
//! ([`crate::buffering_hints`], [`super::hint_ceiling`], [`super::delivered_listing_entry`],
//! [`super::interval_is_the_wait`]). Here the rows span the long end of the published range on
//! every destination member that carries an Amazon S3 location, and each one's configuration is
//! read back from `DescribeDeliveryStream` after its records have been written: the window this
//! emulator chose for a buffer changes nothing about the hints its destination reports, so a
//! client still reads the interval it asked for (or the documented default it did not).
//!
//! No case here sleeps a window out or reads the wall clock. Each destination is read right
//! after its own put, where a window still running must hold nothing, and is then polled until
//! it holds its object, on a deadline many times the longest window any row waits.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{await_active, destination, Member, BIG_RECORD_BYTES};
use crate::destination_delivery::Emulator;

/// The bucket every row delivers into; each row has its own `Prefix` under it, so a listing is
/// per case.
const BUCKET: &str = "window-chosen-bucket";

/// A window INSIDE the one this emulator chooses, in seconds: inside the published range of
/// `IntervalInSeconds` (0..900), long enough that the reading taken right after the put finds
/// nothing, and the whole wait its own records get.
const INSIDE_THE_CHOSEN_WINDOW: i64 = 2;

/// A window of a minute, in seconds: the shortest window of the rows that are delivered on the
/// window this emulator chooses instead of the one they name.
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

/// How long a row is polled for its object before the case fails: many times the longest window
/// any row here waits, so a loaded machine does not fail a delivery the clock would have made.
/// It bounds nothing the case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(180);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// When a row's destination may first hold an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// Once the window it configured has elapsed, that window being inside the one this
    /// emulator chooses.
    AfterItsWholeInterval,
    /// Inside the window it configured, because the records put cross its `SizeInMBs` and the
    /// first condition satisfied is what flushes a buffer.
    OnItsSize,
    /// Once the window this emulator chooses has elapsed: the interval the row names is longer
    /// than that window and its records are far below its size.
    AfterTheChosenWindow,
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
/// (one inside the window this emulator chooses, a minute, minutes, the documented default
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
            case: "a window inside the chosen one, waited out in full",
            member: Member::ExtendedS3,
            hints: Some((128, INSIDE_THE_CHOSEN_WINDOW)),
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
            due: Due::AfterTheChosenWindow,
        },
        Row {
            case: "the same window of a minute on the plain Amazon S3 member",
            member: Member::PlainS3,
            hints: Some((5, A_MINUTE)),
            records: 2,
            filler: 0,
            due: Due::AfterTheChosenWindow,
        },
        Row {
            case: "a window of minutes on the S3 location of an Amazon Redshift destination",
            member: Member::RedshiftS3,
            hints: Some((128, MINUTES)),
            records: 1,
            filler: 0,
            due: Due::AfterTheChosenWindow,
        },
        Row {
            case: "the documented default interval stated explicitly",
            member: Member::ExtendedS3,
            hints: Some((DEFAULT_SIZE, DEFAULT_INTERVAL)),
            records: 1,
            filler: 0,
            due: Due::AfterTheChosenWindow,
        },
        Row {
            case: "no BufferingHints member at all, so that default stands unstated",
            member: Member::ExtendedS3,
            hints: None,
            records: 3,
            filler: 0,
            due: Due::AfterTheChosenWindow,
        },
        Row {
            case: "the longest window the member admits, with records far below its size",
            member: Member::ExtendedS3,
            hints: Some((128, LONGEST_INTERVAL)),
            records: 2,
            filler: 0,
            due: Due::AfterTheChosenWindow,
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
async fn an_interval_longer_than_the_chosen_window_is_delivered_on_that_window() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("window-chosen-stream-{ordinal}");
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

    // The row whose window is inside the chosen one is written once that window has elapsed, in
    // full...
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterItsWholeInterval)
    {
        await_object(&emulator, leg).await;
    }

    // ...and every row naming a longer interval is written once the window this emulator chose
    // has elapsed, whichever member carries its hints and however they are spelled.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterTheChosenWindow)
    {
        await_object(&emulator, leg).await;
    }

    // And the hints each destination reports are the ones it was created with, or the
    // documented defaults where it stated none: the window a buffer was delivered on is not a
    // value the configuration reads back as.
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
