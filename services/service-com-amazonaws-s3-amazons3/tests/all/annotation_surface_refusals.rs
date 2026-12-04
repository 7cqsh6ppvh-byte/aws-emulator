// SPDX-License-Identifier: CC0-1.0

//! What the OBJECT-ANNOTATION surface refuses, and in which class.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle, object-round-trip and annotation suites in this crate already own), so
//! what is pinned is the wire behaviour — status, error code and `<Message>` — and what the
//! store holds afterwards, rather than any handler's internals.
//!
//! The rules under test, each with its source:
//!
//! 1. An annotation NAME is spelled out of letters, decimal digits and the separators a
//!    namespaced name is written with. A name that states nothing at all is its own class —
//!    the field the request did not state — and every other break of the spelling rules is
//!    the invalid-name class; both HTTP 400, and the same refusal wherever the name arrives
//!    (the write, the read, the delete), since "annotation names are UTF-8 encoded"
//!    (`DeleteObjectAnnotationRequest$AnnotationName`) and the model states no `pattern` for
//!    one (`smithy_query(query="shape",shape="AnnotationName")`).
//! 2. A PAYLOAD is refused for the bound it broke: "Must be between 1 byte and 1 MiB in size,
//!    and must be valid UTF-8 encoded text. If the payload contains invalid UTF-8 bytes, the
//!    request fails with HTTP 415 (Unsupported Media Type)"
//!    (`PutObjectAnnotationRequest$AnnotationPayload`) — under the floor, past the ceiling,
//!    and not text, each its own code and sentence.
//! 3. "Objects encrypted with SSE-C cannot have annotations" (`PutObjectAnnotation`'s own
//!    documentation), so an annotation write against such an object is refused and records
//!    nothing.
//! 4. A `versionId` that names a DELETE MARKER names no object, so the method is one that
//!    resource does not allow: 405, with the two delete-marker headers.
//! 5. The object's own precondition is judged BEFORE the annotation the request names, so a
//!    stale `x-amz-object-if-match` is 412 whether or not that name is one this service
//!    accepts and whether or not the object carries it.
//! 6. A DELETE is stated by its EFFECT: the model declares no not-there error for it, where
//!    the READ of the same subresource declares `NoSuchAnnotation`, so a removal of a name the
//!    object does not carry is served and the delete is idempotent.
//! 7. "Annotations are not supported by the following features: … and S3 Express One Zone
//!    (directory buckets)" (same documentation): every annotation call against a directory
//!    bucket is refused 501, and "for directory buckets, annotations are not supported. Use
//!    `EXCLUDE` to copy objects to directory buckets without errors. If you specify `COPY` for
//!    a directory bucket, the request returns HTTP 501 (Not Implemented)"
//!    (`CopyObjectRequest$AnnotationDirective`) — so a copy into one is refused exactly when
//!    it asks for annotations, and served when it excludes them.
//! 8. The annotation directive states which of the SOURCE's annotations a copy carries over,
//!    so a self-copy that changes only it changes nothing about the object and is refused 400.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send_bytes, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::kms_key_references::copy_object;
use super::object_and_tagging_roundtrip::{bucket, expected_etag, put_object, text};
use super::object_annotation_removal::delete_annotation;
use super::object_annotations::{
    get_annotation, get_annotation_at, put_annotation, put_annotation_at,
};
use super::object_customer_key_encryption::{
    borrowed, bucket_permitting_customer_keys, customer_key, presenting,
};
use super::object_versioning::{delete_object, set_versioning};

/// The codes and sentences the refusals below carry, spelled out here rather than read from
/// the service's own constants: what this suite pins is the wire contract a client branches
/// on, not the implementation's spelling of it.
///
/// A name that states nothing is the field-not-stated class, the way a batch delete's entry
/// identifying no object is (`UserKeyMustBeSpecified`, "User key must be specified.").
const NAME_REQUIRED_CODE: &str = "UserAnnotationNameMustBeSpecified";
/// See [`NAME_REQUIRED_CODE`].
const NAME_REQUIRED_MESSAGE: &str = "You must specify a user annotation name.";
/// Every other break of the spelling rules.
const INVALID_ANNOTATION_CODE: &str = "InvalidAnnotation";
/// See [`INVALID_ANNOTATION_CODE`] — the sentence a name spelled with a character no name
/// carries is refused with.
const INVALID_CHARACTERS_MESSAGE: &str = "Your annotation name contains invalid characters.";

