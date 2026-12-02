// SPDX-License-Identifier: CC0-1.0

//! The CREATION DATE a configuration item records for an Amazon S3 bucket, and what a write
//! that changes nothing about the bucket records.
//!
//! The rule pinned here: a configuration item records the state the resource is IN, and a
//! resource's creation date is not part of that state — it is one instant, fixed when the
//! resource came into being. So every item recorded for a bucket carries the same creation
//! date however often the bucket is written to afterwards, and a write that leaves the
//! bucket's state as it was records no new configuration item at all. A member that moved
//! when nothing about the resource changed would be recorded as a further state of it, and a
//! client diffing two items would be shown a change nobody made.
//!
//! This is a rule about WHERE the recorder reads that date. `ListBuckets` reports a bucket's
//! `CreationDate` through the Region a request that names none reaches, while through any
//! other Region's endpoint it reports the instant that Region's record of the bucket was last
//! written — so writing any bucket configuration moves the date the regional endpoint
//! reports, and a recorder reading its listing there would record the move.
//!
//! Each row therefore WAITS for that move: it repeats one write that changes nothing about
//! the bucket until the listing's reported date has moved, which is the condition that makes
//! the row exercise the rule. It then writes a change the bucket's state really does take and
//! waits for the item that change is owed, so a recording pass has certainly run since the
//! move, and reads the whole history back. The rows differ in which bucket configuration is
//! rewritten — the tag set, and the versioning status — because the rule is about any write
//! to the bucket rather than one of them.
//!
//! Config and S3 are mounted on ONE engine, reusing the harness
//! `config_recorded_resource_compliance` builds, so every item read here was captured by a
//! running recorder observing a bucket through S3's own API.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config_recorded_resource_compliance::Emulator;

/// The resource type Config records an Amazon S3 general purpose bucket under — an entry of
/// `com.amazonaws.configservice#ResourceType`.
const BUCKET_RESOURCE_TYPE: &str = "AWS::S3::Bucket";

/// The read the items are taken from.
const HISTORY: &str = "GetResourceConfigHistory";

/// The versioning status the rows write (`com.amazonaws.s3#BucketVersioningStatus`, whose
/// values are `Enabled` and `Suspended`).
const ENABLED: &str = "Enabled";

/// How long a poll waits for the recording the clock owes, or for the listing's reported date
/// to move. A recording pass falls due a fraction of a second after the call that made it
/// due, so this is many passes' worth of slack and not a span any assertion depends on.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(30);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One write to the bucket that leaves the bucket's state exactly as it was.
#[derive(Debug, Clone, Copy)]
enum Rewritten {
    /// The tag set put again, with the tags given here — the ones the bucket already carries.
    Tags(&'static [(&'static str, &'static str)]),
    /// The versioning status set again, to the status already in force.
    Versioning,
}

/// The configuration items Config has recorded for `bucket`, oldest first — or `None` while
/// it has recorded none, which the read refuses with `ResourceNotDiscoveredException` rather
/// than answering with an empty history.
async fn recorded_items(emulator: &Emulator, case: &str, bucket: &str) -> Option<Vec<Value>> {
    let (status, body) = emulator
        .call(
            "config",
            "StarlingDoveService",
            "1.1",
            HISTORY,
            &json!({
                "resourceType": BUCKET_RESOURCE_TYPE,
                "resourceId": bucket,
                "chronologicalOrder": "Forward",
            }),
        )
        .await;
    let not_discovered = body["__type"]
        .as_str()
        .is_some_and(|wire| wire.ends_with("ResourceNotDiscoveredException"));
    if status == 400 && not_discovered {
        return None;
    }
    assert_eq!(
        status, 200,
        "case {case:?}: a history read must answer HTTP 200, got {status} with {body}"
    );
    Some(
        body["configurationItems"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected configurationItems in {body}"))
            .clone(),
    )
}

/// The creation date each recorded item carries, read out of the `configuration` document
/// Config records a bucket's own identity in — which "needs to be deserialized using
/// `json.loads()`" (`ConfigurationItem$configuration`).
fn recorded_creation_dates(case: &str, items: &[Value]) -> Vec<Option<String>> {
    items
        .iter()
        .map(|item| {
            let document = item["configuration"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: expected a configuration document in {item}")
            });
            let parsed: Value = serde_json::from_str(document).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the configuration must be JSON, got {error:?} in {document}"
                )
            });
            parsed["creationDate"].as_str().map(ToString::to_string)
        })
        .collect()
}

/// Read the bucket's history until it reports `want` items, and answer them.
///
/// What is waited for is the recording the clock owes, never a value: the assertion that
/// fails at the deadline names the creation dates the read did report.
async fn await_items(emulator: &Emulator, case: &str, bucket: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let recorded = recorded_items(emulator, case, bucket).await;
        match &recorded {
            Some(items) if items.len() == want => return items.clone(),
            _ => assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {want} configuration item(s), got {dates:?}",
                dates = recorded
                    .as_deref()
                    .map(|items| recorded_creation_dates(case, items)),
            ),
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `CreationDate` the bucket listing reports for `bucket` through the harness's own
/// endpoint — the value that moves when a bucket configuration is written, and so the one
/// whose move each row waits for.
async fn listed_creation_date(
    emulator: &Emulator,
    case: &str,
    bucket: &str,
) -> Option<aws_smithy_types::DateTime> {
    let listed = emulator
        .s3()
        .list_buckets()
        .prefix(bucket)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: listing the account's buckets must succeed, got {error:?}")
        });
    listed
        .buckets()
        .iter()
        .find(|listed| listed.name() == Some(bucket))
        .unwrap_or_else(|| panic!("case {case:?}: the listing must report {bucket}"))
        .creation_date
}

