// SPDX-License-Identifier: CC0-1.0

//! When a byte range a request carries APPLIES, and what a copy does with a `Range` header.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle, object and multipart suites in this crate own), so what is pinned is the
//! wire behaviour: the status, the bound headers, the error document's own members and the
//! state the bucket holds afterwards.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! 1. A `Range` applies to the version a read resolved only while the `If-Range` validator
//!    that read presented MATCHES it: "if the validator given does not match the current
//!    validator for the selected representation of the target resource, then the server MUST
//!    ignore the Range header field" (RFC 9110 §13.1.5). So a stale validator leaves the WHOLE
//!    object served under 200 — with the checksum of all of it, since the body is all of it —
//!    and a matching one leaves the range to be read as it stands (206 with `Content-Range`).
//!    `If-Range = entity-tag / HTTP-date`, compared STRONGLY: only the object's own tag inside
//!    the quotes `opaque-tag` requires, or exactly its `Last-Modified` instant, matches — a tag
//!    spelled without those quotes, a weak tag and a value of neither form match nothing.
//! 2. The validator decides that BEFORE the range is read against the object, so a range a
//!    stale validator ignored earns neither of the answers a range that applies can earn: a
//!    window the object cannot satisfy — past its last byte, or a suffix of no bytes at all —
//!    is the 416 `InvalidRange` when the range applies and the whole object under 200 when it
//!    does not.
//! 3. A whole-object copy has no ranged form at all, so a byte range it is asked for — the
//!    standard `Range` header, or the part copy's own `x-amz-copy-source-range` — is refused
//!    `InvalidArgument` (400) with the sentence S3 words for that header, and NOTHING is
//!    written: the destination key holds nothing and the bucket's listing counts only the
//!    objects that really were written.
//! 4. The byte range a copy DOES take is `x-amz-copy-source-range` on a part copy, "the range
//!    of bytes to copy from the source object" (`UploadPartCopyRequest$CopySourceRange`) —
//!    bounded by the SOURCE's own length and nothing else, so a source of any size serves a
//!    range inside it, and the part it records is listed beside every other part of that
//!    upload.
//! 5. An operation that binds no part selector — `GetObjectAttributes`, which reports the whole
//!    object and pages its parts through `x-amz-max-parts`
//!    (`smithy_query(query="operation",operation="GetObjectAttributes")`) — refuses a
//!    `partNumber` rather than answering the whole object's numbers as if they were one part's.

use aws_smithy_types::base64;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::multipart_part_checksums::list_parts;
use super::multipart_part_copy::upload_part_copy;
use super::multipart_upload_completion::{initiate, upload_part};
use super::object_and_tagging_roundtrip::{bucket, expected_etag, get_object, put_object, text};

/// The checksum algorithm every object in this suite is written under, and the response header
/// its value travels on (`ChecksumCRC32 -> x-amz-checksum-crc32`).
const ALGORITHM: &str = "CRC32";
/// See [`ALGORITHM`].
const ALGORITHM_HEADER: &str = "x-amz-checksum-crc32";

/// The `ChecksumType` of a checksum taken over an object's own bytes, whole
/// (`smithy_query(query="shape",shape="ChecksumType")` publishes `[COMPOSITE,
/// FULL_OBJECT]`).
const FULL_OBJECT: &str = "FULL_OBJECT";

/// `bytes`, the one range unit HTTP defines over a representation's bytes, as
/// `accept-ranges` advertises it.
const ACCEPT_RANGES: &str = "bytes";

/// The server-side encryption S3 reports for an object stored under its own managed keys.
const AES256: &str = "AES256";

/// The Base64 digest of `data` under [`ALGORITHM`], computed by the AWS SDK's own
/// implementation of that checksum rather than by the crate under test.
fn digest_of(data: &[u8]) -> String {
    let parsed: aws_smithy_checksums::ChecksumAlgorithm = ALGORITHM
        .to_ascii_lowercase()
        .parse()
        .expect("CRC32 is one of the algorithms this crate computes");
    let mut checksum = parsed.into_impl();
    checksum.update(data);
    base64::encode(checksum.finalize())
}

