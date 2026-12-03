// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for what the service answers the SECOND of two writes that reach one
//! image set at once.
//!
//! RULE: an image set takes a modification only while it is `ACTIVE` with no modification
//! of its own in flight, and that precondition is decided BEFORE the `latestVersionId` the
//! request quotes — so a write that arrives while one is in flight is refused HTTP 409
//! `ConflictException` with the service's not-`ACTIVE` sentence whatever version it quotes,
//! including the LOSER of two concurrent writes that both quoted the version the image set
//! was on (the winner both locks the image set and advances its latest version, so the
//! loser's claim went stale because the image set is busy). A version that is not the
//! latest, quoted at an image set that has SETTLED, is the other class: HTTP 404
//! `ResourceNotFoundException` with the not-latest sentence, which no retry can turn into
//! an accepted write.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: how many
//! versions the image set holds going in, which version the second write quotes (the one
//! the winner quoted, the one the winner minted, one past it) and which operation makes
//! that write (`UpdateImageSetMetadata`, `CopyImageSet` — both take a `latestVersionId`).
//! Every case drives real HTTP through the production front door
//! (`crate::datastore_lifecycle::Emulator`), so what is asserted is the wire behaviour a
//! `medical-imaging` SDK client sees.
//!
//! ## Why a seeded image set
//!
//! In AWS an image set enters a data store through a DICOM import, which this emulator's
//! import job does not do yet, so each case seeds its image set through the crate's public
//! `state` module with the same `ImageSet` the handlers hold
//! (`crate::image_set_copy::seed_image_set`) and drives everything else over HTTP.

use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use crate::datastore_lifecycle::{Answer, Emulator};
use crate::image_set_copy::{copy_image_set, get_image_set, information, seed_image_set};
use crate::image_set_deletion::move_due_instant;
use crate::image_set_metadata::{document, get_image_set_metadata};
use crate::image_set_metadata_updates::{at, dicom_updates, update_metadata};

/// AWS's sentence for a call on an image set that is not in the `ACTIVE` state — what a
/// write that arrives while another is in flight is refused with.
const NOT_ACTIVE: &str = "Requested ImageSet is not in ACTIVE state.";

/// AWS's sentence for a `latestVersionId` that is not the image set's current latest,
/// quoted at an image set that has settled.
const VERSION_NOT_LATEST: &str = "Requested version(s) of ImageSet(s) is not the latest.";

/// How long a poll waits for a change the CLOCK owes before giving up. Generous on purpose:
/// it bounds a hung emulator rather than the span this service promises, so a loaded host
/// cannot fail a case that is only slow.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How far out the due instant of a transition in flight is pushed so the image set stays
/// locked for the whole of a case. Long enough that no scheduling hiccup can let the clock
/// settle it mid-case.
const HELD: Duration = Duration::from_secs(3600);

/// The document one write sends: a patient name, so the two writers of a row can be told
/// apart by what the image set ends up holding.
fn naming(patient_name: &str) -> serde_json::Value {
    json!({ "Patient": { "DICOM": { "PatientName": patient_name } } })
}

