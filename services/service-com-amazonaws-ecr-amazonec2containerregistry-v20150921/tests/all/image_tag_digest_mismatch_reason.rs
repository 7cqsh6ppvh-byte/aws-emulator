// SPDX-License-Identifier: CC0-1.0

//! What a batch image operation reports for an `imageIds` entry whose `imageTag` and
//! `imageDigest` each name a stored image, but not the same one.
//!
//! The rule under test: such an entry is not a modelled error — the call answers 200 and
//! reports one `failures` entry carrying the `ImageFailureCode` `ImageTagDoesNotMatchDigest`
//! (`smithy_query(query="shape", shape="ImageFailureCode")`) and, in `failureReason`, the one
//! sentence the service uses for that failure class, identical for every such entry and
//! interpolating nothing: the repository, the tag and the digest the caller supplied travel in
//! the sibling `imageId` member (`smithy_query(query="shape", shape="ImageFailure")` —
//! `imageId`/`failureCode`/`failureReason`, the reason documented only as "The reason for the
//! failure", so the text per class is the service's recorded behaviour).
//!
//! The rows differ along what the rule generalises over: which stored pair disagrees, how many
//! images the repository holds, the form and length of the tag (`ImageTag` is
//! `@length(1..300)`), the entry's position in the batch, how many entries the batch carries,
//! which repository is named, and which of the two operations that resolve an entry per item
//! is called.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the handler,
//! the persisted push and serialization — the same path a client takes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::batch_failure_reason::{
    assert_fixed_reason, failures, IMAGE_TAG_DOES_NOT_MATCH_DIGEST,
    IMAGE_TAG_DOES_NOT_MATCH_DIGEST_REASON,
};
use crate::repository_image_lifecycle::{given_repository, manifest_digest};
use crate::wire::{at, emulator, ok};

/// The two operations that resolve an `imageIds` entry per entry and report an unresolvable
/// one in `failures` rather than refusing the whole call.
const BATCH_OPERATIONS: [&str; 2] = ["BatchGetImage", "BatchDeleteImage"];