/// A payload under the one-byte floor and one past the 1 MiB ceiling: the two size classes,
/// with the sentence each carries.
const ENTITY_TOO_SMALL_CODE: &str = "EntityTooSmall";
/// See [`ENTITY_TOO_SMALL_CODE`].
const ENTITY_TOO_SMALL_MESSAGE: &str = "Your proposed upload is smaller than the minimum allowed size";
/// See [`ENTITY_TOO_SMALL_CODE`].
const ENTITY_TOO_LARGE_CODE: &str = "EntityTooLarge";
/// See [`ENTITY_TOO_LARGE_CODE`].
const ENTITY_TOO_LARGE_MESSAGE: &str = "Your proposed upload exceeds the maximum allowed size";
/// A payload that is not UTF-8 text, which is about the MEDIA TYPE of what was sent.
const UNSUPPORTED_MEDIA_TYPE_CODE: &str = "UnsupportedMediaType";
/// See [`UNSUPPORTED_MEDIA_TYPE_CODE`].
const UNSUPPORTED_MEDIA_TYPE_MESSAGE: &str =
    "The request payload contains an unsupported media type.";

/// The published payload bounds, in bytes: "Must be between 1 byte and 1 MiB in size"
/// (`PutObjectAnnotationRequest$AnnotationPayload`), written out here so a row sits on the
/// bound the API publishes rather than on one the crate computes.
const MIN_PAYLOAD_BYTES: usize = 1;
/// See [`MIN_PAYLOAD_BYTES`].
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

/// The refusal an annotation write against an object stored under a customer-provided key
/// earns: a request S3 cannot carry out, at HTTP 400.
const INVALID_REQUEST_CODE: &str = "InvalidRequest";
/// See [`INVALID_REQUEST_CODE`] — the sentence that rule publishes.
const CUSTOMER_KEY_MESSAGE: &str =
    "Adding metadata to object with CUSTOMER_MANAGED encryption is not supported";

/// The refusal an object-level call addressed at a DELETE MARKER earns.
const METHOD_NOT_ALLOWED_CODE: &str = "MethodNotAllowed";
/// See [`METHOD_NOT_ALLOWED_CODE`].
const METHOD_NOT_ALLOWED_MESSAGE: &str = "The specified method is not allowed against this resource.";

/// The refusal a conditional call whose condition does not hold earns.
const PRECONDITION_FAILED_CODE: &str = "PreconditionFailed";
/// See [`PRECONDITION_FAILED_CODE`].
const PRECONDITION_FAILED_MESSAGE: &str = "At least one of the pre-conditions you specified did not hold";

/// The refusal every call asking a DIRECTORY bucket for annotations earns.
const NOT_IMPLEMENTED_CODE: &str = "NotImplemented";
/// See [`NOT_IMPLEMENTED_CODE`].
const ANNOTATIONS_UNSUPPORTED_MESSAGE: &str = "Annotations are not supported for S3 directory buckets.";

/// The sentence a self-copy that would change nothing about the object earns.
const SELF_COPY_MESSAGE: &str = "This copy request is illegal because it is trying to copy an \
                                 object to itself without changing the object's metadata, \
                                 storage class, website redirect location or encryption \
                                 attributes.";

/// `length` bytes of valid UTF-8 text, cycling the printable ASCII range from a fixed start,
/// so a large payload is varied without anything random — and still text, which is what an
/// annotation payload has to be.
fn text_of(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| b'!' + u8::try_from(index % 90).unwrap_or(0))
        .collect()
}

