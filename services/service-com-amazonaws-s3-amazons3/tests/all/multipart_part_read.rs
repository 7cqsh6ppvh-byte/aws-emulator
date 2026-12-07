// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `GetPart`: the read of ONE part of a multipart upload, while the
//! upload is in progress and after it has been completed.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the
//! wire behaviour (status, bound headers, body bytes, error code) rather than any handler's
//! internals.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! 1. A part read answers the bytes recorded for the part its `partNumber` addresses on the
//!    named upload, with that part's own entity tag — the quoted MD5 of those bytes — and
//!    `Content-Length` of the bytes served. Asserted over parts differing in size, in content
//!    and in part number, and over both upload states: `IN_PROGRESS` while
//!    `CompleteMultipartUpload` has not been called, and `COMPLETED` once it has, where the
//!    same part numbers answer the same bytes and the same tags.
//! 2. A `Range` header narrows the answer to a stretch OF THAT PART: the body is that
//!    stretch, `Content-Range` states it against the part's own length, and a range asking
//!    for bytes the part does not have is refused `InvalidRange` (416). `accept-ranges` is
//!    advertised whether or not a read asked for a range.
//! 3. The checksum recorded for the part is reported only to a read that enabled the checksum
//!    mode, under the member the upload's algorithm names — the part's own digest rather than
//!    the object's composition over its parts — and not at all to a read narrowed to a
//!    stretch of the part, whose body those digests do not describe.
//! 4. A read is a read: two reads answer the same thing, and a read leaves what a later
//!    caller sees — the upload's parts, the completed object — untouched.
//! 5. An address that names no part is refused rather than answered: an upload id nothing
//!    minted, an id named under another key, an id that was aborted, a part number nothing
//!    uploaded, a part number outside the published 1..=10,000 range, a bucket this emulator
//!    does not hold, and `x-amz-expected-bucket-owner` naming another account.

use std::sync::Arc;

use aws_smithy_types::base64;
use md5::{Digest as _, Md5};
use service_com_amazonaws_s3_amazons3::state::MIN_MULTIPART_PART_BYTES;
use service_com_amazonaws_s3_amazons3::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The router picks a service by the SigV4 credential scope's service field, so every
/// request carries one naming `s3`. Neither the key id nor the signature is a credential:
/// this harness turns request authentication off, exactly as the emulator runs it unless
/// started with authentication on, so nothing here is verified.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The lowest part number a part may carry: "part numbers can be any number from 1 to 10,000,
/// inclusive" (`GetPart`'s own documentation).
const MIN_PART_NUMBER: i32 = 1;

/// The other end of that published range.
const MAX_PART_NUMBER: i32 = 10_000;

/// The two `MultipartUploadStatus` values the model declares
/// (`smithy_query(query="shape",shape="MultipartUploadStatus")` reports
/// `values: ["IN_PROGRESS", "COMPLETED"]`).
const IN_PROGRESS: &str = "IN_PROGRESS";
/// See [`IN_PROGRESS`].
const COMPLETED: &str = "COMPLETED";

/// One service mounted on its own engine, reached exactly the way the production router
/// reaches it.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    /// The body read as text, for the XML documents and the error envelopes.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The text of the first `<name>` element in the body, or `None` when the body carries
    /// none.
    fn element(&self, name: &str) -> Option<String> {
        let body = self.text();
        body.split_once(&format!("<{name}>"))
            .and_then(|(_, rest)| rest.split_once(&format!("</{name}>")))
            .map(|(value, _)| value.to_string())
    }

    /// The wire error code: the `<Code>` element of S3's restXml error document (the model
    /// sets `noErrorWrapping`, so it is the document's own child).
    fn error_code(&self) -> String {
        self.element("Code").unwrap_or_else(|| self.text())
    }

    /// A bound response header's value.
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// Dispatch one request, carrying `headers` and `body` beside what every request needs.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://s3.us-east-1.amazonaws.com{uri}"))
        .header("host", "s3.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(bytes::Bytes::from(body))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: body.to_vec(),
    }
}

/// `PUT /<bucket>` — `CreateBucket` in the default Region.
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = send(router, "PUT", &format!("/{bucket}"), &[], Vec::new()).await;
    assert_eq!(
        created.status, 200,
        "the bucket the rows upload parts into must be created first, got {} with {}",
        created.status,
        created.text()
    );
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, answering the upload id the
/// store minted.
async fn initiate(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    headers: &[(&str, &str)],
) -> String {
    let initiated = send(
        router,
        "POST",
        &format!("/{bucket}/{key}?uploads"),
        headers,
        Vec::new(),
    )
    .await;
    assert_eq!(
        initiated.status, 200,
        "an initiation must answer HTTP 200, got {} with {}",
        initiated.status,
        initiated.text()
    );
    initiated
        .element("UploadId")
        .expect("an initiation must report an UploadId")
}

