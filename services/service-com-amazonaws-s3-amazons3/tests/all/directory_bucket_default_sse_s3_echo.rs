// SPDX-License-Identifier: CC0-1.0

//! What EVERY answer about an object in a bucket nothing configured says about the encryption
//! that protects it — over the S3 Express One Zone surface of a DIRECTORY bucket, from the
//! session vend that opens that surface to a client through each object call made under it.
//!
//! RULE: a bucket nothing configured protects new objects with server-side encryption with
//! Amazon S3 managed keys — "for directory buckets, there are only two supported options for
//! server-side encryption: server-side encryption with Amazon S3 managed keys (SSE-S3)
//! (`AES256`) and server-side encryption with KMS keys (SSE-KMS) (`aws:kms`). By default,
//! Amazon S3 encrypts data with SSE-S3"
//! (`smithy_query(query="doc",shape="CreateSessionRequest",member="ServerSideEncryption")`) — so
//! every response whose output binds `ServerSideEncryption`, "the server-side encryption
//! algorithm used when you store this object" (`PutObjectOutput$ServerSideEncryption`), reports
//! exactly `AES256`, and none of them names a KMS key, because nothing named one.
//!
//! A client reaches that surface through `CreateSession`, whose credentials "are scoped to the
//! bucket" and whose token is "appl[ied] to the `x-amz-s3session-token` request header for
//! authorization" (`CreateSession`) — so the vend is the first response of the set, and the data
//! plane calls below it are made under the token it vended. The two copies are the documented
//! exception: "unlike other Zonal endpoint API operations, the `CopyObject` API operation
//! doesn't use the temporary security credentials returned from the `CreateSession` API
//! operation" (`CreateSession`), so they present none.
//!
//! The rows differ along what the rule generalises over: WHICH zone the bucket is placed in (so
//! which Region's zone id the name carries, and which Zonal endpoint a client reads out of it),
//! and whether the bucket is a directory bucket at all — the general purpose control row, which
//! keeps the rule from being read as one kind of bucket's. Each row drives the whole set of
//! calls whose output binds the member
//! (`smithy_query(query="operation",operation="CreateSession,PutObject,GetObject,HeadObject,CreateMultipartUpload,UploadPart,CompleteMultipartUpload,CopyObject,UploadPartCopy")`),
//! plus the APPENDING form of the write, which "is only supported for objects in the Amazon S3
//! Express One Zone storage class in directory buckets" (`PutObjectRequest$WriteOffsetBytes`) and
//! so runs on the directory rows alone — what is pinned is the whole surface rather than one
//! operation's echo.
//!
//! Every assertion drives a real HTTP request through the router (the harness, the
//! directory-bucket create, the object writer and readers, the completion payload and the two
//! copy helpers are the ones this crate's suites already own), so what is pinned is the wire
//! answer.

use service_com_amazonaws_s3_amazons3::service::express_session::SESSION_TOKEN_HEADER;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::multipart_part_copy::upload_part_copy;
use super::multipart_upload_completion::completion_payload;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_conditional_reads::head_object;
use super::object_copy::copy_object;

/// The bound header the encryption algorithm travels in, on the vend and on every answer about
/// an object (`ServerSideEncryption: {httpHeader: "x-amz-server-side-encryption"}`).
const ALGORITHM_HEADER: &str = "x-amz-server-side-encryption";

/// The one beside it that names the KMS key an SSE-KMS object is protected by
/// (`SSEKMSKeyId: {httpHeader: "x-amz-server-side-encryption-aws-kms-key-id"}`).
const KEY_ID_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// Server-side encryption with Amazon S3 managed keys, as the `ServerSideEncryption` enum
/// spells it (`smithy_query(query="shape",shape="ServerSideEncryption")` reports
/// `AES256 | aws:backup | aws:fsx | aws:kms | aws:kms:dsse`).
const SSE_S3: &str = "AES256";

/// `PutObjectRequest$WriteOffsetBytes` binds `x-amz-write-offset-bytes` — the header that makes
/// a write an APPEND, and the one Express-only write of the set.
const WRITE_OFFSET_HEADER: &str = "x-amz-write-offset-bytes";

/// The bytes every row's object is written as, and the chunk its append adds.
const SEED: &[u8] = b"sse-s3 by default";
const CHUNK: &[u8] = b" and appended";

/// Assert `answer` was served and reports SSE-S3 as the encryption that protects what it is
/// about, naming no KMS key.
fn assert_sse_s3(case: &str, operation: &str, answer: &Answer) {
    assert_eq!(
        answer.status / 100,
        2,
        "case {case:?}: {operation} must be served, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.header(ALGORITHM_HEADER).as_deref(),
        Some(SSE_S3),
        "case {case:?}: {operation} must report {SSE_S3:?} as the encryption, got {:?}",
        answer.header(ALGORITHM_HEADER)
    );
    assert_eq!(
        answer.header(KEY_ID_HEADER),
        None,
        "case {case:?}: {operation} must name no KMS key, got {:?}",
        answer.header(KEY_ID_HEADER)
    );
}

/// WHICH kind of bucket a row's calls are made against.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// A directory bucket placed in the zone its name carries: the subject.
    Directory(&'static str),
    /// A general purpose bucket, which the same rule covers: the control.
    GeneralPurpose,
}

/// One row: the case, the kind of bucket, and the name it is created under.
type Row = (&'static str, Kind, &'static str);