/// An object to hang annotations on, failing the test when the service did not store it.
async fn object(router: &MultiServiceRouter, bucket_name: &str, key: &str, body: &[u8]) -> Answer {
    let written = put_object(router, bucket_name, key, body, &[]).await;
    assert_eq!(
        written.status, 200,
        "the object {key:?} must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );
    written
}

/// `GET /<bucket>/<key>?annotation&x-id=ListObjectAnnotations` — `ListObjectAnnotations`.
async fn list_annotations(router: &MultiServiceRouter, bucket_name: &str, key: &str) -> Answer {
    let uri = format!("/{bucket_name}/{key}?annotation&x-id=ListObjectAnnotations");
    send_bytes(router, "GET", &uri, &[], b"").await
}

/// One row of the name table: the case, the name the request carries, and the code and
/// sentence every annotation call refuses it with — or `None` for a name the surface accepts.
struct NameRow {
    case: &'static str,
    name: String,
    refusal: Option<(&'static str, &'static str)>,
}

/// RULE 1: an annotation name is spelled out of letters, decimal digits and the namespaced
/// separators; a name stating nothing is its own class, and every other break is the
/// invalid-name one — identically on the write, the read and the delete.
///
/// The rows differ along what the rule generalises over: the CLASS of character a name
/// carries (a symbol, a space, a colon, a path separator, a numeric character that is no
/// decimal digit, a numeral letter), WHERE it carries it (at the front, inside, at the end),
/// the script its letters and digits are written in (Latin, Greek, Arabic-Indic and
/// Devanagari digits, a fullwidth digit) and a name with no character at all.
#[tokio::test]
async fn an_annotation_name_is_spelled_out_of_letters_decimal_digits_and_separators() {
    let router = router();
    let name = "annotation-name-alphabet";
    bucket(&router, name).await;
    object(&router, name, "data.json", b"{}").await;

    let refused_characters = Some((INVALID_ANNOTATION_CODE, INVALID_CHARACTERS_MESSAGE));
    let rows = vec![
        NameRow {
            case: "nothing at all",
            name: String::new(),
            refusal: Some((NAME_REQUIRED_CODE, NAME_REQUIRED_MESSAGE)),
        },
        NameRow {
            case: "a symbol inside the name",
            name: "bad!name".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a space inside the name",
            name: "two words".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a colon, which this namespace is not spelled with",
            name: "team:review".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a path separator inside the name",
            name: "draft/notes".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a leading path separator",
            name: "/notes".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a trailing path separator",
            name: "notes/".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a vulgar fraction, a number that is no decimal digit",
            name: "page\u{bd}".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a superscript, a number that is no decimal digit",
            name: "page\u{b2}".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "a Roman numeral, a numeral letter rather than a decimal digit",
            name: "page\u{2167}".to_string(),
            refusal: refused_characters,
        },
        NameRow {
            case: "letters, decimal digits and all three separators",
            name: "team.review-notes_2026".to_string(),
            refusal: None,
        },
        NameRow {
            case: "letters outside ASCII",
            name: "donn\u{e9}es-\u{3b1}\u{3bd}\u{3b8}".to_string(),
            refusal: None,
        },
        NameRow {
            case: "Arabic-Indic decimal digits",
            name: "page-\u{663}\u{664}".to_string(),
            refusal: None,
        },
        NameRow {
            case: "Devanagari decimal digits",
            name: "page-\u{966}\u{967}".to_string(),
            refusal: None,
        },
        NameRow {
            case: "fullwidth decimal digits",
            name: "page-\u{ff11}\u{ff12}".to_string(),
            refusal: None,
        },
    ];

    for row in &rows {
        let NameRow {
            case,
            name: annotation,
            refusal,
        } = row;
        let written = put_annotation(&router, name, "data.json", annotation, b"payload", &[]).await;
        let read = get_annotation(&router, name, "data.json", annotation).await;
        let removed = delete_annotation(&router, name, "data.json", annotation, "", &[]).await;

        match refusal {
            None => {
                assert_eq!(
                    written.status, 200,
                    "case {case:?}: the write of a name this surface accepts is served, got {} \
                     with body {:?}",
                    written.status,
                    text(&written)
                );
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: the stored annotation must read back, got {} with body {:?}",
                    read.status,
                    text(&read)
                );
                assert_eq!(
                    read.body.as_ref(),
                    b"payload",
                    "case {case:?}: expected the stored payload back, got {:?}",
                    String::from_utf8_lossy(&read.body)
                );
                assert_eq!(
                    removed.status, 204,
                    "case {case:?}: the delete of that name is served, got {} with body {:?}",
                    removed.status,
                    text(&removed)
                );
            }
            Some((code, message)) => {
                for (call, refused) in [
                    ("PutObjectAnnotation", &written),
                    ("GetObjectAnnotation", &read),
                    ("DeleteObjectAnnotation", &removed),
                ] {
                    assert_eq!(
                        refused.status, 400,
                        "case {case:?}/{call}: expected HTTP 400, got {} with body {:?}",
                        refused.status,
                        text(refused)
                    );
                    assert_eq!(
                        refused.error_code(),
                        *code,
                        "case {case:?}/{call}: expected the error code {code:?}, got {:?}",
                        refused.error_code()
                    );
                    assert_eq!(
                        refused.error_message(),
                        *message,
                        "case {case:?}/{call}: expected the published sentence {message:?}, got \
                         {:?}",
                        refused.error_message()
                    );
                }
                // A name the write refused records nothing, so the listing of the object
                // reports it under no entry. (A name that states nothing names no entry to
                // look for.)
                if !annotation.is_empty() {
                    let listed = text(&list_annotations(&router, name, "data.json").await);
                    assert!(
                        !listed.contains(annotation.as_str()),
                        "case {case:?}: a refused name must not be recorded, got listing \
                         {listed:?}"
                    );
                }
            }
        }
    }
}

