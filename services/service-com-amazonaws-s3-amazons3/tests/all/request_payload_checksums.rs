// SPDX-License-Identifier: CC0-1.0

//! The integrity value a request declares over its own PAYLOAD, on the operations whose model
//! says that value describes the payload.
//!
//! Every assertion drives a real HTTP request through the router — the harness is the one
//! [`super::bucket_lifecycle`], [`super::object_and_tagging_roundtrip`] and
//! [`super::object_restore`] already own — so what is pinned is the wire behaviour (status,
//! error code, `<Message>`, and what the store holds afterwards) rather than any handler's
//! internals.
//!
//! The rule under test, asserted over a SET of operations, algorithms and payloads rather than
//! one request:
//!
//! > An operation the model marks `httpChecksum { requestAlgorithmMember }` takes the client's
//! > digest OF THE REQUEST PAYLOAD, so a declared `x-amz-checksum-*` or `Content-MD5` value
//! > that is not the digest of the body received is refused — `BadDigest` (400) naming the
//! > algorithm, `InvalidDigest` (400) for a `Content-MD5` that is no digest at all,
//! > `InvalidRequest` (400) for an `x-amz-checksum-*` value that is no digest at all — and the
//! > call is not carried out; an algorithm named with no value for it is `InvalidRequest`
//! > (400); and a value that IS the digest is served.
//!
//! Its sources: `smithy_query(query="operation",operation="DeleteObjects")` reports
//! `httpChecksum: {requestAlgorithmMember: "ChecksumAlgorithm", requestChecksumRequired:
//! true}`, and the member's own documentation states "when you send this header, there must be
//! a corresponding `x-amz-checksum` or `x-amz-trailer` header sent. Otherwise, Amazon S3 fails
//! the request with the HTTP status code 400 Bad Request". The Object Lock half comes from
//! `PutObjectRequest$ContentMD5`: "the `Content-MD5` or `x-amz-sdk-checksum-algorithm` header
//! is required for any request to upload an object with a retention period configured using
//! Amazon S3 Object Lock".
//!
//! The rows differ along what the rule generalises over: the OPERATION the value travels on
//! (four of them, three of which the report that prompted this suite never named), the
//! ALGORITHM (all ten the model publishes, over both digest widths), HOW the value fails (the
//! digest of other bytes, a value that is not Base64, a value of the wrong width), and WHERE
//! the value is declared (an up-front header, and the trailer of a framed body). The boundary
//! of the rule is pinned too: an operation the model marks with no such trait is served with
//! these headers untouched, because there they describe no request body.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_s3_amazons3::state::{content_md5, full_object_checksum};

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_legal_hold::lock_enabled_bucket;

/// Every value the model's `ChecksumAlgorithm` enum publishes
/// (`smithy_query(query="shape",shape="com.amazonaws.s3#ChecksumAlgorithm",
/// model_path="services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json")`
/// reports exactly these ten), each of which binds its own `x-amz-checksum-*` header.
const CHECKSUM_ALGORITHMS: [&str; 10] = [
    "CRC32",
    "CRC32C",
    "CRC64NVME",
    "SHA1",
    "SHA256",
    "SHA512",
    "MD5",
    "XXHASH64",
    "XXHASH3",
    "XXHASH128",
];

/// The header a request names the algorithm of its request checksum in
/// (`DeleteObjectsRequest$ChecksumAlgorithm` and its siblings bind
/// `x-amz-sdk-checksum-algorithm`).
const ALGORITHM_HEADER: &str = "x-amz-sdk-checksum-algorithm";

/// The codes S3 answers the three ways a declared value can fail, and the status all of them
/// carry (Amazon S3 API Reference, *Error responses*). Spelled out here rather than imported,
/// so a wording regression fails this suite.
const BAD_DIGEST: &str = "BadDigest";
/// See [`BAD_DIGEST`].
const INVALID_DIGEST: &str = "InvalidDigest";
/// See [`BAD_DIGEST`].
const INVALID_REQUEST: &str = "InvalidRequest";

/// The sentence S3 answers a `Content-MD5` that is not a Base64 128-bit digest at all with.
const INVALID_DIGEST_MESSAGE: &str = "The Content-MD5 you specified was invalid.";

