// SPDX-License-Identifier: CC0-1.0

//! S3 Express One Zone: the KEYS a rename may name, and the object an APPEND may extend.
//!
//! Every assertion drives a real HTTP request through the router (the harness, the
//! directory-bucket create and the KMS-backed engine are the ones [`super::bucket_lifecycle`],
//! [`super::directory_bucket_sessions_and_appends`] and [`super::kms_key_references`] already
//! own), so what is pinned is the wire behaviour — status, error code, sentence, and the bytes a
//! later read serves.
//!
//! The rules under test, with their sources:
//!
//! * a directory bucket "organizes keys hierarchically into directories" with `/` between
//!   them, and `RenameObject` gives an existing object "the new name of the object as the
//!   destination within the same directory bucket" (its own documentation) — an OBJECT, so
//!   NEITHER the name it moves nor the name it moves it to may end in that delimiter, which S3
//!   refuses `InvalidRequest` (400) naming both members: "Both Key and SourceKey must not end
//!   in the delimiter";
//! * an append — "`x-amz-write-offset-bytes` specifies the offset for appending data to
//!   existing objects in bytes. The offset must be equal to the size of the existing object
//!   being appended to" (`PutObjectRequest$WriteOffsetBytes`) — EXTENDS the object that is
//!   already there, and an object is stored under ONE server-side encryption algorithm ("the
//!   server-side encryption algorithm that was used when you store this object",
//!   `PutObjectOutput$ServerSideEncryption`), so the bytes it adds are only stored where the
//!   encryption the write settles on is the one that object carries. A write naming none takes
//!   the bucket's DEFAULT configuration, so an append made after `PutBucketEncryption` changed
//!   that default asks for an object encrypted one way to be extended under another: the
//!   modelled `EncryptionTypeMismatch` (400) `PutObject` declares, whose own documentation
//!   states that condition's fixed sentence, and nothing is appended.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{put_encryption, Rule};
use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::kms_key_references::{created_key, router_with_kms};
use super::object_and_tagging_roundtrip::{get_object, put_object, text};

/// The zone the directory buckets below are placed in; such a bucket's name states that same
/// zone (`<base>--<zone-id>--x-s3`).
const ZONE_ID: &str = "use1-az4";

/// The code S3 refuses a request it cannot carry out as given with, and its status — the
/// `httpError 400` the `InvalidRequest` shape declares
/// (`smithy_query(query="shape",shape="InvalidRequest")`).
const INVALID_REQUEST: &str = "InvalidRequest";
/// See [`INVALID_REQUEST`].
const INVALID_REQUEST_STATUS: u16 = 400;

/// The code S3 refuses an append across an encryption change with, its status and its sentence
/// — the `errorKind client` / `httpError 400` error shape and the fixed text its own
/// documentation states (`smithy_query(query="shape",shape="EncryptionTypeMismatch")`).
const ENCRYPTION_TYPE_MISMATCH: &str = "EncryptionTypeMismatch";
/// See [`ENCRYPTION_TYPE_MISMATCH`].
const ENCRYPTION_TYPE_MISMATCH_STATUS: u16 = 400;
/// See [`ENCRYPTION_TYPE_MISMATCH`].
const ENCRYPTION_TYPE_MISMATCH_MESSAGE: &str =
    "The existing object was created with a different encryption type. Subsequent write \
     requests must include the appropriate encryption parameters in the request or while \
     creating the session.";

/// The sentence S3 refuses a rename either of whose keys ends in the delimiter with, naming the
/// two members rather than either key.
const DELIMITER_TERMINATED_KEY_MESSAGE: &str =
    "Both Key and SourceKey must not end in the delimiter";

/// `PUT /<bucket>/<key>?renameObject` — `RenameObject`, carrying the source in
/// `x-amz-rename-source`.
async fn rename_object(
    router: &MultiServiceRouter,
    bucket_name: &str,
    key: &str,
    source: &str,
) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket_name}/{key}?renameObject"),
        &[("x-amz-rename-source", source)],
        "",
    )
    .await
}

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
    let mut all: Vec<(&str, &str)> = vec![("x-amz-write-offset-bytes", offset.as_str())];
    all.extend_from_slice(headers);
    send_bytes(router, "PUT", &format!("/{bucket_name}/{key}"), &all, chunk).await
}