/// Poll `GetImageSet` until the image set has SETTLED back on `ACTIVE`, and answer that
/// answer.
async fn poll_until_active(
    emulator: &Emulator,
    case: &str,
    datastore_id: &str,
    image_set_id: &str,
) -> Answer {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let answer = get_image_set(emulator, datastore_id, image_set_id, None).await;
        if answer.status == 200 && answer.string(&["imageSetState"]) == "ACTIVE" {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the image set never settled back on ACTIVE, last answer {answer:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `answer` is the refusal `(status, code, message)` names.
fn assert_refused(case: &str, answer: &Answer, status: u16, code: &str, message: &str) {
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (status, code),
        "case {case:?}: expected HTTP {status} {code}, got {answer:?}"
    );
    assert_eq!(
        answer.string(&["message"]),
        message,
        "case {case:?}: expected the message {message:?}, got {answer:?}"
    );
}

/// RULE (above): of two concurrent updates quoting one `latestVersionId` exactly one is
/// accepted, the loser is the conflict class, and the winner's write is what the image set
/// holds once it settles.
///
/// Rows span how many versions the image set holds going in, which decides the version both
/// writers quote and the one the winner mints.
#[tokio::test]
async fn the_loser_of_two_concurrent_updates_is_refused_as_a_conflict() {
    for versions in [1_u32, 2, 3] {
        let case = format!("{versions} versions going in");
        let emulator = Emulator::new();
        let datastore_id = emulator
            .active_datastore("concurrent.store", &format!("concurrent-{versions}"))
            .await;
        let image_set_id = seed_image_set(&emulator, &datastore_id, versions);
        let quoted = versions.to_string();
        let minted = (versions + 1).to_string();

        // Both writes are in flight together, and both quote the version the image set is
        // really on: nothing but the service's own ordering decides which of them lands.
        let first_name = "ROE^RICHARD";
        let second_name = "MOORE^MARY";
        let (first, second) = tokio::join!(
            update_metadata(
                &emulator,
                &datastore_id,
                &image_set_id,
                &quoted,
                dicom_updates(Some(&naming(first_name)), None),
                &[],
            ),
            update_metadata(
                &emulator,
                &datastore_id,
                &image_set_id,
                &quoted,
                dicom_updates(Some(&naming(second_name)), None),
                &[],
            ),
        );

        let accepted: Vec<&Answer> = [&first, &second]
            .into_iter()
            .filter(|answer| answer.status == 200)
            .collect();
        assert_eq!(
            accepted.len(),
            1,
            "case {case:?}: expected exactly one of the two concurrent updates to be accepted, \
             got {first:?} and {second:?}"
        );
        let (winner, winner_name, loser) = if first.status == 200 {
            (&first, first_name, &second)
        } else {
            (&second, second_name, &first)
        };
        assert_eq!(
            winner.string(&["latestVersionId"]),
            minted,
            "case {case:?}: expected the winner to mint version {minted}, got {winner:?}"
        );
        assert_refused(&case, loser, 409, "ConflictException", NOT_ACTIVE);

        // The image set is held busy for the rest of the row, so the two writes below are
        // decided by the lock and not by a span the host raced.
        move_due_instant(
            &emulator,
            &case,
            &datastore_id,
            &image_set_id,
            SystemTime::now() + HELD,
        );

        // Whatever version a write quotes while the image set is busy, the answer is the
        // conflict: the version the winner quoted, the one it minted, and one past that.
        for claimed in [quoted.as_str(), minted.as_str(), "4096"] {
            let refused = update_metadata(
                &emulator,
                &datastore_id,
                &image_set_id,
                claimed,
                dicom_updates(Some(&naming("BUSY^WRITE")), None),
                &[],
            )
            .await;
            assert_refused(
                &format!("{case}, UpdateImageSetMetadata quoting {claimed} while busy"),
                &refused,
                409,
                "ConflictException",
                NOT_ACTIVE,
            );
            // The other operation that takes a `latestVersionId` applies the same order.
            let copy_refused = copy_image_set(
                &emulator,
                &datastore_id,
                &image_set_id,
                information(claimed, None, None),
                &[],
            )
            .await;
            assert_refused(
                &format!("{case}, CopyImageSet quoting {claimed} while busy"),
                &copy_refused,
                409,
                "ConflictException",
                NOT_ACTIVE,
            );
        }

        // Settled, the same stale claim is the OTHER class: a version the image set holds
        // no latest of, which is the not-found class and not a conflict.
        move_due_instant(
            &emulator,
            &case,
            &datastore_id,
            &image_set_id,
            SystemTime::now(),
        );
        let settled = poll_until_active(&emulator, &case, &datastore_id, &image_set_id).await;
        assert_eq!(
            settled.string(&["versionId"]),
            minted,
            "case {case:?}: expected the settled image set on the winner's version, got \
             {settled:?}"
        );
        for claimed in [quoted.as_str(), "4096"] {
            let refused = update_metadata(
                &emulator,
                &datastore_id,
                &image_set_id,
                claimed,
                dicom_updates(Some(&naming("STALE^WRITE")), None),
                &[],
            )
            .await;
            assert_refused(
                &format!("{case}, quoting {claimed} once settled"),
                &refused,
                404,
                "ResourceNotFoundException",
                VERSION_NOT_LATEST,
            );
        }

        // And the winner's write is what the image set holds: the loser's name reached it
        // nowhere.
        let served = get_image_set_metadata(&emulator, &datastore_id, &image_set_id, None).await;
        let held = document(&served, &case);
        assert_eq!(
            at(&held, &["Patient", "DICOM", "PatientName"]),
            json!(winner_name),
            "case {case:?}: expected the accepted update's patient name to be held, got {held}"
        );
    }
}
