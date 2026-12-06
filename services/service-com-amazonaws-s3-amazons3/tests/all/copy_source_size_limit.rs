// SPDX-License-Identifier: CC0-1.0

//! The CEILING one server-side copy reads of its source: `UploadPartCopy` and `CopyObject`
//! copy at most 5 GiB in one request.
//!
//! The rule: "you can copy objects less than 5 GB in size in a single atomic action … to copy
//! an object greater than 5 GB, you must use the multipart upload Upload Part - Copy
//! (UploadPartCopy) API" (`CopyObject`'s own documentation), so one copy reads at most
//! [`MAX_COPY_SOURCE_BYTES`] bytes — the published 5 GiB, held as one constant for both
//! operations that copy on the server
//! (`smithy_query(query="operation",operation="CopyObject,UploadPartCopy")`). What is measured
//! against it is the bytes the copy READS: the range an `UploadPartCopy` names
//! (`UploadPartCopyRequest$CopySourceRange`), and the whole source for a copy that names none.
//! A copy naming more is refused HTTP 400 with the code `InvalidRequest` and the fixed
//! sentence "The specified copy source is larger than the maximum allowable size for a copy
//! source: 5368709120", and records nothing — no part, and no object at the destination key.
//!
//! The ceiling is the COPY's and not the object's, so an object larger than it is stored and
//! read like any other and is copied one part of it at a time. Both of those are asserted
//! here over sources of exactly 5 GiB and of 5 GiB + 1, assembled out of the 5 MiB parts a
//! multipart upload assembles such an object from and seeded through the store, because what
//! each row exercises is the SIZE a copy reads rather than the dispatch that stored it.
//!
//! Two tests, over tables whose rows differ along what the rule generalises over:
//!
//! 1. the MEASURE itself ([`oversized_copy_source`], the one rule both handlers are judged
//!    by), over each side of the published bound — no bytes, one byte, one byte under it,
//!    exactly it, one byte over it and a gigabyte over it;
//! 2. the two operations over the wire, over how the bytes are named (a whole object or a byte
//!    range), how many of them there are, and which operation makes the copy — with the parts
//!    a later `ListParts` reports and what each destination key holds afterwards.

use std::collections::BTreeMap;
use std::time::SystemTime;

use service_com_amazonaws_s3_amazons3::state::{
    multipart_object_etag, oversized_copy_source, ComAmazonawsS3Amazons3State, Object,
    ObjectEncryption, ObjectPartRecord, ObjectWrite, StoredBytes, DEFAULT_STORAGE_CLASS,
    INVALID_REQUEST_CODE, MAX_COPY_SOURCE_BYTES, MIN_MULTIPART_PART_BYTES,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router_with_engine, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};

/// The sentence S3 refuses a copy past the ceiling with, whole: fixed text, the published
/// limit included. Written out here rather than read off the service's own constant, so what
/// is pinned is what a client reads.
const TOO_LARGE_MESSAGE: &str =
    "The specified copy source is larger than the maximum allowable size for a copy source: \
     5368709120";

/// The bytes the ceiling admits, as the sentence above states them.
const LIMIT: usize = 5_368_709_120;

/// The two seeded source keys: an object of exactly the ceiling, and one of a single byte
/// more.
const AT_LIMIT_KEY: &str = "sources/at-limit.bin";
const OVER_LIMIT_KEY: &str = "sources/over-limit.bin";

/// The key of a source well inside the ceiling, written over the wire like any other object.
const SMALL_KEY: &str = "sources/small.bin";

/// And one a whole 5 MiB part past the ceiling, so the refused side of the bound is asserted
/// at more than one size.
const WELL_OVER_LIMIT_KEY: &str = "sources/well-over-limit.bin";

