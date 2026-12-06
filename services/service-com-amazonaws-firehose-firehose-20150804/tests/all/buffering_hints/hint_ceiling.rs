// SPDX-License-Identifier: CC0-1.0

//! What a destination asking for an interval at the CEILING of the published range gets: the
//! whole interval it asked for, and never its own put.
//!
//! The rule under test: `BufferingHints$IntervalInSeconds` is how long a destination's records
//! are held before they are written — "buffer incoming data for the specified period of time,
//! in seconds, before delivering it to the destination" — counted from the instant the buffer
//! opened, with the documented default where the configuration states none ("The default value
//! is 300"). So the interval a destination
//! configures is the whole wait its records get: an interval of minutes — a minute, the
//! documented default, the published maximum — holds its records past the put that opened the
//! buffer and keeps holding them while a destination asking for a second has been written and
//! read. The OTHER buffering condition can still flush a buffer earlier
//! ("Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is satisfied
//! first" — `CreateDeliveryStream`). How a configuration is SPELLED makes no difference to any
//! of it — the documented default interval stated explicitly is the same configuration as the
//! member left out — and neither does a tag mutation on the stream, because
//! `TagDeliveryStream` / `UntagDeliveryStream` carry no delivery semantics.
//!
//! The parent suite [`crate::buffering_hints`] pins the same rule on the windows a row asks
//! for, from the published minimum up. What this child adds is the TOP of the published range
//! and the SPELLINGS of a window of minutes: not one of them is collapsed into the put that
//! opened its buffer, and not one of them is written while the case runs. What the
//! destination's own listing then reports about the object is
//! the sibling suite [`super::delivered_listing_entry`].
//!
//! No case here reads the wall clock or waits a fixed time: every destination is read
//! right after its own put, where it must hold nothing, the rows the case waits out are polled
//! until they hold their object, and the rows asking for minutes are read again once those
//! have been written. Which interval a set of hints yields is the window rule's own unit test,
//! beside the function that decides it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::ROLE_ARN;
use crate::destination_delivery::Emulator;
use crate::parquet_serializer_parameters::await_active;

/// The bucket every row here delivers into; each row has its own `Prefix` under it, so a
/// listing is per case.
const BUCKET: &str = "hint-ceiling-bucket";

/// An interval of one second, inside the published range of `IntervalInSeconds` (0..900): long
/// enough that a reader taking its first look right after the put finds nothing, and short
/// enough that the case waits it out.
const A_SECOND: i64 = 1;

/// How long a row whose window the case waits out is polled before the case fails.
///
/// Many times that window, so a loaded machine does not fail a case the clock would have
/// served; it bounds nothing the case measures.
const CEILING_DELIVERY_DEADLINE: Duration = Duration::from_secs(90);

/// How long the control row's delivery — the one asking for the shortest interval its member
/// admits — is waited for before the case fails.
const PROMPT_DELIVERY_DEADLINE: Duration = Duration::from_secs(30);

/// How often a destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// When a row's records may first appear at its destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// At once: the row asks for the shortest interval `IntervalInSeconds` admits.
    AtOnce,
    /// Once the interval the row asked for has elapsed — a window of seconds, which the case
    /// waits out.
    AfterItsInterval,
    /// Not while the case runs: the row asked for an interval of minutes and its records are
    /// far below its size, so its buffer is still held once the shorter windows have been
    /// written.
    HeldWhileItsWindowRuns,
}

/// What the stream's tags are made to do between the create and the put.
///
/// `pub(super)` so the sibling suite reading what the destination's listing says about the
/// delivered object states its rows' tag mutations in the same terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tagging {
    /// Nothing: the stream is never tagged.
    Untouched,
    /// Tagged, re-tagged with another value, and then stripped of its last tag — the
    /// mutations `TagDeliveryStream` and `UntagDeliveryStream` perform, neither of which says
    /// anything about delivery.
    ChangedAndRemoved,
}