/// One row of the payload table: the case, the payload the write carries, and the refusal it
/// earns — or `None` for a payload inside both bounds.
struct PayloadRow {
    case: &'static str,
    name: &'static str,
    payload: Vec<u8>,
    refusal: Option<(u16, &'static str, &'static str)>,
}

/// RULE 2: an annotation payload is refused for the BOUND it broke — the size floor, the size
/// ceiling or the UTF-8 rule — and a payload inside them is stored.
///
/// The rows walk each published bound from both sides (nothing at all, exactly one byte,
/// exactly 1 MiB, one byte past it) and both ways bytes fail to be text (a lone 0xFF, a
/// truncated multi-byte sequence), with a multi-byte UTF-8 payload for the served case.
#[tokio::test]
async fn an_annotation_payload_is_refused_for_the_bound_it_broke() {
    let router = router();
    let name = "annotation-payload-bounds";
    bucket(&router, name).await;
    object(&router, name, "data.json", b"{}").await;

    let rows = vec![
        PayloadRow {
            case: "nothing at all, under the published floor",
            name: "empty",
            payload: Vec::new(),
            refusal: Some((400, ENTITY_TOO_SMALL_CODE, ENTITY_TOO_SMALL_MESSAGE)),
        },
        PayloadRow {
            case: "exactly the floor",
            name: "one-byte",
            payload: text_of(MIN_PAYLOAD_BYTES),
            refusal: None,
        },
        PayloadRow {
            case: "multi-byte UTF-8 text",
            name: "unicode",
            payload: "valeur — oui ✓".as_bytes().to_vec(),
            refusal: None,
        },
        PayloadRow {
            case: "exactly the ceiling",
            name: "one-mebibyte",
            payload: text_of(MAX_PAYLOAD_BYTES),
            refusal: None,
        },
        PayloadRow {
            case: "one byte past the ceiling",
            name: "past-the-ceiling",
            payload: text_of(MAX_PAYLOAD_BYTES + 1),
            refusal: Some((400, ENTITY_TOO_LARGE_CODE, ENTITY_TOO_LARGE_MESSAGE)),
        },
        PayloadRow {
            case: "a byte that encodes no character",
            name: "lone-ff",
            payload: vec![0xFF],
            refusal: Some((
                415,
                UNSUPPORTED_MEDIA_TYPE_CODE,
                UNSUPPORTED_MEDIA_TYPE_MESSAGE,
            )),
        },
        PayloadRow {
            case: "a truncated multi-byte sequence",
            name: "truncated",
            payload: vec![b'o', b'k', 0xE2, 0x9C],
            refusal: Some((
                415,
                UNSUPPORTED_MEDIA_TYPE_CODE,
                UNSUPPORTED_MEDIA_TYPE_MESSAGE,
            )),
        },
    ];

    for row in &rows {
        let PayloadRow {
            case,
            name: annotation,
            payload,
            refusal,
        } = row;
        let written = put_annotation(&router, name, "data.json", annotation, payload, &[]).await;
        let read = get_annotation(&router, name, "data.json", annotation).await;
        match refusal {
            None => {
                assert_eq!(
                    written.status, 200,
                    "case {case:?}: a payload inside both bounds is stored, got {} with body {:?}",
                    written.status,
                    text(&written)
                );
                assert_eq!(
                    read.body.len(),
                    payload.len(),
                    "case {case:?}: expected {} stored bytes back, got {}",
                    payload.len(),
                    read.body.len()
                );
            }
            Some((status, code, message)) => {
                assert_eq!(
                    written.status, *status,
                    "case {case:?}: expected HTTP {status}, got {} with body {:?}",
                    written.status,
                    text(&written)
                );
                assert_eq!(
                    written.error_code(),
                    *code,
                    "case {case:?}: expected the error code {code:?}, got {:?}",
                    written.error_code()
                );
                assert_eq!(
                    written.error_message(),
                    *message,
                    "case {case:?}: expected the published sentence {message:?}, got {:?}",
                    written.error_message()
                );
                // A refused write records nothing, so the name is not one the object carries.
                assert_eq!(
                    read.status, 404,
                    "case {case:?}: a refused write records nothing, so the read answers 404, \
                     got {} with body {:?}",
                    read.status,
                    text(&read)
                );
            }
        }
    }
}

