// SPDX-License-Identifier: CC0-1.0

//! What an `aws.s3` event on the default event bus STATES about a restore and about an Object
//! Lock retention, as a rule's target receives it.
//!
//! RULES under test, both about the EventBridge half of a bucket's notification configuration
//! ("enables delivery of events to Amazon EventBridge",
//! `NotificationConfiguration$EventBridgeConfiguration`):
//!
//! * every event of the RESTORE of an archived copy states the storage class the copy is being
//!   retrieved OUT OF, under `source-storage-class` — the initiation as well as the completion,
//!   because the archive tier an object came from is a fact about the restore and not about its
//!   finish — while `restore-expiry-time` states when that copy goes away and so is stated once
//!   there IS a copy: the completion carries it and the initiation, published before the
//!   retrieval has run, does not;
//! * an Object Lock retention placed on a version is published onto the bus under the
//!   detail-type EventBridge names that change by, for the version it was placed on and
//!   stating the retention that version now carries, so a governance consumer subscribed to
//!   it is told which version's retention changed and what it changed to.
//!
//! The tables span what the rules generalise over rather than one recorded restore: the archive
//! class the version sits in ([`ARCHIVED_STORAGE_CLASSES`], both of them), the retrieval `Tier`
//! and the LIFETIME the copy is asked for; and, for the retention, the `Mode` it is placed in,
//! the period it runs to and the form of the key it is placed on.
//!
//! Every request goes over the wire through a router carrying S3 beside the EventBridge the
//! events are published to and the Amazon SQS a rule's target lives in
//! ([`super::object_event_notifications`]'s harness), and each row's bus inbox is a queue a
//! rule scoped to ONE detail-type targets, so what is asserted is the envelope a consumer of
//! that detail-type receives. Nothing waits for a fixed span: the temporary copy is waited for
//! by polling `HeadObject` until it reports the retrieval finished, inside a deadline well past
//! any span this emulator records.

use std::time::{Duration, Instant, SystemTime};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::Value;
use service_com_amazonaws_s3_amazons3::state::ARCHIVED_STORAGE_CLASSES;

use super::object_event_notifications::{request_key, Emulator, XMLNS};
use super::object_tagging_event_sub_types::rule_on_detail_type;

/// The detail-types EventBridge publishes the two halves of a restore, and a retention change,
/// under for an `aws.s3` event.
const RESTORE_INITIATED: &str = "Object Restore Initiated";
const RESTORE_COMPLETED: &str = "Object Restore Completed";
const RETENTION_UPDATED: &str = "Object Retention Updated";

/// How long a row waits for the temporary copy to fall due.
///
/// A DEADLINE on a poll loop, not a span anything depends on: the emulator records the instant
/// the copy falls due and nothing sleeps for it, so this is many times that span and a loaded
/// host only polls more often.
const COPY_BUDGET: Duration = Duration::from_secs(60);

/// How long the loop waits between two looks while it polls.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One restore row: the archive class the version is written in, the retrieval the restore asks
/// for and the lifetime the copy is asked for.
struct RestoreRow {
    case: &'static str,
    storage_class: &'static str,
    /// The `Tier` the `RestoreRequest` names, or `None` for a request that names none (which
    /// takes the documented default).
    tier: Option<&'static str>,
    /// "Lifetime of the active copy in days" (`RestoreRequest$Days`).
    days: i32,
    /// The key the archived version is written at.
    key: &'static str,
}

/// The restore table. The classes are [`ARCHIVED_STORAGE_CLASSES`] — the two a restore acts on
/// at all — and the tiers are ones each of those classes offers (Amazon S3 User Guide, *Archive
/// retrieval options*: Glacier Flexible Retrieval offers Expedited, Standard and Bulk, Deep
/// Archive offers Standard and Bulk).
fn restore_rows() -> Vec<RestoreRow> {
    vec![
        RestoreRow {
            case: "an expedited Glacier retrieval for a day",
            storage_class: ARCHIVED_STORAGE_CLASSES[0],
            tier: Some("Expedited"),
            days: 1,
            key: "archive/ledger.bin",
        },
        RestoreRow {
            case: "a Glacier retrieval naming no tier, for a month",
            storage_class: ARCHIVED_STORAGE_CLASSES[0],
            tier: None,
            days: 30,
            key: "quarter one/ledger copy.bin",
        },
        RestoreRow {
            case: "a bulk Deep Archive retrieval for a week",
            storage_class: ARCHIVED_STORAGE_CLASSES[1],
            tier: Some("Bulk"),
            days: 7,
            key: "cold.bin",
        },
    ]
}