/// RULE: neither key of a rename may end in the directory delimiter.
///
/// The rows differ along what the rule generalises over: WHICH key ends in the delimiter (the
/// destination, the source, both), how deep the key is (a top-level name and one inside a
/// directory), the form the source is written in (the key alone and the key with the bucket in
/// front of it) — with the control row that names neither key that way and is served.
#[tokio::test]
async fn neither_key_of_a_rename_may_end_in_the_delimiter() {
    let router = router();
    let name = format!("renamekeys--{ZONE_ID}--x-s3");
    directory_bucket(&router, &name, ZONE_ID).await;

    // Every object a row renames, written first so a refusal is about the KEYS and not about a
    // source that is not there.
    for key in ["filed", "deeper/filed", "ending/"] {
        let written = put_object(&router, &name, key, b"payload", &[]).await;
        assert_eq!(
            written.status, 200,
            "the object {key:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }

    // (case, the destination key, the source as the header spells it, the status, the code).
    let rows: &[(&str, &str, String, u16, &str)] = &[
        (
            "a destination naming a directory",
            "filed/",
            "filed".to_string(),
            INVALID_REQUEST_STATUS,
            INVALID_REQUEST,
        ),
        (
            "a destination naming a directory inside one",
            "deeper/filed/",
            "deeper/filed".to_string(),
            INVALID_REQUEST_STATUS,
            INVALID_REQUEST,
        ),
        (
            "a SOURCE naming a directory, qualified by the bucket",
            "moved",
            format!("{name}/ending/"),
            INVALID_REQUEST_STATUS,
            INVALID_REQUEST,
        ),
        (
            "both keys naming a directory",
            "ending/",
            format!("{name}/ending/"),
            INVALID_REQUEST_STATUS,
            INVALID_REQUEST,
        ),
        (
            "neither key naming a directory",
            "renamed",
            "filed".to_string(),
            200,
            "",
        ),
    ];

    for (case, key, source, status, code) in rows {
        let answered = rename_object(&router, &name, key, source).await;
        assert_eq!(
            answered.status, *status,
            "case {case:?}: expected HTTP {status}, got {} with body {:?}",
            answered.status,
            text(&answered)
        );
        if *status == 200 {
            continue;
        }
        assert_eq!(
            answered.error_code(),
            *code,
            "case {case:?}: expected the {code} code, got {:?}",
            answered.error_code()
        );
        assert_eq!(
            answered.error_message(),
            DELIMITER_TERMINATED_KEY_MESSAGE,
            "case {case:?}: expected the sentence naming both members, got {:?}",
            answered.error_message()
        );
        // A refused rename moves nothing: the object the source names is still there, under
        // its own name, with the bytes it held.
        let source_key = source
            .strip_prefix(&format!("{name}/"))
            .unwrap_or(source.as_str());
        let read = get_object(&router, &name, source_key, "", &[]).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the refused rename must leave {source_key:?} where it was, got {} \
             with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            text(&read),
            "payload",
            "case {case:?}: the refused rename must leave the bytes of {source_key:?} alone, \
             got {:?}",
            text(&read)
        );
    }

    // And the served row really moved the object: the destination holds the bytes.
    let moved = get_object(&router, &name, "renamed", "", &[]).await;
    assert_eq!(
        moved.status, 200,
        "case \"neither key naming a directory\": the destination must hold the object, got {} \
         with body {:?}",
        moved.status,
        text(&moved)
    );
}

/// RULE: an append extends the object it names only where the encryption it would be stored
/// under is the one that object carries.
///
/// The rows differ along what the rule generalises over: WHETHER the encryption the append
/// settles on is the object's — the bucket's default unchanged, the same default named
/// explicitly by the request, an append naming another algorithm itself, and a default
/// `PutBucketEncryption` has since changed — and along the state each leaves behind, which is
/// asserted after every row.
#[tokio::test]
async fn an_append_extends_only_an_object_of_its_own_encryption() {
    let router = router_with_kms();
    let (_key_id, key_arn) = created_key(&router, "an append across a default encryption").await;
    let name = format!("appendkeys--{ZONE_ID}--x-s3");
    directory_bucket(&router, &name, ZONE_ID).await;

    // The object every row appends to, written under the bucket's default encryption (SSE-S3,
    // the base default of a bucket no configuration has changed).
    let first = b"first chunk; ";
    let written = put_object(&router, &name, "journal", first, &[]).await;
    assert_eq!(
        written.status, 200,
        "the object must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // An append under that same default EXTENDS it, which is the control the rule is read
    // against: the stored bytes are the two chunks and the write reports the new size.
    let second = b"second chunk; ";
    let appended = append_object(&router, &name, "journal", first.len(), second, &[]).await;
    assert_eq!(
        appended.status, 200,
        "case \"the bucket's default unchanged\": expected the append to be served, got {} with \
         body {:?}",
        appended.status,
        text(&appended)
    );
    assert_eq!(
        appended.header("x-amz-object-size").as_deref(),
        Some((first.len() + second.len()).to_string().as_str()),
        "case \"the bucket's default unchanged\": expected the appended size, got {:?}",
        appended.header("x-amz-object-size")
    );

    // So does one that NAMES that same configuration itself: what matters is the configuration,
    // not whether the request spelled it.
    let third = b"third chunk; ";
    let named = append_object(
        &router,
        &name,
        "journal",
        first.len() + second.len(),
        third,
        &[("x-amz-server-side-encryption", "AES256")],
    )
    .await;
    assert_eq!(
        named.status, 200,
        "case \"the same configuration named by the request\": expected the append to be served, \
         got {} with body {:?}",
        named.status,
        text(&named)
    );

    let stored = first.len() + second.len() + third.len();
    let expected_bytes = String::from_utf8(
        [first.as_slice(), second.as_slice(), third.as_slice()].concat(),
    )
    .expect("the chunks are text");

    // An append naming ANOTHER algorithm asks for the object to be extended under an
    // encryption it is not stored under, which is refused and appends nothing.
    let other_algorithm = append_object(
        &router,
        &name,
        "journal",
        stored,
        b"never appended",
        &[
            ("x-amz-server-side-encryption", "aws:kms"),
            ("x-amz-server-side-encryption-aws-kms-key-id", &key_arn),
        ],
    )
    .await;
    assert_refused(
        "an append naming another algorithm",
        &other_algorithm,
    );

    // And so is one made after `PutBucketEncryption` CHANGED the bucket's default: the append
    // names nothing at all, and the configuration it would now be stored under is no longer the
    // object's.
    let configured = put_encryption(
        &router,
        &name,
        &[Rule::by_default("aws:kms").with_key(&key_arn)],
    )
    .await;
    assert_eq!(
        configured.status, 200,
        "the bucket must take its new default encryption, got {} with body {:?}",
        configured.status,
        text(&configured)
    );
    let across_the_change =
        append_object(&router, &name, "journal", stored, b"never appended", &[]).await;
    assert_refused("an append across a changed default", &across_the_change);

    // Nothing was appended by either refusal: the object still holds exactly the chunks the
    // served appends added.
    let read = get_object(&router, &name, "journal", "", &[]).await;
    assert_eq!(
        read.status, 200,
        "the object must still be served, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        text(&read),
        expected_bytes,
        "the refused appends must leave the object's bytes alone, got {:?}",
        text(&read)
    );
    assert_eq!(
        read.header("x-amz-server-side-encryption").as_deref(),
        Some("AES256"),
        "the refused appends must leave the object's encryption alone, got {:?}",
        read.header("x-amz-server-side-encryption")
    );

    // A write that REPLACES the object rather than appending to it is not bound by the rule at
    // all: it stores a new object, under the configuration in force now.
    let replaced = put_object(&router, &name, "journal", b"replaced", &[]).await;
    assert_eq!(
        replaced.status, 200,
        "case \"a replacing write under the new default\": expected it to be served, got {} with \
         body {:?}",
        replaced.status,
        text(&replaced)
    );
    assert_eq!(
        replaced.header("x-amz-server-side-encryption").as_deref(),
        Some("aws:kms"),
        "case \"a replacing write under the new default\": expected the new default's algorithm, \
         got {:?}",
        replaced.header("x-amz-server-side-encryption")
    );
}

/// Assert `answer` is the refusal an append of another encryption earns: the modelled
/// `EncryptionTypeMismatch`, its status and its sentence, the three the model declares for that
/// error (`smithy_query(query="shape",shape="EncryptionTypeMismatch")`: `errorKind client`,
/// `httpError 400`, and the documentation that shape states, which is the code's fixed text).
fn assert_refused(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, ENCRYPTION_TYPE_MISMATCH_STATUS,
        "case {case:?}: expected HTTP {ENCRYPTION_TYPE_MISMATCH_STATUS}, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        ENCRYPTION_TYPE_MISMATCH,
        "case {case:?}: expected the {ENCRYPTION_TYPE_MISMATCH} code, got {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        ENCRYPTION_TYPE_MISMATCH_MESSAGE,
        "case {case:?}: expected the sentence that code publishes, got {:?}",
        answer.error_message()
    );
}