/// `PUT /<bucket>/<key>?partNumber=<n>&uploadId=<id>` — `UploadPart`, answering what the part
/// write recorded.
async fn write_part(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    body: &[u8],
) -> Answer {
    let uploaded = send(
        router,
        "PUT",
        &format!("/{bucket}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPart"),
        &[],
        body.to_vec(),
    )
    .await;
    assert_eq!(
        uploaded.status, 200,
        "uploading part {part_number} must answer HTTP 200, got {} with {}",
        uploaded.status,
        uploaded.text()
    );
    uploaded
}

/// The same part write, answering the entity tag the store recorded for the part.
async fn upload_part(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    body: &[u8],
) -> String {
    write_part(router, bucket, key, upload_id, part_number, body)
        .await
        .header("etag")
        .expect("a part upload must report an ETag header")
}

/// `GET /<bucket>/<key>?part&partNumber=<n>&uploadId=<id>` — `GetPart`. The `part` literal is
/// the one the model binds this operation under
/// (`smithy_query(query="operation",operation="GetPart")` reports
/// `uri: /{Bucket}/{Key+}?part`), which is what distinguishes it from a read of the object at
/// the same address.
async fn get_part(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    upload_id: &str,
    part_number: &str,
    headers: &[(&str, &str)],
) -> Answer {
    send(
        router,
        "GET",
        &format!("/{bucket}/{key}?part&partNumber={part_number}&uploadId={upload_id}"),
        headers,
        Vec::new(),
    )
    .await
}

/// `GET /<bucket>/<key>?uploadId=<id>&x-id=ListParts` — `ListParts`, the other read of an
/// in-progress upload, used here to show that a part read changes nothing.
async fn list_parts(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    upload_id: &str,
) -> Answer {
    send(
        router,
        "GET",
        &format!("/{bucket}/{key}?uploadId={upload_id}&x-id=ListParts"),
        &[],
        Vec::new(),
    )
    .await
}

/// One part a completion's list names: its number, the entity tag the part upload answered,
/// and the per-part checksum element the list carries for it as `(element name, value)` —
/// `None` for a part the list states no checksum of.
type NamedPart = (i32, String, Option<(String, String)>);

/// One row of the range table: the case name, the part the read addresses, that part's bytes,
/// the `Range` header as sent, and the span of the part it selects.
type RangeRow<'a> = (&'a str, i32, &'a Vec<u8>, String, (usize, usize));

/// `POST /<bucket>/<key>?uploadId=<id>` — `CompleteMultipartUpload` over the parts given, each
/// named by its number, the entity tag its upload answered and, where the upload was
/// initiated under a checksum algorithm, that part's own digest in the element the algorithm
/// names.
async fn complete(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    upload_id: &str,
    parts: &[NamedPart],
) -> Answer {
    let mut payload = String::from("<CompleteMultipartUpload>");
    for (part_number, etag, checksum) in parts {
        payload.push_str(&format!(
            "<Part><PartNumber>{part_number}</PartNumber><ETag>{etag}</ETag>"
        ));
        if let Some((element, value)) = checksum {
            payload.push_str(&format!("<{element}>{value}</{element}>"));
        }
        payload.push_str("</Part>");
    }
    payload.push_str("</CompleteMultipartUpload>");
    send(
        router,
        "POST",
        &format!("/{bucket}/{key}?uploadId={upload_id}"),
        &[("content-type", "application/xml")],
        payload.into_bytes(),
    )
    .await
}

/// The entity tag S3 reports for one part: the MD5 of that part's own bytes, lowercase hex,
/// inside the double quotes S3 wraps a tag in ("entity tag returned when the part was
/// uploaded", `Part$ETag`). Computed here from the bytes rather than read back out of the
/// emulator.
fn part_etag(body: &[u8]) -> String {
    format!("\"{}\"", hex::encode(Md5::digest(body)))
}

/// `length` bytes from a fixed seed, so a part is large and byte-varied without anything
/// random: a 32-bit LCG (the "ANSI C" multiplier and increment), taking the high byte of each
/// step.
fn filler(length: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as u8
        })
        .collect()
}

/// One row of the part table: the case name, the number the part is uploaded under, and the
/// bytes it carries.
struct PartCase {
    case: &'static str,
    part_number: i32,
    body: Vec<u8>,
}

/// The part table. The rows differ along what the rule generalises over — the SIZE of the part
/// (one byte, a short sentence, 64 KiB), WHAT it holds (text, every byte value, bytes that are
/// not UTF-8 at all) and the part NUMBER (both published bounds and numbers with gaps between
/// them, uploaded deliberately out of ascending order).
fn part_cases() -> Vec<PartCase> {
    vec![
        PartCase {
            case: "a short sentence under a middle number",
            part_number: 5,
            body: b"message digest".to_vec(),
        },
        PartCase {
            case: "one byte under the lowest part number there is",
            part_number: MIN_PART_NUMBER,
            body: b"a".to_vec(),
        },
        PartCase {
            case: "every byte value, which is not UTF-8 at all",
            part_number: 3,
            body: (0u8..=255).collect(),
        },
        PartCase {
            case: "64 KiB under the published maximum part number",
            part_number: MAX_PART_NUMBER,
            body: filler(64 * 1024, 7),
        },
    ]
}

