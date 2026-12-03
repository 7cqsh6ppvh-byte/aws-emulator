// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `LensStatus` a lens review reports once the lens it is a
//! review of has been DELETED, and for the review surviving that delete.
//!
//! The rule these pin, over a table of lenses rather than one recorded request: a lens
//! review's `LensStatus` reports what the lens catalog says NOW about the lens that review
//! is a review of — `CURRENT` while the review is against the lens's latest published
//! version, `NOT_CURRENT` once a later version has been published, and `DELETED` once the
//! published content the review is against has been deleted
//! (`smithy_query(query="shape", shape="LensStatus")` publishes `CURRENT`, `NOT_CURRENT`,
//! `DEPRECATED`, `DELETED` and `UNSHARED`). The review itself outlives the lens: "after the
//! lens is deleted, Amazon Web Services accounts and users that you shared the lens with
//! can continue to use it, but they will no longer be able to apply it to new workloads"
//! (`DeleteLens` doc), so the review keeps answering off the content of the version it is
//! against — its name, its pillars, its questions and the risk its authored rules rate an
//! answer at — while the LENS itself is gone from every read of it.
//!
//! The rows differ along which content the delete took (`ALL` removes the lens, `PUBLISHED`
//! removes the versions the review is against), along how many versions the lens had
//! published and which of them the review is pinned at — so a review that was `CURRENT` and
//! one that was already `NOT_CURRENT` both reach `DELETED` — and along the shape of the lens
//! document, because the status is derived from the catalog rather than stored. The
//! boundaries are pinned beside the table: a delete that takes only the lens's DRAFT takes
//! nothing the review is against and leaves it as it stood, publishing a version again
//! moves the same review off `DELETED` — and publishing the same version NAME again is what
//! that version names for the review pinned at it — a lens this emulator holds no content
//! for and no delete took any from reports no status at all rather than claiming a
//! deletion, and the content kept for the reviews of deleted lenses stays within the
//! ceiling the lens's own versions are held at however many times a caller publishes and
//! deletes.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The HTTP client and the workload seeding are the shared
//! `super::workload_harness`; the import, publish and delete wire helpers are the ones
//! `super::custom_lens_import`, `super::custom_lens_versions` and
//! `super::custom_lens_deletion` already spell.

use serde_json::{json, Value};

use super::custom_lens_deletion::{delete_lens, get_lens};
use super::custom_lens_import::{import, imported_arn, lens_document};
use super::custom_lens_versions::create_version;
use super::workload_harness::{
    assert_unresolvable_lens, created_id, encode_path_segment, minimal_create, review_template,
    Answer, Client,
};

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

/// The shape of one lens document: `(pillar id, questions in it, choices per question)`,
/// exactly what `super::custom_lens_import::lens_document` builds a document from.
type Shape = &'static [(&'static str, usize, usize)];

/// The `LensStatus` members a lens review reports (`smithy_query(query="shape",
/// shape="LensStatus")` publishes `CURRENT`, `NOT_CURRENT`, `DEPRECATED`, `DELETED` and
/// `UNSHARED`), spelled here rather than read back out of the code under test.
const CURRENT: &str = "CURRENT";
const NOT_CURRENT: &str = "NOT_CURRENT";
const DELETED: &str = "DELETED";

/// The `LensStatusType` members `DeleteLens` takes — "the status of the lens to be deleted"
/// (`smithy_query(query="shape", shape="LensStatusType")` publishes `ALL`, `DRAFT` and
/// `PUBLISHED`).
const DELETE_ALL: &str = "ALL";
const DELETE_DRAFT: &str = "DRAFT";
const DELETE_PUBLISHED: &str = "PUBLISHED";

/// The alias of the AWS-official Well-Architected Framework lens: the lens every row
/// attaches BESIDE its custom one, so a status that moved for the whole workload rather
/// than for the deleted lens fails.
const FRAMEWORK_LENS: &str = "wellarchitected";

/// An AWS-official lens alias the published catalog names but this emulator ships no
/// question content for — the lens a review can exist against with nothing in the catalog
/// to be at. `super::official_lens_catalog` pins that such a review answers 200.
const UNCARRIED_OFFICIAL_LENS: &str = "mergersandacquisitions";