/// One case: how the destination's `BufferingHints` are spelled, what happens to the stream's
/// tags, and when its records are due.
struct Row {
    case: &'static str,
    /// `BufferingHints` as `(SizeInMBs, IntervalInSeconds)`; `None` leaves the member out
    /// altogether, which is the documented defaults.
    hints: Option<(i64, i64)>,
    /// How many records are put, one `PutRecord` each.
    records: usize,
    tagging: Tagging,
    due: Due,
}

/// The cases.
///
/// The rows differ along what the rule generalises over: the configured `IntervalInSeconds`
/// (the published minimum 0 as the control, a window of a second that the case waits out, the
/// documented default 300 stated explicitly, the member left out so that default stands
/// unstated, and the published maximum 900), the configured `SizeInMBs` beside it (the
/// documented default 5, the published minimum 1 and the published maximum 128 — none of which
/// a handful of small records comes near), how many records one buffer holds, and whether the
/// stream's tags are changed and removed between the create and the put. The published ranges
/// are `SizeInMBs` 1..128 and `IntervalInSeconds` 0..900 (`smithy_query(query="shape",
/// shape="SizeInMBs,IntervalInSeconds")`), and the defaults are `BufferingHints`' own ("The
/// default value is 5", "The default value is 300").
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the documented defaults stated explicitly, with the tags changed and \
                   then removed",
            hints: Some((5, 300)),
            records: 1,
            tagging: Tagging::ChangedAndRemoved,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "the same defaults stated explicitly, with the stream never tagged",
            hints: Some((5, 300)),
            records: 1,
            tagging: Tagging::Untouched,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "no BufferingHints member at all, so the documented default interval \
                   stands unstated",
            hints: None,
            records: 2,
            tagging: Tagging::Untouched,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "the longest interval the member admits, under the largest size it admits",
            hints: Some((128, 900)),
            records: 3,
            tagging: Tagging::ChangedAndRemoved,
            due: Due::HeldWhileItsWindowRuns,
        },
        Row {
            case: "an interval of a second, under the smallest size it admits",
            hints: Some((1, A_SECOND)),
            records: 2,
            tagging: Tagging::Untouched,
            due: Due::AfterItsInterval,
        },
        Row {
            case: "the shortest interval the member admits, as the control",
            hints: Some((1, 0)),
            records: 1,
            tagging: Tagging::ChangedAndRemoved,
            due: Due::AtOnce,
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
    tagging: Tagging,
    due: Due,
}