/// Assert that `answer` carries `expected` as the whole of the part, with the headers a
/// whole-part read reports.
fn assert_serves_the_whole_part(answer: &Answer, case: &str, expected: &[u8], status: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200, got {} with body {:?}",
        answer.status,
        answer.text()
    );
    assert!(
        answer.body == expected,
        "case {case:?}: expected the part's {} recorded bytes, got {} bytes",
        expected.len(),
        answer.body.len()
    );
    assert_eq!(
        answer.header("content-length").as_deref(),
        Some(expected.len().to_string().as_str()),
        "case {case:?}: expected Content-Length {}, got {:?}",
        expected.len(),
        answer.header("content-length")
    );
    assert_eq!(
        answer.header("etag").as_deref(),
        Some(part_etag(expected).as_str()),
        "case {case:?}: expected the part's own entity tag {:?}, got {:?}",
        part_etag(expected),
        answer.header("etag")
    );
    assert_eq!(
        answer.header("x-amz-multipart-upload-status").as_deref(),
        Some(status),
        "case {case:?}: expected the upload status {status:?}, got {:?}",
        answer.header("x-amz-multipart-upload-status")
    );
    assert_eq!(
        answer.header("accept-ranges").as_deref(),
        Some("bytes"),
        "case {case:?}: a part read advertises the byte range unit, got {:?}",
        answer.header("accept-ranges")
    );
    assert_eq!(
        answer.header("content-range"),
        None,
        "case {case:?}: a whole-part read returns no portion, so it reports no \
         Content-Range, got {:?}",
        answer.header("content-range")
    );
}

#[tokio::test]
async fn a_part_read_serves_the_recorded_part_of_an_upload_in_progress() {
    let router = router();
    let bucket = "multipart-part-read-bucket";
    create_bucket(&router, bucket).await;
    let key = "nested/path/assembled.bin";
    let upload_id = initiate(&router, bucket, key, &[]).await;

    let cases = part_cases();
    for case in &cases {
        let etag = upload_part(
            &router,
            bucket,
            key,
            &upload_id,
            case.part_number,
            &case.body,
        )
        .await;
        assert_eq!(
            etag,
            part_etag(&case.body),
            "case {:?}: the part write must answer the MD5 of the bytes it stored",
            case.case
        );
    }

    // Every recorded part is readable by its number, and the read reports the state the
    // upload is really in.
    for case in &cases {
        let answer = get_part(
            &router,
            bucket,
            key,
            &upload_id,
            &case.part_number.to_string(),
            &[],
        )
        .await;
        assert_serves_the_whole_part(&answer, case.case, &case.body, IN_PROGRESS);

        // A read is a read: the second one answers exactly what the first did.
        let again = get_part(
            &router,
            bucket,
            key,
            &upload_id,
            &case.part_number.to_string(),
            &[],
        )
        .await;
        assert!(
            again.body == answer.body,
            "case {:?}: a part read must not change what a later caller sees",
            case.case
        );
        assert_eq!(
            again.header("etag"),
            answer.header("etag"),
            "case {:?}: two reads of one part must report the same entity tag",
            case.case
        );
    }

    // And the upload still holds every part it held: a part read records nothing and
    // consumes nothing.
    let listed = list_parts(&router, bucket, key, &upload_id).await;
    for case in &cases {
        assert!(
            listed
                .text()
                .contains(&format!("<PartNumber>{}</PartNumber>", case.part_number)),
            "case {:?}: the upload must still report the part after the reads, got {}",
            case.case,
            listed.text()
        );
    }
}