/// One row of the table: the lens the review is against, the versions published before and
/// after the review was created, and which content the delete takes.
struct Row {
    case: &'static str,
    shape: Shape,
    /// The versions published BEFORE the review is created, in publication order. The
    /// review pins the last of them, because applying a lens pins the version its content
    /// is published as right then.
    published: &'static [&'static str],
    /// The versions published AFTER the review is created, in publication order: each one
    /// supersedes the version the review is pinned at.
    later: &'static [&'static str],
    /// The `LensStatus` the delete names.
    deleted: &'static str,
    /// The status the review reports BEFORE the delete.
    before: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "current-review-whole-lens-deleted",
        shape: &[("governance", 2, 2)],
        published: &["1.0"],
        later: &[],
        deleted: DELETE_ALL,
        before: CURRENT,
    },
    Row {
        case: "current-review-published-versions-deleted",
        shape: &[("security", 1, 3)],
        published: &["1.0"],
        later: &[],
        deleted: DELETE_PUBLISHED,
        before: CURRENT,
    },
    Row {
        case: "superseded-review-whole-lens-deleted",
        shape: &[("operations", 2, 2), ("cost", 1, 2)],
        published: &["1.0"],
        later: &["2.0"],
        deleted: DELETE_ALL,
        before: NOT_CURRENT,
    },
    Row {
        case: "superseded-review-published-versions-deleted",
        shape: &[("reliability", 1, 2)],
        published: &["2024-01-01"],
        later: &["2024-06-01", "2025-01-01"],
        deleted: DELETE_PUBLISHED,
        before: NOT_CURRENT,
    },
    Row {
        case: "review-pinned-at-the-second-of-two-versions",
        shape: &[("sustainability", 3, 2)],
        published: &["1.0", "2.0"],
        later: &[],
        deleted: DELETE_ALL,
        before: CURRENT,
    },
];

/// Rule: the review of a lens whose published content has been deleted keeps answering 200
/// and reports `LensStatus` `DELETED`, wherever that review is read — the workload's single
/// review read, the workload's review listing and a review template's review of the same
/// lens — while a review of another lens of the same workload is untouched.
#[tokio::test]
async fn a_review_of_a_deleted_lens_reports_deleted_everywhere_it_is_read() {
    for row in ROWS {
        let client = Client::new();
        let lens_arn = published_lens(&client, row).await;
        let workload_id = workload_reviewing(&client, row.case, &[FRAMEWORK_LENS, &lens_arn]).await;
        let template_arn =
            review_template(&client, &format!("tpl-{}", row.case), &[&lens_arn]).await;
        for version in row.later {
            publish(&client, row.case, &lens_arn, version).await;
        }

        let before = lens_review(&client, &workload_id, &lens_arn, row.case).await;
        assert_eq!(
            string_member(&before, "LensStatus"),
            row.before,
            "case {:?}: before the delete the review reports the currency of its version, \
             got {before:?}",
            row.case
        );
        let pinned = string_member(&before, "LensVersion");
        assert_eq!(
            pinned,
            *row.published.last().unwrap_or(&""),
            "case {:?}: the review is pinned at the version the lens was published as when \
             it was applied, got {before:?}",
            row.case
        );

        let deleted = delete_lens(
            &client,
            &lens_arn,
            row.deleted,
            &format!("tok-del-{}", row.case),
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {:?}: DeleteLens must answer an empty 200, got {deleted:?}",
            row.case
        );

        let after = lens_review(&client, &workload_id, &lens_arn, row.case).await;
        assert_eq!(
            string_member(&after, "LensStatus"),
            DELETED,
            "case {:?}: the review of a deleted lens must report DELETED, got {after:?}",
            row.case
        );
        let listed = listed_lens_review(&client, &workload_id, &lens_arn, row.case).await;
        assert_eq!(
            string_member(&listed, "LensStatus"),
            DELETED,
            "case {:?}: the listed review summary must report DELETED too, got {listed:?}",
            row.case
        );
        let template_review = template_lens_review(&client, &template_arn, &lens_arn, row.case);
        let template_review = template_review.await;
        assert_eq!(
            string_member(&template_review, "LensStatus"),
            DELETED,
            "case {:?}: a review template's review of the deleted lens must report DELETED, \
             got {template_review:?}",
            row.case
        );

        let official = lens_review(&client, &workload_id, FRAMEWORK_LENS, row.case).await;
        assert_eq!(
            string_member(&official, "LensStatus"),
            CURRENT,
            "case {:?}: deleting one lens must not move the status of another lens's review, \
             got {official:?}",
            row.case
        );
    }
}

