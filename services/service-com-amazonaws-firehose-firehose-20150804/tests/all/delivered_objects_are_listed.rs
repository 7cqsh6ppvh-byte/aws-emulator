// SPDX-License-Identifier: CC0-1.0

//! What a WHOLE-BUCKET `ListObjectsV2` reports for a bucket a Firehose Amazon S3 destination
//! has delivered into.
//!
//! The rule under test: an object a service-side writer stores in a bucket is an ordinary
//! object of that bucket, so the bucket's own `ListObjectsV2` enumerates it like any other —
//! `KeyCount` "is the number of keys returned with this request" (`ListObjectsV2Output`), so
//! it equals the number of delivered objects the page lists, and there is one `Contents` entry
//! per delivered object carrying that object's `Key`, `LastModified`, `ETag`, `Size` and
//! `StorageClass`. The read here names NO prefix and NO delimiter, which is the read a
//! producer confirming its own pipeline takes: it must see the delivered objects wherever the
//! destination's own configuration put them, including under the automatic `YYYY/MM/DD/HH`
//! segments alone when the destination names no `Prefix` at all.
//!
//! What the sibling suites pin is the WINDOW a buffer waits out
//! ([`crate::buffering_hints`]), the NAME one delivered object is written under
//! ([`crate::delivered_object_name`]) and the members of the ONE entry a single flushed buffer
//! becomes ([`crate::buffering_hints`]'s `delivered_listing_entry`). What this suite adds is
//! the COUNT: that a bucket holding several delivered objects lists every one of them and
//! counts them all, read through a listing that scopes itself to nothing.
//!
//! No case here sleeps a window out or reads the wall clock: each record is put and the
//! listing is then polled until it counts the object that record became, so the number of
//! objects a case asserts on cannot depend on how fast the host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::ROLE_ARN;
use crate::destination_delivery::{carries_time_prefix, Emulator};

/// How long a delivery is waited for before a case fails. Generous beside the window a
/// destination asking for the published minimum interval gets, so a loaded machine does not
/// fail a case the clock would have served; it bounds nothing a case measures.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How often the destination's listing is read while waiting for a delivery.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `StorageClass` an object stored with none of its own carries (`Object$StorageClass`,
/// whose value set names it as the default).
const DEFAULT_STORAGE_CLASS: &str = "STANDARD";

/// The `BufferingHints` every destination here configures, as `(SizeInMBs,
/// IntervalInSeconds)`: the published minimum of each (ranges `SizeInMBs` 1..128 and
/// `IntervalInSeconds` 0..900 — `smithy_query(query="shape",
/// shape="SizeInMBs,IntervalInSeconds")`), because these cases are about what the destination's
/// LISTING says and not about how long a buffer is held.
const PROMPT_HINTS: (i64, i64) = (1, 0);

/// One case: where the destination puts its objects, and what its producer puts.
struct Row {
    case: &'static str,
    /// The `Prefix` the destination configures; `None` leaves the member out, so the
    /// automatic time segments are the whole prefix.
    prefix: Option<&'static str>,
    /// The records put, one `PutRecord` each, each flushed as its own object.
    records: &'static [&'static str],
}

/// The cases.
///
/// The rows differ along what the rule generalises over: how many objects the bucket holds
/// when it is listed (one, two and three, so `KeyCount` is read against a count and not
/// against the single entry a lone delivery makes), whether the destination names a `Prefix`
/// at all and what shape it has (none, a plain folder, a nested one), and the lengths of the
/// records each object carries, which is what each entry's `Size` is read against.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one object under the automatic segments alone, no Prefix configured",
            prefix: None,
            records: &["one record a producer put"],
        },
        Row {
            case: "two objects under a plain folder prefix, of different lengths",
            prefix: Some("landing/"),
            records: &["short", "a considerably longer record than the first"],
        },
        Row {
            case: "three objects under a nested prefix, of three different lengths",
            prefix: Some("raw/events/"),
            records: &["a", "bb", "ccc"],
        },
        Row {
            case: "two objects under the automatic segments alone, no Prefix configured",
            prefix: None,
            records: &["first of two", "second of two"],
        },
    ]
}

/// One row under test: its stream, the bucket it delivers into, and what its producer puts.
struct Leg {
    case: &'static str,
    stream: String,
    bucket: String,
    /// The configured `Prefix` every key it delivers carries, empty when the destination
    /// names none.
    prefix: String,
    records: Vec<Vec<u8>>,
}

/// One `Contents` entry of a listing: the members this suite reads off it.
#[derive(Debug, Default)]
struct Entry {
    key: String,
    size: String,
    storage_class: String,
    e_tag: String,
    last_modified: String,
}