#[tokio::test]
async fn a_completed_uploads_parts_stay_readable_by_their_own_numbers() {
    let router = router();
    let bucket = "multipart-part-read-completed";
    create_bucket(&router, bucket).await;

    // One upload per shape a completed upload can have: a single part, which is the whole
    // object, and several parts, where each part is a stretch of the object at the offset the
    // assembly put it. "Part size: 5 MiB to 5 GiB. There is no minimum size limit on the last
    // part" (Amazon S3 User Guide, *Amazon S3 multipart upload limits*), so every part but the
    // last carries that floor.
    let single: Vec<Vec<u8>> = vec![b"one part, whole object".to_vec()];
    let several: Vec<Vec<u8>> = vec![
        filler(MIN_MULTIPART_PART_BYTES, 3),
        filler(MIN_MULTIPART_PART_BYTES + 17, 5),
        b"the last part, which has no floor".to_vec(),
    ];
    let uploads: Vec<(&str, &str, &Vec<Vec<u8>>)> = vec![
        ("one part", "completed/single.bin", &single),
        ("three parts", "completed/several.bin", &several),
    ];

    for (case, key, parts) in uploads {
        let upload_id = initiate(&router, bucket, key, &[]).await;
        let mut named: Vec<NamedPart> = Vec::new();
        for (position, body) in parts.iter().enumerate() {
            let part_number = i32::try_from(position).expect("a part number fits") + 1;
            let etag = upload_part(&router, bucket, key, &upload_id, part_number, body).await;
            named.push((part_number, etag, None));
        }
        let completed = complete(&router, bucket, key, &upload_id, &named).await;
        assert_eq!(
            completed.status, 200,
            "case {case:?}: the completion must answer HTTP 200, got {} with body {:?}",
            completed.status,
            completed.text()
        );

        // Each part is still addressable by its own number, and answers ITS bytes — which is
        // what the offsets of the assembly are: part 2 is not the start of the object.
        for (position, body) in parts.iter().enumerate() {
            let part_number = i32::try_from(position).expect("a part number fits") + 1;
            let answer = get_part(
                &router,
                bucket,
                key,
                &upload_id,
                &part_number.to_string(),
                &[],
            )
            .await;
            assert_serves_the_whole_part(
                &answer,
                &format!("{case}: part {part_number}"),
                body,
                COMPLETED,
            );

            // A range is read against THAT part: the first byte of each part is its own
            // first byte, not the object's.
            let ranged = get_part(
                &router,
                bucket,
                key,
                &upload_id,
                &part_number.to_string(),
                &[("range", "bytes=0-0")],
            )
            .await;
            assert_eq!(
                ranged.status, 206,
                "case {case:?} part {part_number}: a partial read answers HTTP 206, got {} \
                 with body {:?}",
                ranged.status,
                ranged.text()
            );
            assert_eq!(
                ranged.body,
                vec![body[0]],
                "case {case:?} part {part_number}: expected the part's own first byte"
            );
            assert_eq!(
                ranged.header("content-range").as_deref(),
                Some(format!("bytes 0-0/{}", body.len()).as_str()),
                "case {case:?} part {part_number}: Content-Range states the portion against \
                 the part's own length, got {:?}",
                ranged.header("content-range")
            );
        }

        // "The part number exceeds the number of parts in the completed object"
        // (`NoSuchPart`): a number past the assembly names no part of it.
        let past = i32::try_from(parts.len()).expect("a part count fits") + 1;
        let answer = get_part(&router, bucket, key, &upload_id, &past.to_string(), &[]).await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: a part number past the assembly is 404, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            "NoSuchPart",
            "case {case:?}: expected NoSuchPart, got {:?}",
            answer.error_code()
        );

        // And the object the completion wrote is the parts concatenated in ascending
        // part-number order: the part reads changed nothing about it.
        let object = send(&router, "GET", &format!("/{bucket}/{key}"), &[], Vec::new()).await;
        assert_eq!(
            object.status, 200,
            "case {case:?}: the completed object must be readable, got {} with body {:?}",
            object.status,
            object.text()
        );
        let assembled: Vec<u8> = parts.concat();
        assert!(
            object.body == assembled,
            "case {case:?}: the completed object must hold the parts in ascending \
             part-number order, got {} of {} bytes",
            object.body.len(),
            assembled.len()
        );
    }
}

#[tokio::test]
async fn a_completed_uploads_parts_are_barred_by_the_storage_class_they_are_stored_in() {
    let router = router();
    let bucket = "multipart-part-read-classes";
    create_bucket(&router, bucket).await;

    // "For completed multipart uploads, GetPart does not support retrieving a part from an
    // object that is stored in the S3 Glacier Flexible Retrieval storage class, the S3 Glacier
    // Deep Archive storage class, or the S3 Intelligent-Tiering storage class. Such requests
    // will return an InvalidObjectState error" (`GetPart`'s own documentation) — the three
    // classes that note names, each spelled as `StorageClass` spells it, beside two classes it
    // does not name, which a part read of a completed upload is served from.
    //
    // (the class the upload is stored in, whether a completed upload's part is served)
    let rows: &[(&str, bool)] = &[
        ("GLACIER", false),
        ("DEEP_ARCHIVE", false),
        ("INTELLIGENT_TIERING", false),
        ("STANDARD", true),
        ("STANDARD_IA", true),
    ];
    for (class, served) in rows {
        let key = format!("classes/{class}.bin");
        let body = format!("the part stored in {class}").into_bytes();
        let upload_id = initiate(&router, bucket, &key, &[("x-amz-storage-class", class)]).await;
        let etag = upload_part(&router, bucket, &key, &upload_id, 1, &body).await;

        // While the upload is IN PROGRESS the bar does not apply: the note is about a part of
        // a completed upload, whose bytes are the object's.
        let in_progress = get_part(&router, bucket, &key, &upload_id, "1", &[]).await;
        assert_serves_the_whole_part(
            &in_progress,
            &format!("{class}: in progress"),
            &body,
            IN_PROGRESS,
        );
        assert_eq!(
            in_progress.header("x-amz-storage-class").as_deref(),
            Some(*class),
            "case {class:?}: the read reports the class the part is stored in, got {:?}",
            in_progress.header("x-amz-storage-class")
        );

        let completed = complete(&router, bucket, &key, &upload_id, &[(1, etag, None)]).await;
        assert_eq!(
            completed.status, 200,
            "case {class:?}: the completion must answer HTTP 200, got {} with body {:?}",
            completed.status,
            completed.text()
        );

        let answer = get_part(&router, bucket, &key, &upload_id, "1", &[]).await;
        match served {
            true => assert_serves_the_whole_part(
                &answer,
                &format!("{class}: completed"),
                &body,
                COMPLETED,
            ),
            false => {
                assert_eq!(
                    answer.status, 403,
                    "case {class:?}: expected HTTP 403, got {} with body {:?}",
                    answer.status,
                    answer.text()
                );
                assert_eq!(
                    answer.error_code(),
                    "InvalidObjectState",
                    "case {class:?}: expected InvalidObjectState, got {:?}",
                    answer.error_code()
                );
            }
        }
    }
}