/// Rule: the review outlives the lens, so everything it reports about the lens is still the
/// content of the version it is against — the lens's ARN, the name that version's document
/// gives it, the version itself and the pillars it defines.
#[tokio::test]
async fn a_review_of_a_deleted_lens_still_reports_the_deleted_version_s_content() {
    for row in ROWS {
        let client = Client::new();
        let lens_arn = published_lens(&client, row).await;
        let workload_id = workload_reviewing(&client, row.case, &[&lens_arn]).await;
        for version in row.later {
            publish(&client, row.case, &lens_arn, version).await;
        }

        let before = lens_review(&client, &workload_id, &lens_arn, row.case).await;
        delete_lens(
            &client,
            &lens_arn,
            row.deleted,
            &format!("tok-del-{}", row.case),
        )
        .await;
        let after = lens_review(&client, &workload_id, &lens_arn, row.case).await;

        for member in ["LensAlias", "LensArn", "LensName", "LensVersion"] {
            assert_eq!(
                after.get(member),
                before.get(member),
                "case {:?}: {member} is the content of the version the review is against, \
                 which the delete does not move, before {before:?} after {after:?}",
                row.case
            );
        }
        assert_eq!(
            string_member(&after, "LensArn"),
            lens_arn,
            "case {:?}: the review reports the deleted lens's own ARN, got {after:?}",
            row.case
        );
        assert_eq!(
            string_member(&after, "LensName"),
            expected_lens_name(row.case),
            "case {:?}: the review reports the name the deleted version's document gives the \
             lens, got {after:?}",
            row.case
        );
        assert_eq!(
            pillar_ids(&after),
            row.shape
                .iter()
                .map(|(pillar_id, _, _)| (*pillar_id).to_string())
                .collect::<Vec<String>>(),
            "case {:?}: the review still reports the pillars the deleted version defines, \
             got {after:?}",
            row.case
        );
    }
}

/// Rule: the review stays writable after the delete, and the authored risk rules of the
/// version it is against are still what rate an answer — every best practice in place
/// clears the question, at least one reduces it
/// (`super::custom_lens_import::authored_risk_rules` is the rule set every document these
/// suites build authors).
#[tokio::test]
async fn the_answers_of_a_review_of_a_deleted_lens_stay_editable() {
    for row in ROWS {
        let client = Client::new();
        let lens_arn = published_lens(&client, row).await;
        let workload_id = workload_reviewing(&client, row.case, &[&lens_arn]).await;
        for version in row.later {
            publish(&client, row.case, &lens_arn, version).await;
        }
        delete_lens(
            &client,
            &lens_arn,
            row.deleted,
            &format!("tok-del-{}", row.case),
        )
        .await;

        let (pillar_id, _, choices) = row.shape[0];
        let question_id = format!("{pillar_id}_q0");
        let choice_ids: Vec<String> = (0..choices)
            .map(|choice| format!("{question_id}_c{choice}"))
            .collect();

        // Every best practice in place: the first authored rule clears the question.
        let safe = update_answer(
            &client,
            &workload_id,
            &lens_arn,
            &question_id,
            json!({ "SelectedChoices": choice_ids }),
        )
        .await;
        assert_eq!(
            safe.status, 200,
            "case {:?}: an answer of a deleted lens's review stays writable, got {safe:?}",
            row.case
        );
        assert_eq!(
            string_member(&answer_of(&safe), "Risk"),
            "NONE",
            "case {:?}: the deleted version's own rules must still clear a question every \
             choice of which is in place, got {safe:?}",
            row.case
        );

        // One best practice in place: the second authored rule reduces the question, and
        // the default rule rates nothing here, so the two selections cannot be confused.
        let risky = update_answer(
            &client,
            &workload_id,
            &lens_arn,
            &question_id,
            json!({ "SelectedChoices": [choice_ids[0].clone()] }),
        )
        .await;
        assert_eq!(
            string_member(&answer_of(&risky), "Risk"),
            "MEDIUM",
            "case {:?}: the deleted version's own rules must still rate a thinner answer, \
             got {risky:?}",
            row.case
        );
        let read_back = get_answer(&client, &workload_id, &lens_arn, &question_id).await;
        assert_eq!(
            read_back.status, 200,
            "case {:?}: the written answer must read back, got {read_back:?}",
            row.case
        );
        assert_eq!(
            selected_choices(&answer_of(&read_back)),
            vec![choice_ids[0].clone()],
            "case {:?}: the answer the delete's review recorded must read back as written, \
             got {read_back:?}",
            row.case
        );
    }
}

