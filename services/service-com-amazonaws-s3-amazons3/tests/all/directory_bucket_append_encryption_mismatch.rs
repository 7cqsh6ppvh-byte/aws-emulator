// SPDX-License-Identifier: CC0-1.0

//! S3 Express One Zone: the refusal an APPEND earns when the encryption it would be stored
//! under is not the one the object it extends carries.
//!
//! RULE: an append — a `PutObject` carrying `x-amz-write-offset-bytes`, which "specifies the
//! offset for appending data to existing objects in bytes" and is "only supported for objects
//! in the Amazon S3 Express One Zone storage class in directory buckets"
//! (`PutObjectRequest$WriteOffsetBytes`) — extends an object that is already stored under ONE
//! server-side encryption ("the server-side encryption algorithm that was used when you store
//! this object", `PutObjectOutput$ServerSideEncryption`), so it is served only where the
//! encryption the write SETTLES ON is that same one. The settings a write settles on are the
//! ones it names itself, else the ones the S3 Express session it presents was established with
//! ("Amazon S3 will use the encryption settings values from the `CreateSession` request to
//! protect new objects in the directory bucket", `PutObjectRequest$ServerSideEncryption`), else
//! the bucket's own default encryption configuration. An append that settles on another
//! encryption is refused with the modelled `EncryptionTypeMismatch` — `errorKind client`,
//! `httpError 400`, and the fixed sentence that shape's own documentation states
//! (`smithy_query(query="shape",shape="EncryptionTypeMismatch")`): "the existing object was
//! created with a different encryption type. Subsequent write requests must include the
//! appropriate encryption parameters in the request or while creating the session" — and the
//! object is left exactly as it was, bytes, size and encryption alike.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the DIRECTION of the difference — an append settling on SSE-KMS onto an object stored
//!   under SSE-S3, and the mirror, SSE-S3 onto an object stored under SSE-KMS;
//! * WHERE the encryption the append settles on comes from — the request's own
//!   `x-amz-server-side-encryption`, the bucket's default after `PutBucketEncryption` moved it,
//!   and the session the request presents;
//! * and WHETHER the two agree at all: the served control rows, one of them a session
//!   established BEFORE the bucket's default moved, which settles the object's own encryption
//!   and is served even though the bucket's default is now another — the row that keeps the
//!   rule from being read as one about the bucket's configuration.
//!
//! Every assertion drives a real HTTP request through the router (the harness, the
//! directory-bucket create, the object writer and readers, the encryption configuration and the
//! KMS-backed engine are the ones this crate's suites already own), so what is pinned is the
//! wire answer and the state the refusal leaves behind.

