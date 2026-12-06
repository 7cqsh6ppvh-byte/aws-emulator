// SPDX-License-Identifier: CC0-1.0

//! The `failureReason` a batch operation reports beside a per-item `failureCode`.
//!
//! The rule under test: a batch operation that answers 200 and reports an entry it could
//! not act on reports, in `failureReason`, the one fixed sentence the service uses for
//! that failure class — the same text for every entry of the class, interpolating nothing
//! the request supplied, because the offending entry itself travels in the failure's own
//! identifier member (`LayerFailure$layerDigest`, `ImageFailure$imageId`). The reason is
//! the only human-readable explanation a client gets for such an entry (the call
//! succeeded), so a client can branch on it with a constant string.
//!
//! The model documents `LayerFailure$failureReason` and `ImageFailure$failureReason` only
//! as "The reason for the failure"
//! (`smithy_query(query="shape", shape="LayerFailure,ImageFailure")`), so the text per
//! class is the service's recorded behaviour; the classes themselves come from the
//! model's `LayerFailureCode` and `ImageFailureCode` enums.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler and serialization — the same path a client takes. The wire plumbing is the
//! crate's shared harness (`tests/all/wire.rs`); the seeding helpers are the lifecycle
//! suite's.

use serde_json::{json, Value};

use crate::repository_image_lifecycle::{given_repository, manifest_digest};
use crate::wire::{at, emulator, ok};

/// The `LayerFailureCode` values, from the model's enum
/// (`smithy_query(query="shape", shape="LayerFailureCode")` →
/// `["InvalidLayerDigest", "MissingLayerDigest"]`).
const INVALID_LAYER_DIGEST: &str = "InvalidLayerDigest";
/// See [`INVALID_LAYER_DIGEST`].
const MISSING_LAYER_DIGEST: &str = "MissingLayerDigest";

/// The `ImageFailureCode` values this suite covers, from the model's enum
/// (`smithy_query(query="shape", shape="ImageFailureCode")`, which also carries the
/// upstream and KMS classes a cached copy reports).
const MISSING_DIGEST_AND_TAG: &str = "MissingDigestAndTag";
/// See [`MISSING_DIGEST_AND_TAG`].
const INVALID_IMAGE_DIGEST: &str = "InvalidImageDigest";
/// See [`MISSING_DIGEST_AND_TAG`].
const IMAGE_NOT_FOUND: &str = "ImageNotFound";
/// See [`MISSING_DIGEST_AND_TAG`]. Shared with the suite that covers this class over every
/// pairing of a stored digest with another image's tag (`image_tag_digest_mismatch_reason`),
/// so the class is spelled in one place.
pub(crate) const IMAGE_TAG_DOES_NOT_MATCH_DIGEST: &str = "ImageTagDoesNotMatchDigest";

/// The reason reported for a `layerDigests` entry that is not a content digest. Spelled
/// out literally here, as a client pinned to it spells it, so a change in the service's
/// wording fails this suite.
const INVALID_LAYER_DIGEST_REASON: &str =
    "Invalid request parameters: layer digest does not match expected regex.";
/// The reason reported for a `layerDigests` entry that carries no digest at all.
const MISSING_LAYER_DIGEST_REASON: &str = "Invalid request parameters: layer digest cannot be null";
/// The reason reported for an `imageIds` entry carrying neither member.
const MISSING_DIGEST_AND_TAG_REASON: &str =
    "Invalid request parameters: both tag and digest cannot be null";
/// The reason reported for an `imageIds` entry whose `imageDigest` is not a content
/// digest. The regex it states is the model's own digest pattern (`LayerDigest`,
/// `^[a-zA-Z0-9-_+.]+:[a-fA-F0-9]+$`).
const INVALID_IMAGE_DIGEST_REASON: &str = "Invalid request parameters: image digest should \
     satisfy the regex '[a-zA-Z0-9-_+.]+:[a-fA-F0-9]+'";
/// The reason reported for an `imageIds` entry nothing in the repository answers to.
const IMAGE_NOT_FOUND_REASON: &str = "Requested image not found";
/// The reason reported for an `imageIds` entry whose two members name different images.
/// A public registry reports the same classes in the same words
/// (`service-com-amazonaws-ecrpublic-spencerfrontendservice`). Shared with
/// `image_tag_digest_mismatch_reason`, so the sentence is spelled in one place.
pub(crate) const IMAGE_TAG_DOES_NOT_MATCH_DIGEST_REASON: &str =
    "Invalid request parameters: given tag does not map to the given digest";