/// `payload` bytes from a fixed seed, so a body is byte-varied without anything random.
fn payload(seed: u32, length: usize) -> Vec<u8> {
    let mut state = seed;
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 24) as u8
        })
        .collect()
}

/// `HEAD /<bucket>/<key>` carrying `headers` — the read whose options are "the same options as
/// a GET operation on an object".
async fn head_object(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    headers: &[(&str, &str)],
) -> Answer {
    send_bytes(
        router,
        "HEAD",
        &format!("/{bucket}/{key}"),
        headers,
        b"",
    )
    .await
}

/// `PUT /<bucket>/<key>` carrying `x-amz-copy-source` and whatever else a case names —
/// `CopyObject`.
async fn copy_object(
    router: &MultiServiceRouter,
    bucket: &str,
    destination: &str,
    copy_source: &str,
    headers: &[(&str, &str)],
) -> Answer {
    let mut all: Vec<(&str, &str)> = vec![("x-amz-copy-source", copy_source)];
    all.extend_from_slice(headers);
    send_bytes(
        router,
        "PUT",
        &format!("/{bucket}/{destination}"),
        &all,
        b"",
    )
    .await
}

/// What a `ListObjectsV2` of `bucket` reports: every `<Key>` it lists and the `<KeyCount>` it
/// states.
async fn listed(router: &MultiServiceRouter, bucket: &str) -> (Vec<String>, Option<String>) {
    let answer = send(router, "GET", &format!("/{bucket}?list-type=2"), &[], "").await;
    assert_eq!(
        answer.status,
        200,
        "a listing must answer HTTP 200, got {} with body {:?}",
        answer.status,
        text(&answer)
    );
    (answer.elements("Key"), answer.element("KeyCount"))
}

/// One row of the `If-Range` table: the case name, how the validator is spelled, and whether
/// the request's `Range` applies to the object it was presented against.
struct Validator {
    case: &'static str,
    /// How the row spells its validator, given the object's own entity tag and the
    /// `Last-Modified` it reports.
    spelled: fn(&str, &str) -> String,
    applies: bool,
}