/// The sentence it answers a well-formed `Content-MD5` that is not the payload's digest with.
const CONTENT_MD5_MISMATCH_MESSAGE: &str =
    "The Content-MD5 you specified did not match what we received.";

/// The sentence it answers a request that named a checksum algorithm and supplied no value
/// under it with.
const NO_CHECKSUM_FOR_THE_ALGORITHM_MESSAGE: &str =
    "x-amz-sdk-checksum-algorithm specified, but no corresponding x-amz-checksum-* or \
     x-amz-trailer headers were found.";

/// The sentence it answers an upload that configures an Object Lock retention period and
/// declares no integrity value with.
const OBJECT_LOCK_NEEDS_AN_INTEGRITY_CHECK_MESSAGE: &str =
    "Content-MD5 OR x-amz-checksum- HTTP header is required for Put Object requests with \
     Object Lock parameters";

/// The Base64 digest of `data` under the `ChecksumAlgorithm` value `algorithm`, as every
/// `Checksum*` header carries it.
///
/// Computed through the store's own helper, which is what the handler computes with — and
/// which [`super::request_integrity_headers`] pins against digests published outside this
/// process (RFC 1321 and FIPS 180-4 vectors), so the tables below rest on an outside
/// expectation rather than on the helper agreeing with itself. The AWS SDK's own checksum
/// crate implements only five of the ten algorithms this model publishes, so it cannot stand
/// in for a table that spans all of them.
fn digest_of(algorithm: &str, data: &[u8]) -> String {
    full_object_checksum(algorithm, data)
        .unwrap_or_else(|| panic!("the store must compute a {algorithm} checksum"))
}

/// The `x-amz-checksum-*` header one algorithm's digest arrives on: `x-amz-checksum-` followed
/// by the algorithm in lower case (`ChecksumCRC64NVME -> x-amz-checksum-crc64nvme`).
fn checksum_header(algorithm: &str) -> String {
    format!("x-amz-checksum-{}", algorithm.to_ascii_lowercase())
}

/// The same digest with its LAST BYTE dropped: still Base64, still the right alphabet, and a
/// width no digest of this algorithm has.
fn digest_one_byte_short(algorithm: &str, data: &[u8]) -> String {
    shortened(&digest_of(algorithm, data))
}

/// `digest` with its last byte dropped — see [`digest_one_byte_short`].
fn shortened(digest: &str) -> String {
    let decoded = aws_smithy_types::base64::decode(digest).expect("a checksum is Base64");
    aws_smithy_types::base64::encode(&decoded[..decoded.len() - 1])
}

/// The `Content-MD5` of `data`: the Base64 128-bit MD5 digest the header carries, through the
/// same helper the store computes it with (see [`digest_of`]).
fn content_md5_of(data: &[u8]) -> String {
    content_md5(data)
}

/// The bucket every row but the bucket-tagging ones addresses.
const BUCKET: &str = "request-payload-checksums";

/// The storage class an object must be in for a restore to act on it: "objects in the S3
/// Glacier Flexible Retrieval … storage class" (`RestoreObject`'s own documentation).
const ARCHIVED_CLASS: &str = "GLACIER";

/// One operation whose declared checksum covers its request payload.
///
/// Four of the thirty-two the model marks with the trait, chosen so the table spans what the
/// rule generalises over rather than one call: two the report that prompted this suite named
/// (the batch delete and the restore) and two it did not (an object's tag set and a bucket's),
/// over two methods and both address shapes (bucket-level and object-level).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// `POST /{Bucket}?delete` — `DeleteObjects`.
    DeleteObjects,
    /// `POST /{Bucket}/{Key+}?restore` — `RestoreObject`.
    RestoreObject,
    /// `PUT /{Bucket}/{Key+}?tagging` — `PutObjectTagging`.
    PutObjectTagging,
    /// `PUT /{Bucket}?tagging` — `PutBucketTagging`.
    PutBucketTagging,
}

/// What one row acts on: the bucket it addresses and the key (or keys) it names.
struct Scope {
    bucket: String,
    key: String,
    second: String,
}

