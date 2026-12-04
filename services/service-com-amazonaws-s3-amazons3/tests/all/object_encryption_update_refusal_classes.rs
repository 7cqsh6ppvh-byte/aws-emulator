// SPDX-License-Identifier: CC0-1.0

//! WHICH source object `UpdateObjectEncryption` re-encrypts, and WHICH target key it will move
//! an envelope onto — each refusal in the class and the sentence S3 publishes for it.
//!
//! The rules under test:
//!
//! * The SOURCE's own encryption decides whether the call can be carried out at all: "source
//!   objects that are unencrypted, or encrypted with either dual-layer server-side encryption
//!   with KMS keys (DSSE-KMS) or server-side encryption with customer-provided keys (SSE-C)
//!   aren't supported by this operation" and "only source objects encrypted with SSE-S3 or
//!   SSE-KMS are supported" (`smithy_query(query="doc",shape="UpdateObjectEncryption")`). So an
//!   object of an unsupported TYPE is refused `InvalidRequest` (HTTP 400, one of the three
//!   errors the operation models) in the sentence naming that type, an object carrying no
//!   encryption at all in the sentence for an unencrypted source, and the two supported types
//!   are served — each refusal leaving the object exactly as it was.
//! * A key whose addressed version is a DELETE MARKER is such a source: the bucket holds that
//!   version, it just holds no bytes and no encryption, so the call is refused as the
//!   unencrypted source it is rather than as an address the bucket does not hold. A noncurrent
//!   OBJECT version of that same key, addressed by its own version id, is still served.
//! * The TARGET key is resolved against KMS before anything is recorded, and a key ARN
//!   addresses one key at ONE endpoint — its partition, its Region and its account — so an ARN
//!   of another partition or another Region, and one this account holds no key for, each
//!   resolve to no key here: the call fails inside KMS and S3 relays KMS's own failure (HTTP
//!   400 under the KMS exception's name qualified by the service that raised it, with KMS's own
//!   sentence), with nothing written. A target ARN naming another ACCOUNT is the ownership
//!   refusal instead, pinned by
//!   [`super::object_encryption_update::a_target_key_outside_this_account_is_refused_and_re_encrypts_nothing`].
//! * A DIRECTORY bucket serves no such call at all — "this operation is not supported for
//!   directory buckets" (the operation's own documentation) — and S3 publishes its own sentence
//!   for that refusal, naming the operation and the bucket kind rather than a feature of the
//!   bucket.
//!
//! Every key, bucket and object here is made with KMS's and S3's own operations over one shared
//! engine: nothing reaches into a store to plant a key or an encryption.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{send, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::kms_key_references::{created_key, kms_arn, router_with_kms, REGION};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_customer_key_encryption::{borrowed, bucket_permitting_customer_keys, customer_key, key_digest};
use super::object_encryption_update::{head_object, payload, update_object_encryption};
use super::object_versioning::{delete_object, set_versioning};

/// The `ServerSideEncryption` values this suite names: SSE-KMS, its DUAL-LAYER form and SSE-S3
/// (`smithy_query(query="shape",shape="ServerSideEncryption")` publishes all three).
const SSE_KMS: &str = "aws:kms";
/// See [`SSE_KMS`].
const DSSE_KMS: &str = "aws:kms:dsse";
/// See [`SSE_KMS`].
const SSE_S3: &str = "AES256";

/// The error code and status every source refusal of this operation carries: `InvalidRequest`
/// with `httpError 400` (`smithy_query(query="operation",operation="UpdateObjectEncryption")`).
const INVALID_REQUEST: &str = "InvalidRequest";

/// The code S3 answers with when the KMS call behind a re-encryption fails inside KMS, and the
/// status it carries: the KMS exception's name qualified by the service that raised it.
/// Recorded behaviour — the s3 model binds no error shape for the relay — and the code this
/// crate already relays a WRITE's failed envelope call under
/// ([`super::kms_key_references`] pins that half).
const KMS_NOT_FOUND_CODE: &str = "KMS.NotFoundException";

/// The three headers a customer-provided key travels in, as this suite's sibling publishes
/// them, with the algorithm S3 serves such a key under ("`AES256` is the only supported value",
/// `PutObjectRequest$SSECustomerAlgorithm`).
const CUSTOMER_ALGORITHM_HEADER: &str = "x-amz-server-side-encryption-customer-algorithm";
/// See [`CUSTOMER_ALGORITHM_HEADER`].
const CUSTOMER_KEY_HEADER: &str = "x-amz-server-side-encryption-customer-key";
/// See [`CUSTOMER_ALGORITHM_HEADER`].
const CUSTOMER_KEY_MD5_HEADER: &str = "x-amz-server-side-encryption-customer-key-md5";