#[tokio::test]
async fn an_interval_of_minutes_is_not_collapsed_into_the_put_that_opened_the_buffer() {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let stream = format!("hint-ceiling-stream-{ordinal}");
        let prefix = format!("row-{ordinal}/");
        emulator
            .firehose_ok(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": &stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration":
                        destination(BUCKET, &prefix, row.hints),
                }),
            )
            .await;
        legs.push(Leg {
            case: row.case,
            stream,
            prefix,
            records: (0..row.records)
                .map(|index| format!("row-{ordinal}-record-{index}").into_bytes())
                .collect(),
            tagging: row.tagging,
            due: row.due,
        });
    }
    for leg in &legs {
        await_active(&emulator, leg.case, &leg.stream).await;
    }

    // The tag mutations, before anything is put: a stream whose tags were changed and then
    // removed is the same stream as far as its destination is concerned.
    for leg in legs
        .iter()
        .filter(|leg| leg.tagging == Tagging::ChangedAndRemoved)
    {
        change_and_remove_tags(&emulator, leg.case, &leg.stream).await;
    }

    // The puts. A put is the only Firehose call a producer makes, so what follows is what the
    // emulator's own delivery clock does with the records these accepted. Each row is read
    // right after its OWN put — where a window still running holds its records — so what the
    // reading says does not depend on how long the other rows took.
    for leg in &legs {
        for record in &leg.records {
            let (status, answered) = emulator.put_record(&leg.stream, record).await;
            assert_eq!(
                status, 200,
                "case {:?}: the put must be accepted, got {answered:?}",
                leg.case
            );
        }
        if leg.due != Due::AtOnce {
            let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
            assert!(
                keys.is_empty(),
                "case {:?}: the window this destination asked for is not collapsed into the \
                 put that opened its buffer, got {keys:?}",
                leg.case
            );
        }
    }

    // The control row is delivered with no window to wait out.
    for leg in legs.iter().filter(|leg| leg.due == Due::AtOnce) {
        await_object(&emulator, leg, PROMPT_DELIVERY_DEADLINE).await;
    }

    // The row asking for an interval of a second is delivered once that interval has elapsed:
    // the window it asked for is waited out and not collapsed.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::AfterItsInterval)
    {
        await_object(&emulator, leg, CEILING_DELIVERY_DEADLINE).await;
    }

    // And every row asking for minutes is still holding its records, whichever way its hints
    // were spelled: the interval is the whole wait, so a window of minutes is not traded for
    // the seconds the rows above waited — and each of them held its records past its own put,
    // which is what the readings above took.
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::HeldWhileItsWindowRuns)
    {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        assert!(
            keys.is_empty(),
            "case {:?}: a window of minutes is still running once the shorter windows of the \
             case have been written, got {keys:?}",
            leg.case
        );
    }
}

/// The `ExtendedS3DestinationConfiguration` a row is created with: a location in `bucket`
/// under `prefix`, carrying `hints` when the row states them.
fn destination(bucket: &str, prefix: &str, hints: Option<(i64, i64)>) -> Value {
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": format!("arn:aws:s3:::{bucket}"),
        "Prefix": prefix,
        "CompressionFormat": "UNCOMPRESSED",
    });
    if let Some((size, interval)) = hints {
        config["BufferingHints"] = json!({
            "SizeInMBs": size,
            "IntervalInSeconds": interval,
        });
    }
    config
}

/// Tag `stream`, change that tag's value, and then remove the last tag it carries — a tag
/// mutation that says nothing about delivery.
///
/// `pub(super)` so the sibling suite reading what the destination's listing says about the
/// delivered object mutates its streams' tags the same way rather than re-spelling the calls.
pub(super) async fn change_and_remove_tags(emulator: &Emulator, case: &str, stream: &str) {
    for value in ["first", "second"] {
        emulator
            .firehose_ok(
                "TagDeliveryStream",
                json!({
                    "DeliveryStreamName": stream,
                    "Tags": [{ "Key": "stage", "Value": value }],
                }),
            )
            .await;
    }
    emulator
        .firehose_ok(
            "UntagDeliveryStream",
            json!({ "DeliveryStreamName": stream, "TagKeys": ["stage"] }),
        )
        .await;
    let listed = emulator
        .firehose_ok(
            "ListTagsForDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    let tags = listed["Tags"].as_array().cloned().unwrap_or_default();
    assert!(
        tags.is_empty(),
        "case {case:?}: the last tag was removed, so none is left, got {tags:?}"
    );
}

/// Wait until `leg`'s destination holds exactly one object carrying every record of its buffer
/// in arrival order, or fail naming the case once `deadline` has passed.
async fn await_object(emulator: &Emulator, leg: &Leg, deadline: Duration) {
    let expire = Instant::now() + deadline;
    let keys = loop {
        let keys = emulator.keys_under(BUCKET, &leg.prefix).await;
        if !keys.is_empty() {
            break keys;
        }
        assert!(
            Instant::now() < expire,
            "case {:?}: expected the records put to be delivered under {:?}, it holds nothing",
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
         got {} bytes: {:?}",
        leg.case,
        leg.records.len(),
        expected.len(),
        body.len(),
        String::from_utf8_lossy(&body)
    );
}