/// The tag value a tag-set row writes, so an accepted call can be told from a refused one by
/// what the store holds afterwards.
const TAG_VALUE: &str = "ledger";

impl Call {
    /// The resources this call needs, created fresh for `label` so a refused call can be shown
    /// to have changed nothing.
    async fn prepare(self, router: &MultiServiceRouter, label: &str) -> Scope {
        let scope = Scope {
            bucket: match self {
                // A bucket of its own per row: the call writes the BUCKET's tag set, so the
                // "nothing changed" check is that the bucket still carries none.
                Self::PutBucketTagging => format!("request-checksum-tags-{label}"),
                _ => BUCKET.to_string(),
            },
            key: format!("{label}/first.bin"),
            second: format!("{label}/second.bin"),
        };
        if self == Self::PutBucketTagging {
            bucket(router, &scope.bucket).await;
            return scope;
        }
        let class: &[(&str, &str)] = match self {
            Self::RestoreObject => &[("x-amz-storage-class", ARCHIVED_CLASS)],
            _ => &[],
        };
        for key in [&scope.key, &scope.second] {
            let written = put_object(router, &scope.bucket, key, b"the stored bytes", class).await;
            assert_eq!(
                written.status, 200,
                "case {label:?}: {key} must be stored first, got {} with body {:?}",
                written.status,
                text(&written)
            );
        }
        scope
    }

    /// The request payload this call carries — the document whose digest the declared value is
    /// a statement about.
    fn payload(self, scope: &Scope) -> String {
        match self {
            Self::DeleteObjects => format!(
                "<Delete xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Object><Key>{}\
                 </Key></Object><Object><Key>{}</Key></Object></Delete>",
                scope.key, scope.second
            ),
            Self::RestoreObject => String::from(
                "<RestoreRequest xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                 <Days>1</Days></RestoreRequest>",
            ),
            Self::PutObjectTagging | Self::PutBucketTagging => format!(
                "<Tagging xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><TagSet><Tag>\
                 <Key>owner</Key><Value>{TAG_VALUE}</Value></Tag></TagSet></Tagging>"
            ),
        }
    }

    /// The method and address this call is made at.
    fn request_line(self, scope: &Scope) -> (&'static str, String) {
        match self {
            Self::DeleteObjects => ("POST", format!("/{}?delete", scope.bucket)),
            Self::RestoreObject => {
                ("POST", format!("/{}/{}?restore", scope.bucket, scope.key))
            }
            Self::PutObjectTagging => {
                ("PUT", format!("/{}/{}?tagging", scope.bucket, scope.key))
            }
            Self::PutBucketTagging => ("PUT", format!("/{}?tagging", scope.bucket)),
        }
    }

    /// Make the call against `scope`, carrying `headers`.
    async fn send(
        self,
        router: &MultiServiceRouter,
        scope: &Scope,
        headers: &[(&str, &str)],
    ) -> Answer {
        let (method, uri) = self.request_line(scope);
        send(router, method, &uri, headers, &self.payload(scope)).await
    }

    /// Whether the store holds exactly what it held before the call: nothing was deleted, no
    /// retrieval was started, and no tag set was recorded.
    async fn is_untouched(self, router: &MultiServiceRouter, scope: &Scope) -> bool {
        match self {
            Self::DeleteObjects => {
                let mut present = true;
                for key in [&scope.key, &scope.second] {
                    let read = get_object(router, &scope.bucket, key, "", &[]).await;
                    present &= read.status == 200;
                }
                present
            }
            Self::RestoreObject => head(router, &scope.bucket, &scope.key)
                .await
                .header("x-amz-restore")
                .is_none(),
            Self::PutObjectTagging => {
                let read = send(
                    router,
                    "GET",
                    &format!("/{}/{}?tagging", scope.bucket, scope.key),
                    &[],
                    "",
                )
                .await;
                !text(&read).contains(TAG_VALUE)
            }
            Self::PutBucketTagging => {
                let read =
                    send(router, "GET", &format!("/{}?tagging", scope.bucket), &[], "").await;
                read.status != 200 || !text(&read).contains(TAG_VALUE)
            }
        }
    }

