// SPDX-License-Identifier: CC0-1.0

//! Copying one object into MANY keys of the same bucket: how much a bucket may come to hold,
//! and the only failure a copy of a source that is not there has.
//!
//! RULE: S3 bounds neither how many objects a bucket holds nor how many bytes they carry
//! (the published object limits bound ONE payload — up to 5 GiB in a single
//! `CopyObject`/`PutObject` — and `CopyObject` models a single error,
//! `ObjectNotInActiveTierError`, for an archived source:
//! `smithy_query(query="operation",operation="CopyObject")`), so a `CopyObject` of a stored
//! object into a key of a bucket is SERVED — HTTP 200 with a `CopyObjectResult` carrying the
//! copy's `ETag` and `LastModified` — however many objects and bytes that bucket already
//! holds, and the only failure of a copy whose source key is no longer there is HTTP 404
//! with `<Code>NoSuchKey</Code>` and that code's own fixed sentence
//! ([`NO_SUCH_KEY_MESSAGE`]), leaving nothing at the destination.
//!
//! The rows differ along what the rule generalises over: the size of the object being
//! copied, how many copies of it the bucket ends up holding, and the form of the destination
//! key (flat, and under a prefix). Each row drives the bucket's total — read off the bucket
//! itself — past [`PAST_THE_WITHDRAWN_CEILING_BYTES`], one row with few large objects and the
//! other with many small ones.
//!
//! The copy-racing-a-delete half is driven BOTH deterministically (the delete lands first,
//! so every later copy must answer `NoSuchKey`) and with the copies and the delete in
//! flight together, where each copy must end either whole — the source's bytes and entity
//! tag at the destination — or as that one refusal, and never as any other code.
//!
//! Every assertion drives a real HTTP request through the router (the harness and the
//! object helpers are the ones the suites beside this one own), so what is pinned is the
//! wire behaviour a client doing a fan-out copy sees. The WRITE half of the same rule — what
//! the object store admits through `PutObject` and `UploadPart`, however much is already
//! stored — is pinned by [`super::object_store_capacity_is_not_a_quota`] and
//! [`super::object_plane_byte_budget`]; this suite is the COPY half, which reads one stored
//! object and writes another beside it. That a copy naming a source key the source bucket
//! never held is `NoSuchKey` is one row of [`super::object_copy`]'s own table; what this
//! suite adds is the key that WAS there and has been deleted, at either destination key
//! form, and the destination left holding nothing.

use std::sync::Arc;

use service_com_amazonaws_s3_amazons3::state::{
    NO_SUCH_KEY_CODE, NO_SUCH_KEY_MESSAGE, NO_SUCH_KEY_STATUS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, Answer};
use super::object_and_tagging_roundtrip::{bucket, expected_etag, get_object, put_object, text};
use super::object_copy::copy_object;
use super::object_partial_reads::seeded_payload;
use super::object_storage::{delete_object, list_objects_v2, listing_of, Listing};

/// One row of the fan-out table: the case name, the bytes of the one source object, and the
/// destination keys it is copied to — enough of them that the bucket ends up holding many
/// times the bytes of any one payload.
struct Row {
    case: &'static str,
    source_bytes: usize,
    copies: usize,
    /// `true` when the destination keys live under a prefix rather than at the root, which
    /// is the other shape a fan-out's keys take.
    prefixed: bool,
}

/// The byte figure the rows drive one bucket PAST: 64 MiB, the per-bucket ceiling this
/// emulator once enforced and S3 publishes nothing like. Nothing about the rule depends on
/// this number — it is the figure a row has to pass for the row to be evidence that no such
/// ceiling is left.
const PAST_THE_WITHDRAWN_CEILING_BYTES: usize = 64 * 1024 * 1024;

fn rows() -> Vec<Row> {
    vec![
        // A few large copies: 9 MiB each, so the bucket holds 72 MiB once the last one is
        // served.
        Row {
            case: "a 9 MiB object copied to 7 fresh keys of its own bucket",
            source_bytes: 9 * 1024 * 1024,
            copies: 7,
            prefixed: false,
        },
        // Many smaller ones, under a prefix: the same total reached as object COUNT rather
        // than as payload size.
        Row {
            case: "a 1 MiB object copied to 70 keys under one prefix",
            source_bytes: 1024 * 1024,
            copies: 70,
            prefixed: true,
        },
    ]
}

/// The destination key of copy `index` at either key form: under a prefix, or at the root.
/// The ONE place this suite spells a destination key, so the two tests that drive both forms
/// cannot drift apart.
fn destination_key_at(prefixed: bool, index: usize) -> String {
    if prefixed {
        format!("fan-out/copies/dest-{index}.bin")
    } else {
        format!("dest-{index}.bin")
    }
}

/// The destination key of copy `index` in `row`.
fn destination_key(row: &Row, index: usize) -> String {
    destination_key_at(row.prefixed, index)
}

