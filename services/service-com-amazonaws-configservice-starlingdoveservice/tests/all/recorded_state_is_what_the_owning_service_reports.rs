// SPDX-License-Identifier: CC0-1.0

//! What a recording pass records of a resource's state: the state the OWNING SERVICE
//! reports, and nothing else.
//!
//! RULE under test: every member of a configuration item comes from a read of the owning
//! service, so a feature that service reports as NOT CONFIGURED is recorded as absent —
//! Amazon S3 states "this bucket carries no tag set" by a refusal of its own
//! (`GetBucketTagging`'s documented `NoSuchTagSet`), which is an answer about the bucket —
//! while a read the owning service could not answer says NOTHING about the resource: it is
//! left unobserved, and the pass records no item for it rather than one reporting the
//! unread feature as absent. Both halves together are what makes a configuration item's
//! state the state its resource was really in, so observing an unchanged resource — however
//! many passes observe it — records no further item, and only a state the resource actually
//! went into adds one.
//!
//! The rows vary what the rule generalises over: which feature of a resource is read (a
//! bucket's tag set, its versioning status, its default encryption, a queue's tags), which
//! way that feature is unset (never configured, and configured and then removed), and
//! whether the owning service ANSWERS the read or refuses it.
//!
//! Every resource below is created and changed through its OWN service's API and every
//! item asserted on is one the recorder observed, over the one engine the
//! `config_recorded_resource_compliance` harness mounts Config, Amazon S3 and Amazon SQS
//! on. What a recorded item's capture INSTANT does across those passes is
//! `recorded_configuration_item_capture_time`'s subject.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use aws_sdk_s3::error::ProvideErrorMetadata;
use serde_json::{json, Value};

use crate::config_recorded_resource_compliance::Emulator;
use crate::recorded_queue_across_every_read_surface::QUEUE_RESOURCE_TYPE;

/// The resource type Config records an Amazon S3 general purpose bucket under — an entry of
/// `com.amazonaws.configservice#ResourceType`, from
/// `smithy_query(query="shape", shape="ResourceType")`.
const BUCKET_RESOURCE_TYPE: &str = "AWS::S3::Bucket";

/// The `supplementaryConfiguration` blocks Config records a bucket's versioning status and
/// its default encryption in, as `state::recording` names them.
const VERSIONING_BLOCK: &str = "BucketVersioningConfiguration";
/// See [`VERSIONING_BLOCK`].
const ENCRYPTION_BLOCK: &str = "ServerSideEncryptionConfiguration";

/// The bucket versioning statuses `PutBucketVersioning` takes
/// (`com.amazonaws.s3#BucketVersioningStatus`, whose values are `Enabled` and `Suspended`).
const ENABLED: &str = "Enabled";

/// The error code Amazon S3 answers a read of the tag set of a bucket carrying none with:
/// "GetBucketTagging has the following special error: Error code: NoSuchTagSet" (that
/// operation's own documentation).
const NO_SUCH_TAG_SET: &str = "NoSuchTagSet";

/// The error code Amazon S3 refuses a read its bucket policy denies with.
const ACCESS_DENIED: &str = "AccessDenied";

/// The error a configuration-item read answers for a resource key the account has recorded
/// no configuration item for, which is how a history read reports "nothing recorded yet".
const NOT_DISCOVERED: &str = "ResourceNotDiscoveredException";

/// How long a poll waits for the recording pass the clock owes before giving up. A pass
/// falls due a fraction of a second after the call that made it due, and every history read
/// observes the resource it is about, so this is many observations' worth of slack and not a
/// span any assertion depends on.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(15);