/// RULE 3: an annotation write against an object stored under a customer-provided key is
/// refused, and records nothing.
///
/// The rows differ along the key material and the FORM and size of the object, none of which
/// the rule depends on — and one object of the same bucket stored WITHOUT such a key takes
/// the identical write, so what the refusal is about is the object's encryption.
#[tokio::test]
async fn an_annotation_write_against_a_customer_key_object_is_refused() {
    let router = router();
    let name = "annotation-sse-c";
    bucket_permitting_customer_keys(&router, name).await;

    // (case, the key seed, the object key, the bytes stored there).
    let sealed: [(&str, u8, &str, &[u8]); 3] = [
        ("a plain key", 1, "sealed.txt", b"sealed bytes"),
        (
            "another key and a key with separators",
            7,
            "reports/2026/sealed.csv",
            b"region,total\n",
        ),
        ("a third key and a larger object", 29, "bulk.bin", b"x"),
    ];

    for (case, seed, key, body) in sealed {
        let presented = presenting(&customer_key(seed));
        let stored = put_object(&router, name, key, body, &borrowed(&presented)).await;
        assert_eq!(
            stored.status, 200,
            "case {case:?}: the SSE-C object must be stored first, got {} with body {:?}",
            stored.status,
            text(&stored)
        );

        let refused = put_annotation(&router, name, key, "review", b"annotation payload", &[]).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_REQUEST_CODE,
            "case {case:?}: expected the error code {INVALID_REQUEST_CODE:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            CUSTOMER_KEY_MESSAGE,
            "case {case:?}: expected the published sentence, got {:?}",
            refused.error_message()
        );

        // Nothing was recorded: the object carries no annotation under that name.
        let read = get_annotation(&router, name, key, "review").await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: the refused write must have recorded nothing, got {} with body {:?}",
            read.status,
            text(&read)
        );
    }

    // The same write against an object of the same bucket stored under no customer key is
    // served, so the refusal is about the object's encryption and not about the bucket.
    object(&router, name, "plain.txt", b"plain bytes").await;
    let served = put_annotation(&router, name, "plain.txt", "review", b"annotation payload", &[])
        .await;
    assert_eq!(
        served.status, 200,
        "an object stored under no customer key takes the annotation, got {} with body {:?}",
        served.status,
        text(&served)
    );
}

/// RULE 4: a `versionId` that names a delete marker names no object, so the annotation call is
/// refused for the METHOD, naming the marker in the two delete-marker headers.
///
/// Both calls that take a `versionId` and act on an annotation are driven: the write and the
/// delete.
#[tokio::test]
async fn an_annotation_call_addressed_at_a_delete_marker_is_refused_for_the_method() {
    let router = router();
    let name = "annotation-delete-marker";
    bucket(&router, name).await;
    set_versioning(&router, name, "Enabled").await;
    object(&router, name, "versioned.txt", b"the first revision").await;

    let marked = delete_object(&router, name, "versioned.txt", "").await;
    assert_eq!(
        marked.status, 204,
        "the delete that places the marker must be served, got {} with body {:?}",
        marked.status,
        text(&marked)
    );
    let marker = marked
        .header("x-amz-version-id")
        .expect("a delete in a versioning-enabled bucket reports the marker's version id");
    assert_eq!(
        marked.header("x-amz-delete-marker").as_deref(),
        Some("true"),
        "the delete must report that it placed a marker, got {:?}",
        marked.header("x-amz-delete-marker")
    );

    let query = format!("&versionId={marker}");
    let write = put_annotation_at(
        &router,
        name,
        "versioned.txt",
        "review",
        &query,
        b"annotation payload",
        &[],
    )
    .await;
    let removal = delete_annotation(&router, name, "versioned.txt", "review", &query, &[]).await;

    for (call, refused) in [
        ("PutObjectAnnotation", &write),
        ("DeleteObjectAnnotation", &removal),
    ] {
        assert_eq!(
            refused.status, 405,
            "case {call}: expected HTTP 405 against a delete marker, got {} with body {:?}",
            refused.status,
            text(refused)
        );
        assert_eq!(
            refused.error_code(),
            METHOD_NOT_ALLOWED_CODE,
            "case {call}: expected the error code {METHOD_NOT_ALLOWED_CODE:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            METHOD_NOT_ALLOWED_MESSAGE,
            "case {call}: expected the published sentence, got {:?}",
            refused.error_message()
        );
        assert_eq!(
            refused.header("x-amz-delete-marker").as_deref(),
            Some("true"),
            "case {call}: the refusal must report that the version is a marker, got {:?}",
            refused.header("x-amz-delete-marker")
        );
        assert_eq!(
            refused.header("x-amz-version-id").as_deref(),
            Some(marker.as_str()),
            "case {call}: the refusal must name the marker it was addressed at, got {:?}",
            refused.header("x-amz-version-id")
        );
    }
}