/// What a bucket holds, as a CLIENT sees it.
struct Held {
    /// The `Size` of every object `ListObjectsV2` reports, summed.
    bytes: usize,
    /// How many objects it reported.
    objects: usize,
}

/// Read [`Held`] off the bucket — an accounting read of the store rather than a figure
/// recomputed from what the test wrote.
async fn held(router: &MultiServiceRouter, name: &str) -> Held {
    let listed = list_objects_v2(router, name, "&max-keys=1000").await;
    assert_eq!(
        listed.status,
        200,
        "the bucket {name:?} must list, got {} with body {:?}",
        listed.status,
        text(&listed)
    );
    let listing = listing_of(&listed);
    // One page is read, so a sum off a TRUNCATED listing would silently be a partial one.
    assert_eq!(
        listing.field("IsTruncated"),
        "false",
        "the bucket {name:?} must list in one page for its total to be read off it, got \
         IsTruncated {:?} over {} entries",
        listing.field("IsTruncated"),
        listing.contents.len()
    );
    Held {
        bytes: listing
            .contents
            .iter()
            .map(|entry| {
                let size = Listing::entry_field(entry, "Size");
                size.parse::<usize>().unwrap_or_else(|error| {
                    panic!("a listed object's Size must be an integer, got {size:?}: {error}")
                })
            })
            .sum(),
        objects: listing.contents.len(),
    }
}

/// Store `bytes` at `<name>/<key>` and assert the write was taken, so a later copy's answer
/// is about the COPY rather than about a source that was never recorded.
async fn stored_source(router: &MultiServiceRouter, name: &str, key: &str, bytes: &[u8]) {
    let stored = put_object(router, name, key, bytes, &[]).await;
    assert_eq!(
        stored.status,
        200,
        "the source {key:?} ({} bytes) must be stored first, got {} with body {:?}",
        bytes.len(),
        stored.status,
        text(&stored)
    );
}

/// What a SERVED copy must report and hold: the `CopyObjectResult` members, and the
/// source's bytes and entity tag at the destination.
async fn assert_copy_served(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    key: &str,
    answer: &Answer,
    bytes: &[u8],
) {
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: copying to {key:?} must be served, got {} with code {:?} and body \
         {:?}",
        answer.status,
        answer.error_code(),
        text(answer)
    );
    assert_eq!(
        answer.element("ETag"),
        Some(expected_etag(bytes)),
        "case {case:?}: CopyObjectResult for {key:?} must report the copy's entity tag, got \
         {:?}",
        answer.element("ETag")
    );
    assert!(
        answer
            .element("LastModified")
            .is_some_and(|at| !at.is_empty()),
        "case {case:?}: CopyObjectResult for {key:?} must report when the copy was written, \
         got {:?}",
        answer.element("LastModified")
    );

    let read = get_object(router, name, key, "", &[]).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: the copy at {key:?} must read back, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.header("content-length"),
        Some(bytes.len().to_string()),
        "case {case:?}: the copy at {key:?} must hold {} bytes, got {:?}",
        bytes.len(),
        read.header("content-length")
    );
    assert!(
        read.body.as_ref() == bytes,
        "case {case:?}: the copy at {key:?} must hold the source's bytes, got {} of them",
        read.body.len()
    );
}

/// What a copy REFUSED because its source key is gone must answer, and that it left nothing
/// at the destination.
async fn assert_copy_refused_as_no_such_key(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    key: &str,
    answer: &Answer,
) {
    assert_eq!(
        answer.status,
        NO_SUCH_KEY_STATUS,
        "case {case:?}: copying to {key:?} from a deleted source must answer HTTP \
         {NO_SUCH_KEY_STATUS}, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        NO_SUCH_KEY_CODE,
        "case {case:?}: copying to {key:?} from a deleted source must answer \
         {NO_SUCH_KEY_CODE:?}, got {:?} with body {:?}",
        answer.error_code(),
        text(answer)
    );
    assert_eq!(
        answer.error_message(),
        NO_SUCH_KEY_MESSAGE,
        "case {case:?}: copying to {key:?} must carry {NO_SUCH_KEY_MESSAGE:?}, got {:?}",
        answer.error_message()
    );

    let read = get_object(router, name, key, "", &[]).await;
    assert_eq!(
        read.status,
        NO_SUCH_KEY_STATUS,
        "case {case:?}: a refused copy must leave {key:?} holding nothing, got {} with body \
         {:?}",
        read.status,
        text(&read)
    );
}