#[tokio::test]
async fn a_part_stored_under_a_customer_provided_key_is_not_served() {
    let router = router();
    // SSE-C is served by this emulator only where the bucket's default encryption
    // configuration permits that type, which is what this helper stands up — reused from the
    // suite that pins the customer-key rules rather than kept as a second copy of it.
    let bucket = "multipart-part-read-sse-c";
    crate::object_customer_key_encryption::bucket_permitting_customer_keys(&router, bucket).await;
    let key = "sse-c/part.bin";
    let body = b"the bytes a customer-provided key seals".to_vec();

    // The three headers a request presenting its own key carries: the algorithm, the key, and
    // "the 128-bit MD5 digest of the encryption key according to RFC 1321"
    // (`CreateMultipartUploadRequest$SSECustomerKeyMD5`).
    let material: Vec<u8> = (0..32_u8).map(|index| index.wrapping_mul(29)).collect();
    let material = base64::encode(&material);
    let digest = base64::encode(Md5::digest(
        base64::decode(&material).expect("the key is base64"),
    ));
    let presenting: Vec<(&str, &str)> = vec![
        (
            "x-amz-server-side-encryption-customer-algorithm",
            "AES256",
        ),
        ("x-amz-server-side-encryption-customer-key", &material),
        ("x-amz-server-side-encryption-customer-key-md5", &digest),
    ];

    let upload_id = initiate(&router, bucket, key, &presenting).await;
    let uploaded = send(
        &router,
        "PUT",
        &format!("/{bucket}/{key}?partNumber=1&uploadId={upload_id}&x-id=UploadPart"),
        &presenting,
        body.clone(),
    )
    .await;
    assert_eq!(
        uploaded.status, 200,
        "the part under the upload's own key must be stored first, got {} with body {:?}",
        uploaded.status,
        uploaded.text()
    );
    let etag = uploaded
        .header("etag")
        .expect("a part upload must report an ETag header");

    // "Server-side encryption with customer-provided keys (SSE-C) is not supported for
    // GetPart" (`GetPart`'s own documentation), and the operation binds no member a key could
    // arrive on — so such a part is never served, in either upload state. A read that
    // PRESENTS the headers anyway is refused too: they are write-only on a read of this
    // service.
    for status in [IN_PROGRESS, COMPLETED] {
        if status == COMPLETED {
            // The completion presents the upload's own key, as every call of an upload
            // initiated under one must ("this must be the same encryption key specified in
            // the initiate multipart upload request").
            let completed = send(
                &router,
                "POST",
                &format!("/{bucket}/{key}?uploadId={upload_id}"),
                &[
                    presenting[0],
                    presenting[1],
                    presenting[2],
                    ("content-type", "application/xml"),
                ],
                format!(
                    "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                     <ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
                )
                .into_bytes(),
            )
            .await;
            assert_eq!(
                completed.status, 200,
                "the completion must answer HTTP 200, got {} with body {:?}",
                completed.status,
                completed.text()
            );
        }
        for (case, headers) in [
            ("presenting no key", Vec::new()),
            ("presenting the upload's own key", presenting.clone()),
        ] {
            let answer = get_part(&router, bucket, key, &upload_id, "1", &headers).await;
            assert_eq!(
                answer.status, 400,
                "case {status}/{case:?}: expected HTTP 400, got {} with body {:?}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                answer.error_code(),
                "InvalidRequest",
                "case {status}/{case:?}: expected InvalidRequest, got {:?}",
                answer.error_code()
            );
            assert!(
                answer.body != body,
                "case {status}/{case:?}: the sealed bytes must not reach the caller"
            );
        }
    }
}