#[tokio::test]
async fn a_range_applies_only_while_the_if_range_validator_matches_the_version() {
    let router = router();
    let name = "if-range-bucket";
    bucket(&router, name).await;

    let body = payload(0x1234_5678, 36);
    let key = "validated.txt";
    let declared = digest_of(&body);
    let written = put_object(
        &router,
        name,
        key,
        &body,
        &[
            // The algorithm, and the digest it names: "when you send this header, there must
            // be a corresponding `x-amz-checksum` or `x-amz-trailer` header sent"
            // (`PutObjectRequest$ChecksumAlgorithm`).
            ("x-amz-sdk-checksum-algorithm", ALGORITHM),
            (ALGORITHM_HEADER, declared.as_str()),
            ("content-type", "text/plain"),
        ],
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "the fixture write must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );
    let etag = expected_etag(&body);
    let whole = get_object(&router, name, key, "", &[]).await;
    let last_modified = whole
        .header("last-modified")
        .expect("a served read reports the instant the object was last modified");

    // The rows differ along what the rule generalises over: which KIND of validator is
    // presented (an entity tag, an HTTP date, neither), whether it is the object's own, and how
    // it is spelled (quoted, bare, weakened, the wildcard).
    let rows: [Validator; 9] = [
        Validator {
            case: "the object's own entity tag",
            spelled: |etag, _| etag.to_string(),
            applies: true,
        },
        Validator {
            case: "the object's own entity tag without the quotes a tag carries",
            spelled: |etag, _| etag.trim_matches('"').to_string(),
            applies: false,
        },
        Validator {
            case: "the instant the object was last modified",
            spelled: |_, last_modified| last_modified.to_string(),
            applies: true,
        },
        Validator {
            case: "an entity tag of other bytes",
            spelled: |_, _| "\"00000000000000000000000000000000\"".to_string(),
            applies: false,
        },
        Validator {
            case: "the object's own entity tag weakened",
            spelled: |etag, _| format!("W/{etag}"),
            applies: false,
        },
        Validator {
            case: "an instant before the object was last modified",
            spelled: |_, _| "Mon, 01 Jan 2001 00:00:00 GMT".to_string(),
            applies: false,
        },
        Validator {
            case: "an instant after the object was last modified",
            spelled: |_, _| "Fri, 31 Dec 2100 23:59:59 GMT".to_string(),
            applies: false,
        },
        Validator {
            case: "a validator that is neither a tag nor a date",
            spelled: |_, _| "not-a-validator".to_string(),
            applies: false,
        },
        Validator {
            case: "the wildcard, which names no one validator",
            spelled: |_, _| "*".to_string(),
            applies: false,
        },
    ];

    for row in &rows {
        let case = row.case;
        let validator = (row.spelled)(&etag, &last_modified);
        let headers: Vec<(&str, &str)> = vec![
            ("x-amz-checksum-mode", "ENABLED"),
            ("range", "bytes=0-9"),
            ("if-range", validator.as_str()),
        ];
        let answer = get_object(&router, name, key, "", &headers).await;

        if row.applies {
            assert_eq!(
                answer.status,
                206,
                "case {case:?}: a matching validator must leave the range in force, got {} \
                 with body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.header("content-range"),
                Some(format!("bytes 0-9/{}", body.len())),
                "case {case:?}: expected the window the Range named, got {:?}",
                answer.header("content-range")
            );
            assert_eq!(
                answer.body.as_ref(),
                &body[0..=9],
                "case {case:?}: expected exactly the window's bytes, got {} of them",
                answer.body.len()
            );
        } else {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: a stale validator must leave the whole object served, got {} \
                 with body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.header("content-range"),
                None,
                "case {case:?}: a whole-object read reports no Content-Range, got {:?}",
                answer.header("content-range")
            );
            assert_eq!(
                answer.body.as_ref(),
                body.as_slice(),
                "case {case:?}: expected every byte of the object, got {} of them",
                answer.body.len()
            );
            // The body being all of the object, what it advertises is the whole object's own
            // checksum — which is what a resuming client verifies the restarted download by.
            assert_eq!(
                answer.header(ALGORITHM_HEADER),
                Some(digest_of(&body)),
                "case {case:?}: expected the whole object's checksum on {ALGORITHM_HEADER}, \
                 got {:?}",
                answer.header(ALGORITHM_HEADER)
            );
            assert_eq!(
                answer.header("x-amz-checksum-type").as_deref(),
                Some(FULL_OBJECT),
                "case {case:?}: expected the checksum type of a whole-object digest, got {:?}",
                answer.header("x-amz-checksum-type")
            );
            assert_eq!(
                answer.header("content-type").as_deref(),
                Some("text/plain"),
                "case {case:?}: expected the object's own content type, got {:?}",
                answer.header("content-type")
            );
            assert_eq!(
                answer.header("accept-ranges").as_deref(),
                Some(ACCEPT_RANGES),
                "case {case:?}: a served read advertises the range unit, got {:?}",
                answer.header("accept-ranges")
            );
            assert_eq!(
                answer.header("etag").as_deref(),
                Some(etag.as_str()),
                "case {case:?}: expected the object's own entity tag, got {:?}",
                answer.header("etag")
            );
        }

        // A HEAD of the same request is answered about the same span: "a HEAD request has the
        // same options as a GET operation on an object".
        let headed = head_object(&router, name, key, &headers).await;
        assert_eq!(
            headed.status,
            answer.status,
            "case {case:?}: a HEAD must answer the status the GET did ({}), got {}",
            answer.status,
            headed.status
        );
        assert_eq!(
            headed.header("content-range"),
            answer.header("content-range"),
            "case {case:?}: a HEAD must report the Content-Range the GET did ({:?}), got {:?}",
            answer.header("content-range"),
            headed.header("content-range")
        );
    }

    // Without any validator the range applies, which is what makes the rows above about the
    // validator rather than about the range.
    let unconditional = get_object(&router, name, key, "", &[("range", "bytes=0-9")]).await;
    assert_eq!(
        unconditional.status,
        206,
        "a read stating no validator must be answered its range, got {} with body {:?}",
        unconditional.status,
        text(&unconditional)
    );

    // And whatever the validator says, a window the object cannot satisfy is refused when the
    // range APPLIES — pinned beside the stale-validator answer for the same window by
    // [`a_range_a_stale_validator_ignored_is_not_refused_either`].
    let refused = get_object(
        &router,
        name,
        key,
        "",
        &[
            ("range", &format!("bytes={}-{}", body.len(), body.len() + 9)),
            ("if-range", etag.as_str()),
        ],
    )
    .await;
    assert_eq!(
        refused.status,
        416,
        "a window past the object's bytes must be refused where the validator matches, got {} \
         with body {:?}",
        refused.status,
        text(&refused)
    );
}

