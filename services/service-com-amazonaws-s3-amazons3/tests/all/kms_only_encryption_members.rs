// SPDX-License-Identifier: CC0-1.0

//! An SSE-KMS-only encryption member is refused without SSE-KMS, and the sentence states
//! which half of the request the caller has to change.
//!
//! The rule under test: three request members name something only SSE-KMS has — "this
//! parameter is allowed if and only if `SSEAlgorithm` is set to `aws:kms` or `aws:kms:dsse`"
//! (`ApplyServerSideEncryptionByDefault$KMSMasterKeyID`), the encryption context that "gets
//! passed on to Amazon Web Services KMS" (`PutObjectOutput$SSEKMSEncryptionContext`), and the
//! S3 Bucket Key that `BucketKeyEnabled` switches on. A write that names one of them without
//! SSE-KMS is refused HTTP 400 `InvalidArgument`, and the `<Message>` depends on WHY the
//! combination is not one S3 can carry out:
//!
//! * the write named NO `x-amz-server-side-encryption` at all — what is missing is that
//!   header, so the sentence names it and the value it has to carry: "Server Side Encryption
//!   with AWS KMS managed key requires HTTP header x-amz-server-side-encryption : aws:kms";
//! * the write named an algorithm that is not an SSE-KMS one — the member and the algorithm
//!   disagree, so the sentence names the member and the two algorithms it is valid with.
//!
//! A client that keys on the message, or a person reading it, is told to ADD a header in the
//! first case and to change a value it really sent in the second; the two must not be worded
//! alike.
//!
//! The rows differ along what the rule generalises over: which of the three KMS-only members
//! the request carries, which OPERATION carries it (`PutObject`, `CopyObject` and
//! `CreateMultipartUpload` all bind the same members), and whether an encryption header is
//! absent or names a non-KMS algorithm. The boundary rows are the combinations the rule
//! admits — a Bucket Key switched OFF, which asks for nothing KMS-only, and a non-KMS
//! algorithm by itself — which are served, so the refusal is about the rule and not about the
//! headers appearing at all.

use super::bucket_lifecycle::{router, send, send_bytes};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};

/// The code S3 answers a parameter that is not valid for the request with.
const INVALID_ARGUMENT: &str = "InvalidArgument";

/// The sentence S3 states when NO encryption header was sent: fixed text in full, naming the
/// header the caller has to add and the value it has to carry.
const NEEDS_THE_HEADER: &str = "Server Side Encryption with AWS KMS managed key requires HTTP \
                                header x-amz-server-side-encryption : aws:kms";

/// The sentence S3 states when the member was sent BESIDE an algorithm that is not an SSE-KMS
/// one: it names the member at fault and the two algorithms that member is valid with.
fn only_valid_with_kms(member: &str) -> String {
    format!("{member} is only valid with a server-side encryption algorithm of aws:kms or aws:kms:dsse")
}

/// The three members only SSE-KMS has, as the API names them on the wire, with a value each
/// that is well formed for the member — so what a row is refused for is the COMBINATION and
/// never the value. The context is "a Base64-encoded string holding a UTF-8 encoded JSON of
/// additional encryption context key-value pairs"
/// (`PutObjectRequest$SSEKMSEncryptionContext`); the value below is `{"tenant":"blue"}`.
const KMS_ONLY_MEMBERS: [(&str, &str); 3] = [
    (
        "x-amz-server-side-encryption-aws-kms-key-id",
        "alias/aws/s3",
    ),
    (
        "x-amz-server-side-encryption-context",
        "eyJ0ZW5hbnQiOiJibHVlIn0=",
    ),
    ("x-amz-server-side-encryption-bucket-key-enabled", "true"),
];

/// RULE: a KMS-only encryption member without SSE-KMS is refused `InvalidArgument`, with the
/// missing-header sentence when the write named no encryption header and the member sentence
/// when it named a non-KMS algorithm — on every write that binds those members.
#[tokio::test]
async fn a_kms_only_member_without_sse_kms_is_refused_for_what_is_missing() {
    let router = router();
    let name = "kms-only-members";
    bucket(&router, name).await;
    // The source a copy row reads, stored with no encryption member at all.
    let stored = put_object(&router, name, "source.txt", b"the stored bytes", &[]).await;
    assert_eq!(
        stored.status, 200,
        "the copy source must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    for (member, value) in KMS_ONLY_MEMBERS {
        // (how the write states its algorithm, the sentence the refusal carries)
        let conditions: [(Option<&str>, String); 2] = [
            (None, NEEDS_THE_HEADER.to_string()),
            (Some("AES256"), only_valid_with_kms(member)),
        ];
        for (algorithm, message) in conditions {
            let mut headers: Vec<(&str, &str)> = vec![(member, value)];
            if let Some(algorithm) = algorithm {
                headers.push(("x-amz-server-side-encryption", algorithm));
            }
            let case = format!("{member} with the algorithm {algorithm:?}");

            // `PutObject`.
            let written = put_object(&router, name, "written.txt", b"the bytes", &headers).await;
            assert_refused(&written, &case, "PutObject", &message);

            // `CopyObject` — the same members, on the write that reads another object's
            // bytes.
            let source = format!("/{name}/source.txt");
            let mut copy = headers.clone();
            copy.push(("x-amz-copy-source", source.as_str()));
            let copied = send_bytes(
                &router,
                "PUT",
                &format!("/{name}/copied.txt"),
                &copy,
                b"",
            )
            .await;
            assert_refused(&copied, &case, "CopyObject", &message);

            // `CreateMultipartUpload` — the initiation settles the encryption every part of
            // the upload is stored under, so it is judged by the same rule.
            let initiated = send(
                &router,
                "POST",
                &format!("/{name}/multipart.bin?uploads"),
                &headers,
                "",
            )
            .await;
            assert_refused(&initiated, &case, "CreateMultipartUpload", &message);
        }
    }

    // The boundaries of the rule, both served: an S3 Bucket Key switched OFF asks for nothing
    // KMS-only — "setting this header to true causes Amazon S3 to use an S3 Bucket Key"
    // (`PutObjectRequest$BucketKeyEnabled`) — and a non-KMS algorithm by itself names no
    // KMS-only member to disagree with.
    for (case, headers) in [
        (
            "an S3 Bucket Key switched off and no encryption header",
            vec![(
                "x-amz-server-side-encryption-bucket-key-enabled",
                "false",
            )],
        ),
        (
            "a non-KMS algorithm with no KMS-only member",
            vec![("x-amz-server-side-encryption", "AES256")],
        ),
    ] {
        let written = put_object(&router, name, "admitted.txt", b"the bytes", &headers).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the rule admits it, expected HTTP 200, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }

    // Refused before anything was written: neither refused key holds an object.
    for key in ["written.txt", "copied.txt"] {
        let read = super::object_and_tagging_roundtrip::get_object(&router, name, key, "", &[])
            .await;
        assert_eq!(
            read.status, 404,
            "case {key:?}: a refused write must store nothing, got HTTP {} with body {:?}",
            read.status,
            text(&read)
        );
    }
}

/// `answer` is the refusal the rule states: 400 `InvalidArgument` carrying `message`.
fn assert_refused(
    answer: &super::bucket_lifecycle::Answer,
    case: &str,
    operation: &str,
    message: &str,
) {
    assert_eq!(
        answer.status, 400,
        "case {case:?} on {operation}: expected HTTP 400, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        INVALID_ARGUMENT,
        "case {case:?} on {operation}: expected the error code {INVALID_ARGUMENT:?}, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        message,
        "case {case:?} on {operation}: expected the message {message:?}, got {:?}",
        answer.error_message()
    );
}