    /// Whether the store holds what a SERVED call would have left: the keys gone, the
    /// retrieval started, the tag set recorded.
    async fn is_carried_out(self, router: &MultiServiceRouter, scope: &Scope) -> bool {
        match self {
            Self::DeleteObjects => {
                let mut gone = true;
                for key in [&scope.key, &scope.second] {
                    let read = get_object(router, &scope.bucket, key, "", &[]).await;
                    gone &= read.status == 404;
                }
                gone
            }
            Self::RestoreObject => head(router, &scope.bucket, &scope.key)
                .await
                .header("x-amz-restore")
                .is_some(),
            Self::PutObjectTagging | Self::PutBucketTagging => {
                !self.is_untouched(router, scope).await
            }
        }
    }
}

/// `HEAD /<bucket>/<key>` — how a client reads back whether a retrieval was started.
async fn head(router: &MultiServiceRouter, bucket_name: &str, key: &str) -> Answer {
    send(router, "HEAD", &format!("/{bucket_name}/{key}"), &[], "").await
}

/// Assert one refused call: the status, the code, the `<Message>`, and that the call was not
/// carried out.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    call: Call,
    scope: &Scope,
    refused: &Answer,
    code: &str,
    message: &str,
) {
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        refused.status,
        text(refused)
    );
    assert_eq!(
        refused.error_code(),
        code,
        "case {case:?}: expected the {code} code, got {:?} in body {:?}",
        refused.error_code(),
        text(refused)
    );
    assert_eq!(
        refused.error_message(),
        message,
        "case {case:?}: expected the message {message:?}, got {:?}",
        refused.error_message()
    );
    assert!(
        call.is_untouched(router, scope).await,
        "case {case:?}: a refused call must change nothing, but {call:?} was carried out"
    );
}