#[tokio::test]
async fn a_range_a_stale_validator_ignored_is_not_refused_either() {
    let router = router();
    let name = "zero-length-range-bucket";
    bucket(&router, name).await;

    // The rows differ along the object's SIZE — one byte, a short text, a kilobyte — because
    // what the rule turns on is whether the range APPLIES, not how long the object is.
    for (case, length) in [
        ("a one-byte object", 1usize),
        ("a short object", 36),
        ("a kilobyte object", 1_024),
    ] {
        let body = payload(0x0f0f_0f0f + length as u32, length);
        let key = format!("sized/{length}.txt");
        let declared = digest_of(&body);
        let written = put_object(
            &router,
            name,
            &key,
            &body,
            &[
                ("x-amz-sdk-checksum-algorithm", ALGORITHM),
                (ALGORITHM_HEADER, declared.as_str()),
                ("content-type", "text/plain"),
            ],
        )
        .await;
        assert_eq!(
            written.status,
            200,
            "case {case:?}: the fixture write must be served, got {} with body {:?}",
            written.status,
            text(&written)
        );

        // Every range the object cannot satisfy: a zero-length suffix (which names a window no
        // `Content-Range` can state), the first byte past the end, and an open end past it.
        let unsatisfiable = [
            "bytes=-0".to_string(),
            format!("bytes={length}-{length}"),
            format!("bytes={length}-"),
        ];
        for range in &unsatisfiable {
            // Stated on its own, or under a validator that MATCHES, the range applies — and a
            // range that applies and cannot be satisfied is the 416.
            for (how, headers) in [
                ("on its own", vec![("range", range.as_str())]),
                (
                    "under the object's own entity tag",
                    vec![
                        ("range", range.as_str()),
                        ("if-range", expected_etag(&body).as_str()),
                    ],
                ),
            ] {
                let refused = get_object(&router, name, &key, "", &headers).await;
                assert_eq!(
                    refused.status,
                    416,
                    "case {case:?} range {range:?} {how}: a range the object cannot satisfy \
                     must be refused, got {} with body {:?}",
                    refused.status,
                    text(&refused)
                );
                assert_eq!(
                    refused.error_code(),
                    "InvalidRange",
                    "case {case:?} range {range:?} {how}: expected the InvalidRange code, got \
                     {:?}",
                    refused.error_code()
                );
                assert_eq!(
                    refused.element("RangeRequested").as_deref(),
                    Some(range.as_str()),
                    "case {case:?} range {range:?} {how}: the document must echo the range as \
                     sent, got {:?} in {:?}",
                    refused.element("RangeRequested"),
                    text(&refused)
                );
            }

            // Under a validator that does NOT match, the same range is out of the request
            // altogether: the whole object is served, with the checksum of all of it, and
            // neither the 206 of a window nor the 416 of a window that cannot be served.
            let answer = get_object(
                &router,
                name,
                &key,
                "",
                &[
                    ("x-amz-checksum-mode", "ENABLED"),
                    ("range", range.as_str()),
                    ("if-range", "\"00000000000000000000000000000000\""),
                ],
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?} range {range:?}: a range a stale validator ignored must leave \
                 the whole object served, got {} with body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.body.as_ref(),
                body.as_slice(),
                "case {case:?} range {range:?}: expected every byte of the object, got {} of \
                 them",
                answer.body.len()
            );
            for (header, expected) in [
                ("etag", Some(expected_etag(&body))),
                ("accept-ranges", Some(ACCEPT_RANGES.to_string())),
                ("content-type", Some("text/plain".to_string())),
                ("x-amz-server-side-encryption", Some(AES256.to_string())),
                (ALGORITHM_HEADER, Some(digest_of(&body))),
                ("x-amz-checksum-type", Some(FULL_OBJECT.to_string())),
                ("content-range", None),
            ] {
                assert_eq!(
                    answer.header(header),
                    expected,
                    "case {case:?} range {range:?}: expected {header} = {expected:?}, got {:?}",
                    answer.header(header)
                );
            }
            assert!(
                answer.header("last-modified").is_some(),
                "case {case:?} range {range:?}: a served read reports last-modified, got body \
                 {:?}",
                text(&answer)
            );
        }
    }

    // And an object holding NO bytes has no window any range can name, so every form — the
    // zero-length suffix included — is refused when the range applies.
    let empty_key = "sized/empty.txt";
    let stored_empty = put_object(&router, name, empty_key, b"", &[]).await;
    assert_eq!(
        stored_empty.status,
        200,
        "the empty fixture write must be served, got {} with body {:?}",
        stored_empty.status,
        text(&stored_empty)
    );
    for range in ["bytes=-0", "bytes=-10", "bytes=0-0"] {
        let refused = get_object(&router, name, empty_key, "", &[("range", range)]).await;
        assert_eq!(
            refused.status,
            416,
            "case an empty object, range {range:?}: no range of it can be satisfied, got {} \
             with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            "InvalidRange",
            "case an empty object, range {range:?}: expected the InvalidRange code, got {:?}",
            refused.error_code()
        );
    }
}