/// Rule: the lens is gone even though its reviews are not — every read OF THE LENS is the
/// lookup's 404, and it "can no longer be applied to new workloads" (`DeleteLens` doc).
#[tokio::test]
async fn a_deleted_lens_is_gone_from_every_read_of_the_lens() {
    for row in ROWS {
        let client = Client::new();
        let lens_arn = published_lens(&client, row).await;
        let workload_id = workload_reviewing(&client, row.case, &[&lens_arn]).await;
        delete_lens(
            &client,
            &lens_arn,
            row.deleted,
            &format!("tok-del-{}", row.case),
        )
        .await;

        // Every row's lens carries no content a version was not published from, so each
        // delete leaves none: the lens is gone and every read of it is the lookup's 404,
        // whichever content the request named.
        let read = get_lens(&client, &lens_arn, None).await;
        assert_eq!(
            read.status, 404,
            "case {:?}: a deleted lens is the lookup's 404, got {read:?}",
            row.case
        );
        // It can no longer be APPLIED either: the refusal every operation that attaches
        // lenses words for a lens the caller cannot get a lens through.
        let mut request = minimal_create(
            &format!("wl-reapply-{}", row.case),
            &format!("tok-reapply-{}", row.case),
        );
        request["Lenses"] = json!([&lens_arn]);
        let reapplied = client.create(request).await;
        assert_unresolvable_lens(row.case, &reapplied, &lens_arn);
        // And the review that already exists is untouched by that refusal.
        let review = lens_review(&client, &workload_id, &lens_arn, row.case).await;
        assert_eq!(
            string_member(&review, "LensStatus"),
            DELETED,
            "case {:?}: the existing review still reports DELETED, got {review:?}",
            row.case
        );
    }
}

/// Boundary: `LensStatus` is "the status of the lens to be deleted", so a delete that takes
/// only the lens's DRAFT takes nothing a review is against — the review stays on the
/// published version it was pinned at and reports it exactly as before.
#[tokio::test]
async fn a_delete_of_only_the_draft_leaves_the_review_as_it_stood() {
    let client = Client::new();
    let case = "draft-deleted";
    let shape: Shape = &[("governance", 2, 2)];
    let document = lens_document(expected_lens_name(case).as_str(), None, shape).to_string();
    let lens_arn = imported_arn(
        &import(&client, &document, None, &format!("tok-import-{case}"), None).await,
        case,
    );
    publish(&client, case, &lens_arn, "1.0").await;
    let workload_id = workload_reviewing(&client, case, &[&lens_arn]).await;

    // A second import over the same lens is content no version has been published from:
    // the lens carries a draft BESIDE its published version.
    let updated = lens_document("Lens draft-deleted, redrafted", None, shape).to_string();
    let reimported = import(
        &client,
        &updated,
        Some(&lens_arn),
        &format!("tok-reimport-{case}"),
        None,
    )
    .await;
    assert_eq!(
        reimported.status, 200,
        "case {case:?}: the update import must be accepted, got {reimported:?}"
    );

    let before = lens_review(&client, &workload_id, &lens_arn, case).await;
    let dropped = delete_lens(&client, &lens_arn, DELETE_DRAFT, &format!("tok-del-{case}")).await;
    assert_eq!(
        dropped.status, 200,
        "case {case:?}: deleting the draft must answer an empty 200, got {dropped:?}"
    );

    let after = lens_review(&client, &workload_id, &lens_arn, case).await;
    assert_eq!(
        string_member(&after, "LensStatus"),
        CURRENT,
        "case {case:?}: the published version the review is against is untouched, so the \
         review is still on the lens's latest, got {after:?}"
    );
    assert_eq!(
        after.get("LensName"),
        before.get("LensName"),
        "case {case:?}: the review reads its own version's name, before {before:?} after \
         {after:?}"
    );
}