#[test]
fn the_ceiling_admits_exactly_the_published_limit_and_no_more() {
    // The constant the sentence states and the one the handlers measure against are the same
    // 5 GiB.
    assert_eq!(
        MAX_COPY_SOURCE_BYTES,
        LIMIT as u64,
        "the ceiling the service measures against must be the published {LIMIT} bytes, got {}",
        MAX_COPY_SOURCE_BYTES
    );

    // Each side of the published bound, and a value far past it.
    for (case, bytes, refused) in [
        ("no bytes at all", 0u64, false),
        ("one byte", 1, false),
        ("one byte under the ceiling", LIMIT as u64 - 1, false),
        ("exactly the ceiling", LIMIT as u64, false),
        ("one byte past the ceiling", LIMIT as u64 + 1, true),
        ("a gibibyte past the ceiling", LIMIT as u64 + (1 << 30), true),
    ] {
        let refusal = oversized_copy_source(bytes);
        assert_eq!(
            refusal.is_some(),
            refused,
            "case {case:?} ({bytes} bytes): expected refused={refused}, got {refusal:?}"
        );
        if refused {
            assert_eq!(
                refusal.as_deref(),
                Some(TOO_LARGE_MESSAGE),
                "case {case:?}: expected the published sentence, got {refusal:?}"
            );
        }
    }
}