#[tokio::test]
async fn a_whole_bucket_listing_counts_and_describes_every_delivered_object() {
    let emulator = Emulator::new();

    // Every stream is created before any of them is awaited, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per row. Each row delivers into its
    // OWN bucket, so the whole-bucket listing a producer takes is per case.
    let mut legs: Vec<Leg> = Vec::new();
    for (ordinal, row) in rows().into_iter().enumerate() {
        let bucket = format!("delivered-listing-bucket-{ordinal}");
        let stream = format!("delivered-listing-stream-{ordinal}");
        emulator.create_bucket(&bucket).await;
        emulator
            .firehose_ok(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": &stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration": destination(&bucket, row.prefix),
                }),
            )
            .await;
        legs.push(Leg {
            case: row.case,
            stream,
            bucket,
            prefix: row.prefix.unwrap_or_default().to_string(),
            records: row
                .records
                .iter()
                .map(|record| record.as_bytes().to_vec())
                .collect(),
        });
    }
    for leg in &legs {
        emulator.await_active(&leg.stream).await;
    }

    // An empty bucket counts no key at all, which is what says the counts below come from the
    // deliveries and not from whatever the bucket started with.
    for leg in &legs {
        let listed = emulator.listing_elements(&leg.bucket).await;
        assert_eq!(
            single(leg.case, &listed, KEY_COUNT),
            "0",
            "case {:?}: a bucket nothing was delivered into counts no key, got {listed:?}",
            leg.case
        );
        assert!(
            entries(&listed).is_empty(),
            "case {:?}: and it lists no entry either, got {listed:?}",
            leg.case
        );
    }

    // One put at a time, each awaited into the listing: a record put into a destination asking
    // for the published minimum interval is flushed as its own object, so the bucket holds one
    // more object per put and the listing must count exactly that many.
    for leg in &legs {
        for (delivered, record) in leg.records.iter().enumerate() {
            let (status, answered) = emulator.put_record(&leg.stream, record).await;
            assert_eq!(
                status, 200,
                "case {:?}: the put must be accepted, got {answered:?}",
                leg.case
            );
            await_counted(&emulator, leg, delivered + 1).await;
        }
    }

    // And the page that counts them describes each one: the whole-bucket listing is the only
    // thing a producer confirming its own pipeline can see.
    for leg in &legs {
        let listed = emulator.listing_elements(&leg.bucket).await;
        assert_entries(&emulator, leg, &listed).await;
    }
}

/// The `ExtendedS3DestinationConfiguration` a row is created with: a location in `bucket`
/// under `prefix` when the row names one, flushing on the published minimum of both hints.
fn destination(bucket: &str, prefix: Option<&str>) -> Value {
    let (size, interval) = PROMPT_HINTS;
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": format!("arn:aws:s3:::{bucket}"),
        "CompressionFormat": "UNCOMPRESSED",
        "BufferingHints": { "SizeInMBs": size, "IntervalInSeconds": interval },
    });
    if let Some(prefix) = prefix {
        config["Prefix"] = json!(prefix);
    }
    config
}

/// The elements of a `ListBucketResult` this suite reads by name.
const KEY: &str = "Key";
const KEY_COUNT: &str = "KeyCount";
const IS_TRUNCATED: &str = "IsTruncated";
const NAME: &str = "Name";
const SIZE: &str = "Size";
const STORAGE_CLASS: &str = "StorageClass";
const E_TAG: &str = "ETag";
const LAST_MODIFIED: &str = "LastModified";

/// The text of the ONE `name` element of a listing; a page carrying none or several fails the
/// case naming it.
fn single(case: &str, listed: &[(String, String)], name: &str) -> String {
    let read: Vec<&String> = listed
        .iter()
        .filter(|(element, _)| element == name)
        .map(|(_, text)| text)
        .collect();
    assert_eq!(
        read.len(),
        1,
        "case {case:?}: expected exactly one {name} element in the listing, got {read:?}"
    );
    read.into_iter().next().cloned().unwrap_or_default()
}

/// The `Contents` entries of a listing, in document order.
///
/// Every entry opens with its `Key` — the member order of `Object` — so a `Key` element starts
/// a new entry and the members between it and the next one belong to it.
fn entries(listed: &[(String, String)]) -> Vec<Entry> {
    let mut read: Vec<Entry> = Vec::new();
    for (element, text) in listed {
        if element == KEY {
            read.push(Entry {
                key: text.clone(),
                ..Entry::default()
            });
            continue;
        }
        let Some(entry) = read.last_mut() else {
            continue;
        };
        match element.as_str() {
            SIZE => entry.size = text.clone(),
            STORAGE_CLASS => entry.storage_class = text.clone(),
            E_TAG => entry.e_tag = text.clone(),
            LAST_MODIFIED => entry.last_modified = text.clone(),
            _ => {}
        }
    }
    read
}

