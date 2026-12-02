// SPDX-License-Identifier: CC0-1.0

//! The COMPLETION of a restore as a consumer sees it: `s3:ObjectRestore:Completed` reaching
//! the destination a bucket's notification configuration names.
//!
//! RULE: a restore is TWO events. The call that asks for the temporary copy of an archived
//! version publishes `s3:ObjectRestore:Post` at once, and the copy BECOMING AVAILABLE — the
//! state every reader reports through `x-amz-restore` as
//! `ongoing-request="false", expiry-date="…"` (`HeadObjectOutput$Restore` publishes both
//! renderings) — publishes `s3:ObjectRestore:Completed` to whatever destinations the bucket's
//! configuration names for it. "You must first initiate a restore request, and then wait until
//! a temporary copy of the object is available" (`RestoreObject`'s own documentation): the
//! second event is owed by the clock rather than by any call, so it follows the first without
//! any further request asking for it, and a destination receives exactly ONE of it per
//! restore.
//!
//! The table spans what the rule generalises over rather than one recorded restore: the archive
//! STORAGE CLASS the version sits in ([`ARCHIVED_STORAGE_CLASSES`], both of them), the retrieval
//! `Tier` the restore is processed at, the LIFETIME the copy is asked for, and — the part that
//! decides which events reach the destination at all — WHICH `Event` values the configuration
//! names: the type wildcard, the two values spelled out, and the completion alone (where the
//! initiation reaches nothing).
//!
//! The harness is [`super::object_event_notifications`]'s: every call goes over the wire through
//! a router carrying S3 beside the Amazon SQS the destination lives in, the put is validated and
//! takes the `s3:TestEvent` that validation publishes, and the deliveries are read with
//! `ReceiveMessage` — so what is pinned is the message a consumer receives. Nothing waits for a
//! fixed span: the copy is waited for by polling `HeadObject` until it reports the restore
//! finished, inside a deadline well past any span this emulator records.

use std::time::{Duration, Instant};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::Value;
use service_com_amazonaws_s3_amazons3::state::ARCHIVED_STORAGE_CLASSES;

use super::object_event_notifications::{queue_arn, request_key, Destination, Emulator, XMLNS};

/// The `eventName` each half of a restore delivers — the `Event` value without its `s3:`
/// prefix, which is how a record names the event.
const RESTORE_POST: &str = "ObjectRestore:Post";
const RESTORE_COMPLETED: &str = "ObjectRestore:Completed";

/// How long a row waits for the temporary copy to fall due and for the completion it owes to
/// be delivered.
///
/// A DEADLINE on a poll loop, not a span anything depends on: the emulator records the instant
/// the copy falls due and nothing sleeps for it, so this is many times that span and a loaded
/// host only polls more often.
const COPY_BUDGET: Duration = Duration::from_secs(60);

/// How long the loop waits between two looks while it polls.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One row: the archive class the version is written in, the retrieval the restore asks for,
/// the `Event` values the configuration names, and the event names the queue must receive in
/// order.
struct Row {
    case: &'static str,
    storage_class: &'static str,
    /// The `Tier` the `RestoreRequest` names, or `None` for a request that names none (which
    /// takes the documented default).
    tier: Option<&'static str>,
    /// "Lifetime of the active copy in days" (`RestoreRequest$Days`).
    days: i32,
    /// The `Event` values the one queue configuration names.
    events: &'static [&'static str],
    /// The `eventName`s the queue must receive, in order.
    expected: &'static [&'static str],
}