#[tokio::test]
async fn a_part_read_is_not_served_for_a_directory_bucket() {
    let router = router();
    // "GetPart is only supported for Amazon S3 general purpose buckets. It is not supported
    // for … S3 directory buckets" (`GetPart`'s own documentation), so the call is refused for
    // the bucket's KIND — whatever the rest of the address says, and whether or not that
    // bucket has an upload in progress. A directory bucket is one created in a zone:
    // "the location type is Availability Zone or Local Zone" (`LocationInfo`), of the Region
    // whose endpoint the create reached.
    let bucket = "multipart-part-read--use1-az4--x-s3";
    let created = send(
        &router,
        "PUT",
        &format!("/{bucket}"),
        &[("content-type", "application/xml")],
        "<CreateBucketConfiguration><Location><Type>AvailabilityZone</Type>\
         <Name>use1-az4</Name></Location><Bucket><Type>Directory</Type>\
         <DataRedundancy>SingleAvailabilityZone</DataRedundancy></Bucket>\
         </CreateBucketConfiguration>"
            .as_bytes()
            .to_vec(),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the directory bucket must be created first, got {} with body {:?}",
        created.status,
        created.text()
    );

    // One row per part number form, so the refusal is about the BUCKET rather than about the
    // part the request named.
    for part_number in ["1", "7", MAX_PART_NUMBER.to_string().as_str()] {
        let answer = get_part(
            &router,
            bucket,
            "zonal/part.bin",
            "any-upload-id",
            part_number,
            &[],
        )
        .await;
        assert_eq!(
            answer.status, 501,
            "case {part_number:?}: expected HTTP 501, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            "NotImplemented",
            "case {part_number:?}: expected NotImplemented, got {:?}",
            answer.error_code()
        );
    }
}

#[tokio::test]
async fn a_range_narrows_a_part_read_to_a_stretch_of_that_part() {
    let router = router();
    let bucket = "multipart-part-range-bucket";
    create_bucket(&router, bucket).await;
    let key = "ranged/part.bin";

    // Two parts of different lengths, so a range is judged against THE PART the read
    // addresses rather than against the object or the first part.
    let first: Vec<u8> = b"0123456789abcdef".to_vec();
    let second: Vec<u8> = filler(4096, 11);
    let upload_id = initiate(&router, bucket, key, &[]).await;
    upload_part(&router, bucket, key, &upload_id, 1, &first).await;
    upload_part(&router, bucket, key, &upload_id, 2, &second).await;

    // (case, the part addressed, its bytes, the Range header, the span it selects)
    let served: Vec<RangeRow> = vec![
        ("the first byte alone", 1, &first, "bytes=0-0".into(), (0, 0)),
        ("a span inside the part", 1, &first, "bytes=2-5".into(), (2, 5)),
        (
            "the whole part stated as a span",
            1,
            &first,
            format!("bytes=0-{}", first.len() - 1),
            (0, first.len() - 1),
        ),
        (
            "an open-ended range to the end of the part",
            1,
            &first,
            "bytes=11-".into(),
            (11, first.len() - 1),
        ),
        (
            "a suffix range",
            1,
            &first,
            "bytes=-4".into(),
            (first.len() - 4, first.len() - 1),
        ),
        (
            "a last byte past the end, clamped to the part",
            1,
            &first,
            format!("bytes=3-{}", first.len() + 100),
            (3, first.len() - 1),
        ),
        (
            "a span of the SECOND part, which is longer than the first",
            2,
            &second,
            "bytes=1000-1003".into(),
            (1000, 1003),
        ),
        (
            "the last byte of the second part",
            2,
            &second,
            format!("bytes={}-", second.len() - 1),
            (second.len() - 1, second.len() - 1),
        ),
    ];
    for (case, part_number, part, header, (from, to)) in &served {
        let answer = get_part(
            &router,
            bucket,
            key,
            &upload_id,
            &part_number.to_string(),
            &[("range", header.as_str())],
        )
        .await;
        assert_eq!(
            answer.status, 206,
            "case {case:?}: a partial read answers HTTP 206, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert!(
            answer.body == part[*from..=*to],
            "case {case:?}: expected the bytes {from}..={to} of the part, got {} bytes",
            answer.body.len()
        );
        assert_eq!(
            answer.header("content-range").as_deref(),
            Some(format!("bytes {from}-{to}/{}", part.len()).as_str()),
            "case {case:?}: Content-Range states the portion against the PART's own length, \
             got {:?}",
            answer.header("content-range")
        );
        assert_eq!(
            answer.header("content-length").as_deref(),
            Some((to - from + 1).to_string().as_str()),
            "case {case:?}: Content-Length is the length of the stretch served, got {:?}",
            answer.header("content-length")
        );
        // The tag names the PART, not the stretch: it is the tag of the whole part either
        // way.
        assert_eq!(
            answer.header("etag").as_deref(),
            Some(part_etag(part).as_str()),
            "case {case:?}: expected the part's own entity tag, got {:?}",
            answer.header("etag")
        );
    }

    // A range asking for bytes the PART does not have is the one range condition HTTP
    // refuses, judged against that part's length — so a range inside the OBJECT but outside
    // the addressed part is refused too.
    let refused: Vec<(&str, i32, String)> = vec![
        (
            "a first byte at the end of the part",
            1,
            format!("bytes={}-", first.len()),
        ),
        (
            "a span wholly past the part",
            1,
            format!("bytes={}-{}", first.len() + 1, first.len() + 10),
        ),
        ("a zero-length suffix", 1, "bytes=-0".into()),
        (
            "a span inside the object but past the addressed part",
            1,
            format!("bytes={}-{}", first.len(), first.len() + 3),
        ),
    ];
    for (case, part_number, header) in &refused {
        let answer = get_part(
            &router,
            bucket,
            key,
            &upload_id,
            &part_number.to_string(),
            &[("range", header.as_str())],
        )
        .await;
        assert_eq!(
            answer.status, 416,
            "case {case:?}: expected HTTP 416, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            "InvalidRange",
            "case {case:?}: expected InvalidRange, got {:?}",
            answer.error_code()
        );
    }
}