/// The sentence S3 publishes for a source object whose encryption TYPE this operation does not
/// support, naming that type: fixed text with the type as its one variable part.
///
/// Spelled out here rather than read from the crate, so this suite pins the wording a client
/// branches on and not merely that the handler and the test agree.
fn unsupported_source_type(encryption_type: &str) -> String {
    format!("Source objects with encryption type '{encryption_type}' are not supported.")
}

/// The sentence S3 publishes for a source that carries no encryption at all — fixed text.
const UNENCRYPTED_SOURCE_MESSAGE: &str = "Unencrypted source objects are not supported.";

/// KMS's own sentence for a key reference this endpoint holds no key for, which S3 relays:
/// the key named by the ARN the request gave.
fn key_does_not_exist(key_arn: &str) -> String {
    format!("Key '{key_arn}' does not exist")
}

/// KMS's own sentence for an ARN this endpoint cannot resolve at all, naming the part of it
/// that cannot be served here: a key ARN pins the request to the partition and the Region it
/// carries, so an ARN of another partition or another Region can never be served by this
/// endpoint — there is no resource of this endpoint to report as missing — and KMS answers by
/// naming that field.
fn invalid_arn(part: &str) -> String {
    format!("Invalid arn {part}")
}

/// What the object under test was encrypted with BEFORE the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Encryption with Amazon S3 managed keys: what an object written with no encryption
    /// headers carries, and one of the two supported source types.
    SseS3,
    /// Encryption under a customer-managed KMS key of this account — the other supported type.
    SseKms,
    /// DUAL-LAYER encryption under that same key: a type this operation does not re-encrypt.
    DsseKms,
    /// A customer-provided key, seeded so no two rows present the same one: the other
    /// unsupported type.
    CustomerKey(u8),
}

impl Source {
    /// The part of an object key that says which source this is, so one row's object is never
    /// another's.
    fn slug(self) -> String {
        match self {
            Self::SseS3 => "sse-s3".to_string(),
            Self::SseKms => "sse-kms".to_string(),
            Self::DsseKms => "dsse-kms".to_string(),
            Self::CustomerKey(seed) => format!("sse-c-{seed}"),
        }
    }

    /// The headers the write that stores such an object sends.
    fn write_headers(self, key_arn: &str) -> Vec<(&'static str, String)> {
        match self {
            Self::SseS3 => Vec::new(),
            Self::SseKms => vec![
                ("x-amz-server-side-encryption", SSE_KMS.to_string()),
                (
                    "x-amz-server-side-encryption-aws-kms-key-id",
                    key_arn.to_string(),
                ),
            ],
            Self::DsseKms => vec![
                ("x-amz-server-side-encryption", DSSE_KMS.to_string()),
                (
                    "x-amz-server-side-encryption-aws-kms-key-id",
                    key_arn.to_string(),
                ),
            ],
            Self::CustomerKey(seed) => {
                let key = customer_key(seed);
                vec![
                    (CUSTOMER_ALGORITHM_HEADER, SSE_S3.to_string()),
                    (CUSTOMER_KEY_HEADER, key.clone()),
                    (CUSTOMER_KEY_MD5_HEADER, key_digest(&key)),
                ]
            }
        }
    }

    /// The headers a READ of such an object must carry: an object sealed with a key the caller
    /// supplied is served only to that key, and every other source is read with none.
    fn read_headers(self) -> Vec<(&'static str, String)> {
        match self {
            Self::CustomerKey(seed) => {
                let key = customer_key(seed);
                vec![
                    (CUSTOMER_ALGORITHM_HEADER, SSE_S3.to_string()),
                    (CUSTOMER_KEY_HEADER, key.clone()),
                    (CUSTOMER_KEY_MD5_HEADER, key_digest(&key)),
                ]
            }
            _ => Vec::new(),
        }
    }

    /// The `x-amz-server-side-encryption` such an object reports: an object stored under a
    /// customer-provided key reports NONE, which is what tells a client which form it was
    /// stored under.
    fn reported_algorithm(self) -> Option<&'static str> {
        match self {
            Self::SseS3 => Some(SSE_S3),
            Self::SseKms => Some(SSE_KMS),
            Self::DsseKms => Some(DSSE_KMS),
            Self::CustomerKey(_) => None,
        }
    }

    /// Why this operation will not re-encrypt such a source, or `None` for a supported one.
    fn refusal(self) -> Option<String> {
        match self {
            Self::SseS3 | Self::SseKms => None,
            // The dual-layer and customer-key types, each named as the refusal names it: the
            // `EncryptionType` enum publishes the customer-key one as `SSE-C`
            // (`smithy_query(query="shape",shape="EncryptionType")`), and the dual layer is
            // published as DSSE.
            Self::DsseKms => Some(unsupported_source_type("DSSE")),
            Self::CustomerKey(_) => Some(unsupported_source_type("SSE-C")),
        }
    }
}