/// Boundary: the status is DERIVED from the catalog on every read rather than recorded by
/// the delete — publishing a version from the lens that survived the delete moves the same
/// review from `DELETED` to `NOT_CURRENT`, with no upgrade of the review involved.
#[tokio::test]
async fn publishing_again_moves_the_same_review_off_deleted() {
    let client = Client::new();
    let case = "republished";
    let shape: Shape = &[("security", 1, 2)];
    let document = lens_document(expected_lens_name(case).as_str(), None, shape).to_string();
    let lens_arn = imported_arn(
        &import(&client, &document, None, &format!("tok-import-{case}"), None).await,
        case,
    );
    publish(&client, case, &lens_arn, "1.0").await;
    let workload_id = workload_reviewing(&client, case, &[&lens_arn]).await;

    // A document imported over the lens is content no version has been published from, so
    // deleting the lens's published versions leaves the lens standing with that draft —
    // the lens survives, while the version the review is against does not.
    let redraft = lens_document("Lens republished, redrafted", None, shape).to_string();
    let reimported = import(
        &client,
        &redraft,
        Some(&lens_arn),
        &format!("tok-reimport-{case}"),
        None,
    )
    .await;
    assert_eq!(
        reimported.status, 200,
        "case {case:?}: the update import must be accepted, got {reimported:?}"
    );

    delete_lens(
        &client,
        &lens_arn,
        DELETE_PUBLISHED,
        &format!("tok-del-{case}"),
    )
    .await;
    let deleted = lens_review(&client, &workload_id, &lens_arn, case).await;
    assert_eq!(
        string_member(&deleted, "LensStatus"),
        DELETED,
        "case {case:?}: with its published versions gone the review reports DELETED, got \
         {deleted:?}"
    );

    publish(&client, case, &lens_arn, "2.0").await;
    let republished = lens_review(&client, &workload_id, &lens_arn, case).await;
    assert_eq!(
        string_member(&republished, "LensStatus"),
        NOT_CURRENT,
        "case {case:?}: the lens publishes a version again, so the review is behind it \
         rather than deleted, got {republished:?}"
    );
    assert_eq!(
        string_member(&republished, "LensVersion"),
        "1.0",
        "case {case:?}: nothing upgraded the review, so it is still against its own \
         version, got {republished:?}"
    );
    assert_eq!(
        string_member(&republished, "LensName"),
        expected_lens_name(case),
        "case {case:?}: the review still reads the name of the version it is against, got \
         {republished:?}"
    );
}

/// Boundary: a lens this emulator holds NO content for and no delete took any from has no
/// version to be at, so its review reports no status at all — absence of content is not a
/// deletion.
#[tokio::test]
async fn a_lens_with_no_content_here_reports_no_status() {
    let client = Client::new();
    let case = "uncarried";
    let workload_id = workload_reviewing(&client, case, &[UNCARRIED_OFFICIAL_LENS]).await;

    let review = lens_review(&client, &workload_id, UNCARRIED_OFFICIAL_LENS, case).await;
    assert!(
        review.get("LensStatus").is_none(),
        "case {case:?}: a lens with no content here is not a deleted lens, so the review \
         reports no status, got {review:?}"
    );
}

/// Boundary: the kept content answers for exactly the versions the lens no longer holds, so
/// publishing the same `LensVersion` name again — which the delete freed — is what that
/// version names from then on, for a review already pinned at it as much as for a lens
/// applied afresh.
#[tokio::test]
async fn a_version_name_published_again_is_what_the_review_pinned_at_it_reads() {
    let client = Client::new();
    let case = "republished-name";
    let shape: Shape = &[("security", 1, 2)];
    let first = lens_document(expected_lens_name(case).as_str(), None, shape).to_string();
    let lens_arn = imported_arn(
        &import(&client, &first, None, &format!("tok-import-{case}"), None).await,
        case,
    );
    publish(&client, case, &lens_arn, "1.0").await;
    let workload_id = workload_reviewing(&client, case, &[&lens_arn]).await;

    // A document imported over the lens, so the delete of its published versions leaves the
    // lens standing — and then the SAME version name published from that document.
    let second_name = "Lens republished-name, second publication";
    let second = lens_document(second_name, None, &[("cost", 2, 2)]).to_string();
    let reimported = import(
        &client,
        &second,
        Some(&lens_arn),
        &format!("tok-reimport-{case}"),
        None,
    )
    .await;
    assert_eq!(
        reimported.status, 200,
        "case {case:?}: the update import must be accepted, got {reimported:?}"
    );
    delete_lens(
        &client,
        &lens_arn,
        DELETE_PUBLISHED,
        &format!("tok-del-{case}"),
    )
    .await;
    publish(&client, case, &lens_arn, "1.0").await;

    let review = lens_review(&client, &workload_id, &lens_arn, case).await;
    assert_eq!(
        (
            string_member(&review, "LensVersion"),
            string_member(&review, "LensStatus"),
            string_member(&review, "LensName"),
        ),
        ("1.0".to_string(), CURRENT.to_string(), second_name.to_string()),
        "case {case:?}: the review is against the version name it pinned, which the lens \
         publishes again, so it reads that publication, got {review:?}"
    );
    assert_eq!(
        pillar_ids(&review),
        vec!["cost".to_string()],
        "case {case:?}: the questions the review asks are the republished version's, got \
         {review:?}"
    );
}