/// RULE: on every operation whose declared checksum covers its request payload, a value that
/// is not that payload's digest is refused and the call is not carried out — for every
/// algorithm the model publishes — while the true digest is served.
#[tokio::test]
async fn a_declared_request_checksum_is_judged_against_the_payload() {
    let router = router();
    bucket(&router, BUCKET).await;

    for call in [
        Call::DeleteObjects,
        Call::RestoreObject,
        Call::PutObjectTagging,
        Call::PutBucketTagging,
    ] {
        for algorithm in CHECKSUM_ALGORITHMS {
            let header = checksum_header(algorithm);
            let label = format!("{call:?}-{algorithm}").to_ascii_lowercase();

            // The COMPARISON refusal: a well-formed digest of this very algorithm, over other
            // bytes, is `BadDigest` naming the algorithm.
            let scope = call.prepare(&router, &format!("{label}-mismatched")).await;
            let other = format!("{} and one more thing", call.payload(&scope));
            let refused = call
                .send(
                    &router,
                    &scope,
                    &[(header.as_str(), digest_of(algorithm, other.as_bytes()).as_str())],
                )
                .await;
            assert_refused(
                &router,
                &format!("{call:?} declaring a {algorithm} of other bytes"),
                call,
                &scope,
                &refused,
                BAD_DIGEST,
                &format!("The {algorithm} you specified did not match the calculated checksum."),
            )
            .await;

            // The SHAPE refusals: two values that cannot be a digest of this algorithm at all.
            for (index, (fault, value)) in [
                ("a value that is not Base64", "not~base64~at~all".to_string()),
                (
                    "the true digest one byte short",
                    digest_one_byte_short(algorithm, call.payload(&scope).as_bytes()),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let scope = call.prepare(&router, &format!("{label}-shape{index}")).await;
                let refused = call
                    .send(&router, &scope, &[(header.as_str(), value.as_str())])
                    .await;
                assert_refused(
                    &router,
                    &format!("{call:?} declaring a {algorithm} that is {fault}"),
                    call,
                    &scope,
                    &refused,
                    INVALID_REQUEST,
                    &format!("Value for {header} header is invalid."),
                )
                .await;
            }

            // And the value that IS the digest: the call is served and carried out, so the
            // refusals above are about the VALUE rather than about the header.
            let scope = call.prepare(&router, &format!("{label}-matched")).await;
            let declared = digest_of(algorithm, call.payload(&scope).as_bytes());
            let served = call
                .send(
                    &router,
                    &scope,
                    &[
                        (ALGORITHM_HEADER, algorithm),
                        (header.as_str(), declared.as_str()),
                    ],
                )
                .await;
            let case = format!("{call:?} declaring the true {algorithm} of its payload");
            assert!(
                (200..300).contains(&served.status),
                "case {case:?}: expected the call to be served, got {} with body {:?}",
                served.status,
                text(&served)
            );
            assert!(
                call.is_carried_out(&router, &scope).await,
                "case {case:?}: a served call must be carried out"
            );
        }
    }
}

/// RULE: `Content-MD5` is judged by the same two steps on those same operations, with the
/// codes and the fixed sentences AWS publishes for that header.
#[tokio::test]
async fn a_declared_content_md5_is_judged_against_the_payload() {
    let router = router();
    bucket(&router, BUCKET).await;

    for call in [
        Call::DeleteObjects,
        Call::RestoreObject,
        Call::PutObjectTagging,
        Call::PutBucketTagging,
    ] {
        let label = format!("{call:?}-md5").to_ascii_lowercase();
        for (index, (fault, value, code, message)) in [
            (
                "the digest of other bytes",
                content_md5_of(b"not the payload"),
                BAD_DIGEST,
                CONTENT_MD5_MISMATCH_MESSAGE,
            ),
            (
                "a value that is not Base64",
                "not-base64-at-all".to_string(),
                INVALID_DIGEST,
                INVALID_DIGEST_MESSAGE,
            ),
            (
                "a Base64 value that is not 128 bits wide",
                shortened(&content_md5_of(b"anything")),
                INVALID_DIGEST,
                INVALID_DIGEST_MESSAGE,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let scope = call.prepare(&router, &format!("{label}-row{index}")).await;
            let refused = call
                .send(&router, &scope, &[("content-md5", value.as_str())])
                .await;
            assert_refused(
                &router,
                &format!("{call:?} declaring a Content-MD5 that is {fault}"),
                call,
                &scope,
                &refused,
                code,
                message,
            )
            .await;
        }

        // And the true digest of the payload: served and carried out.
        let scope = call.prepare(&router, &format!("{label}-matched")).await;
        let declared = content_md5_of(call.payload(&scope).as_bytes());
        let served = call
            .send(&router, &scope, &[("content-md5", declared.as_str())])
            .await;
        let case = format!("{call:?} declaring the true Content-MD5 of its payload");
        assert!(
            (200..300).contains(&served.status),
            "case {case:?}: expected the call to be served, got {} with body {:?}",
            served.status,
            text(&served)
        );
        assert!(
            call.is_carried_out(&router, &scope).await,
            "case {case:?}: a served call must be carried out"
        );
    }
}

/// RULE: naming the algorithm is not declaring the checksum — "when you send this header,
/// there must be a corresponding `x-amz-checksum` or `x-amz-trailer` header sent. Otherwise,
/// Amazon S3 fails the request with the HTTP status code 400 Bad Request" — so a request that
/// names one and supplies no value is refused on every operation that takes a request
/// checksum, and is served as soon as a value arrives, whichever of the two ways it does.
#[tokio::test]
async fn an_algorithm_named_with_no_checksum_is_refused() {
    let router = router();
    bucket(&router, BUCKET).await;

    // The rows span the two kinds of operation the trait marks: the ones whose payload is the
    // object's own bytes and whose values the model binds as members (`PutObject`,
    // `UploadPart`), and the ones whose payload is a document (the batch delete, a tag set).
    for algorithm in CHECKSUM_ALGORITHMS {
        for call in [
            Call::DeleteObjects,
            Call::RestoreObject,
            Call::PutObjectTagging,
            Call::PutBucketTagging,
        ] {
            let label = format!("{call:?}-{algorithm}-bare").to_ascii_lowercase();
            let scope = call.prepare(&router, &label).await;
            let refused = call
                .send(&router, &scope, &[(ALGORITHM_HEADER, algorithm)])
                .await;
            assert_refused(
                &router,
                &format!("{call:?} naming {algorithm} with no checksum"),
                call,
                &scope,
                &refused,
                INVALID_REQUEST,
                NO_CHECKSUM_FOR_THE_ALGORITHM_MESSAGE,
            )
            .await;
        }

        // The same on the write whose payload is the object itself, which stores nothing and
        // reports no checksum of its own for a declaration it was never given.
        let key = format!("bare/{algorithm}.bin");
        let refused = put_object(
            &router,
            BUCKET,
            &key,
            b"the bytes a write carries",
            &[(ALGORITHM_HEADER, algorithm)],
        )
        .await;
        let case = format!("PutObject naming {algorithm} with no checksum");
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} code, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            NO_CHECKSUM_FOR_THE_ALGORITHM_MESSAGE,
            "case {case:?}: expected the sentence that names the headers a value may arrive \
             on, got {:?}",
            refused.error_message()
        );
        let absent = get_object(&router, BUCKET, &key, "", &[]).await;
        assert_eq!(
            absent.status, 404,
            "case {case:?}: a refused write must store nothing, got {}",
            absent.status
        );

        // And the two ways a value satisfies the requirement: the up-front header, and the
        // trailer of a framed body ("if you specify `x-amz-trailer` … the checksum is sent in
        // the trailing header").
        let body = b"the bytes a write carries";
        let declared = digest_of(algorithm, body);
        let header = checksum_header(algorithm);
        let served = put_object(
            &router,
            BUCKET,
            &format!("declared/{algorithm}.bin"),
            body,
            &[
                (ALGORITHM_HEADER, algorithm),
                (header.as_str(), declared.as_str()),
            ],
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case \"PutObject naming {algorithm} with its digest\": expected the write to be \
             served, got {} with body {:?}",
            served.status,
            text(&served)
        );
        let length = body.len().to_string();
        let mut framed = format!("{:x}\r\n", body.len()).into_bytes();
        framed.extend_from_slice(body);
        framed.extend_from_slice(b"\r\n0\r\n");
        framed.extend_from_slice(format!("{header}:{declared}\r\n\r\n").as_bytes());
        let trailed = send_bytes(
            &router,
            "PUT",
            &format!("/{BUCKET}/trailed/{algorithm}.bin"),
            &[
                (ALGORITHM_HEADER, algorithm),
                ("x-amz-trailer", header.as_str()),
                ("content-encoding", "aws-chunked"),
                ("x-amz-decoded-content-length", length.as_str()),
                ("x-amz-content-sha256", "STREAMING-UNSIGNED-PAYLOAD-TRAILER"),
            ],
            &framed,
        )
        .await;
        assert_eq!(
            trailed.status, 200,
            "case \"PutObject naming {algorithm} with the digest in its trailer\": expected \
             the write to be served, got {} with body {:?}",
            trailed.status,
            text(&trailed)
        );
    }
}