/// RULE 5: the OBJECT's precondition is judged before the annotation the request names, so a
/// stale `x-amz-object-if-match` is 412 whatever that name is.
///
/// The rows differ along the name beside the stale condition: one the object carries, one it
/// does not, one no name of the namespace could be spelled, and one that states nothing at
/// all — the rule is about the object, so every row answers the same.
#[tokio::test]
async fn a_stale_object_if_match_is_refused_before_the_annotation_name_is_resolved() {
    let router = router();
    let name = "annotation-stale-if-match";
    bucket(&router, name).await;
    let body = b"the object this annotation hangs on";
    object(&router, name, "conditional.txt", body).await;
    let held = put_annotation(&router, name, "conditional.txt", "held", b"kept", &[]).await;
    assert_eq!(
        held.status, 200,
        "the annotation the rows are judged beside must be written first, got {} with body {:?}",
        held.status,
        text(&held)
    );
    // A tag of OTHER bytes, so it is a tag this object never carried.
    let stale = expected_etag(b"bytes this object never held");

    for (case, annotation) in [
        ("a name the object carries", "held"),
        ("a name the object does not carry", "never-written"),
        ("a name no name of this namespace could be", "draft/notes"),
        ("a name that states nothing at all", ""),
    ] {
        let condition: [(&str, &str); 1] = [("x-amz-object-if-match", stale.as_str())];
        let write = put_annotation(
            &router,
            name,
            "conditional.txt",
            annotation,
            b"only on a match",
            &condition,
        )
        .await;
        let removal =
            delete_annotation(&router, name, "conditional.txt", annotation, "", &condition).await;
        for (call, refused) in [
            ("PutObjectAnnotation", &write),
            ("DeleteObjectAnnotation", &removal),
        ] {
            assert_eq!(
                refused.status, 412,
                "case {case:?}/{call}: expected HTTP 412, got {} with body {:?}",
                refused.status,
                text(refused)
            );
            assert_eq!(
                refused.error_code(),
                PRECONDITION_FAILED_CODE,
                "case {case:?}/{call}: expected the error code {PRECONDITION_FAILED_CODE:?}, \
                 got {:?}",
                refused.error_code()
            );
            assert_eq!(
                refused.error_message(),
                PRECONDITION_FAILED_MESSAGE,
                "case {case:?}/{call}: expected the published sentence, got {:?}",
                refused.error_message()
            );
            assert_eq!(
                refused.element("Condition").as_deref(),
                Some("x-amz-object-if-match"),
                "case {case:?}/{call}: the refusal must name the condition that did not hold, \
                 got {:?} in {:?}",
                refused.element("Condition"),
                text(refused)
            );
        }
    }

    // Nothing was written or removed: the annotation the object carried is still there, with
    // the payload the first write recorded.
    let still = get_annotation(&router, name, "conditional.txt", "held").await;
    assert_eq!(
        still.status, 200,
        "a refused condition must leave the annotation there, got {} with body {:?}",
        still.status,
        text(&still)
    );
    assert_eq!(
        still.body.as_ref(),
        b"kept",
        "the stored payload must be untouched, got {:?}",
        String::from_utf8_lossy(&still.body)
    );
}