/// The table. The classes are [`ARCHIVED_STORAGE_CLASSES`] — the two a restore acts on at all —
/// and the tiers are the ones each of those classes offers (Amazon S3 User Guide, *Archive
/// retrieval options*: Glacier Flexible Retrieval offers Expedited, Standard and Bulk, Deep
/// Archive offers Standard and Bulk).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the type wildcard over an expedited Glacier retrieval",
            storage_class: ARCHIVED_STORAGE_CLASSES[0],
            tier: Some("Expedited"),
            days: 1,
            events: &["s3:ObjectRestore:*"],
            expected: &[RESTORE_POST, RESTORE_COMPLETED],
        },
        Row {
            case: "both values spelled out over a bulk Deep Archive retrieval",
            storage_class: ARCHIVED_STORAGE_CLASSES[1],
            tier: Some("Bulk"),
            days: 7,
            events: &["s3:ObjectRestore:Post", "s3:ObjectRestore:Completed"],
            expected: &[RESTORE_POST, RESTORE_COMPLETED],
        },
        Row {
            case: "the completion alone, with no tier named",
            storage_class: ARCHIVED_STORAGE_CLASSES[0],
            tier: None,
            days: 30,
            events: &["s3:ObjectRestore:Completed"],
            expected: &[RESTORE_COMPLETED],
        },
    ]
}

/// The `RestoreRequest` container a row sends.
fn restore_payload(days: i32, tier: Option<&str>) -> String {
    let mut body = format!("<RestoreRequest xmlns=\"{XMLNS}\"><Days>{days}</Days>");
    if let Some(tier) = tier {
        body.push_str(&format!("<Tier>{tier}</Tier>"));
    }
    body.push_str("</RestoreRequest>");
    body
}

/// The `eventName` and the whole record of every delivery one message carries.
fn records_of(message: &Value) -> Vec<(String, Value)> {
    message["Records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|record| {
            (
                record["eventName"].as_str().unwrap_or_default().to_string(),
                record.clone(),
            )
        })
        .collect()
}

/// The epoch seconds the instant `rendered` names, read back through the format the renderer
/// published it in.
fn epoch_seconds(case: &str, what: &str, rendered: &str, format: Format) -> i64 {
    DateTime::from_str(rendered, format)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {what} {rendered:?} must be a {format:?} instant: {error}")
        })
        .secs()
}