#[tokio::test]
async fn the_parts_checksum_is_reported_only_to_a_read_that_enabled_the_mode() {
    let router = router();
    let bucket = "multipart-part-checksum-read";
    create_bucket(&router, bucket).await;

    // One row per algorithm the rows exercise, each with the member its digest is reported
    // in: the header name is `x-amz-checksum-` followed by the algorithm in lowercase, which
    // is what every `Checksum*` member of this model binds
    // (`smithy_query(query="operation",operation="GetPart")`).
    let rows: &[(&str, &str)] = &[
        ("SHA256", "x-amz-checksum-sha256"),
        ("CRC32", "x-amz-checksum-crc32"),
    ];
    for (algorithm, header) in rows {
        let key = format!("checksummed/{algorithm}.bin");
        let body = filler(2048, 23);
        let upload_id = initiate(
            &router,
            bucket,
            &key,
            &[("x-amz-checksum-algorithm", algorithm)],
        )
        .await;
        // The digest the part write itself answered for these bytes, so what the read is
        // judged against is the value the WRITE recorded rather than one computed twice here.
        let written = write_part(&router, bucket, &key, &upload_id, 1, &body).await;
        let etag = written
            .header("etag")
            .expect("a part upload must report an ETag header");
        let expected = written
            .header(header)
            .unwrap_or_else(|| panic!("case {algorithm:?}: the part write must report {header}"));
        assert!(
            !expected.is_empty() && base64::decode(&expected).is_ok(),
            "case {algorithm:?}: the recorded digest must be a Base64 value, got {expected:?}"
        );

        // The upload stays in one state per pass: in progress first, then completed, where
        // the part data "is immutable, and the full object exists" and the same digest is
        // still what describes the part's bytes.
        for status in [IN_PROGRESS, COMPLETED] {
            if status == COMPLETED {
                let completed = complete(
                    &router,
                    bucket,
                    &key,
                    &upload_id,
                    &[(
                        1,
                        etag.clone(),
                        Some((format!("Checksum{algorithm}"), expected.clone())),
                    )],
                )
                .await;
                assert_eq!(
                    completed.status, 200,
                    "case {algorithm:?}: the completion must answer HTTP 200, got {} with \
                     body {:?}",
                    completed.status,
                    completed.text()
                );
            }

            // Without the mode, no checksum is reported at all.
            let plain = get_part(&router, bucket, &key, &upload_id, "1", &[]).await;
            assert_eq!(
                plain.status, 200,
                "case {algorithm:?}/{status}: expected HTTP 200, got {} with body {:?}",
                plain.status,
                plain.text()
            );
            assert_eq!(
                plain.header(header),
                None,
                "case {algorithm:?}/{status}: a read that did not enable the mode reports no \
                 checksum, got {:?}",
                plain.header(header)
            );

            // With it, the digest recorded for the part — in that member and in no other.
            let enabled = get_part(
                &router,
                bucket,
                &key,
                &upload_id,
                "1",
                &[("x-amz-checksum-mode", "ENABLED")],
            )
            .await;
            assert_eq!(
                enabled.status, 200,
                "case {algorithm:?}/{status}: expected HTTP 200, got {} with body {:?}",
                enabled.status,
                enabled.text()
            );
            assert_eq!(
                enabled.header(header).as_deref(),
                Some(expected.as_str()),
                "case {algorithm:?}/{status}: expected {header} = {expected:?}, got {:?}",
                enabled.header(header)
            );
            for (other, other_header) in rows.iter().filter(|(other, _)| other != algorithm) {
                assert_eq!(
                    enabled.header(other_header),
                    None,
                    "case {algorithm:?}/{status}: a part carries ONE algorithm's digest, so \
                     {other:?}'s member must be absent, got {:?}",
                    enabled.header(other_header)
                );
            }

            // A read narrowed to a stretch of the part advertises no digest: these values
            // describe the whole part, not the bytes such a response carries.
            let narrowed = get_part(
                &router,
                bucket,
                &key,
                &upload_id,
                "1",
                &[("x-amz-checksum-mode", "ENABLED"), ("range", "bytes=0-9")],
            )
            .await;
            assert_eq!(
                narrowed.status, 206,
                "case {algorithm:?}/{status}: a partial read answers HTTP 206, got {} with \
                 body {:?}",
                narrowed.status,
                narrowed.text()
            );
            assert_eq!(
                narrowed.header(header),
                None,
                "case {algorithm:?}/{status}: a narrowed read reports no checksum of the \
                 whole part, got {:?}",
                narrowed.header(header)
            );
        }
    }
}