/// One row of the Object Lock table: the case, the integrity headers the write carries, and
/// whether it asks for a retention period at all.
type ServedRow<'a> = (&'a str, Vec<(&'a str, &'a str)>, bool);

/// RULE: "the `Content-MD5` or `x-amz-sdk-checksum-algorithm` header is required for any
/// request to upload an object with a retention period configured using Amazon S3 Object
/// Lock" — so such a write is refused when it declares no integrity value, and served when it
/// declares one, whichever way it does. A write that asks for NO retention period keeps the
/// requirement off.
#[tokio::test]
async fn an_object_lock_retention_write_must_declare_an_integrity_check() {
    let router = router();
    let name = "retention-integrity-bucket";
    lock_enabled_bucket(&router, name).await;

    let body = b"the bytes a locked write carries";
    let until = aws_smithy_types::DateTime::from(
        std::time::SystemTime::now() + std::time::Duration::from_secs(60 * 60),
    )
    .fmt(aws_smithy_types::date_time::Format::DateTime)
    .expect("a retain-until date renders");
    let retention: Vec<(&str, &str)> = vec![
        ("x-amz-object-lock-mode", "GOVERNANCE"),
        ("x-amz-object-lock-retain-until-date", until.as_str()),
    ];

    // Refused: the write asks for a period and says nothing about what its bytes hash to.
    let refused = put_object(&router, name, "unchecked.bin", body, &retention).await;
    assert_eq!(
        refused.status, 400,
        "case \"a retention write declaring nothing\": expected HTTP 400, got {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert_eq!(
        refused.error_code(),
        INVALID_REQUEST,
        "case \"a retention write declaring nothing\": expected {INVALID_REQUEST}, got {:?}",
        refused.error_code()
    );
    assert_eq!(
        refused.error_message(),
        OBJECT_LOCK_NEEDS_AN_INTEGRITY_CHECK_MESSAGE,
        "case \"a retention write declaring nothing\": expected the sentence the requirement \
         publishes, got {:?}",
        refused.error_message()
    );
    let absent = get_object(&router, name, "unchecked.bin", "", &[]).await;
    assert_eq!(
        absent.status, 404,
        "case \"a retention write declaring nothing\": nothing may be stored, got {}",
        absent.status
    );

    // Served: each way a write states the integrity of its bytes, and the one write that asks
    // for no period at all.
    let md5 = content_md5_of(body);
    let crc32 = digest_of("CRC32", body);
    let rows: Vec<ServedRow> = vec![
        (
            "a retention write carrying a Content-MD5",
            vec![("content-md5", md5.as_str())],
            true,
        ),
        (
            "a retention write carrying its own digest",
            vec![("x-amz-checksum-crc32", crc32.as_str())],
            true,
        ),
        (
            "a retention write naming the algorithm beside its digest",
            vec![
                (ALGORITHM_HEADER, "CRC32"),
                ("x-amz-checksum-crc32", crc32.as_str()),
            ],
            true,
        ),
        (
            "a write that asks for no retention period",
            vec![("x-amz-object-lock-legal-hold", "ON")],
            false,
        ),
    ];
    for (index, (case, headers, locked)) in rows.iter().enumerate() {
        let key = format!("checked/{index}.bin");
        let mut all = headers.clone();
        if *locked {
            all.extend_from_slice(&retention);
        }
        let served = put_object(&router, name, &key, body, &all).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the write to be served, got {} with body {:?}",
            served.status,
            text(&served)
        );
        let read = get_object(&router, name, &key, "", &[]).await;
        assert_eq!(
            read.body.as_ref(),
            body.as_slice(),
            "case {case:?}: the stored bytes must read back, got {} of them",
            read.body.len()
        );
    }
}