/// A Docker image manifest V2 schema 2. The manifests this suite pushes reference no
/// blob: what is under test is how an unresolvable entry is REPORTED, not the blobs a
/// repository holds.
const MANIFEST_STORED: &str = concat!(
    r#"{"schemaVersion":2,"#,
    r#""mediaType":"application/vnd.docker.distribution.manifest.v2+json"}"#
);

/// A second stored manifest, so a digest and a tag can name different images.
const MANIFEST_OTHER: &str = r#"{"schemaVersion":2,"other":"stored"}"#;

/// A manifest nothing is ever pushed under, so its digest names no stored image.
const MANIFEST_NEVER_PUSHED: &str = r#"{"schemaVersion":2,"never":"pushed"}"#;

/// One row of the layer table: the case name, the digest the request names, and the
/// `LayerFailureCode` class it can only be answered as.
type LayerRow = (&'static str, String, &'static str);

/// One row of the image table: the case name, the `imageIds` entry, its
/// `ImageFailureCode` class and the reason reported for that class.
type ImageRow = (&'static str, Value, &'static str, &'static str);

/// The fixed reason the service reports for a `LayerFailureCode`.
fn layer_reason(code: &str) -> &'static str {
    match code {
        MISSING_LAYER_DIGEST => MISSING_LAYER_DIGEST_REASON,
        _ => INVALID_LAYER_DIGEST_REASON,
    }
}

/// Assert that `failure` reports `code` with the fixed reason for that class, and that
/// the reason carries none of `supplied` — the values the request itself sent.
///
/// A value shorter than three characters is skipped: it is too short for "contains" to
/// say anything about interpolation.
pub(crate) fn assert_fixed_reason(
    case: &str,
    failure: &Value,
    code: &str,
    reason: &str,
    supplied: &[&str],
) {
    assert_eq!(
        at(failure, "/failureCode"),
        json!(code),
        "case {case:?}: expected failureCode {code}, got {failure:?}"
    );
    let reported = at(failure, "/failureReason");
    assert_eq!(
        reported,
        json!(reason),
        "case {case:?}: expected failureReason {reason:?}, got {reported:?}"
    );
    let text = reported.as_str().unwrap_or_default().to_string();
    for value in supplied {
        if value.len() < 3 {
            continue;
        }
        assert!(
            !text.contains(value),
            "case {case:?}: the reason is fixed text for its class, so it must not carry the \
             requested {value:?}, got {text:?}"
        );
    }
}