/// `HEAD /<bucket>/<key>` carrying `headers` — the reader of an object sealed with a key the
/// caller has to present.
async fn head_presenting(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    headers: &[(&'static str, String)],
) -> Answer {
    super::bucket_lifecycle::send_bytes(
        router,
        "HEAD",
        &format!("/{name}/{key}"),
        &borrowed(headers),
        b"",
    )
    .await
}

#[tokio::test]
async fn a_source_is_re_encrypted_only_where_its_own_encryption_type_is_supported() {
    let router = router_with_kms();
    let name = "object-encryption-source-types";
    // A bucket that PERMITS a write supplying its own key, so the customer-key rows can be
    // stored at all; the other rows are written into the same bucket.
    bucket_permitting_customer_keys(&router, name).await;
    let (_, source_key) = created_key(&router, "object-encryption-source-key").await;
    let (_, target_key) = created_key(&router, "object-encryption-source-target").await;

    // The rows span the source TYPES the rule generalises over: both supported ones, both
    // unsupported ones, and the customer-key type twice under different keys so nothing is
    // keyed to one value.
    let rows: [Source; 5] = [
        Source::SseS3,
        Source::SseKms,
        Source::DsseKms,
        Source::CustomerKey(3),
        Source::CustomerKey(11),
    ];

    for (index, source) in rows.into_iter().enumerate() {
        let case = format!("a source stored with {}", source.slug());
        let object_key = format!("subject-{index}-{}.bin", source.slug());
        let body: Vec<u8> = (0..=u8::try_from(index).unwrap_or(0))
            .cycle()
            .take(40 + index)
            .collect();
        let write_headers = source.write_headers(&source_key);
        let stored = put_object(
            &router,
            name,
            &object_key,
            &body,
            &borrowed(&write_headers),
        )
        .await;
        assert_eq!(
            stored.status, 200,
            "case {case:?}: the object must be stored first, got {} with body {:?}",
            stored.status,
            text(&stored)
        );
        assert_eq!(
            stored.header("x-amz-server-side-encryption").as_deref(),
            source.reported_algorithm(),
            "case {case:?}: the write must report the encryption the row asked for, got {:?}",
            stored.header("x-amz-server-side-encryption")
        );

        let answer =
            update_object_encryption(&router, name, &object_key, "", &payload(&target_key, None))
                .await;

        let read_headers = source.read_headers();
        match source.refusal() {
            Some(message) => {
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: a source type this operation does not support is HTTP 400, \
                     got {} with body {:?}",
                    answer.status,
                    text(&answer)
                );
                assert_eq!(
                    answer.error_code(),
                    INVALID_REQUEST,
                    "case {case:?}: expected {INVALID_REQUEST:?}, got {:?} with body {:?}",
                    answer.error_code(),
                    text(&answer)
                );
                assert_eq!(
                    answer.error_message(),
                    message,
                    "case {case:?}: expected the published sentence naming the source's own \
                     encryption type, got {:?}",
                    answer.error_message()
                );
                // Nothing was re-encrypted: the object still reports what it was stored with.
                let read = head_presenting(&router, name, &object_key, &read_headers).await;
                assert_eq!(
                    read.header("x-amz-server-side-encryption").as_deref(),
                    source.reported_algorithm(),
                    "case {case:?}: a refused update must leave the object's encryption alone, \
                     got {:?}",
                    read.header("x-amz-server-side-encryption")
                );
            }
            None => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: a supported source type must be served, got {} with body \
                     {:?}",
                    answer.status,
                    text(&answer)
                );
                let read = head_presenting(&router, name, &object_key, &read_headers).await;
                assert_eq!(
                    read.header("x-amz-server-side-encryption").as_deref(),
                    Some(SSE_KMS),
                    "case {case:?}: a served update leaves the object under SSE-KMS, got {:?}",
                    read.header("x-amz-server-side-encryption")
                );
                assert_eq!(
                    read.header("x-amz-server-side-encryption-aws-kms-key-id")
                        .as_deref(),
                    Some(target_key.as_str()),
                    "case {case:?}: the object must report the key the update named, got {:?}",
                    read.header("x-amz-server-side-encryption-aws-kms-key-id")
                );
            }
        }
    }
}