/// The content kept for a deleted lens is BOUNDED: a caller that publishes a version and
/// deletes it in a loop — one fresh version per turn — cannot grow the store past the
/// ceiling the lens's own versions are held at, and the review keeps answering throughout.
#[tokio::test]
async fn the_content_kept_for_a_deleted_lens_stays_bounded() {
    let client = Client::new();
    let case = "bounded";
    // The smallest document the format accepts, so the loop below measures the ceiling
    // rather than the content.
    let shape: Shape = &[("governance", 1, 1)];
    let document = lens_document(expected_lens_name(case).as_str(), None, shape).to_string();
    let lens_arn = imported_arn(
        &import(&client, &document, None, &format!("tok-import-{case}"), None).await,
        case,
    );
    publish(&client, case, &lens_arn, "1.0").await;
    let workload_id = workload_reviewing(&client, case, &[&lens_arn]).await;

    // One turn: a document imported over the lens (so the delete leaves the lens standing),
    // the delete that moves its published version into the kept content, and a fresh
    // publish for the next turn to take. One turn past the ceiling is what proves the
    // ceiling holds.
    for turn in 0..=state::MAX_LENS_VERSIONS_PER_LENS {
        let redraft = lens_document(&format!("Lens {case} turn {turn}"), None, shape).to_string();
        let reimported = import(
            &client,
            &redraft,
            Some(&lens_arn),
            &format!("tok-redraft-{case}-{turn}"),
            None,
        )
        .await;
        assert_eq!(
            reimported.status, 200,
            "turn {turn}: the update import must be accepted, got {reimported:?}"
        );
        let dropped = delete_lens(
            &client,
            &lens_arn,
            DELETE_PUBLISHED,
            &format!("tok-del-{case}-{turn}"),
        )
        .await;
        assert_eq!(
            dropped.status, 200,
            "turn {turn}: deleting the published versions must answer 200, got {dropped:?}"
        );
        publish(&client, case, &lens_arn, &format!("{}.0", turn + 2)).await;
    }

    let kept = {
        let store = client.store();
        let store = store.lock();
        store
            .deleted_lens(&lens_arn)
            .map(|record| record.versions.len())
    };
    assert_eq!(
        kept,
        Some(state::MAX_LENS_VERSIONS_PER_LENS),
        "case {case:?}: the content kept for a deleted lens must stay at the ceiling a \
         lens's own versions are held at, got {kept:?}"
    );

    // And the review still answers, which is what the kept content is for.
    let review = lens_review(&client, &workload_id, &lens_arn, case).await;
    assert_eq!(
        string_member(&review, "LensVersion"),
        "1.0",
        "case {case:?}: nothing upgraded the review, so it is still against its own \
         version, got {review:?}"
    );
}

/// The name the document of `case` gives its lens, so the name a review reports proves it
/// read that document.
fn expected_lens_name(case: &str) -> String {
    format!("Lens {case}")
}

/// Import the row's document as a fresh custom lens, publish every version the review is to
/// be created after, and answer the lens's ARN.
async fn published_lens(client: &Client, row: &Row) -> String {
    let document = lens_document(expected_lens_name(row.case).as_str(), None, row.shape).to_string();
    let lens_arn = imported_arn(
        &import(
            client,
            &document,
            None,
            &format!("tok-import-{}", row.case),
            None,
        )
        .await,
        row.case,
    );
    for version in row.published {
        publish(client, row.case, &lens_arn, version).await;
    }
    lens_arn
}