#[tokio::test]
async fn a_copy_carrying_a_byte_range_header_is_refused_and_writes_nothing() {
    let router = router();
    let name = "copy-range-bucket";
    bucket(&router, name).await;

    let body = payload(0x5eed_1234, 48);
    let source = "sources/original.txt";
    let written = put_object(&router, name, source, &body, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the fixture write must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // The rows differ along WHICH header states the range and along what it says — a closed
    // window, a suffix, an open end, a unit the service does not serve, a specifier that is no
    // range at all — because what is refused is the header being there at all rather than any
    // value of it. The sentence is the one S3 words for that header: the standard HTTP one is
    // refused for the RANGE it states, the part copy's own for being a copy header this
    // operation does not take.
    let rows: [(&str, &str, &str); 7] = [
        ("range", "bytes=0-9", "RANGE is not supported in Copy!"),
        ("range", "bytes=-10", "RANGE is not supported in Copy!"),
        ("range", "bytes=10-", "RANGE is not supported in Copy!"),
        ("range", "items=0-9", "RANGE is not supported in Copy!"),
        (
            "range",
            "bytes=not-a-range",
            "RANGE is not supported in Copy!",
        ),
        (
            "x-amz-copy-source-range",
            "bytes=0-9",
            "Illegal copy header",
        ),
        (
            "x-amz-copy-source-range",
            "bytes=not-a-range",
            "Illegal copy header",
        ),
    ];
    for (index, (header, value, message)) in rows.iter().enumerate() {
        let case = format!("{header}: {value}");
        let destination = format!("copies/{index}.txt");
        let refused = copy_object(
            &router,
            name,
            &destination,
            &format!("{name}/{source}"),
            &[(header, value)],
        )
        .await;
        assert_eq!(
            refused.status,
            400,
            "case {case:?}: a copy stating a byte range must be refused, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            "InvalidArgument",
            "case {case:?}: expected the InvalidArgument code, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            *message,
            "case {case:?}: expected the sentence that header's refusal publishes, got {:?}",
            refused.error_message()
        );
        assert_eq!(
            refused.element("ArgumentName").as_deref(),
            Some(match *header {
                "range" => "Range",
                other => other,
            }),
            "case {case:?}: the document must name the header it refused, got {:?} in {:?}",
            refused.element("ArgumentName"),
            text(&refused)
        );
        assert_eq!(
            refused.element("ArgumentValue").as_deref(),
            Some(*value),
            "case {case:?}: the document must echo the range as sent, got {:?} in {:?}",
            refused.element("ArgumentValue"),
            text(&refused)
        );

        // And NOTHING was written under the destination the refused copy named.
        let absent = get_object(&router, name, &destination, "", &[]).await;
        assert_eq!(
            absent.status,
            404,
            "case {case:?}: a refused copy must leave its destination empty, got {} with body \
             {:?}",
            absent.status,
            text(&absent)
        );
    }

    // So the bucket holds exactly the one object that really was written, which is what a
    // listing of it counts.
    let (keys, key_count) = listed(&router, name).await;
    assert_eq!(
        keys,
        vec![source.to_string()],
        "a refused copy must add no key to the bucket, got {keys:?}"
    );
    assert_eq!(
        key_count.as_deref(),
        Some("1"),
        "the listing must count only the object that was written, got {key_count:?}"
    );

    // The boundary: the same copy without either header is served, and the destination then
    // holds the WHOLE source — a copy has no ranged form, so there is nothing else it could
    // hold.
    let copied = copy_object(
        &router,
        name,
        "copies/unranged.txt",
        &format!("{name}/{source}"),
        &[],
    )
    .await;
    assert_eq!(
        copied.status,
        200,
        "a copy carrying no Range must be served, got {} with body {:?}",
        copied.status,
        text(&copied)
    );
    let read = get_object(&router, name, "copies/unranged.txt", "", &[]).await;
    assert_eq!(
        read.body.as_ref(),
        body.as_slice(),
        "the copy must hold every byte of the source, got {} of them",
        read.body.len()
    );
}

#[tokio::test]
async fn a_part_copy_records_the_range_its_copy_source_range_names_beside_every_other_part() {
    let router = router();
    let name = "part-copy-range-bucket";
    bucket(&router, name).await;

    let source_body = payload(0xfeed_0001, 64);
    let source = "sources/small.txt";
    let written = put_object(&router, name, source, &source_body, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the fixture write must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );

    let key = "assembled.bin";
    let upload_id = initiate(&router, name, key).await;
    // One part written from a body, so the upload holds a part before the ranged copy adds
    // its own: what the listing reports afterwards is BOTH of them.
    let uploaded_body = payload(0xfeed_0002, 32);
    let uploaded_tag = upload_part(&router, name, key, &upload_id, 1, &uploaded_body).await;

    // The rows differ along where in the source the range falls and how long it is: the first
    // bytes, an interior byte, the final bytes, and the whole source spelled as a range.
    let spans: [(usize, usize); 4] = [(0, 9), (31, 31), (54, 63), (0, 63)];
    for (ordinal, (first, last)) in spans.iter().copied().enumerate() {
        let part_number = i32::try_from(ordinal).unwrap_or_default() + 2;
        let range = format!("bytes={first}-{last}");
        let copied = upload_part_copy(
            &router,
            name,
            key,
            &upload_id,
            part_number,
            &format!("{name}/{source}"),
            &[("x-amz-copy-source-range", range.as_str())],
        )
        .await;
        assert_eq!(
            copied.status,
            200,
            "case {range:?}: a ranged part copy must be served, got {} with body {:?}",
            copied.status,
            text(&copied)
        );
        let expected = &source_body[first..=last];
        assert_eq!(
            copied.element("ETag").as_deref(),
            Some(expected_etag(expected).as_str()),
            "case {range:?}: the CopyPartResult must carry the tag of exactly those bytes, got \
             {:?} in {:?}",
            copied.element("ETag"),
            text(&copied)
        );
        assert!(
            copied.element("LastModified").is_some(),
            "case {range:?}: the CopyPartResult must carry a LastModified, got {:?}",
            text(&copied)
        );
        assert_eq!(
            copied.header("x-amz-server-side-encryption").as_deref(),
            Some(AES256),
            "case {range:?}: a part copy reports the encryption the upload holds, got {:?}",
            copied.header("x-amz-server-side-encryption")
        );
    }

    // Every part the upload holds is listed — the uploaded one and the copied ones — each with
    // the number it was recorded under, its own entity tag and the count of its bytes.
    let listed = list_parts(&router, name, key, &upload_id).await;
    assert_eq!(
        listed.status,
        200,
        "the part listing must be served, got {} with body {:?}",
        listed.status,
        text(&listed)
    );
    let mut expected_numbers: Vec<String> = vec!["1".to_string()];
    let mut expected_tags: Vec<String> = vec![uploaded_tag.clone()];
    let mut expected_sizes: Vec<String> = vec![uploaded_body.len().to_string()];
    for (ordinal, (first, last)) in spans.iter().copied().enumerate() {
        expected_numbers.push((ordinal + 2).to_string());
        expected_tags.push(expected_etag(&source_body[first..=last]));
        expected_sizes.push((last - first + 1).to_string());
    }
    assert_eq!(
        listed.elements("PartNumber"),
        expected_numbers,
        "the listing must report every part of the upload in part order, got body {:?}",
        text(&listed)
    );
    assert_eq!(
        listed.elements("ETag"),
        expected_tags,
        "the listing must report each part's own entity tag, got body {:?}",
        text(&listed)
    );
    assert_eq!(
        listed.elements("Size"),
        expected_sizes,
        "the listing must report each part's own byte count, got body {:?}",
        text(&listed)
    );
}

#[tokio::test]
async fn object_attributes_refuses_a_part_number_whatever_it_names() {
    let router = router();
    let name = "attributes-part-number-bucket";
    bucket(&router, name).await;

    let body = payload(0x0bad_cafe, 40);
    let key = "attributed.txt";
    let written = put_object(&router, name, key, &body, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the fixture write must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // The rows differ along what the parameter CARRIES — the first part, a part the object has
    // none of, a number outside the published 1..=10,000, text that is no integer, no value at
    // all, and the bare parameter with no `=` — because what is refused is the parameter being
    // stated rather than any value of it.
    for stated in [
        "partNumber=1",
        "partNumber=2",
        "partNumber=0",
        "partNumber=10001",
        "partNumber=not-a-number",
        "partNumber=",
        "partNumber",
    ] {
        // Either ORDER the two parameters are written in: the subresource names the call and
        // the parameter is refused whichever side of it the request puts it on.
        for query in [
            format!("?attributes&{stated}"),
            format!("?{stated}&attributes"),
        ] {
            let case = query.as_str();
            let refused = get_object(
                &router,
                name,
                key,
                &query,
                &[("x-amz-object-attributes", "ObjectSize")],
            )
            .await;
            assert_eq!(
                refused.status,
                400,
                "case {case:?}: a partNumber must be refused, got {} with body {:?}",
                refused.status,
                text(&refused)
            );
            assert_eq!(
                refused.error_code(),
                "InvalidArgument",
                "case {case:?}: expected the InvalidArgument code, got {:?}",
                refused.error_code()
            );
            assert_eq!(
                refused.error_message(),
                "This operation does not accept partNumber",
                "case {case:?}: expected the sentence that class publishes, got {:?}",
                refused.error_message()
            );
            for member in ["ArgumentName", "ArgumentValue"] {
                assert_eq!(
                    refused.element(member).as_deref(),
                    Some("partNumber"),
                    "case {case:?}: the document's {member} must name the parameter, got {:?} \
                     in {:?}",
                    refused.element(member),
                    text(&refused)
                );
            }
        }
    }

    // And the boundary of the NAME: a query parameter's name is signed and matched verbatim, so
    // a differently-cased one is a parameter S3 knows nothing about and the read is served.
    for stated in ["PartNumber=1", "partnumber=1"] {
        let query = format!("?attributes&{stated}");
        let served = get_object(
            &router,
            name,
            key,
            &query,
            &[("x-amz-object-attributes", "ObjectSize")],
        )
        .await;
        assert_eq!(
            served.status,
            200,
            "case {stated:?}: a parameter of another name must leave the read served, got {} \
             with body {:?}",
            served.status,
            text(&served)
        );
    }

    // The boundary: the same read without the parameter is served, and reports the WHOLE
    // object's size — which is exactly what a per-part probe must not be answered with.
    let served = get_object(
        &router,
        name,
        key,
        "?attributes",
        &[("x-amz-object-attributes", "ObjectSize")],
    )
    .await;
    assert_eq!(
        served.status,
        200,
        "a read stating no partNumber must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.element("ObjectSize").as_deref(),
        Some(body.len().to_string().as_str()),
        "expected the whole object's size, got {:?} in {:?}",
        served.element("ObjectSize"),
        text(&served)
    );
}