/// RULE: once the temporary copy a `RestoreObject` asked for is available — which is when
/// `HeadObject` reports `ongoing-request="false"` with the expiry date of the copy — the bucket
/// publishes `s3:ObjectRestore:Completed`, after the `s3:ObjectRestore:Post` the call itself
/// published and without any further call asking for it.
#[tokio::test]
async fn a_finished_restore_publishes_its_completion_to_the_configured_queue() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let bucket = format!("restore-completion-bucket-{index}");
        let queue = format!("restore-completion-queue-{index}");
        let key = "archive/ledger.bin";
        emulator.create_bucket(&bucket).await;
        let queue_url = emulator.create_queue(&queue).await;
        let arn = queue_arn(&queue);
        emulator
            .put_notification(&bucket, &Destination::queue(&arn), row.events, &[], false)
            .await;

        // The archived version the restore acts on: "Amazon S3 returns this header for all
        // objects except for S3 Standard storage class objects"
        // (`HeadObjectOutput$StorageClass`), so the class is named on the write.
        let written = emulator
            .send(
                "s3",
                "PUT",
                &format!("/{bucket}/{}", request_key(key)),
                &[("x-amz-storage-class", row.storage_class)],
                b"archived payload".to_vec(),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: writing the archived version must succeed, got {} with {}",
            written.status,
            written.text()
        );

        // "If the object is not previously restored, then Amazon S3 returns 202 Accepted in
        // the response" (`RestoreObject`'s documentation of its responses).
        let initiated = emulator
            .s3_xml(
                "POST",
                &format!("/{bucket}/{}?restore", request_key(key)),
                &restore_payload(row.days, row.tier),
            )
            .await;
        assert_eq!(
            initiated.status, 202,
            "case {case:?}: initiating the restore must answer 202, got {} with {}",
            initiated.status,
            initiated.text()
        );

        // The copy is NOT there when the call returns, so the restore is waited for by asking
        // the object what state it is in until it reports the copy available — the one
        // observation the completion follows.
        let reported = restore_header(&emulator, &bucket, key, case).await;
        assert!(
            reported.contains("ongoing-request=\"false\"") && reported.contains("expiry-date="),
            "case {case:?}: expected the restore to be reported as finished with an expiry \
             date, got {reported:?}"
        );

        // What the queue received, in order: one record per delivery, each naming this key.
        let mut received: Vec<String> = Vec::new();
        let mut completion: Option<Value> = None;
        let deadline = Instant::now() + COPY_BUDGET;
        while received.len() < row.expected.len() {
            match emulator.delivered(&queue_url).await {
                Some(message) => {
                    for (event_name, record) in records_of(&message) {
                        let delivered_key = record["s3"]["object"]["key"].as_str().unwrap_or("");
                        assert_eq!(
                            delivered_key, key,
                            "case {case:?}: every record must name the restored key, got \
                             {delivered_key:?} in {record}"
                        );
                        if event_name == RESTORE_COMPLETED {
                            completion = Some(record.clone());
                        }
                        received.push(event_name);
                    }
                }
                None => break,
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        assert_eq!(
            received,
            row.expected
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
            "case {case:?}: expected the queue to receive {:?}, got {received:?}",
            row.expected
        );

        // What the completion STATES about the copy it is of: "the `glacierEventData` key is
        // only visible for `s3:ObjectRestore:Completed` events" (Amazon S3 User Guide, *Event
        // message structure*), and its `restoreEventData` names when the temporary copy expires
        // and which storage class it was restored from.
        let completion = completion.unwrap_or_else(|| {
            panic!("case {case:?}: the completion record must have been delivered")
        });
        let restore_data = &completion["glacierEventData"]["restoreEventData"];
        assert_eq!(
            restore_data["lifecycleRestoreStorageClass"].as_str(),
            Some(row.storage_class),
            "case {case:?}: the completion must name the class it was restored from, got \
             {completion}"
        );
        let published = restore_data["lifecycleRestorationExpiryTime"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the completion must state the restore expiry: {completion}")
            });
        // The same instant the object's own `x-amz-restore` reports as the `expiry-date` of the
        // copy, in each member's own rendering: a consumer that reads either is told when the
        // copy goes away, and the two cannot disagree.
        let reported_expiry = reported
            .split("expiry-date=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_else(|| {
                panic!("case {case:?}: the reported restore must carry an expiry date: {reported:?}")
            });
        assert_eq!(
            epoch_seconds(case, "the published restore expiry", published, Format::DateTime),
            epoch_seconds(case, "the reported expiry date", reported_expiry, Format::HttpDate),
            "case {case:?}: expected the completion's {published:?} to be the instant \
             {reported_expiry:?} names"
        );

        // And exactly once: the completion is owed by the clock, not by the reads that observe
        // it, so further reads of the restored object publish nothing more.
        let reported = restore_header(&emulator, &bucket, key, case).await;
        assert!(
            reported.contains("ongoing-request=\"false\""),
            "case {case:?}: the copy must still be reported as available, got {reported:?}"
        );
        let late = emulator.nothing_delivered(&queue_url).await;
        assert!(
            late.is_empty(),
            "case {case:?}: expected no further delivery once the completion arrived, got \
             {late:?}"
        );
    }
}

/// The `x-amz-restore` header a `HeadObject` of this version reports, polled until the restore
/// is no longer ongoing or [`COPY_BUDGET`] has passed.
async fn restore_header(emulator: &Emulator, bucket: &str, key: &str, case: &str) -> String {
    let deadline = Instant::now() + COPY_BUDGET;
    loop {
        let head = emulator
            .send(
                "s3",
                "HEAD",
                &format!("/{bucket}/{}", request_key(key)),
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            head.status, 200,
            "case {case:?}: HeadObject of the restored version must answer 200, got {}",
            head.status
        );
        let reported = head.header("x-amz-restore").unwrap_or_default();
        if !reported.contains("ongoing-request=\"true\"") || Instant::now() >= deadline {
            return reported;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