/// `CreateLensVersion`: `POST /lenses/{LensAlias}/versions`.
async fn publish(client: &Client, case: &str, lens_arn: &str, version: &str) {
    let published = create_version(
        client,
        lens_arn,
        version,
        Some(true),
        &format!("tok-publish-{case}-{version}"),
    )
    .await;
    assert_eq!(
        published.status, 200,
        "case {case:?}: publishing {version} must succeed, got {published:?}"
    );
}

/// A workload reviewing `lenses`, and its `WorkloadId`.
async fn workload_reviewing(client: &Client, case: &str, lenses: &[&str]) -> String {
    let mut request = minimal_create(&format!("wl-{case}"), &format!("tok-wl-{case}"));
    request["Lenses"] = json!(lenses);
    created_id(&client.create(request).await, case)
}

/// `GetLensReview`: `GET /workloads/{WorkloadId}/lensReviews/{LensAlias}`. The lens travels
/// percent-encoded, because a custom lens is named by its ARN — which carries `:` and `/`
/// inside ONE path segment.
async fn lens_review(client: &Client, workload_id: &str, lens: &str, case: &str) -> Value {
    let answer = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{}",
                encode_path_segment(workload_id),
                encode_path_segment(lens)
            ),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the review of a deleted lens still answers 200, got {answer:?}"
    );
    answer
        .body
        .get("LensReview")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: LensReview must be present, got {answer:?}"))
}

/// The `LensReviewSummary` `ListLensReviews` reports for one lens of a workload.
async fn listed_lens_review(client: &Client, workload_id: &str, lens: &str, case: &str) -> Value {
    let answer = client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews",
                encode_path_segment(workload_id)
            ),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected ListLensReviews 200, got {answer:?}"
    );
    answer
        .body
        .get("LensReviewSummaries")
        .and_then(Value::as_array)
        .and_then(|summaries| {
            summaries
                .iter()
                .find(|summary| string_member(summary, "LensAlias") == lens)
                .cloned()
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: a summary of lens {lens:?} must be listed, got {answer:?}")
        })
}

/// The `ReviewTemplateLensReview` `GetReviewTemplateLensReview` reports for one lens of a
/// review template.
async fn template_lens_review(
    client: &Client,
    template_arn: &str,
    lens: &str,
    case: &str,
) -> Value {
    let answer = client
        .get_review_template_lens_review(template_arn, lens)
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: a review template's review of a deleted lens still answers 200, got \
         {answer:?}"
    );
    answer
        .body
        .get("LensReview")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: LensReview must be present, got {answer:?}"))
}

/// `UpdateAnswer`: `PATCH
/// /workloads/{WorkloadId}/lensReviews/{LensAlias}/answers/{QuestionId}`.
async fn update_answer(
    client: &Client,
    workload_id: &str,
    lens: &str,
    question_id: &str,
    body: Value,
) -> Answer {
    client
        .send(
            "PATCH",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(lens),
                encode_path_segment(question_id)
            ),
            Some(body),
        )
        .await
}

/// `GetAnswer`: the same path read with `GET`.
async fn get_answer(client: &Client, workload_id: &str, lens: &str, question_id: &str) -> Answer {
    client
        .send(
            "GET",
            &format!(
                "/workloads/{}/lensReviews/{}/answers/{}",
                encode_path_segment(workload_id),
                encode_path_segment(lens),
                encode_path_segment(question_id)
            ),
            None,
        )
        .await
}

/// The `Answer` an answer read or write carries.
fn answer_of(answer: &Answer) -> Value {
    answer.body.get("Answer").cloned().unwrap_or(Value::Null)
}

/// One string member of a JSON object, the empty string when the object does not carry it.
fn string_member(owner: &Value, name: &str) -> String {
    owner
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `SelectedChoices` an answer reports, in the order it serves them.
fn selected_choices(answer: &Value) -> Vec<String> {
    answer
        .get("SelectedChoices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .map(|choice| choice.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The `PillarId`s a lens review's pillar summaries report, in the order it serves them.
fn pillar_ids(review: &Value) -> Vec<String> {
    review
        .get("PillarReviewSummaries")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .map(|summary| string_member(summary, "PillarId"))
                .collect()
        })
        .unwrap_or_default()
}