#[tokio::test]
async fn a_key_whose_addressed_version_is_a_delete_marker_is_refused_as_an_unencrypted_source() {
    let router = router_with_kms();
    let name = "object-encryption-delete-marker";
    bucket(&router, name).await;
    set_versioning(&router, name, "Enabled").await;
    let (_, target_key) = created_key(&router, "object-encryption-delete-marker-target").await;

    let object_key = "subject.bin";
    let stored = put_object(&router, name, object_key, b"the stored bytes", &[]).await;
    assert_eq!(
        stored.status, 200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    let object_version = stored
        .header("x-amz-version-id")
        .expect("a versioning-enabled bucket reports the version id it minted");
    let deleted = delete_object(&router, name, object_key, "").await;
    assert_eq!(
        deleted.status, 204,
        "the delete must place a marker, got {} with body {:?}",
        deleted.status,
        text(&deleted)
    );
    let marker_version = deleted
        .header("x-amz-version-id")
        .expect("the delete must report the version id of the marker it placed");

    // The rows differ in HOW the marker is addressed: as the key's CURRENT version (no version
    // id at all) and by the marker's OWN version id.
    let rows: [(&str, String); 2] = [
        ("the key's current version, which is the marker", String::new()),
        (
            "the marker addressed by its own version id",
            format!("&versionId={marker_version}"),
        ),
    ];
    for (case, query) in rows {
        let answer =
            update_object_encryption(&router, name, object_key, &query, &payload(&target_key, None))
                .await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: a delete marker is no encryptable source, so HTTP 400, got {} with \
             body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST:?}, got {:?} with body {:?}",
            answer.error_code(),
            text(&answer)
        );
        assert_eq!(
            answer.error_message(),
            UNENCRYPTED_SOURCE_MESSAGE,
            "case {case:?}: expected the published unencrypted-source sentence, got {:?}",
            answer.error_message()
        );
    }

    // The OBJECT version behind the marker is still served, addressed by its own version id —
    // so the rows above were refused for the version they addressed and not for the key.
    let served = update_object_encryption(
        &router,
        name,
        object_key,
        &format!("&versionId={object_version}"),
        &payload(&target_key, None),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "the object version behind the marker must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    let read = get_object(
        &router,
        name,
        object_key,
        &format!("?versionId={object_version}"),
        &[],
    )
    .await;
    assert_eq!(
        read.header("x-amz-server-side-encryption").as_deref(),
        Some(SSE_KMS),
        "the re-encrypted version must report SSE-KMS, got {:?}",
        read.header("x-amz-server-side-encryption")
    );
    assert_eq!(
        read.header("x-amz-server-side-encryption-aws-kms-key-id")
            .as_deref(),
        Some(target_key.as_str()),
        "the re-encrypted version must report the key the update named, got {:?}",
        read.header("x-amz-server-side-encryption-aws-kms-key-id")
    );
    assert_eq!(
        read.body.as_ref(),
        b"the stored bytes".as_slice(),
        "a served update moves no data, got {} bytes",
        read.body.len()
    );
}