/// How long a row watches a history it expects NOT to change: several passes' worth of
/// time, and — since each read below observes the resource itself — many observations'
/// worth, so a pass that was going to record an item would have recorded it.
const QUIET_BUDGET: Duration = Duration::from_millis(2_500);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// What a row changes about the bucket before the history is read again.
#[derive(Debug, Clone, Copy)]
enum Change {
    /// Nothing at all: the bucket as the row before it left it.
    Nothing,
    /// These tags put on the bucket, replacing the ones it carried.
    Tags(&'static [(&'static str, &'static str)]),
    /// The bucket's whole tag set removed, after which Amazon S3 reports the bucket as
    /// carrying none — by refusing a read of it ([`NO_SUCH_TAG_SET`]).
    TagSetRemoved,
    /// The bucket's versioning status set to this value.
    Versioning(&'static str),
}

/// Every configuration item Config holds for one resource, NEWEST first (the order
/// `GetResourceConfigHistory` reports by default), or none at all while the recorder has
/// captured none — which the read refuses with [`NOT_DISCOVERED`] rather than answering
/// with an empty history.
async fn recorded_items(emulator: &Emulator, resource_type: &str, resource_id: &str) -> Vec<Value> {
    let (status, body) = emulator
        .call(
            "config",
            "StarlingDoveService",
            "1.1",
            "GetResourceConfigHistory",
            &json!({ "resourceType": resource_type, "resourceId": resource_id }),
        )
        .await;
    let not_discovered = body["__type"]
        .as_str()
        .is_some_and(|wire| wire.ends_with(NOT_DISCOVERED));
    if status == 400 && not_discovered {
        return Vec::new();
    }
    assert_eq!(
        status, 200,
        "a history read of {resource_id} must answer HTTP 200, got {status} with {body}"
    );
    body["configurationItems"]
        .as_array()
        .unwrap_or_else(|| panic!("expected configurationItems for {resource_id}, got {body}"))
        .clone()
}

/// Read `resource_id`'s history until it holds `want` items, and answer them newest first.
///
/// What is waited for is the observation the recorder owes, never a value: the assertion
/// that fails at the deadline names how many items the read did report.
async fn await_items(
    case: &str,
    emulator: &Emulator,
    resource_type: &str,
    resource_id: &str,
    want: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let items = recorded_items(emulator, resource_type, resource_id).await;
        if items.len() == want {
            return items;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {want} configuration item(s) for {resource_id}, got \
             {} ({items:?})",
            items.len()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Watch `resource_id`'s history for [`QUIET_BUDGET`], requiring every read to report
/// exactly `want` items, and answer the last read.
async fn stays_at(
    case: &str,
    emulator: &Emulator,
    resource_type: &str,
    resource_id: &str,
    want: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + QUIET_BUDGET;
    loop {
        let items = recorded_items(emulator, resource_type, resource_id).await;
        assert_eq!(
            items.len(),
            want,
            "case {case:?}: the recorder observed no further state of {resource_id}, so its \
             history must stand at {want} item(s), got {} ({items:?})",
            items.len()
        );
        if Instant::now() >= deadline {
            return items;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The tags Amazon S3 reports for `bucket`: the tag set it answers with, or none at all for
/// a bucket it reports as carrying no tag set ([`NO_SUCH_TAG_SET`]).
async fn tags_s3_reports(case: &str, emulator: &Emulator, bucket: &str) -> BTreeMap<String, String> {
    match emulator
        .s3()
        .get_bucket_tagging()
        .bucket(bucket)
        .send()
        .await
    {
        Ok(answer) => answer
            .tag_set
            .into_iter()
            .map(|tag| (tag.key, tag.value))
            .collect(),
        Err(error) => {
            assert_eq!(
                error.code(),
                Some(NO_SUCH_TAG_SET),
                "case {case:?}: the only refusal of a tag read this suite expects is \
                 {NO_SUCH_TAG_SET}, got {error:?}"
            );
            BTreeMap::new()
        }
    }
}

/// The versioning status Amazon S3 reports for `bucket`, absent for a bucket whose
/// versioning has never been set.
async fn versioning_s3_reports(case: &str, emulator: &Emulator, bucket: &str) -> Option<String> {
    let answer = emulator
        .s3()
        .get_bucket_versioning()
        .bucket(bucket)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: reading {bucket}'s versioning must answer, got {error:?}")
        });
    answer.status().map(|status| status.as_str().to_string())
}

/// The default encryption algorithms Amazon S3 reports in force on `bucket`, one per rule
/// its configuration carries.
async fn encryption_s3_reports(case: &str, emulator: &Emulator, bucket: &str) -> Vec<String> {
    let answer = emulator
        .s3()
        .get_bucket_encryption()
        .bucket(bucket)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: reading {bucket}'s encryption must answer, got {error:?}")
        });
    answer
        .server_side_encryption_configuration
        .map(|configuration| {
            configuration
                .rules
                .iter()
                .filter_map(|rule| {
                    rule.apply_server_side_encryption_by_default
                        .as_ref()
                        .map(|default| default.sse_algorithm.as_str().to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The tags a configuration item records.
fn recorded_tags(item: &Value) -> BTreeMap<String, String> {
    item["tags"]
        .as_object()
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One `supplementaryConfiguration` block of a configuration item, parsed: Config carries
/// each block as a JSON document in a string-to-string map.
fn supplementary_block(item: &Value, block: &str) -> Value {
    item["supplementaryConfiguration"][block]
        .as_str()
        .map(|document| serde_json::from_str(document).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

/// The versioning status a configuration item records for a bucket.
fn recorded_versioning(item: &Value) -> Option<String> {
    supplementary_block(item, VERSIONING_BLOCK)["status"]
        .as_str()
        .map(str::to_string)
}

/// The default encryption algorithms a configuration item records for a bucket.
fn recorded_encryption(item: &Value) -> Vec<String> {
    supplementary_block(item, ENCRYPTION_BLOCK)["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|rule| {
            rule["applyServerSideEncryptionByDefault"]["sseAlgorithm"]
                .as_str()
                .map(str::to_string)
        })
        .collect()
}

/// Put `tags` on `bucket` through Amazon S3's own API, replacing the tags it carried.
async fn tag_bucket(case: &str, emulator: &Emulator, bucket: &str, tags: &[(&str, &str)]) {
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
        .unwrap_or_else(|error| panic!("case {case:?}: tagging {bucket} must succeed, got {error:?}"));
}

/// Assert that the newest configuration item records exactly the state Amazon S3 reports
/// for `bucket` now — each feature read from the service that owns it, so nothing here is
/// a literal the recorder could also be carrying.
async fn item_matches_s3(case: &str, emulator: &Emulator, bucket: &str, item: &Value) {
    let reported_tags = tags_s3_reports(case, emulator, bucket).await;
    assert_eq!(
        recorded_tags(item),
        reported_tags,
        "case {case:?}: the item must record the tags Amazon S3 reports ({reported_tags:?}), \
         got {item}"
    );
    let reported_versioning = versioning_s3_reports(case, emulator, bucket).await;
    assert_eq!(
        recorded_versioning(item),
        reported_versioning,
        "case {case:?}: the item must record the versioning status Amazon S3 reports \
         ({reported_versioning:?}), got {item}"
    );
    let reported_encryption = encryption_s3_reports(case, emulator, bucket).await;
    assert_eq!(
        recorded_encryption(item),
        reported_encryption,
        "case {case:?}: the item must record the default encryption Amazon S3 reports \
         ({reported_encryption:?}), got {item}"
    );
}

/// RULE, the half the owning service ANSWERS: each feature of a recorded resource is
/// recorded as that service reports it — including a feature it reports as not configured,
/// whether it says so in its answer (a versioning status it leaves out) or by its own
/// documented refusal (`NoSuchTagSet` for a bucket carrying no tag set) — and a state the
/// resource is already in records no further item however many passes observe it.
#[tokio::test]
async fn each_recorded_feature_is_the_one_the_owning_service_reports() {
    let bucket = "reported-state-bucket";
    let emulator = Emulator::new();
    emulator.recording().await;
    emulator.create_bucket(bucket, &[]).await;

    // Rows differ along which feature changes and how it is left unset: the bucket as
    // created (no tag set, versioning never set, S3's own default encryption), a tag set
    // put on it, that tag set removed again, and its versioning switched on.
    let rows: [(&str, Change, usize); 4] = [
        (
            "as created: no tag set, versioning never set",
            Change::Nothing,
            0,
        ),
        (
            "a tag set put on the bucket",
            Change::Tags(&[("stage", "prod")]),
            1,
        ),
        ("the tag set removed again", Change::TagSetRemoved, 1),
        ("versioning enabled", Change::Versioning(ENABLED), 1),
    ];

    // The first item, which the recorder captures as soon as it observes the new bucket.
    let mut held = await_items("the bucket's discovery", &emulator, BUCKET_RESOURCE_TYPE, bucket, 1)
        .await
        .len();

    for (case, change, added) in rows {
        match change {
            Change::Nothing => {}
            Change::Tags(tags) => tag_bucket(case, &emulator, bucket, tags).await,
            Change::TagSetRemoved => {
                emulator
                    .s3()
                    .delete_bucket_tagging()
                    .bucket(bucket)
                    .send()
                    .await
                    .unwrap_or_else(|error| {
                        panic!("case {case:?}: removing {bucket}'s tag set must succeed, got {error:?}")
                    });
            }
            Change::Versioning(status) => emulator.set_versioning(bucket, status).await,
        }
        held += added;
        let items = await_items(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, held).await;
        let newest = items
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: a history of {held} items has a newest"));
        item_matches_s3(case, &emulator, bucket, newest).await;
        // And the state the bucket is in now is recorded once: further observations of it
        // record nothing, so what the next row changes is the only thing that adds an item.
        let items = stays_at(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, held).await;
        let newest = items
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: a history of {held} items has a newest"));
        item_matches_s3(case, &emulator, bucket, newest).await;
    }
}

/// RULE, the half the owning service REFUSES: a read the owning service could not answer
/// says nothing about the resource, so the recorder records NO item for it — never one
/// reporting the unread feature as absent, which would be a state the resource was never in
/// — and once the read answers again the state the resource is in is recorded, so nothing
/// an unread pass owed is lost.
///
/// The read is made unanswerable the way a client can make it so: the bucket's own policy
/// denies the tag read, which Amazon S3 then refuses for every principal, the account's own
/// credential included.
#[tokio::test]
async fn a_read_the_owning_service_refuses_records_no_item_at_all() {
    let bucket = "unreadable-feature-bucket";
    let tagged = [("stage", "prod")];
    let retagged = [("stage", "staging")];
    let emulator = Emulator::new();
    emulator.recording().await;
    emulator.create_bucket(bucket, &tagged).await;

    let case = "the tagged bucket, read freely";
    let items = await_items(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, 1).await;
    item_matches_s3(case, &emulator, bucket, &items[0]).await;
    assert_eq!(
        recorded_tags(&items[0]),
        tagged
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        "case {case:?}: the bucket's own tags must be recorded, got {}",
        items[0]
    );

    // The bucket's policy now denies a read of its tag set to every principal: "an explicit
    // deny wins over every grant", so Amazon S3 refuses that read — and a refusal is not an
    // answer about the bucket's tags.
    let case = "the tag read denied by the bucket's policy";
    emulator
        .s3()
        .put_bucket_policy()
        .bucket(bucket)
        .policy(
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "DenyEveryTagRead",
                    "Effect": "Deny",
                    "Principal": "*",
                    "Action": "s3:GetBucketTagging",
                    "Resource": format!("arn:aws:s3:::{bucket}"),
                }],
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: policying {bucket} must succeed, got {error:?}")
        });
    let refused = emulator
        .s3()
        .get_bucket_tagging()
        .bucket(bucket)
        .send()
        .await
        .err()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a denied tag read must be refused, and it answered")
        });
    assert_eq!(
        refused.code(),
        Some(ACCESS_DENIED),
        "case {case:?}: the denied read must be refused {ACCESS_DENIED}, got {refused:?}"
    );

    // So every observation of the bucket from here on is an unread one, and the history
    // STANDS at the item that recorded the state the bucket really is in: an item reporting
    // the bucket as carrying no tag would be a state it was never in.
    let items = stays_at(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, 1).await;
    assert_eq!(
        recorded_tags(&items[0]),
        tagged
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        "case {case:?}: the item recorded before the read was denied must stand unchanged, \
         got {}",
        items[0]
    );

    // And nothing the unread passes owed is lost: with the policy gone the read answers
    // again, and the state the bucket is in — the tags it carries now — is recorded, as one
    // item for the one state it changed into.
    let case = "the deny lifted and the bucket retagged";
    emulator
        .s3()
        .delete_bucket_policy()
        .bucket(bucket)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: removing {bucket}'s policy must succeed, got {error:?}")
        });
    tag_bucket(case, &emulator, bucket, &retagged).await;
    let items = await_items(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, 2).await;
    item_matches_s3(case, &emulator, bucket, &items[0]).await;
    stays_at(case, &emulator, BUCKET_RESOURCE_TYPE, bucket, 2).await;
}

/// The same rule over a resource of ANOTHER service, whose features another API reports:
/// an Amazon SQS queue's tags, which that service reports in an answer holding none for a
/// queue carrying none — so the queue is recorded with no tag, and a tag put on it adds one
/// item.
#[tokio::test]
async fn a_queues_recorded_tags_are_the_tags_amazon_sqs_reports() {
    let emulator = Emulator::new();
    emulator.recording().await;
    let created = emulator
        .sqs("CreateQueue", &json!({ "QueueName": "reported-state-queue" }))
        .await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a QueueUrl, got {created}"))
        .to_string();

    let case = "a queue carrying no tag";
    let items = await_items(case, &emulator, QUEUE_RESOURCE_TYPE, &queue_url, 1).await;
    assert_eq!(
        recorded_tags(&items[0]),
        BTreeMap::new(),
        "case {case:?}: Amazon SQS reports no tag for this queue, so the item records none, \
         got {}",
        items[0]
    );
    stays_at(case, &emulator, QUEUE_RESOURCE_TYPE, &queue_url, 1).await;

    let case = "a tag put on the queue";
    emulator
        .sqs(
            "TagQueue",
            &json!({ "QueueUrl": queue_url, "Tags": { "stage": "prod" } }),
        )
        .await;
    let items = await_items(case, &emulator, QUEUE_RESOURCE_TYPE, &queue_url, 2).await;
    let reported = emulator
        .sqs("ListQueueTags", &json!({ "QueueUrl": queue_url }))
        .await;
    let reported_tags: BTreeMap<String, String> = reported["Tags"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected the queue's tags, got {reported}"))
        .iter()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
        .collect();
    assert_eq!(
        recorded_tags(&items[0]),
        reported_tags,
        "case {case:?}: the item must record the tags Amazon SQS reports ({reported_tags:?}), \
         got {}",
        items[0]
    );
    stays_at(case, &emulator, QUEUE_RESOURCE_TYPE, &queue_url, 2).await;
}