/// RULE 6: a delete of a name the addressed object does not carry is SERVED — the state it
/// asks for is the state the object is in — so the delete is idempotent, while the READ of
/// the same name is refused about the annotation.
///
/// The rows differ along how the name comes to be absent: never written, written and already
/// deleted, written on ANOTHER object, and written on another VERSION of the same key.
#[tokio::test]
async fn a_delete_of_an_absent_annotation_is_served_and_the_read_of_it_is_not() {
    let router = router();
    let name = "annotation-idempotent-delete";
    bucket(&router, name).await;
    set_versioning(&router, name, "Enabled").await;
    let first = object(&router, name, "versioned.txt", b"the first revision").await;
    let noncurrent = first
        .header("x-amz-version-id")
        .expect("a write into a versioning-enabled bucket reports the version it stored");
    object(&router, name, "versioned.txt", b"the second revision").await;
    object(&router, name, "elsewhere.txt", b"another object").await;

    // One annotation on the NONCURRENT version and one on the other object, so two rows
    // address a name that exists somewhere else.
    for (key, query) in [
        ("versioned.txt", format!("&versionId={noncurrent}")),
        ("elsewhere.txt", String::new()),
    ] {
        let written = put_annotation_at(&router, name, key, "stage", &query, b"curated", &[]).await;
        assert_eq!(
            written.status, 200,
            "the annotation on {key:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }
    // And one on the current version, which the second row deletes twice.
    let written = put_annotation(&router, name, "versioned.txt", "owner", b"data team", &[]).await;
    assert_eq!(
        written.status, 200,
        "the annotation the repeated delete removes must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    // (case, the name the delete addresses, how many deletes of it to drive).
    let rows: [(&str, &str, u8); 4] = [
        ("a name never written", "never-written", 1),
        ("a name written and then deleted twice", "owner", 2),
        ("a name another object carries", "stage", 1),
        (
            "a name another version of the same key carries",
            "stage",
            1,
        ),
    ];

    for (case, annotation, attempts) in rows {
        for attempt in 1..=attempts {
            let removed = delete_annotation(&router, name, "versioned.txt", annotation, "", &[])
                .await;
            assert_eq!(
                removed.status, 204,
                "case {case:?} (attempt {attempt}): a delete is served whether or not the name \
                 is there, got {} with body {:?}",
                removed.status,
                text(&removed)
            );
            assert!(
                removed.body.is_empty(),
                "case {case:?} (attempt {attempt}): a 204 carries no body, got {:?}",
                text(&removed)
            );
        }
        // The READ of the same name is refused about the annotation, which is the difference
        // the model draws between the two calls.
        let read = get_annotation(&router, name, "versioned.txt", annotation).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: the read of an absent name is refused, got {} with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.error_code(),
            "NoSuchAnnotation",
            "case {case:?}: expected the error code \"NoSuchAnnotation\", got {:?}",
            read.error_code()
        );
    }

    // No delete above touched the annotations of the OTHER object or of the other version.
    let elsewhere = get_annotation(&router, name, "elsewhere.txt", "stage").await;
    assert_eq!(
        elsewhere.status, 200,
        "the other object's annotation must be untouched, got {} with body {:?}",
        elsewhere.status,
        text(&elsewhere)
    );
    let other_version = get_annotation_at(
        &router,
        name,
        "versioned.txt",
        "stage",
        &format!("&versionId={noncurrent}"),
    )
    .await;
    assert_eq!(
        other_version.status, 200,
        "the other version's annotation must be untouched, got {} with body {:?}",
        other_version.status,
        text(&other_version)
    );
}

/// RULE 7, first half: every annotation call against a DIRECTORY bucket is refused for the
/// plane that kind of bucket does not have, and records nothing.
#[tokio::test]
async fn the_annotation_surface_is_not_served_for_a_directory_bucket() {
    let router = router();
    let directory = "annotation-zonal--use1-az4--x-s3";
    directory_bucket(&router, directory, "use1-az4").await;
    object(&router, directory, "data.json", b"{}").await;

    let write = put_annotation(&router, directory, "data.json", "review", b"payload", &[]).await;
    let read = get_annotation(&router, directory, "data.json", "review").await;
    let listing = list_annotations(&router, directory, "data.json").await;
    let removal = delete_annotation(&router, directory, "data.json", "review", "", &[]).await;

    for (call, refused) in [
        ("PutObjectAnnotation", &write),
        ("GetObjectAnnotation", &read),
        ("ListObjectAnnotations", &listing),
        ("DeleteObjectAnnotation", &removal),
    ] {
        assert_eq!(
            refused.status, 501,
            "case {call}: expected HTTP 501 against a directory bucket, got {} with body {:?}",
            refused.status,
            text(refused)
        );
        assert_eq!(
            refused.error_code(),
            NOT_IMPLEMENTED_CODE,
            "case {call}: expected the error code {NOT_IMPLEMENTED_CODE:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            ANNOTATIONS_UNSUPPORTED_MESSAGE,
            "case {call}: expected the published sentence, got {:?}",
            refused.error_message()
        );
    }
}

/// RULE 7, second half, and RULE 8: a copy into a directory bucket is refused exactly when it
/// asks for the source's annotations, and a self-copy that changes only the directive is
/// refused for changing nothing.
///
/// The rows differ along what the rule generalises over: whether the request STATES the
/// directive and which value it states, and whether the source carries annotations at all.
#[tokio::test]
async fn a_copy_asking_for_annotations_in_a_directory_bucket_is_refused() {
    let router = router();
    let general = "annotation-copy-source";
    bucket(&router, general).await;
    object(&router, general, "annotated.txt", b"copied bytes").await;
    object(&router, general, "bare.txt", b"copied bytes").await;
    for annotation in ["owner", "stage"] {
        let written =
            put_annotation(&router, general, "annotated.txt", annotation, b"value", &[]).await;
        assert_eq!(
            written.status, 200,
            "the source's annotation {annotation:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }
    let directory = "annotation-copy-zonal--use1-az4--x-s3";
    directory_bucket(&router, directory, "use1-az4").await;

    // (case, the source key, the directive the copy states, whether the copy is refused).
    let rows: [(&str, &str, Option<&str>, bool); 5] = [
        (
            "an annotated source and no directive, which is COPY",
            "annotated.txt",
            None,
            true,
        ),
        (
            "an annotated source and the directive COPY",
            "annotated.txt",
            Some("COPY"),
            true,
        ),
        (
            "a source carrying none and the directive COPY, which asks for the plane",
            "bare.txt",
            Some("COPY"),
            true,
        ),
        (
            "an annotated source and the directive EXCLUDE",
            "annotated.txt",
            Some("EXCLUDE"),
            false,
        ),
        (
            "a source carrying none and no directive",
            "bare.txt",
            None,
            false,
        ),
    ];

    for (index, (case, source, directive, refused)) in rows.iter().enumerate() {
        let destination = format!("copied-{index}.txt");
        let headers: Vec<(&str, &str)> = directive
            .map(|value| vec![("x-amz-object-annotation-directive", value)])
            .unwrap_or_default();
        let copied = copy_object(
            &router,
            directory,
            &destination,
            &format!("/{general}/{source}"),
            &headers,
        )
        .await;
        match refused {
            true => {
                assert_eq!(
                    copied.status, 501,
                    "case {case:?}: expected HTTP 501, got {} with body {:?}",
                    copied.status,
                    text(&copied)
                );
                assert_eq!(
                    copied.error_code(),
                    NOT_IMPLEMENTED_CODE,
                    "case {case:?}: expected the error code {NOT_IMPLEMENTED_CODE:?}, got {:?}",
                    copied.error_code()
                );
                assert_eq!(
                    copied.error_message(),
                    ANNOTATIONS_UNSUPPORTED_MESSAGE,
                    "case {case:?}: expected the published sentence, got {:?}",
                    copied.error_message()
                );
                // The refused copy wrote nothing at the destination key.
                let absent = send_bytes(
                    &router,
                    "HEAD",
                    &format!("/{directory}/{destination}"),
                    &[],
                    b"",
                )
                .await;
                assert_eq!(
                    absent.status, 404,
                    "case {case:?}: a refused copy must write nothing, got {} at the \
                     destination key",
                    absent.status
                );
            }
            false => {
                assert_eq!(
                    copied.status, 200,
                    "case {case:?}: expected the copy to be served, got {} with body {:?}",
                    copied.status,
                    text(&copied)
                );
                let stored = send_bytes(
                    &router,
                    "HEAD",
                    &format!("/{directory}/{destination}"),
                    &[],
                    b"",
                )
                .await;
                assert_eq!(
                    stored.status, 200,
                    "case {case:?}: the served copy must have written the destination, got {}",
                    stored.status
                );
            }
        }
    }

    // RULE 8: a self-copy inside the general purpose bucket that changes only the annotation
    // directive changes nothing about the object, whichever value it names.
    for directive in ["COPY", "EXCLUDE"] {
        let refused = copy_object(
            &router,
            general,
            "annotated.txt",
            &format!("/{general}/annotated.txt"),
            &[("x-amz-object-annotation-directive", directive)],
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {directive:?}: a self-copy changing only the directive is refused, got {} with \
             body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_REQUEST_CODE,
            "case {directive:?}: expected the error code {INVALID_REQUEST_CODE:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            SELF_COPY_MESSAGE,
            "case {directive:?}: expected the published sentence, got {:?}",
            refused.error_message()
        );
        // The source's annotations are untouched by the refusal.
        for annotation in ["owner", "stage"] {
            let read = get_annotation(&router, general, "annotated.txt", annotation).await;
            assert_eq!(
                read.status, 200,
                "case {directive:?}: the refused self-copy must leave {annotation:?} there, got \
                 {} with body {:?}",
                read.status,
                text(&read)
            );
        }
    }
}