/// RULE (the boundary of it): an operation the model marks with no request-checksum trait is
/// served with these headers untouched — there they describe no request body, so nothing is
/// compared against one.
#[tokio::test]
async fn an_operation_that_takes_no_request_checksum_ignores_these_headers() {
    let router = router();
    bucket(&router, BUCKET).await;
    let key = "read-with-bogus-headers.bin";
    let body = b"the bytes a read serves";
    let stored = put_object(&router, BUCKET, key, body, &[]).await;
    assert_eq!(
        stored.status, 200,
        "the object the rows read must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    // Values that would be refused on an operation that takes a request checksum: a digest of
    // other bytes, and text that is no digest at all.
    for (case, headers) in [
        (
            "a Content-MD5 of other bytes",
            vec![("content-md5", content_md5_of(b"other bytes"))],
        ),
        (
            "a Content-MD5 that is not Base64",
            vec![("content-md5", "not-base64-at-all".to_string())],
        ),
        (
            "a CRC32 of other bytes",
            vec![("x-amz-checksum-crc32", digest_of("CRC32", b"other bytes"))],
        ),
    ] {
        let borrowed: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        for (operation, method) in [("GetObject", "GET"), ("HeadObject", "HEAD")] {
            let answered = send(
                &router,
                method,
                &format!("/{BUCKET}/{key}"),
                &borrowed,
                "",
            )
            .await;
            assert_eq!(
                answered.status, 200,
                "case {case:?} on {operation}: a read takes no request checksum, so it must \
                 still be served, got {} with body {:?}",
                answered.status,
                text(&answered)
            );
        }
    }
}
