// SPDX-License-Identifier: CC0-1.0

//! What one SERVER-SIDE COPY costs: the bytes it copies are SHARED, not duplicated, so the
//! copy's cost does not grow with the size of what it names.
//!
//! "Uploads a part by copying data from an existing object as data source" (`UploadPartCopy`)
//! and "creates a copy of an object that is already stored in Amazon S3" (`CopyObject`): both
//! move no bytes through the client, which is what makes assembling a large object out of
//! repeated server-side copies — the documented way to grow, move or re-key one without
//! downloading it — complete in server time. A copy of bytes this emulator already holds
//! therefore holds no bytes of its own, and what the store's own byte budget counts for a
//! stored object is the memory it keeps alive rather than the size it reports
//! ([`MAX_RETAINED_BYTES_TOTAL`] bounds this process's memory and nothing else: S3 bounds
//! neither the objects a bucket holds nor what they come to).
//!
//! What this pins, over copies that differ in how the bytes are named and in how large the
//! object they name is:
//!
//! 1. a CHAIN of whole-object copies, each naming the copy before it, is served end to end,
//!    and every copy reads back at the size it took;
//! 2. an object MANY TIMES that whole-store ceiling in size is held, and byte ranges of it are
//!    copied into the parts of an upload, which `ListParts` then reports at the sizes they
//!    took — all of it inside a budget that admits a fraction of what those objects report;
//! 3. a write of FRESH bytes after all of them is still served;
//! 4. and the two ceilings that bound it all the same: a body larger than one object may BE
//!    ([`MAX_STORED_BODY_BYTES`]) is not stored, and a READ of more bytes than this process
//!    holds as one buffer is refused rather than attempted, while a range of the same object
//!    is served.

use service_com_amazonaws_s3_amazons3::state::{
    ComAmazonawsS3Amazons3State, ObjectWrite, MAX_RETAINED_BYTES_TOTAL, MAX_STORED_BODY_BYTES,
    MIN_MULTIPART_PART_BYTES,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router_with_engine, send, send_bytes, Answer};
use super::copy_source_size_limit::assembled_source;
use super::object_and_tagging_roundtrip::{bucket, put_object, text};

/// How many whole-object copies the chain is: enough that the copies report several times the
/// bytes that ever arrived, and few enough that nothing here turns on how fast the host runs.
const CHAIN: usize = 32;

/// How large the oversized source is: five times the whole-store byte ceiling, so a budget
/// counting what an object REPORTS could not hold it at all.
const OVERSIZED_BYTES: usize = 5 * MAX_RETAINED_BYTES_TOTAL;

/// `PUT /<bucket>/<key>?x-id=CopyObject` carrying `x-amz-copy-source` — `CopyObject`.
async fn copy_object(router: &MultiServiceRouter, name: &str, key: &str, source: &str) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!("/{name}/{key}?x-id=CopyObject"),
        &[("x-amz-copy-source", source)],
        b"",
    )
    .await
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, answering the upload id.
async fn initiate(router: &MultiServiceRouter, name: &str, key: &str) -> String {
    let initiated = send(router, "POST", &format!("/{name}/{key}?uploads"), &[], "").await;
    assert_eq!(
        initiated.status,
        200,
        "an initiation must answer HTTP 200, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    initiated
        .element("UploadId")
        .expect("an initiation must report an UploadId")
}

/// `PUT /<bucket>/<key>?partNumber=<n>&uploadId=<id>&x-id=UploadPartCopy` carrying
/// `x-amz-copy-source` and `x-amz-copy-source-range` — `UploadPartCopy`, the other operation
/// that copies on the server.
async fn part_copy(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    source: &str,
    range: &str,
) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!(
            "/{name}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPartCopy"
        ),
        &[
            ("x-amz-copy-source", source),
            ("x-amz-copy-source-range", range),
        ],
        b"",
    )
    .await
}

/// `HEAD /<bucket>/<key>` — `HeadObject`.
async fn head_object(router: &MultiServiceRouter, name: &str, key: &str) -> Answer {
    send(router, "HEAD", &format!("/{name}/{key}"), &[], "").await
}

/// The `<Size>` of every `<Part>` a `ListParts` reports, in the order the response carries
/// them.
fn reported_sizes(answer: &Answer) -> Vec<i64> {
    let body = text(answer);
    body.split("<Size>")
        .skip(1)
        .filter_map(|chunk| chunk.split("</Size>").next())
        .filter_map(|value| value.parse().ok())
        .collect()
}