/// One source object of `len` bytes, held the way a multipart upload's completion holds one.
///
/// The bytes are whole 5 MiB parts — the fewest a part of a completed upload may carry
/// ([`MIN_MULTIPART_PART_BYTES`]) — with a shorter last part for a length that is not a
/// multiple of it, exactly as such an object is assembled; every part is the SAME arrival,
/// which is what lets a 5 GiB fixture be built without 5 GiB of memory, the same sharing a
/// server-side copy of one gets. The entity tag is therefore the multipart tag over those
/// parts ([`multipart_object_etag`]), and each part is recorded beside the object the way a
/// completion records it.
///
/// `pub(crate)`: the suite that asserts what a server-side copy COSTS
/// ([`super::zz_timing`]) seeds its own oversized source through this one fixture rather than
/// spelling the same object a second way.
pub(crate) fn assembled_source(len: usize) -> Object {
    let part = StoredBytes::from(vec![b'p'; MIN_MULTIPART_PART_BYTES]);
    let whole = len / MIN_MULTIPART_PART_BYTES;
    let remainder = len % MIN_MULTIPART_PART_BYTES;
    let last = StoredBytes::from(vec![b'l'; remainder]);
    let mut parts: Vec<&StoredBytes> = vec![&part; whole];
    if remainder > 0 {
        parts.push(&last);
    }
    let body = StoredBytes::concat(parts.iter().copied());
    assert_eq!(
        body.len(),
        len,
        "the fixture's own object must hold exactly {len} bytes, got {}",
        body.len()
    );
    Object {
        etag: multipart_object_etag(&parts),
        body,
        // How the object was assembled, as a completion records it: each part's number and
        // the bytes it carried.
        parts: parts
            .iter()
            .enumerate()
            .map(|(index, part)| ObjectPartRecord {
                part_number: i32::try_from(index + 1).unwrap_or(i32::MAX),
                size: i64::try_from(part.len()).unwrap_or(i64::MAX),
                // The upload named no checksum algorithm, so no part carries a digest of
                // its own.
                checksum: None,
            })
            .collect(),
        // The store mints the version id; an object handed to `put_object` carries none.
        version_id: None,
        last_modified: SystemTime::now(),
        storage_class: DEFAULT_STORAGE_CLASS.to_string(),
        content_type: None,
        cache_control: None,
        content_disposition: None,
        content_encoding: None,
        content_language: None,
        expires: None,
        website_redirect_location: None,
        metadata: BTreeMap::new(),
        tags: Vec::new(),
        // A write that names no server-side encryption records none.
        encryption: ObjectEncryption::default(),
        // And no upload id addresses it: the fixture seeds the completed object, not the
        // upload it would have come of.
        completed_upload_id: None,
        // None of the members a LATER call places on a stored version.
        retention: None,
        legal_hold: None,
        // Nor an Object Lock event hold, which an initiation or a write is what names.
        event_hold: None,
        restore: None,
        annotations: BTreeMap::new(),
        acl: None,
        // The upload named no checksum algorithm, so the object carries no digest of its own
        // either — which is what a read of it reports.
        checksum: None,
        // Replication is settled by the store once a version is recorded, from the bucket's
        // own configuration.
        replication: None,
    }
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
/// `x-amz-copy-source` and, for a row that names one, `x-amz-copy-source-range`.
async fn part_copy(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    copy_source: &str,
    range: Option<&str>,
) -> Answer {
    let mut headers: Vec<(&str, &str)> = vec![("x-amz-copy-source", copy_source)];
    if let Some(range) = range {
        headers.push(("x-amz-copy-source-range", range));
    }
    send_bytes(
        router,
        "PUT",
        &format!(
            "/{name}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPartCopy"
        ),
        &headers,
        b"",
    )
    .await
}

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

/// `HEAD /<bucket>/<key>` — `HeadObject`, which is how a row reads back how large a stored
/// object is and whether a refused copy left anything at its destination key.
async fn head_object(router: &MultiServiceRouter, name: &str, key: &str) -> Answer {
    send(router, "HEAD", &format!("/{name}/{key}"), &[], "").await
}

/// Every `<Part>` a `ListParts` reports, as `(PartNumber, Size)` in the order the response
/// carries them.
fn reported_parts(answer: &Answer) -> Vec<(i32, i64)> {
    let body = text(answer);
    body.split("<Part>")
        .skip(1)
        .filter_map(|chunk| chunk.split("</Part>").next().map(str::to_string))
        .map(|chunk| {
            let number = |name: &str| {
                chunk
                    .split_once(&format!("<{name}>"))
                    .and_then(|(_, rest)| rest.split_once(&format!("</{name}>")))
                    .and_then(|(value, _)| value.parse::<i64>().ok())
                    .unwrap_or_default()
            };
            (
                i32::try_from(number("PartNumber")).unwrap_or_default(),
                number("Size"),
            )
        })
        .collect()
}

/// One row of the part-copy table: the case name, which source key the copy names, the range
/// it asks for (when any), the part number it records under, and — for a row the ceiling
/// admits — how many bytes the part must then hold.
struct PartRow {
    case: &'static str,
    source: &'static str,
    range: Option<String>,
    part_number: i32,
    taken: Option<i64>,
}

#[tokio::test]
async fn a_copy_reads_at_most_the_ceiling_of_its_source_whichever_operation_makes_it() {
    let (router, engine) = router_with_engine();
    let name = "copy-source-ceiling";
    bucket(&router, name).await;

    let small = vec![b's'; 32];
    let written = put_object(&router, name, SMALL_KEY, &small, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the small fixture source must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );
    {
        let state = engine.state::<ComAmazonawsS3Amazons3State>();
        let mut store = state.lock();
        for (key, len) in [
            (AT_LIMIT_KEY, LIMIT),
            (OVER_LIMIT_KEY, LIMIT + 1),
            (WELL_OVER_LIMIT_KEY, LIMIT + MIN_MULTIPART_PART_BYTES),
        ] {
            let outcome = store.put_object(name, key, assembled_source(len));
            assert_eq!(
                outcome,
                Some(ObjectWrite::Created),
                "case {key:?}: the fixture source of {len} bytes must be recorded, got \
                 {outcome:?}"
            );
        }
    }

    // An object past the ceiling is held and read like any other: the ceiling bounds a COPY,
    // not what S3 stores.
    for (key, len) in [
        (SMALL_KEY, small.len()),
        (AT_LIMIT_KEY, LIMIT),
        (OVER_LIMIT_KEY, LIMIT + 1),
        (WELL_OVER_LIMIT_KEY, LIMIT + MIN_MULTIPART_PART_BYTES),
    ] {
        let head = head_object(&router, name, key).await;
        assert_eq!(
            (head.status, head.header("content-length")),
            (200, Some(len.to_string())),
            "case {key:?}: a source of {len} bytes must read back with that size, got {} / {:?}",
            head.status,
            head.header("content-length")
        );
    }

    let target = "targets/assembled.bin";
    let upload = initiate(&router, name, target).await;
    let rows: Vec<PartRow> = vec![
        PartRow {
            case: "the whole of a source well inside the ceiling",
            source: SMALL_KEY,
            range: None,
            part_number: 1,
            taken: Some(small.len() as i64),
        },
        PartRow {
            case: "a handful of bytes of a source past the ceiling",
            source: OVER_LIMIT_KEY,
            range: Some("bytes=0-4".to_string()),
            part_number: 2,
            taken: Some(5),
        },
        PartRow {
            case: "the five MiB a part of a completed upload carries, of a source past the \
                   ceiling",
            source: OVER_LIMIT_KEY,
            range: Some(format!("bytes=0-{}", MIN_MULTIPART_PART_BYTES - 1)),
            part_number: 3,
            taken: Some(MIN_MULTIPART_PART_BYTES as i64),
        },
        PartRow {
            case: "a range one byte past the ceiling",
            source: OVER_LIMIT_KEY,
            range: Some(format!("bytes=0-{LIMIT}")),
            part_number: 4,
            taken: None,
        },
        PartRow {
            case: "the whole of a source one byte past the ceiling",
            source: OVER_LIMIT_KEY,
            range: None,
            part_number: 5,
            taken: None,
        },
        PartRow {
            case: "the whole of a source a 5 MiB part past the ceiling",
            source: WELL_OVER_LIMIT_KEY,
            range: None,
            part_number: 6,
            taken: None,
        },
    ];

    for row in &rows {
        let answer = part_copy(
            &router,
            name,
            target,
            &upload,
            row.part_number,
            &format!("/{name}/{}", row.source),
            row.range.as_deref(),
        )
        .await;
        match row.taken {
            Some(_) => {
                assert_eq!(
                    answer.status,
                    200,
                    "case {:?}: a copy inside the ceiling must answer HTTP 200, got {} with \
                     body {:?}",
                    row.case,
                    answer.status,
                    text(&answer)
                );
                assert!(
                    answer
                        .element("ETag")
                        .is_some_and(|etag| !etag.trim().is_empty()),
                    "case {:?}: an accepted part copy must report the part's entity tag, got \
                     body {:?}",
                    row.case,
                    text(&answer)
                );
            }
            None => {
                assert_eq!(
                    (answer.status, answer.error_code(), answer.error_message()),
                    (
                        400,
                        INVALID_REQUEST_CODE.to_string(),
                        TOO_LARGE_MESSAGE.to_string()
                    ),
                    "case {:?}: a copy past the ceiling must be refused with that code and \
                     sentence, got {} / {:?} / {:?}",
                    row.case,
                    answer.status,
                    answer.error_code(),
                    answer.error_message()
                );
            }
        }
    }

    // A refused copy recorded NOTHING: the upload holds exactly the parts the rows inside the
    // ceiling recorded, at the sizes they read.
    let listed = send(
        &router,
        "GET",
        &format!("/{name}/{target}?uploadId={upload}&x-id=ListParts"),
        &[],
        "",
    )
    .await;
    assert_eq!(
        listed.status,
        200,
        "the parts listing must be served, got {} with body {:?}",
        listed.status,
        text(&listed)
    );
    let expected: Vec<(i32, i64)> = rows
        .iter()
        .filter_map(|row| row.taken.map(|taken| (row.part_number, taken)))
        .collect();
    assert_eq!(
        reported_parts(&listed),
        expected,
        "the upload must hold exactly the parts the admitted copies recorded, got {:?}",
        reported_parts(&listed)
    );

    // And the same ceiling bounds the OTHER server-side copy, whose source is always the whole
    // object: a source inside the ceiling is copied, one past it is refused, and a refused copy
    // leaves nothing at the destination key.
    for (case, source, expected_status, holds) in [
        (
            "a source well inside the ceiling",
            SMALL_KEY,
            200,
            Some(small.len()),
        ),
        (
            "a source one byte past the ceiling",
            OVER_LIMIT_KEY,
            400,
            None,
        ),
    ] {
        let destination = format!("copies/{}", source.replace('/', "-"));
        let copied = copy_object(&router, name, &destination, &format!("/{name}/{source}")).await;
        assert_eq!(
            copied.status, expected_status,
            "case {case:?}: CopyObject must answer HTTP {expected_status}, got {} with body \
             {:?}",
            copied.status,
            text(&copied)
        );
        if expected_status != 200 {
            assert_eq!(
                (copied.error_code(), copied.error_message()),
                (
                    INVALID_REQUEST_CODE.to_string(),
                    TOO_LARGE_MESSAGE.to_string()
                ),
                "case {case:?}: the refusal must carry that code and sentence, got {:?} / {:?}",
                copied.error_code(),
                copied.error_message()
            );
        }
        let head = head_object(&router, name, &destination).await;
        let expected_head = (
            if holds.is_some() { 200 } else { 404 },
            holds.map(|bytes| bytes.to_string()),
        );
        assert_eq!(
            (head.status, head.header("content-length")),
            expected_head,
            "case {case:?}: the destination key must hold exactly what the copy did, got {} / \
             {:?}",
            head.status,
            head.header("content-length")
        );
    }
}