use service_com_amazonaws_s3_amazons3::service::express_session::SESSION_TOKEN_HEADER;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{put_encryption, Rule};
use super::bucket_lifecycle::{send, send_bytes, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::kms_key_references::{created_key, router_with_kms};
use super::object_and_tagging_roundtrip::{get_object, put_object, text};
use super::object_conditional_reads::head_object;

/// The zone the directory buckets below are placed in; such a bucket's name states that same
/// zone (`<base>--<zone-id>--x-s3`).
const ZONE_ID: &str = "use1-az4";

/// The bound header an encryption algorithm travels in, on a write and on every answer about an
/// object (`ServerSideEncryption: {httpHeader: "x-amz-server-side-encryption"}`).
const ALGORITHM_HEADER: &str = "x-amz-server-side-encryption";

/// The one beside it that names the KMS key an SSE-KMS object is protected by
/// (`SSEKMSKeyId: {httpHeader: "x-amz-server-side-encryption-aws-kms-key-id"}`).
const KEY_ID_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";

/// `PutObjectRequest$WriteOffsetBytes` binds `x-amz-write-offset-bytes` — the header that makes
/// a write an APPEND.
const WRITE_OFFSET_HEADER: &str = "x-amz-write-offset-bytes";

/// The header a served append reports the object's new size in
/// (`PutObjectOutput$Size`: "the size of the object in bytes. This will only be present if you
/// append to an object").
const OBJECT_SIZE_HEADER: &str = "x-amz-object-size";

/// The code, status and sentence S3 refuses an append across an encryption difference with: the
/// `errorKind client` / `httpError 400` error shape `PutObject` declares and the fixed text its
/// own documentation states (`smithy_query(query="shape",shape="EncryptionTypeMismatch")`).
const ENCRYPTION_TYPE_MISMATCH: &str = "EncryptionTypeMismatch";
/// See [`ENCRYPTION_TYPE_MISMATCH`].
const ENCRYPTION_TYPE_MISMATCH_STATUS: u16 = 400;
/// See [`ENCRYPTION_TYPE_MISMATCH`].
const ENCRYPTION_TYPE_MISMATCH_MESSAGE: &str =
    "The existing object was created with a different encryption type. Subsequent write \
     requests must include the appropriate encryption parameters in the request or while \
     creating the session.";

/// The key every row writes and appends to, and the bytes of each half.
const KEY: &str = "journal/append.log";
const SEED: &[u8] = b"first chunk";
const CHUNK: &[u8] = b" and appended";

/// One of the two server-side encryptions a directory bucket serves: "for directory buckets,
/// there are only two supported options for server-side encryption: server-side encryption with
/// Amazon S3 managed keys (SSE-S3) (`AES256`) and server-side encryption with KMS keys (SSE-KMS)
/// (`aws:kms`)" (`CreateSessionRequest$ServerSideEncryption`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sse {
    /// `AES256`.
    S3,
    /// `aws:kms`, under the customer managed key each row creates.
    Kms,
}

impl Sse {
    /// The algorithm as the `ServerSideEncryption` enum spells it
    /// (`smithy_query(query="shape",shape="ServerSideEncryption")`).
    fn algorithm(self) -> &'static str {
        match self {
            Sse::S3 => "AES256",
            Sse::Kms => "aws:kms",
        }
    }

    /// The headers a request names this encryption with: the algorithm, and for SSE-KMS the key
    /// the object is to be protected by.
    fn named(self, key_arn: &str) -> Vec<(&'static str, &str)> {
        match self {
            Sse::S3 => vec![(ALGORITHM_HEADER, self.algorithm())],
            Sse::Kms => vec![
                (ALGORITHM_HEADER, self.algorithm()),
                (KEY_ID_HEADER, key_arn),
            ],
        }
    }

    /// The bucket default encryption configuration that names this encryption.
    fn rule(self, key_arn: &str) -> Rule {
        match self {
            Sse::S3 => Rule::by_default(self.algorithm()),
            Sse::Kms => Rule::by_default(self.algorithm()).with_key(key_arn),
        }
    }
}

/// Which S3 Express session, if any, the append presents — and when it was established, which
/// is what decides the encryption it committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Session {
    /// The append presents none, so the bucket's own default decides.
    None,
    /// Established BEFORE `PutBucketEncryption` moved the bucket's default: it committed the
    /// encryption the object is stored under.
    BeforeTheMove,
    /// Established AFTER it: it committed the default the bucket carries now.
    AfterTheMove,
}

/// One row: the case, the encryption the object is stored under, the default the bucket is moved
/// to after it is written, the session the append presents, the encryption the append names
/// itself, and whether the rule serves it.
struct Row {
    case: &'static str,
    object: Sse,
    moved_default: Option<Sse>,
    session: Session,
    named: Option<Sse>,
    served: bool,
}