/// The failures one answer reported, in the order the batch reports them.
pub(crate) fn failures(case: &str, answer: &Value) -> Vec<Value> {
    answer["failures"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the answer must carry a failures list: {answer:?}"))
}

/// The repository every image case reads: one manifest under a tag, a second manifest
/// under another tag, both seeded through `PutImage` so a resolution can only come from
/// the persisted push.
async fn seeded_images(router: &smithy_server_runtime::MultiServiceRouter, name: &str) {
    given_repository(router, name, json!({})).await;
    for (case, manifest, tag) in [
        ("the stored manifest", MANIFEST_STORED, "stored"),
        ("the other stored manifest", MANIFEST_OTHER, "other"),
    ] {
        ok(
            router,
            case,
            "PutImage",
            &json!({"repositoryName": name, "imageManifest": manifest, "imageTag": tag}),
        )
        .await;
    }
}

/// Every malformed `layerDigests` entry is reported with the fixed reason for its class,
/// whatever the entry carries and whichever repository is asked.
///
/// The rows differ along WHICH part of the digest form is broken — the separator, the
/// algorithm, the encoded value, its alphabet — along length, and along carrying nothing
/// at all, which is the other class the model declares.
#[tokio::test]
async fn a_layer_failure_reports_the_fixed_reason_for_its_class() {
    let router = emulator();
    given_repository(&router, "layers", json!({})).await;
    // A second repository, to show the reason is a statement about the ENTRY and not
    // about what any repository holds.
    given_repository(&router, "other-layers", json!({})).await;

    let rows: Vec<LayerRow> = vec![
        (
            "a bare hex string with no algorithm prefix",
            "29a539533a52add2666af72bc2719758ed46f9b9753f8806e47636af202be4a1".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "a word that is no digest at all",
            "not-a-digest".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an algorithm with no encoded value",
            "sha256:".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an encoded value with no algorithm",
            ":abcdef".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an encoded value that is not hexadecimal",
            "sha256:zzzzzz".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an algorithm carrying a character the digest form excludes",
            "sha 256:abcdef".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an encoded value whose letters are outside the hexadecimal alphabet",
            "sha512:ABCDEFGZ".to_string(),
            INVALID_LAYER_DIGEST,
        ),
        (
            // `BatchedOperationLayerDigest` is `@length(min: 0, max: 1000)`, so an entry
            // this long is still deserialized and answered per entry.
            "an entry at the longest length the model allows",
            "z".repeat(1000),
            INVALID_LAYER_DIGEST,
        ),
        (
            "an entry carrying no digest at all",
            String::new(),
            MISSING_LAYER_DIGEST,
        ),
    ];

    for (case, digest, code) in &rows {
        for repository in ["layers", "other-layers"] {
            let answer = ok(
                &router,
                case,
                "BatchCheckLayerAvailability",
                &json!({"repositoryName": repository, "layerDigests": [digest]}),
            )
            .await;
            let reported = failures(case, &answer);
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: expected exactly one failure in {repository}, got {reported:?}"
            );
            assert_fixed_reason(case, &reported[0], code, layer_reason(code), &[digest]);
            assert_eq!(
                at(&reported[0], "/layerDigest"),
                json!(digest),
                "case {case:?}: the offending entry travels in layerDigest, got {:?}",
                reported[0]
            );
        }
    }

    // The same entries in ONE batch, beside a well-formed digest the repository does not
    // hold: each failure keeps its own class's reason, and the addressed layer is no
    // failure at all.
    let absent = manifest_digest(MANIFEST_NEVER_PUSHED);
    let mut digests: Vec<String> = rows.iter().map(|(_, digest, _)| digest.clone()).collect();
    digests.push(absent.clone());
    let answer = ok(
        &router,
        "the whole table in one batch",
        "BatchCheckLayerAvailability",
        &json!({"repositoryName": "layers", "layerDigests": digests}),
    )
    .await;
    let reported = failures("the whole table in one batch", &answer);
    assert_eq!(
        reported.len(),
        rows.len(),
        "only the entries addressing no layer are failures, got {reported:?}"
    );
    for ((case, digest, code), failure) in rows.iter().zip(reported.iter()) {
        assert_fixed_reason(case, failure, code, layer_reason(code), &[digest]);
    }
    assert_eq!(
        at(&answer, "/layers"),
        json!([{"layerDigest": absent, "layerAvailability": "UNAVAILABLE"}]),
        "the well-formed digest addresses a layer and is reported there, got {answer:?}"
    );
}

/// Every unresolvable `imageIds` entry is reported with the fixed reason for its class,
/// by both operations that resolve an identifier per entry.
///
/// The rows differ along which members the entry carries, whether each names a stored
/// image, whether the two agree, and how the digest is malformed.
#[tokio::test]
async fn an_image_failure_reports_the_fixed_reason_for_its_class() {
    let router = emulator();
    seeded_images(&router, "images").await;
    let stored = manifest_digest(MANIFEST_STORED);
    let absent = manifest_digest(MANIFEST_NEVER_PUSHED);

    let rows: Vec<ImageRow> = vec![
        (
            "an entry carrying neither member",
            json!({}),
            MISSING_DIGEST_AND_TAG,
            MISSING_DIGEST_AND_TAG_REASON,
        ),

        (
            "a digest that is no content digest at all",
            json!({"imageDigest": "not-a-digest"}),
            INVALID_IMAGE_DIGEST,
            INVALID_IMAGE_DIGEST_REASON,
        ),
        (
            "a digest whose encoded value is not hexadecimal",
            json!({"imageDigest": "sha256:zzzz"}),
            INVALID_IMAGE_DIGEST,
            INVALID_IMAGE_DIGEST_REASON,
        ),
        (
            "a malformed digest beside a tag that does resolve",
            json!({"imageDigest": "sha256:", "imageTag": "stored"}),
            INVALID_IMAGE_DIGEST,
            INVALID_IMAGE_DIGEST_REASON,
        ),
        (
            "a tag nothing in the repository carries",
            json!({"imageTag": "no-such-tag-at-all"}),
            IMAGE_NOT_FOUND,
            IMAGE_NOT_FOUND_REASON,
        ),
        (
            "a well-formed digest nothing was pushed under",
            json!({"imageDigest": absent.clone()}),
            IMAGE_NOT_FOUND,
            IMAGE_NOT_FOUND_REASON,
        ),
        (
            "a stored digest with a tag that resolves to another image",
            json!({"imageDigest": stored.clone(), "imageTag": "other"}),
            IMAGE_TAG_DOES_NOT_MATCH_DIGEST,
            IMAGE_TAG_DOES_NOT_MATCH_DIGEST_REASON,
        ),
    ];

    for (case, image_id, code, reason) in &rows {
        // Both operations resolve an `imageIds` entry the same way, so both report the
        // same reason for the same entry. Neither resolves here, so the delete deletes
        // nothing and the repository is unchanged between rows.
        for operation in ["BatchGetImage", "BatchDeleteImage"] {
            let answer = ok(
                &router,
                case,
                operation,
                &json!({"repositoryName": "images", "imageIds": [image_id.clone()]}),
            )
            .await;
            let reported = failures(case, &answer);
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: expected exactly one failure from {operation}, got {reported:?}"
            );
            let supplied: Vec<&str> = ["/imageDigest", "/imageTag"]
                .iter()
                .filter_map(|member| image_id.pointer(member).and_then(Value::as_str))
                .collect();
            assert_fixed_reason(case, &reported[0], code, reason, &supplied);
            assert_eq!(
                at(&reported[0], "/imageId"),
                image_id.clone(),
                "case {case:?}: the offending entry travels in imageId, got {:?}",
                reported[0]
            );
        }
    }

    // Nothing resolved, so nothing was deleted: both stored images are still listed.
    let listed = ok(
        &router,
        "after the failing batches",
        "ListImages",
        &json!({"repositoryName": "images"}),
    )
    .await;
    assert_eq!(
        listed["imageIds"].as_array().map(Vec::len).unwrap_or_default(),
        2,
        "the failing entries deleted nothing, got {listed:?}"
    );
}