/// One stored image: the tag it is pushed under (`None` standing for the longest tag the
/// model admits, built by [`longest_tag`]), and the manifest bytes that give it its digest.
/// The tags differ in form and length, because the rule is about the entry's two members
/// disagreeing and not about how either is spelled.
const STORED: [(Option<&str>, &str); 5] = [
    (Some("v1"), r#"{"schemaVersion":2,"image":"one"}"#),
    (
        Some("release-2024.09_rc.1"),
        r#"{"schemaVersion":2,"image":"two"}"#,
    ),
    (Some("a"), r#"{"schemaVersion":2,"image":"three"}"#),
    (
        Some("SHA256-LOOKING-BUT-A-TAG"),
        r#"{"schemaVersion":2,"image":"four"}"#,
    ),
    (None, r#"{"schemaVersion":2,"image":"five"}"#),
];

/// A tag at the longest length `ImageTag` admits (`@length(min: 1, max: 300)`), so a row
/// covers the published bound of the member the entry carries.
fn longest_tag() -> String {
    format!("l{}", "o".repeat(299))
}

/// The tag `STORED` row `index` is pushed under.
fn tag_of(index: usize) -> String {
    STORED[index]
        .0
        .map(ToString::to_string)
        .unwrap_or_else(longest_tag)
}

/// The digest `STORED` row `index` is addressed by.
fn digest_of(index: usize) -> String {
    manifest_digest(STORED[index].1)
}

/// Seed `name` with every image of [`STORED`], each pushed under its own tag, so a digest and
/// a tag can be combined into an entry whose halves name different stored images.
async fn seeded(router: &MultiServiceRouter, name: &str) {
    given_repository(router, name, json!({})).await;
    for (index, (_, manifest)) in STORED.iter().enumerate() {
        ok(
            router,
            &format!("seed {name} row {index}"),
            "PutImage",
            &json!({
                "repositoryName": name,
                "imageManifest": manifest,
                "imageTag": tag_of(index),
            }),
        )
        .await;
    }
}

/// Assert that `failure` is the mismatch failure for `image_id`: the class's fixed code and
/// reason (the shared check of `batch_failure_reason`, which also proves the reason carries
/// none of the values the request supplied), plus the echoed identifier.
fn assert_mismatch_failure(case: &str, failure: &Value, image_id: &Value, repository: &str) {
    let mut supplied: Vec<&str> = vec![repository];
    supplied.extend(
        ["/imageDigest", "/imageTag"]
            .iter()
            .filter_map(|member| image_id.pointer(member).and_then(Value::as_str)),
    );
    assert_fixed_reason(
        case,
        failure,
        IMAGE_TAG_DOES_NOT_MATCH_DIGEST,
        IMAGE_TAG_DOES_NOT_MATCH_DIGEST_REASON,
        &supplied,
    );
    assert_eq!(
        at(failure, "/imageId"),
        image_id.clone(),
        "case {case:?}: the offending entry travels in imageId, got {failure:?}"
    );
}

/// Every pairing of a stored digest with another stored image's tag is answered 200 with the
/// one mismatch failure, by both operations that resolve an entry per entry, in either
/// repository.
#[tokio::test]
async fn a_disagreeing_entry_reports_the_fixed_mismatch_reason() {
    let router = emulator();
    // A plain name and a namespaced one, to show the reason is a statement about the ENTRY
    // and not about which repository was asked.
    for repository in ["mismatch", "team-a/mismatch-ns"] {
        seeded(&router, repository).await;
    }

    for digest_row in 0..STORED.len() {
        for tag_row in 0..STORED.len() {
            if digest_row == tag_row {
                continue;
            }
            let image_id = json!({
                "imageDigest": digest_of(digest_row),
                "imageTag": tag_of(tag_row),
            });
            let case = format!("the digest of row {digest_row} with the tag of row {tag_row}");
            for repository in ["mismatch", "team-a/mismatch-ns"] {
                for operation in BATCH_OPERATIONS {
                    let case = format!("{case}, through {operation} in {repository}");
                    let answer = ok(
                        &router,
                        &case,
                        operation,
                        &json!({"repositoryName": repository, "imageIds": [image_id.clone()]}),
                    )
                    .await;
                    let reported = failures(&case, &answer);
                    assert_eq!(
                        reported.len(),
                        1,
                        "case {case:?}: expected exactly one failure, got {reported:?}"
                    );
                    assert_mismatch_failure(&case, &reported[0], &image_id, repository);
                }
            }
        }
    }

    // Nothing resolved, so the delete deleted nothing: every seeded image is still listed.
    for repository in ["mismatch", "team-a/mismatch-ns"] {
        let listed = ok(
            &router,
            "after the disagreeing batches",
            "ListImages",
            &json!({"repositoryName": repository}),
        )
        .await;
        assert_eq!(
            listed["imageIds"].as_array().map(Vec::len).unwrap_or_default(),
            STORED.len(),
            "the disagreeing entries deleted nothing in {repository}, got {listed:?}"
        );
    }
}

/// The reason does not depend on the rest of the batch: the same disagreeing entry reads the
/// same whatever precedes or follows it, and an entry whose halves AGREE resolves instead of
/// failing.
#[tokio::test]
async fn the_mismatch_reason_does_not_depend_on_the_rest_of_the_batch() {
    let router = emulator();
    seeded(&router, "context").await;

    let offending = json!({"imageDigest": digest_of(0), "imageTag": tag_of(1)});
    let agreeing = json!({"imageDigest": digest_of(2), "imageTag": tag_of(2)});
    let absent_tag = json!({"imageTag": "no-such-tag-at-all"});
    let other_offending = json!({"imageDigest": digest_of(3), "imageTag": tag_of(4)});

    // Rows: the entries sent, and how many failures precede the offending one.
    let cases: Vec<(&str, Vec<Value>, usize)> = vec![
        ("alone in the batch", vec![offending.clone()], 0),
        (
            "after an entry whose halves agree",
            vec![agreeing.clone(), offending.clone()],
            0,
        ),
        (
            "before an entry whose halves agree",
            vec![offending.clone(), agreeing.clone()],
            0,
        ),
        (
            "after another kind of failure",
            vec![absent_tag.clone(), offending.clone()],
            1,
        ),
        (
            "between two entries that resolve, after two other failures",
            vec![
                agreeing.clone(),
                absent_tag.clone(),
                other_offending.clone(),
                offending.clone(),
                json!({"imageTag": tag_of(2)}),
            ],
            2,
        ),
    ];

    for (case, image_ids, preceding) in &cases {
        let answer = ok(
            &router,
            case,
            "BatchGetImage",
            &json!({"repositoryName": "context", "imageIds": image_ids.clone()}),
        )
        .await;
        let reported = failures(case, &answer);
        let failure = reported.get(*preceding).cloned().unwrap_or(Value::Null);
        assert_mismatch_failure(case, &failure, &offending, "context");
        let resolved = answer["images"].as_array().map(Vec::len).unwrap_or_default();
        let agreeing_entries = image_ids
            .iter()
            .filter(|id| {
                **id != offending && **id != other_offending && **id != absent_tag
            })
            .count();
        assert_eq!(
            resolved, agreeing_entries,
            "case {case:?}: only the entries whose halves agree resolve, got {answer:?}"
        );
    }

    // A batch of nothing but disagreeing entries reports one identical reason per entry — a
    // client matching a constant string matches all of them.
    let entries: Vec<Value> = (0..STORED.len())
        .map(|row| {
            json!({
                "imageDigest": digest_of(row),
                "imageTag": tag_of((row + 1) % STORED.len()),
            })
        })
        .collect();
    let answer = ok(
        &router,
        "every entry disagreeing",
        "BatchGetImage",
        &json!({"repositoryName": "context", "imageIds": entries.clone()}),
    )
    .await;
    let reported = failures("every entry disagreeing", &answer);
    assert_eq!(
        reported.len(),
        entries.len(),
        "every entry is reported exactly once, got {reported:?}"
    );
    for (index, (failure, image_id)) in reported.iter().zip(entries.iter()).enumerate() {
        assert_mismatch_failure(
            &format!("entry {index} of an all-disagreeing batch"),
            failure,
            image_id,
            "context",
        );
    }
}