/// The rows, spanning the direction of the difference, where the append's encryption comes from,
/// and whether the two agree.
const ROWS: &[Row] = &[
    Row {
        case: "an append naming nothing under the bucket's unchanged default",
        object: Sse::S3,
        moved_default: None,
        session: Session::None,
        named: None,
        served: true,
    },
    Row {
        case: "an append naming the object's own encryption",
        object: Sse::S3,
        moved_default: None,
        session: Session::None,
        named: Some(Sse::S3),
        served: true,
    },
    Row {
        case: "an append naming SSE-KMS onto an SSE-S3 object",
        object: Sse::S3,
        moved_default: None,
        session: Session::None,
        named: Some(Sse::Kms),
        served: false,
    },
    Row {
        case: "an append under a bucket default moved to SSE-KMS",
        object: Sse::S3,
        moved_default: Some(Sse::Kms),
        session: Session::None,
        named: None,
        served: false,
    },
    Row {
        case: "an append under a session established after the default moved to SSE-KMS",
        object: Sse::S3,
        moved_default: Some(Sse::Kms),
        session: Session::AfterTheMove,
        named: None,
        served: false,
    },
    Row {
        case: "an append under a session established before the default moved to SSE-KMS",
        object: Sse::S3,
        moved_default: Some(Sse::Kms),
        session: Session::BeforeTheMove,
        named: None,
        served: true,
    },
    Row {
        case: "an append naming SSE-S3 onto an SSE-KMS object",
        object: Sse::Kms,
        moved_default: None,
        session: Session::None,
        named: Some(Sse::S3),
        served: false,
    },
    Row {
        case: "an append under a bucket default moved back to SSE-S3, onto an SSE-KMS object",
        object: Sse::Kms,
        moved_default: Some(Sse::S3),
        session: Session::None,
        named: None,
        served: false,
    },
    Row {
        case: "an append naming SSE-KMS onto an SSE-KMS object",
        object: Sse::Kms,
        moved_default: None,
        session: Session::None,
        named: Some(Sse::Kms),
        served: true,
    },
];

/// `PUT /<bucket>/<key>` carrying `x-amz-write-offset-bytes` — an APPENDING `PutObject`.
async fn append_object(
    router: &MultiServiceRouter,
    bucket_name: &str,
    key: &str,
    offset: usize,
    chunk: &[u8],
    headers: &[(&str, &str)],
) -> Answer {
    let offset = offset.to_string();
    let mut all: Vec<(&str, &str)> = vec![(WRITE_OFFSET_HEADER, offset.as_str())];
    all.extend_from_slice(headers);
    send_bytes(router, "PUT", &format!("/{bucket_name}/{key}"), &all, chunk).await
}

/// `GET /<bucket>?session` — `CreateSession` — and the token it vended, which a Zonal endpoint
/// call presents in `x-amz-s3session-token`.
async fn session_token(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let vended = send(router, "GET", &format!("/{name}?session"), &[], "").await;
    assert_eq!(
        vended.status, 200,
        "case {case:?}: the session on {name:?} must be vended, got {} with body {:?}",
        vended.status,
        text(&vended)
    );
    let token = vended.element("SessionToken").unwrap_or_default();
    assert!(
        !token.is_empty(),
        "case {case:?}: the session on {name:?} must carry a SessionToken, got {:?}",
        text(&vended)
    );
    token
}