/// One retention row: the mode the retention is placed in, how far out it runs and the key of
/// the version it is placed on.
struct RetentionRow {
    case: &'static str,
    /// A `ObjectLockRetentionMode` value — "the Object Lock retention mode"
    /// (`ObjectLockRetention$Mode`).
    mode: &'static str,
    /// How far past this instant `RetainUntilDate` is set.
    retain_for: Duration,
    key: &'static str,
}

/// The retention table: both modes the model carries, two very different periods, and keys of
/// two forms.
fn retention_rows() -> Vec<RetentionRow> {
    vec![
        RetentionRow {
            case: "a governance retention an hour out",
            mode: "GOVERNANCE",
            retain_for: Duration::from_secs(3_600),
            key: "ledger.json",
        },
        RetentionRow {
            case: "a compliance retention a month out, on a prefixed key with a space",
            mode: "COMPLIANCE",
            retain_for: Duration::from_secs(30 * 24 * 3_600),
            key: "legal hold/case 1.json",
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

/// `PUT /<bucket>?notification` carrying the `EventBridgeConfiguration` alone, which is the
/// whole of what these rows need: the bus is the destination under test, and a configuration
/// that names no queue, topic or function publishes nothing anywhere else.
async fn enable_event_bridge(emulator: &Emulator, bucket: &str) {
    let body = format!(
        "<NotificationConfiguration xmlns=\"{XMLNS}\">\
         <EventBridgeConfiguration></EventBridgeConfiguration></NotificationConfiguration>"
    );
    let answer = emulator
        .s3_xml("PUT", &format!("/{bucket}?notification"), &body)
        .await;
    assert_eq!(
        answer.status,
        200,
        "enabling EventBridge delivery on {bucket} must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// The envelope the rule's target queue received, or a failure naming the detail-type nothing
/// arrived for.
async fn envelope_of(emulator: &Emulator, queue_url: &str, case: &str, detail_type: &str) -> Value {
    let envelope = emulator.delivered(queue_url).await.unwrap_or_else(|| {
        panic!("case {case:?}: no {detail_type:?} envelope reached the rule's target queue")
    });
    assert_eq!(
        envelope["source"].as_str(),
        Some("aws.s3"),
        "case {case:?}: expected the event's source to be aws.s3, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"].as_str(),
        Some(detail_type),
        "case {case:?}: expected detail-type {detail_type:?}, got {envelope}"
    );
    envelope
}

/// The epoch seconds the instant `rendered` names, read back through the format it was
/// published in.
fn epoch_seconds(case: &str, what: &str, rendered: &str, format: Format) -> i64 {
    DateTime::from_str(rendered, format)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {what} {rendered:?} must be a {format:?} instant: {error}")
        })
        .secs()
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

/// RULE: both events of a restore state the storage class the copy is retrieved out of, and
/// only the completion states when that copy expires.
#[tokio::test]
async fn every_restore_event_names_the_class_it_is_restored_from() {
    for (index, row) in restore_rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let bucket = format!("restore-detail-bucket-{index}");
        let initiated_queue = format!("restore-initiated-queue-{index}");
        let completed_queue = format!("restore-completed-queue-{index}");
        emulator.create_bucket(&bucket).await;
        let initiated_url = emulator.create_queue(&initiated_queue).await;
        let completed_url = emulator.create_queue(&completed_queue).await;
        // One inbox per detail-type, so each assertion reads the envelope of the half of the
        // restore it is about and nothing else.
        rule_on_detail_type(
            &emulator,
            &format!("restore-initiated-rule-{index}"),
            &bucket,
            RESTORE_INITIATED,
            &initiated_queue,
        )
        .await;
        rule_on_detail_type(
            &emulator,
            &format!("restore-completed-rule-{index}"),
            &bucket,
            RESTORE_COMPLETED,
            &completed_queue,
        )
        .await;
        enable_event_bridge(&emulator, &bucket).await;

        // The archived version the restore acts on: "Amazon S3 returns this header for all
        // objects except for S3 Standard storage class objects"
        // (`HeadObjectOutput$StorageClass`), so the class is named on the write.
        let written = emulator
            .send(
                "s3",
                "PUT",
                &format!("/{bucket}/{}", request_key(row.key)),
                &[("x-amz-storage-class", row.storage_class)],
                b"archived payload".to_vec(),
            )
            .await;
        assert_eq!(
            written.status,
            200,
            "case {case:?}: writing the archived version must succeed, got {} with {}",
            written.status,
            written.text()
        );

        // "If the object is not previously restored, then Amazon S3 returns 202 Accepted in
        // the response" (`RestoreObject`'s documentation of its responses).
        let initiated = emulator
            .s3_xml(
                "POST",
                &format!("/{bucket}/{}?restore", request_key(row.key)),
                &restore_payload(row.days, row.tier),
            )
            .await;
        assert_eq!(
            initiated.status,
            202,
            "case {case:?}: initiating the restore must answer 202, got {} with {}",
            initiated.status,
            initiated.text()
        );
        let (request_id, _) = initiated.correlation(case);

        let envelope = envelope_of(&emulator, &initiated_url, case, RESTORE_INITIATED).await;
        let detail = &envelope["detail"];
        assert_eq!(
            detail["source-storage-class"].as_str(),
            Some(row.storage_class),
            "case {case:?}: the initiation must name the class it is restored from, got \
             {envelope}"
        );
        // The copy is not there yet, so there is no expiry to state for it.
        assert!(
            detail["restore-expiry-time"].is_null(),
            "case {case:?}: the initiation states no expiry for a copy that is not there, got \
             {envelope}"
        );
        assert_eq!(
            detail["reason"].as_str(),
            Some("RestoreObject"),
            "case {case:?}: expected the initiation's reason to name the call, got {envelope}"
        );
        assert_eq!(
            detail["object"]["key"].as_str(),
            Some(row.key),
            "case {case:?}: expected detail.object.key {:?}, got {envelope}",
            row.key
        );
        assert_eq!(
            detail["request-id"].as_str(),
            Some(request_id.as_str()),
            "case {case:?}: expected detail.request-id {request_id:?}, got {envelope}"
        );

        // The copy is waited for by asking the object what state it is in until it reports the
        // retrieval finished — the one observation the completion follows.
        let reported = restore_header(&emulator, &bucket, row.key, case).await;
        assert!(
            reported.contains("ongoing-request=\"false\"") && reported.contains("expiry-date="),
            "case {case:?}: expected the restore to be reported as finished with an expiry \
             date, got {reported:?}"
        );

        let envelope = envelope_of(&emulator, &completed_url, case, RESTORE_COMPLETED).await;
        let detail = &envelope["detail"];
        assert_eq!(
            detail["source-storage-class"].as_str(),
            Some(row.storage_class),
            "case {case:?}: the completion must name the class it was restored from, got \
             {envelope}"
        );
        let published = detail["restore-expiry-time"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the completion must state the restore expiry: {envelope}")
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
    }
}

/// RULE: a retention placed on a version is published onto the bus under the detail-type
/// EventBridge names that change by, naming the version it was placed on.
#[tokio::test]
async fn a_retention_change_reaches_the_bus_for_the_version_it_was_placed_on() {
    for (index, row) in retention_rows().into_iter().enumerate() {
        let case = row.case;
        let emulator = Emulator::new();
        let bucket = format!("retention-detail-bucket-{index}");
        let queue = format!("retention-queue-{index}");

        // A retention needs a bucket that locks objects:
        // `CreateBucketRequest$ObjectLockEnabledForBucket` "specifies whether you want S3
        // Object Lock to be enabled for the new bucket".
        let created = emulator
            .send(
                "s3",
                "PUT",
                &format!("/{bucket}"),
                &[("x-amz-bucket-object-lock-enabled", "true")],
                Vec::new(),
            )
            .await;
        assert_eq!(
            created.status,
            200,
            "case {case:?}: creating the lock-enabled bucket must succeed, got {} with {}",
            created.status,
            created.text()
        );
        let queue_url = emulator.create_queue(&queue).await;
        rule_on_detail_type(
            &emulator,
            &format!("retention-rule-{index}"),
            &bucket,
            RETENTION_UPDATED,
            &queue,
        )
        .await;
        enable_event_bridge(&emulator, &bucket).await;

        let written = emulator
            .put_object(&bucket, row.key, b"locked payload")
            .await;
        let version_id = written.header("x-amz-version-id");

        let retain_until = DateTime::from(SystemTime::now() + row.retain_for)
            .fmt(Format::DateTime)
            .expect("the test's own retention date must render as an ISO8601 date-time");
        let body = format!(
            "<Retention xmlns=\"{XMLNS}\"><Mode>{}</Mode>\
             <RetainUntilDate>{retain_until}</RetainUntilDate></Retention>",
            row.mode
        );
        let placed = emulator
            .s3_xml(
                "PUT",
                &format!("/{bucket}/{}?retention", request_key(row.key)),
                &body,
            )
            .await;
        assert_eq!(
            placed.status,
            200,
            "case {case:?}: placing the retention must succeed, got {} with {}",
            placed.status,
            placed.text()
        );
        let (request_id, _) = placed.correlation(case);

        let envelope = envelope_of(&emulator, &queue_url, case, RETENTION_UPDATED).await;
        let detail = &envelope["detail"];
        assert_eq!(
            detail["bucket"]["name"].as_str(),
            Some(bucket.as_str()),
            "case {case:?}: expected detail.bucket.name {bucket:?}, got {envelope}"
        );
        assert_eq!(
            detail["object"]["key"].as_str(),
            Some(row.key),
            "case {case:?}: expected detail.object.key {:?}, got {envelope}",
            row.key
        );
        assert_eq!(
            detail["object"]["version-id"].as_str().map(str::to_string),
            version_id,
            "case {case:?}: expected the event to name the version the retention was placed \
             on ({version_id:?}), got {envelope}"
        );
        assert_eq!(
            detail["reason"].as_str(),
            Some("PutObjectRetention"),
            "case {case:?}: expected the reason to name the call, got {envelope}"
        );
        // What the change was TO: the mode the version is now locked in and the date that
        // lock runs to, which is what a governance consumer reacts to.
        let retention_data = &detail["object-retention-event-data"];
        assert_eq!(
            retention_data["mode"].as_str(),
            Some(row.mode),
            "case {case:?}: expected the event to state the mode {:?}, got {envelope}",
            row.mode
        );
        let published = retention_data["retain-until-date"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the event must state the retain-until date: {envelope}")
            });
        assert_eq!(
            epoch_seconds(case, "the published retain-until date", published, Format::DateTime),
            epoch_seconds(case, "the requested retain-until date", &retain_until, Format::DateTime),
            "case {case:?}: expected the event's {published:?} to be the instant the call \
             asked for ({retain_until:?})"
        );
        assert_eq!(
            detail["request-id"].as_str(),
            Some(request_id.as_str()),
            "case {case:?}: expected detail.request-id {request_id:?}, got {envelope}"
        );

        // What the version now carries, read back through the operation that reports it: the
        // event is about a retention the store really holds.
        let read_back = emulator
            .s3_xml(
                "GET",
                &format!("/{bucket}/{}?retention", request_key(row.key)),
                "",
            )
            .await;
        assert_eq!(
            read_back.status,
            200,
            "case {case:?}: reading the retention back must succeed, got {} with {}",
            read_back.status,
            read_back.text()
        );
        let document = read_back.text();
        assert!(
            document.contains(&format!("<Mode>{}</Mode>", row.mode)),
            "case {case:?}: expected the read-back to report the mode {:?}, got {document}",
            row.mode
        );
    }
}