/// `GET /<bucket>?session` — `CreateSession` — asserted to report SSE-S3 like every answer
/// below it, and the token it vended, which the data plane calls then present.
async fn sessioned(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let vended = send(router, "GET", &format!("/{name}?session"), &[], "").await;
    assert_sse_s3(case, "CreateSession", &vended);
    let token = vended.element("SessionToken").unwrap_or_default();
    assert!(
        !token.is_empty(),
        "case {case:?}: the session on {name:?} must carry a SessionToken, got {:?}",
        text(&vended)
    );
    token
}

/// RULE: a bucket nothing configured encrypts new objects with SSE-S3, so every response whose
/// output binds `ServerSideEncryption` reports exactly `AES256` and names no KMS key — the
/// session vend that opens a directory bucket's Zonal endpoint included, and the whole object
/// surface reached under it.
#[tokio::test]
async fn every_answer_about_an_unconfigured_buckets_object_reports_sse_s3() {
    let router = router();

    let rows: [Row; 4] = [
        (
            "a directory bucket in one Availability Zone of the endpoint's Region",
            Kind::Directory("use1-az4"),
            "ssedefault-east--use1-az4--x-s3",
        ),
        (
            "a directory bucket in another Availability Zone of that Region",
            Kind::Directory("use1-az5"),
            "ssedefault-west--use1-az5--x-s3",
        ),
        (
            "a directory bucket in a third Availability Zone of that Region",
            Kind::Directory("use1-az6"),
            "ssedefault-ireland--use1-az6--x-s3",
        ),
        (
            "a general purpose bucket",
            Kind::GeneralPurpose,
            "ssedefault-general-purpose",
        ),
    ];

    for (case, kind, name) in rows {
        // The bucket, and — for a directory bucket — the session a client takes on it the
        // moment the create accepted its name.
        let token = match kind {
            Kind::Directory(zone_id) => {
                directory_bucket(&router, name, zone_id).await;
                Some(sessioned(&router, case, name).await)
            }
            Kind::GeneralPurpose => {
                bucket(&router, name).await;
                None
            }
        };
        // What a Zonal endpoint call carries to say which session it acts under; a general
        // purpose bucket's calls carry nothing.
        let under_session: Vec<(&str, &str)> = token
            .iter()
            .map(|token| (SESSION_TOKEN_HEADER, token.as_str()))
            .collect();

        let key = "reported/object.bin";
        let written = put_object(&router, name, key, SEED, &under_session).await;
        assert_sse_s3(case, "PutObject", &written);

        // The APPENDING form of that same write, on the buckets it is supported for.
        if matches!(kind, Kind::Directory(_)) {
            let offset = SEED.len().to_string();
            let mut appending = vec![(WRITE_OFFSET_HEADER, offset.as_str())];
            appending.extend_from_slice(&under_session);
            let appended = put_object(&router, name, key, CHUNK, &appending).await;
            assert_sse_s3(case, "PutObject appending", &appended);
        }

        let read = get_object(&router, name, key, "", &under_session).await;
        assert_sse_s3(case, "GetObject", &read);
        let headed = head_object(&router, name, key, "", &under_session).await;
        assert_sse_s3(case, "HeadObject", &headed);

        // The multipart form of a write: the initiation "settles the options you want on the
        // finished object", and each of the three answers reports them.
        let parted = "reported/parted.bin";
        let initiated = send_bytes(
            &router,
            "POST",
            &format!("/{name}/{parted}?uploads"),
            &under_session,
            b"",
        )
        .await;
        assert_sse_s3(case, "CreateMultipartUpload", &initiated);
        let upload_id = initiated
            .element("UploadId")
            .unwrap_or_else(|| panic!("case {case:?}: an initiation must report an UploadId"));
        let part = send_bytes(
            &router,
            "PUT",
            &format!("/{name}/{parted}?partNumber=1&uploadId={upload_id}"),
            &under_session,
            SEED,
        )
        .await;
        assert_sse_s3(case, "UploadPart", &part);
        let etag = part
            .header("etag")
            .unwrap_or_else(|| panic!("case {case:?}: a part must report its ETag"));
        let completed = send(
            &router,
            "POST",
            &format!("/{name}/{parted}?uploadId={upload_id}"),
            &under_session,
            &completion_payload(&[(1, etag)]),
        )
        .await;
        assert_sse_s3(case, "CompleteMultipartUpload", &completed);

        // The two copies, which present no session token: the object they write is protected
        // by the destination bucket's own encryption all the same.
        let copied = copy_object(
            &router,
            name,
            "reported/copy.bin",
            &format!("{name}/{key}"),
            &[],
        )
        .await;
        assert_sse_s3(case, "CopyObject", &copied);

        let copy_parted = "reported/copy-parted.bin";
        let copy_initiated = send_bytes(
            &router,
            "POST",
            &format!("/{name}/{copy_parted}?uploads"),
            &under_session,
            b"",
        )
        .await;
        assert_sse_s3(case, "CreateMultipartUpload of the part copy", &copy_initiated);
        let copy_upload_id = copy_initiated
            .element("UploadId")
            .unwrap_or_else(|| panic!("case {case:?}: an initiation must report an UploadId"));
        let part_copied = upload_part_copy(
            &router,
            name,
            copy_parted,
            &copy_upload_id,
            1,
            &format!("{name}/{key}"),
            &[],
        )
        .await;
        assert_sse_s3(case, "UploadPartCopy", &part_copied);
    }
}