/// The reason is a statement about the ENTRY: the same under-specified identifier reads
/// the same whatever else the batch carries — its position, how many entries there are,
/// which repository is named — and however many of them fail.
#[tokio::test]
async fn the_reason_does_not_depend_on_the_rest_of_the_batch() {
    let router = emulator();
    seeded_images(&router, "context").await;
    seeded_images(&router, "context-two").await;
    let stored = manifest_digest(MANIFEST_STORED);

    // Rows: the repository asked, the entries sent, and how many entries precede the
    // under-specified one.
    let cases: Vec<(&str, &str, Vec<Value>, usize)> = vec![
        ("alone in the batch", "context", vec![json!({})], 0),
        (
            "after an entry that resolves",
            "context",
            vec![json!({"imageTag": "stored"}), json!({})],
            0,
        ),
        (
            "between entries that resolve, in another repository",
            "context-two",
            vec![
                json!({"imageDigest": stored.clone()}),
                json!({}),
                json!({"imageTag": "other"}),
            ],
            0,
        ),
        (
            "after another kind of failure",
            "context",
            vec![json!({"imageTag": "no-such-tag-at-all"}), json!({})],
            1,
        ),
        (
            "last of many under-specified entries",
            "context",
            vec![json!({}), json!({}), json!({}), json!({})],
            3,
        ),
    ];

    for (case, repository, image_ids, preceding) in &cases {
        let answer = ok(
            &router,
            case,
            "BatchGetImage",
            &json!({"repositoryName": repository, "imageIds": image_ids.clone()}),
        )
        .await;
        let reported = failures(case, &answer);
        let failure = reported.get(*preceding).cloned().unwrap_or(Value::Null);
        assert_fixed_reason(
            case,
            &failure,
            MISSING_DIGEST_AND_TAG,
            MISSING_DIGEST_AND_TAG_REASON,
            &[stored.as_str()],
        );
    }

    // A batch whose every entry is under-specified reports one identical reason per
    // entry — a client matching a constant string matches all of them.
    let answer = ok(
        &router,
        "every entry under-specified",
        "BatchDeleteImage",
        &json!({"repositoryName": "context", "imageIds": [{}, {}, {}]}),
    )
    .await;
    let reported = failures("every entry under-specified", &answer);
    assert_eq!(
        reported.len(),
        3,
        "every entry is reported exactly once, got {reported:?}"
    );
    for (index, failure) in reported.iter().enumerate() {
        assert_fixed_reason(
            &format!("entry {index} of an all-failing batch"),
            failure,
            MISSING_DIGEST_AND_TAG,
            MISSING_DIGEST_AND_TAG_REASON,
            &[],
        );
    }
}