/// Put `tags` on `bucket` through S3's own API, replacing the tags it carried.
async fn tag_bucket(emulator: &Emulator, case: &str, bucket: &str, tags: &[(&str, &str)]) {
    let tag_set: Vec<aws_sdk_s3::types::Tag> = tags
        .iter()
        .map(|(key, value)| {
            aws_sdk_s3::types::Tag::builder()
                .key(*key)
                .value(*value)
                .build()
                .expect("a tag with a key and a value is well formed")
        })
        .collect();
    emulator
        .s3()
        .put_bucket_tagging()
        .bucket(bucket)
        .tagging(
            aws_sdk_s3::types::Tagging::builder()
                .set_tag_set(Some(tag_set))
                .build()
                .expect("a tagging with a tag set is well formed"),
        )
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: tagging {bucket} must succeed, got {error:?}")
        });
}

/// One row: the bucket, and which write is made — first as a change of the bucket's state,
/// then repeated as a write that changes nothing.
struct Row {
    case: &'static str,
    bucket: &'static str,
    rewritten: Rewritten,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the tag set written again",
            bucket: "creation-date-rewritten-tags",
            rewritten: Rewritten::Tags(&[("stage", "prod")]),
        },
        Row {
            case: "the versioning status written again",
            bucket: "creation-date-rewritten-versioning",
            rewritten: Rewritten::Versioning,
        },
    ]
}

/// The tags a row's LAST write puts on the bucket: a state the bucket was not in under any
/// row, so that write is a change of its state and the item recording it is owed.
const CHANGED_TAGS: [(&str, &str); 1] = [("stage", "changed")];

#[tokio::test]
async fn a_write_that_changes_nothing_records_no_item_and_moves_no_creation_date() {
    for row in rows() {
        let case = row.case;
        let emulator = Emulator::new();
        emulator.recording().await;
        emulator.create_bucket(row.bucket, &[]).await;

        // The bucket's first item: its discovery, which every later item has to agree with
        // about the creation date. Awaited before the bucket is written to, so the states it
        // goes into are recorded one item each.
        let discovered = await_items(&emulator, case, row.bucket, 1).await;
        let created = recorded_creation_dates(case, &discovered)[0].clone();
        assert!(
            created.is_some(),
            "case {case:?}: a recorded bucket carries the creation date S3 reports for it, \
             got {discovered:?}"
        );

        // The one state change of this row: a second item records it.
        write(&emulator, case, &row).await;
        let items = await_items(&emulator, case, row.bucket, 2).await;
        let dates = recorded_creation_dates(case, &items);

        // Repeat a write that leaves the bucket's state exactly as it was, until the date
        // the listing reports for the bucket has MOVED — the condition that makes this row
        // exercise the rule, because that moved date is what a recorder reading the listing
        // through its own Region's endpoint would record as a further state.
        let listed_before = listed_creation_date(&emulator, case, row.bucket).await;
        let deadline = Instant::now() + CONVERGENCE_BUDGET;
        loop {
            write(&emulator, case, &row).await;
            let listed = listed_creation_date(&emulator, case, row.bucket).await;
            if listed != listed_before {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: writing {rewritten:?} must move the date the listing reports, \
                 got {listed:?} after {listed_before:?}",
                rewritten = row.rewritten,
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // Nothing about the bucket changed, so the recorder captured no further item. What
        // is waited for is a RECORDING: the bucket is written to in a way that does change
        // its state, and the item that change is owed is awaited — so a pass has certainly
        // run since the listing's date moved, and had the move been recorded it would be an
        // item of this history, before the one awaited here.
        tag_bucket(&emulator, case, row.bucket, &CHANGED_TAGS).await;
        let after = await_items(&emulator, case, row.bucket, items.len() + 1).await;
        let dates_after = recorded_creation_dates(case, &after);
        assert_eq!(
            dates_after.len(),
            items.len() + 1,
            "case {case:?}: a write that changed nothing about the bucket records no further \
             configuration item, got {dates_after:?} after {dates:?}"
        );
        assert!(
            dates_after.iter().all(|date| *date == created),
            "case {case:?}: every recorded item carries the bucket's own creation date, got \
             {dates_after:?} after {created:?}"
        );
    }
}

/// Make this row's write on its bucket: the state change the first time, and the write that
/// changes nothing every time after that — one writer, so the two cannot differ.
async fn write(emulator: &Emulator, case: &str, row: &Row) {
    match row.rewritten {
        Rewritten::Tags(tags) => tag_bucket(emulator, case, row.bucket, tags).await,
        Rewritten::Versioning => emulator.set_versioning(row.bucket, ENABLED).await,
    }
}