#[tokio::test]
async fn a_copy_is_served_however_many_bytes_the_destination_bucket_already_holds() {
    for row in rows() {
        // One router (and so one store) per row, so what a row's copies are judged against
        // is the bucket THIS row filled.
        let router = router();
        let name = "copy-fan-out";
        bucket(&router, name).await;

        let bytes = seeded_payload(0x2200_0000 ^ row.source_bytes as u32, row.source_bytes);
        stored_source(&router, name, "fan-out-source.bin", &bytes).await;

        for index in 0..row.copies {
            let key = destination_key(&row, index);
            let copied = copy_object(
                &router,
                name,
                &key,
                &format!("{name}/fan-out-source.bin"),
                &[],
            )
            .await;
            assert_copy_served(&router, row.case, name, &key, &copied, &bytes).await;
        }

        // The whole point of the table, read off the bucket itself rather than recomputed
        // from the row: the `Size` every object the listing reports carries, summed, is what
        // the bucket came to hold while every copy above was being served.
        let holding = held(&router, name).await;
        assert!(
            holding.bytes > PAST_THE_WITHDRAWN_CEILING_BYTES,
            "case {:?}: the copies must leave the bucket holding more than \
             {PAST_THE_WITHDRAWN_CEILING_BYTES} bytes, got {} over {} listed objects",
            row.case,
            holding.bytes,
            holding.objects
        );
    }
}

#[tokio::test]
async fn a_copy_of_a_deleted_source_fails_only_as_no_such_key() {
    let router = router();
    let name = "copy-after-delete";
    bucket(&router, name).await;

    // One copy taken while the source is there, so what changes below is the SOURCE KEY and
    // nothing else; the capacity dimension is the table above's, so this bucket stays small.
    let bytes = seeded_payload(0x3300_0000, 1024 * 1024);
    stored_source(&router, name, "deleted-source.bin", &bytes).await;
    for index in 0..2 {
        let key = format!("dest-{index}.bin");
        let copied = copy_object(
            &router,
            name,
            &key,
            &format!("{name}/deleted-source.bin"),
            &[],
        )
        .await;
        assert_copy_served(
            &router,
            "the copies taken before the delete",
            name,
            &key,
            &copied,
            &bytes,
        )
        .await;
    }

    let deleted = delete_object(&router, name, "deleted-source.bin").await;
    assert_eq!(
        deleted.status,
        204,
        "the source must be deleted, got {} with body {:?}",
        deleted.status,
        text(&deleted)
    );

    // Every copy taken after the delete, at both destination key forms.
    for key in [
        destination_key_at(false, 2),
        destination_key_at(true, 3),
    ] {
        let copied = copy_object(
            &router,
            name,
            &key,
            &format!("{name}/deleted-source.bin"),
            &[],
        )
        .await;
        assert_copy_refused_as_no_such_key(
            &router,
            "a copy taken after the source was deleted",
            name,
            &key,
            &copied,
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_in_flight_with_a_delete_of_the_source_end_whole_or_as_no_such_key() {
    let router = Arc::new(router());
    let name = "copy-races-delete";
    bucket(&router, name).await;

    let bytes = seeded_payload(0x4400_0000, 1024 * 1024);
    stored_source(&router, name, "race-source.bin", &bytes).await;

    // Eight copies of the one source into fresh keys of the same bucket, each on its own
    // task, with a delete of that source running beside them: what each copy may end as is
    // the question here, so the payload is small and the capacity dimension is the table's.
    // The DELETE is started first, so the copies fall on both sides of it rather than every
    // one of them being served before it is ever scheduled.
    let source = format!("{name}/race-source.bin");
    let keys: Vec<String> = (1..=8)
        .map(|index| format!("race-dest-{index}.bin"))
        .collect();
    let deleting = {
        let router = Arc::clone(&router);
        tokio::spawn(async move { delete_object(&router, name, "race-source.bin").await })
    };
    let mut copying = Vec::new();
    for key in &keys {
        let (router, key, source) = (Arc::clone(&router), key.clone(), source.clone());
        copying.push(tokio::spawn(async move {
            copy_object(&router, name, &key, &source, &[]).await
        }));
    }

    let mut answers = Vec::new();
    for (key, task) in keys.iter().zip(copying) {
        answers.push(
            task.await
                .unwrap_or_else(|error| panic!("the copy of {key:?} must not panic: {error}")),
        );
    }
    let deleted = deleting
        .await
        .unwrap_or_else(|error| panic!("the delete must not panic: {error}"));
    assert_eq!(
        deleted.status,
        204,
        "the delete racing the copies must be served, got {} with body {:?}",
        deleted.status,
        text(&deleted)
    );

    // Whichever way the race fell for a given key, there are only two legal ends — and the
    // refusal, when one happened, is the source-key one and nothing else.
    let case = "a copy in flight with the delete of its source";
    for (key, answer) in keys.iter().zip(answers.iter()) {
        if answer.status == 200 {
            assert_copy_served(&router, case, name, key, answer, &bytes).await;
        } else {
            assert_copy_refused_as_no_such_key(&router, case, name, key, answer).await;
        }
    }
}