#[tokio::test]
async fn a_target_key_arn_naming_no_key_of_this_endpoint_relays_kms_own_failure() {
    let router = router_with_kms();
    let name = "object-encryption-target-endpoint";
    bucket(&router, name).await;
    let object_key = "subject.bin";
    let stored = put_object(&router, name, object_key, b"held", &[]).await;
    assert_eq!(
        stored.status, 200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    let (_, held) = created_key(&router, "object-encryption-target-held").await;
    // Two key ids no `CreateKey` of this endpoint ever minted, in the hyphenated form KMS
    // issues one in.
    let unminted = "4f5fb9d9-3e64-4ee1-a07a-0cf0bcfee9f9";
    let also_unminted = "0d8a1e3f-1111-4a1b-9c2d-5e6f70819203";

    // Every row is inside `NonEmptyKmsKeyArnString`'s published pattern and names this
    // account, so the ARN-format refusal and the ownership refusal are not what is under test.
    // The rows differ along WHICH field of the key ARN points away from the endpoint the
    // request reached — the partition, the Region, or the key itself — and KMS's own sentence
    // names the part it could not serve.
    let rows: &[(&str, String, String)] = &[
        (
            "a key ARN of this account and Region that no key has",
            kms_arn(&format!("key/{unminted}")),
            key_does_not_exist(&kms_arn(&format!("key/{unminted}"))),
        ),
        (
            "another unminted key id, so nothing is keyed to one value",
            kms_arn(&format!("key/{also_unminted}")),
            key_does_not_exist(&kms_arn(&format!("key/{also_unminted}"))),
        ),
        (
            "a key of this account in another Region",
            held.replace(REGION, "eu-west-1"),
            invalid_arn("eu-west-1"),
        ),
        (
            "a key of this account in a second other Region",
            held.replace(REGION, "ap-southeast-2"),
            invalid_arn("ap-southeast-2"),
        ),
        (
            "this key's ARN written in the China partition",
            held.replacen("arn:aws:", "arn:aws-cn:", 1),
            invalid_arn("aws-cn"),
        ),
        (
            "this key's ARN written in the GovCloud partition",
            held.replacen("arn:aws:", "arn:aws-us-gov:", 1),
            invalid_arn("aws-us-gov"),
        ),
    ];

    for (case, target, message) in rows {
        let answer =
            update_object_encryption(&router, name, object_key, "", &payload(target, None)).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: a relayed KMS failure is HTTP 400, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            KMS_NOT_FOUND_CODE,
            "case {case:?}: expected {KMS_NOT_FOUND_CODE:?}, got {:?} with body {:?}",
            answer.error_code(),
            text(&answer)
        );
        assert_eq!(
            answer.error_message(),
            *message,
            "case {case:?}: expected KMS's own sentence, got {:?}",
            answer.error_message()
        );
        // Nothing was re-encrypted: the object still carries the encryption it was stored
        // with, which every refused row is judged against.
        let read = head_object(&router, name, object_key).await;
        assert_eq!(
            read.header("x-amz-server-side-encryption").as_deref(),
            Some(SSE_S3),
            "case {case:?}: a refused update must leave the object's encryption alone, got {:?}",
            read.header("x-amz-server-side-encryption")
        );
    }

    // The same call naming the key as this endpoint holds it IS served, so every row above
    // failed on the field that pointed away from the endpoint.
    let served =
        update_object_encryption(&router, name, object_key, "", &payload(&held, None)).await;
    assert_eq!(
        served.status, 200,
        "the key this endpoint holds must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
}

#[tokio::test]
async fn a_directory_bucket_is_refused_the_published_put_encryption_sentence() {
    let router = router_with_kms();
    let (_, target_key) = created_key(&router, "object-encryption-directory-target").await;

    // Two directory buckets, each in its own Availability Zone and carrying the name shape such
    // a bucket has (`<base>--<zone-id>--x-s3`, Amazon S3 User Guide, *Directory bucket naming
    // rules*), so nothing is keyed to one bucket or one zone.
    let rows: [(&str, &str); 2] = [
        ("putencryption-a--use1-az4--x-s3", "use1-az4"),
        ("putencryption-b--use1-az5--x-s3", "use1-az5"),
    ];
    for (name, zone) in rows {
        directory_bucket(&router, name, zone).await;
        let object_key = "subject.bin";
        let stored = put_object(&router, name, object_key, b"held", &[]).await;
        assert_eq!(
            stored.status, 200,
            "bucket {name:?}: the object must be stored first, got {} with body {:?}",
            stored.status,
            text(&stored)
        );

        let answer =
            update_object_encryption(&router, name, object_key, "", &payload(&target_key, None))
                .await;
        assert_eq!(
            answer.status, 501,
            "bucket {name:?}: a call a directory bucket does not serve is HTTP 501, got {} with \
             body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            "NotImplemented",
            "bucket {name:?}: expected NotImplemented, got {:?}",
            answer.error_code()
        );
        assert_eq!(
            answer.error_message(),
            DIRECTORY_BUCKET_MESSAGE,
            "bucket {name:?}: expected the sentence S3 publishes for this call, got {:?}",
            answer.error_message()
        );

        // The bucket still holds the object, untouched: the refusal happened before any write.
        let read = send(&router, "HEAD", &format!("/{name}/{object_key}"), &[], "").await;
        assert_eq!(
            read.status, 200,
            "bucket {name:?}: the object must still be readable, got {}",
            read.status
        );
    }
}

/// The sentence S3 publishes for a re-keying addressed at an S3 Express One Zone bucket: fixed
/// text naming the put of an object's encryption and the bucket kind that does not serve it,
/// rather than the feature wording a call asking a directory bucket for a plane it does not
/// have earns.
const DIRECTORY_BUCKET_MESSAGE: &str =
    "This Put Encryption operation is not supported for S3 directory buckets.";