#[tokio::test]
async fn a_server_side_copy_holds_no_bytes_of_its_own() {
    let (router, engine) = router_with_engine();
    let name = "copy-cost";
    bucket(&router, name).await;

    // The only bytes that ever arrive over the wire: one object, the fewest a part of a
    // completed upload may carry.
    let arrived = vec![b'a'; MIN_MULTIPART_PART_BYTES];
    let source_key = "sources/arrived.bin";
    let written = put_object(&router, name, source_key, &arrived, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the one object that really arrives must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // Copied over and over, each copy naming the copy before it.
    let mut source = source_key.to_string();
    for index in 0..CHAIN {
        let key = format!("copies/copy-{index}.bin");
        let copied = copy_object(&router, name, &key, &format!("/{name}/{source}")).await;
        assert_eq!(
            copied.status,
            200,
            "case {index}: a copy of bytes this emulator already holds must be served, got {} \
             with body {:?}",
            copied.status,
            text(&copied)
        );
        source = key;
    }
    for index in [0, CHAIN / 2, CHAIN - 1] {
        let head = head_object(&router, name, &format!("copies/copy-{index}.bin")).await;
        assert_eq!(
            (head.status, head.header("content-length")),
            (200, Some(MIN_MULTIPART_PART_BYTES.to_string())),
            "case {index}: the copy must read back at the size it took, got {} / {:?}",
            head.status,
            head.header("content-length")
        );
    }

    // An object whose SIZE is five times everything this store may hold is held like any
    // other: what the budget counts is the memory the object keeps alive, and this one's bytes
    // are the 5 MiB its parts share. Seeded through the store, because what the rows below
    // exercise is the copying rather than the dispatch that stored it.
    let oversized_key = "sources/oversized.bin";
    {
        let state = engine.state::<ComAmazonawsS3Amazons3State>();
        let mut store = state.lock();
        let outcome = store.put_object(name, oversized_key, assembled_source(OVERSIZED_BYTES));
        assert_eq!(
            outcome,
            Some(ObjectWrite::Created),
            "an object of {OVERSIZED_BYTES} bytes whose parts share their arrival must be \
             recorded, got {outcome:?}"
        );
    }
    let head = head_object(&router, name, oversized_key).await;
    assert_eq!(
        (head.status, head.header("content-length")),
        (200, Some(OVERSIZED_BYTES.to_string())),
        "the oversized object must read back at its own size, got {} / {:?}",
        head.status,
        head.header("content-length")
    );

    // What one object may BE is bounded all the same: a body past that ceiling is not stored,
    // because every write digests all of its bytes.
    {
        let state = engine.state::<ComAmazonawsS3Amazons3State>();
        let mut store = state.lock();
        let past = assembled_source(MAX_STORED_BODY_BYTES + MIN_MULTIPART_PART_BYTES);
        let outcome = store.put_object(name, "sources/past-the-ceiling.bin", past);
        assert!(
            matches!(
                outcome,
                Some(ObjectWrite::TotalByteBudgetReached { .. })
            ),
            "a body larger than the {MAX_STORED_BODY_BYTES} bytes one object may be must not be \
             stored, got {outcome:?}"
        );
    }

    // And byte ranges of it are copied into the parts of an upload, each range a 5 MiB stretch
    // taken from a different place in those 5 GiB.
    let target = "targets/assembled.bin";
    let upload = initiate(&router, name, target).await;
    let parts = 8;
    for part_number in 1..=parts {
        let first = (part_number as usize - 1) * (OVERSIZED_BYTES / parts as usize);
        let copied = part_copy(
            &router,
            name,
            target,
            &upload,
            part_number,
            &format!("/{name}/{oversized_key}"),
            &format!("bytes={first}-{}", first + MIN_MULTIPART_PART_BYTES - 1),
        )
        .await;
        assert_eq!(
            copied.status,
            200,
            "case part {part_number}: a part copied out of an oversized object must be served, \
             got {} with body {:?}",
            copied.status,
            text(&copied)
        );
    }
    let listed = send(
        &router,
        "GET",
        &format!("/{name}/{target}?uploadId={upload}&x-id=ListParts"),
        &[],
        "",
    )
    .await;
    assert_eq!(
        reported_sizes(&listed),
        vec![MIN_MULTIPART_PART_BYTES as i64; parts as usize],
        "the upload must hold the {parts} parts those copies recorded, each the size it took, \
         got {:?}",
        reported_sizes(&listed)
    );

    // And what a READ of such an object may carry is bounded by the same ceiling, because a
    // response carries its bytes in this process's memory: a range inside it is served, and a
    // read of the whole object is answered with the condition this emulator states for a
    // request it cannot handle rather than attempted.
    let ranged = send_bytes(
        &router,
        "GET",
        &format!("/{name}/{oversized_key}"),
        &[("range", "bytes=0-1023")],
        b"",
    )
    .await;
    assert_eq!(
        (ranged.status, ranged.body.len()),
        (206, 1024),
        "a range of the oversized object must be served, got {} with {} bytes",
        ranged.status,
        ranged.body.len()
    );
    let whole = send_bytes(&router, "GET", &format!("/{name}/{oversized_key}"), &[], b"").await;
    assert_eq!(
        (whole.status, whole.error_code()),
        (503, "ServiceUnavailable".to_string()),
        "a read of the whole oversized object must be refused with that condition, got {} / \
         {:?}",
        whole.status,
        whole.error_code()
    );

    // So a write of FRESH bytes after all of them is still served: what the budget bounds is
    // the memory this process holds, and the copies hold none of their own.
    let after = put_object(&router, name, "sources/after.bin", b"after", &[]).await;
    assert_eq!(
        after.status,
        200,
        "a write after copies reporting many times the byte budget's ceiling must still be \
         served, got {} with body {:?}",
        after.status,
        text(&after)
    );
}