/// RULE: an append extends an object only where the encryption the write settles on — its own
/// headers, else the session it presents, else the bucket's default — is the one that object is
/// stored under; otherwise it is refused `EncryptionTypeMismatch` (400) with that code's fixed
/// sentence and the object is left exactly as it was.
#[tokio::test]
async fn an_append_settling_on_another_encryption_is_refused_encryption_type_mismatch() {
    let router = router_with_kms();
    let (_key_id, key_arn) = created_key(&router, "an append across an encryption change").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("appendsse{index}--{ZONE_ID}--x-s3");
        directory_bucket(&router, &name, ZONE_ID).await;

        // The object the row's append extends, written naming its own encryption so what the
        // append is judged against is stated rather than inherited.
        let written = put_object(&router, &name, KEY, SEED, &row.object.named(&key_arn)).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the object must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
        assert_eq!(
            written.header(ALGORITHM_HEADER).as_deref(),
            Some(row.object.algorithm()),
            "case {case:?}: the object must be stored under {:?}, got {:?}",
            row.object.algorithm(),
            written.header(ALGORITHM_HEADER)
        );

        // A session established BEFORE the bucket's default moves commits the encryption in
        // force now, which is the object's own.
        let before = match row.session {
            Session::BeforeTheMove => Some(session_token(&router, case, &name).await),
            _ => None,
        };

        if let Some(moved) = row.moved_default {
            let configured = put_encryption(&router, &name, &[moved.rule(&key_arn)]).await;
            assert_eq!(
                configured.status, 200,
                "case {case:?}: the bucket must take its new default encryption, got {} with \
                 body {:?}",
                configured.status,
                text(&configured)
            );
        }

        // And one established AFTER it commits the default the bucket carries now.
        let after = match row.session {
            Session::AfterTheMove => Some(session_token(&router, case, &name).await),
            _ => None,
        };

        let token = before.or(after);
        let mut headers: Vec<(&str, &str)> = row
            .named
            .map(|named| named.named(&key_arn))
            .unwrap_or_default();
        if let Some(token) = token.as_deref() {
            headers.push((SESSION_TOKEN_HEADER, token));
        }
        let appended = append_object(&router, &name, KEY, SEED.len(), CHUNK, &headers).await;

        // What the object holds afterwards, which is what an append either performed or did not.
        let (expected_bytes, expected_size) = if row.served {
            (
                [SEED, CHUNK].concat(),
                SEED.len() + CHUNK.len(),
            )
        } else {
            (SEED.to_vec(), SEED.len())
        };
        if row.served {
            assert_eq!(
                appended.status, 200,
                "case {case:?}: the append must be served, got {} with body {:?}",
                appended.status,
                text(&appended)
            );
            assert_eq!(
                appended.header(OBJECT_SIZE_HEADER).as_deref(),
                Some(expected_size.to_string().as_str()),
                "case {case:?}: the served append must report the new size {expected_size}, got \
                 {:?}",
                appended.header(OBJECT_SIZE_HEADER)
            );
        } else {
            assert_eq!(
                appended.status, ENCRYPTION_TYPE_MISMATCH_STATUS,
                "case {case:?}: expected HTTP {ENCRYPTION_TYPE_MISMATCH_STATUS}, got {} with \
                 body {:?}",
                appended.status,
                text(&appended)
            );
            assert_eq!(
                appended.error_code(),
                ENCRYPTION_TYPE_MISMATCH,
                "case {case:?}: expected the {ENCRYPTION_TYPE_MISMATCH} code, got {:?}",
                appended.error_code()
            );
            assert_eq!(
                appended.error_message(),
                ENCRYPTION_TYPE_MISMATCH_MESSAGE,
                "case {case:?}: expected the sentence that code publishes, got {:?}",
                appended.error_message()
            );
        }

        // The object the append was judged against: its bytes, its size and its encryption,
        // every one of them unchanged by a refusal.
        let read = get_object(&router, &name, KEY, "", &[]).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the object must still be served, got {} with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.body.as_ref(),
            expected_bytes.as_slice(),
            "case {case:?}: expected the object to hold {:?}, got {:?}",
            String::from_utf8_lossy(&expected_bytes),
            text(&read)
        );
        let headed = head_object(&router, &name, KEY, "", &[]).await;
        assert_eq!(
            headed.header("content-length").as_deref(),
            Some(expected_size.to_string().as_str()),
            "case {case:?}: expected the object to be {expected_size} bytes, got {:?}",
            headed.header("content-length")
        );
        assert_eq!(
            headed.header(ALGORITHM_HEADER).as_deref(),
            Some(row.object.algorithm()),
            "case {case:?}: expected the object to still report {:?}, got {:?}",
            row.object.algorithm(),
            headed.header(ALGORITHM_HEADER)
        );
        if row.object == Sse::Kms {
            assert_eq!(
                headed.header(KEY_ID_HEADER).as_deref(),
                Some(key_arn.as_str()),
                "case {case:?}: expected the object to still name the key it was written \
                 under, got {:?}",
                headed.header(KEY_ID_HEADER)
            );
        }
    }
}