/// Poll `leg`'s bucket until its whole-bucket listing counts `want` keys, or fail naming the
/// case once [`DELIVERY_DEADLINE`] has passed.
async fn await_counted(emulator: &Emulator, leg: &Leg, want: usize) {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let listed = emulator.listing_elements(&leg.bucket).await;
        let counted = single(leg.case, &listed, KEY_COUNT);
        let listed_keys = entries(&listed).len();
        if listed_keys >= want {
            assert_eq!(
                counted,
                want.to_string(),
                "case {:?}: KeyCount is the number of keys the page returns, and it lists \
                 {listed_keys}, got {counted:?}",
                leg.case
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected {want} delivered object(s) in {}, its listing counts \
             {counted:?} and holds {listed_keys}",
            leg.case,
            leg.bucket
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Require `listed` to describe every object `leg`'s records became, and each object to read
/// back as what its entry says it is.
async fn assert_entries(emulator: &Emulator, leg: &Leg, listed: &[(String, String)]) {
    let read = entries(listed);
    assert_eq!(
        read.len(),
        leg.records.len(),
        "case {:?}: one entry per delivered object, got {read:?}",
        leg.case
    );
    assert_eq!(
        single(leg.case, listed, KEY_COUNT),
        leg.records.len().to_string(),
        "case {:?}: KeyCount counts the keys the page lists, got {read:?}",
        leg.case
    );
    assert_eq!(
        single(leg.case, listed, IS_TRUNCATED),
        "false",
        "case {:?}: a page holding every key is not truncated, got {listed:?}",
        leg.case
    );
    assert_eq!(
        single(leg.case, listed, NAME),
        leg.bucket,
        "case {:?}: the page names the bucket it listed",
        leg.case
    );

    let keys: std::collections::BTreeSet<&str> =
        read.iter().map(|entry| entry.key.as_str()).collect();
    assert_eq!(
        keys.len(),
        read.len(),
        "case {:?}: each delivered object is its own key, got {keys:?}",
        leg.case
    );

    for entry in &read {
        assert!(
            carries_time_prefix(&entry.key, &leg.prefix),
            "case {:?}: expected a key under {:?} and the automatic YYYY/MM/DD/HH segments, \
             got {:?}",
            leg.case,
            leg.prefix,
            entry.key
        );
        assert_eq!(
            entry.storage_class, DEFAULT_STORAGE_CLASS,
            "case {:?}: expected the storage class a write naming none is stored under, got \
             {entry:?}",
            leg.case
        );
        assert!(
            !entry.e_tag.is_empty(),
            "case {:?}: the entry carries the object's ETag, got {entry:?}",
            leg.case
        );
        assert!(
            entry.last_modified.contains('T') && entry.last_modified.ends_with('Z'),
            "case {:?}: expected an instant for LastModified, got {entry:?}",
            leg.case
        );
    }

    // The entries size the records delivered, and the objects they describe hold them: an
    // UNCOMPRESSED destination with no processing writes one buffer's records as they arrived,
    // and each of these buffers held one record.
    let mut sized: Vec<usize> = read
        .iter()
        .map(|entry| {
            entry.size.parse().unwrap_or_else(|error| {
                panic!(
                    "case {:?}: Size is a number of bytes, got {:?}: {error}",
                    leg.case, entry.size
                )
            })
        })
        .collect();
    sized.sort_unstable();
    let mut expected: Vec<usize> = leg.records.iter().map(Vec::len).collect();
    expected.sort_unstable();
    assert_eq!(
        sized, expected,
        "case {:?}: the entries size the {} record(s) delivered",
        leg.case,
        leg.records.len()
    );

    let mut stored: Vec<Vec<u8>> = Vec::new();
    for entry in &read {
        stored.push(emulator.object(&leg.bucket, &entry.key).await);
    }
    stored.sort();
    let mut delivered = leg.records.clone();
    delivered.sort();
    let text = |bodies: &[Vec<u8>]| -> Vec<String> {
        bodies
            .iter()
            .map(|body| String::from_utf8_lossy(body).into_owned())
            .collect()
    };
    assert_eq!(
        text(&stored),
        text(&delivered),
        "case {:?}: every listed object holds the record its buffer delivered",
        leg.case
    );
}