#[tokio::test]
async fn an_address_that_names_no_part_is_refused() {
    let router = router();
    let bucket = "multipart-part-read-refusals";
    create_bucket(&router, bucket).await;
    let key = "refused/part.bin";
    let body = b"the part that is there".to_vec();
    let upload_id = initiate(&router, bucket, key, &[]).await;
    upload_part(&router, bucket, key, &upload_id, 1, &body).await;

    // An upload that was ABORTED holds no part at all afterwards, and neither does an id
    // nothing minted.
    let aborted_key = "refused/aborted.bin";
    let aborted_id = initiate(&router, bucket, aborted_key, &[]).await;
    upload_part(&router, bucket, aborted_key, &aborted_id, 1, &body).await;
    let abort = send(
        &router,
        "DELETE",
        &format!("/{bucket}/{aborted_key}?uploadId={aborted_id}"),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        abort.status, 204,
        "the upload must be abortable, got {} with body {:?}",
        abort.status,
        abort.text()
    );

    // (case, bucket, key, upload id, part number as sent, expected status, expected code)
    let rows: Vec<(&str, String, String, String, String, u16, &str)> = vec![
        (
            "an upload id nothing minted",
            bucket.to_string(),
            key.to_string(),
            "not-an-upload-id".to_string(),
            "1".to_string(),
            404,
            "NoSuchUpload",
        ),
        (
            "the upload id named under another key",
            bucket.to_string(),
            "refused/another.bin".to_string(),
            upload_id.clone(),
            "1".to_string(),
            404,
            "NoSuchUpload",
        ),
        (
            "an upload that was aborted",
            bucket.to_string(),
            aborted_key.to_string(),
            aborted_id.clone(),
            "1".to_string(),
            404,
            "NoSuchUpload",
        ),
        (
            "a part number nothing uploaded",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            "2".to_string(),
            404,
            "NoSuchPart",
        ),
        (
            "the highest part number there is, which nothing uploaded",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            MAX_PART_NUMBER.to_string(),
            404,
            "NoSuchPart",
        ),
        (
            "a part number below the published range",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            "0".to_string(),
            400,
            "InvalidArgument",
        ),
        (
            "a negative part number",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            "-1".to_string(),
            400,
            "InvalidArgument",
        ),
        (
            "a part number above the published range",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            (MAX_PART_NUMBER + 1).to_string(),
            400,
            "InvalidArgument",
        ),
        (
            "a part number that is no integer at all",
            bucket.to_string(),
            key.to_string(),
            upload_id.clone(),
            "first".to_string(),
            400,
            "InvalidArgument",
        ),
        (
            "a bucket this emulator does not hold",
            "no-such-bucket-at-all".to_string(),
            key.to_string(),
            upload_id.clone(),
            "1".to_string(),
            404,
            "NoSuchBucket",
        ),
    ];
    for (case, bucket, key, upload, part_number, status, code) in &rows {
        let answer = get_part(&router, bucket, key, upload, part_number, &[]).await;
        assert_eq!(
            answer.status, *status,
            "case {case:?}: expected HTTP {status}, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.error_code(),
            *code,
            "case {case:?}: expected the code {code:?}, got {:?} in {:?}",
            answer.error_code(),
            answer.text()
        );
    }

    // An expected bucket owner that is not this emulator's account: "the request fails with
    // the HTTP status code 403 Forbidden (access denied)" (`$ExpectedBucketOwner`).
    let foreign = get_part(
        &router,
        bucket,
        key,
        &upload_id,
        "1",
        &[("x-amz-expected-bucket-owner", "999988887777")],
    )
    .await;
    assert_eq!(
        foreign.status, 403,
        "case \"a foreign expected bucket owner\": expected HTTP 403, got {} with body {:?}",
        foreign.status,
        foreign.text()
    );
    assert_eq!(
        foreign.error_code(),
        "AccessDenied",
        "case \"a foreign expected bucket owner\": expected AccessDenied, got {:?}",
        foreign.error_code()
    );

    // The emulator's own account id is accepted, so the 403 above is about the MISMATCH and
    // not about the header being present.
    let owned = get_part(
        &router,
        bucket,
        key,
        &upload_id,
        "1",
        &[("x-amz-expected-bucket-owner", engine::emulator_account_id())],
    )
    .await;
    assert_serves_the_whole_part(
        &owned,
        "the emulator's own account as expected owner",
        &body,
        IN_PROGRESS,
    );

    // And every refusal above left the upload exactly as it was: the part it holds is still
    // readable.
    let served = get_part(&router, bucket, key, &upload_id, "1", &[]).await;
    assert_serves_the_whole_part(&served, "the part that is there", &body, IN_PROGRESS);
}
