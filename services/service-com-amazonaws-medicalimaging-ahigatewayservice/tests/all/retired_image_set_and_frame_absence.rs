// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the two absences an image-frame read can run into, and for the one
//! a retired image set is.
//!
//! Two rules:
//!
//! 1. An image set whose deletion has LANDED is absent to every read of it: `GetImageSet`,
//!    `GetImageSetMetadata`, `ListImageSetVersions` and `GetImageFrame` all answer HTTP 404
//!    `ResourceNotFoundException` with the service's one sentence for an image set it does
//!    not hold, whichever version the request names and whether it names one at all — so a
//!    client cannot tell a retired image set from an identifier the data store never held,
//!    and a loop that waits for a deletion by reading the image set terminates.
//! 2. A well-formed `imageFrameId` an image set that is still there holds no pixel data
//!    under is the FRAME's own absence: HTTP 404 `ResourceNotFoundException` with the
//!    sentence naming the frame asked for and the image set it was asked inside, which is a
//!    different sentence from the image set's own.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: how many
//! versions the image set holds, how much pixel data it holds, which read the client makes,
//! which version it names, and which well-formed identifier the frame request carries.
//! Every case drives real HTTP through the production front door
//! (`crate::datastore_lifecycle::Emulator`), so what is asserted is the wire behaviour a
//! `medical-imaging` SDK client sees.
//!
//! ## Why a seeded image set
//!
//! In AWS an image set and its pixel data enter a data store through a DICOM import, which
//! this emulator's import job does not do yet, so each case seeds its image set through the
//! crate's public `state` module with the same `ImageSet` / `ImageFrame` the handlers hold
//! and drives the delete, and everything it asserts, over HTTP.

use std::time::{Duration, Instant};

use service_com_amazonaws_medicalimaging_ahigatewayservice::state::ImageSetState;

use crate::datastore_lifecycle::{unheld_id, Answer, Emulator};
use crate::image_frames::{get_image_frame, pixel_data, seed_image_set_with_frames, SeedFrame};
use crate::image_set_copy::{get_image_set, seed_image_set};
use crate::image_set_deletion::delete_image_set;
use crate::image_set_metadata::get_image_set_metadata;
use crate::image_set_version_listing::list_versions;

/// AWS's one sentence for an image set a data store does not hold, which covers an absent
/// image set and an absent version of one alike.
const IMAGE_SET_ABSENT: &str = "Requested ImageSet resource or its version does not exist.";

/// AWS's sentence for an image frame an image set holds no pixel data under.
const IMAGE_FRAME_ABSENT: &str =
    "Requested ImageFrame for provided ImageSet resource does not exist.";

/// How long a poll waits for the deletion the clock owes before giving up. Generous on
/// purpose: it bounds a hung emulator rather than the span this service promises.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Which read of an image set a row makes.
#[derive(Debug, Clone, Copy)]
enum Read {
    /// `GetImageSet`, with the version the request names or none.
    Properties(Option<&'static str>),
    /// `GetImageSetMetadata`.
    Metadata,
    /// `ListImageSetVersions`.
    Versions,
}

impl Read {
    async fn make(self, emulator: &Emulator, datastore_id: &str, image_set_id: &str) -> Answer {
        match self {
            Self::Properties(version) => {
                get_image_set(emulator, datastore_id, image_set_id, version).await
            }
            Self::Metadata => {
                get_image_set_metadata(emulator, datastore_id, image_set_id, None).await
            }
            Self::Versions => list_versions(emulator, datastore_id, image_set_id, "").await,
        }
    }
}

/// Every read a row makes of the retired image set: the properties with no version, with
/// each of the versions such an image set can hold and with one past them, the metadata
/// document and the version listing.
const READS: [Read; 7] = [
    Read::Properties(None),
    Read::Properties(Some("1")),
    Read::Properties(Some("2")),
    Read::Properties(Some("3")),
    Read::Properties(Some("4096")),
    Read::Metadata,
    Read::Versions,
];

/// Assert `answer` is the refusal `(code, message)` names, with HTTP 404.
fn assert_absent(case: &str, answer: &Answer, message: &str) {
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected HTTP 404 ResourceNotFoundException, got {answer:?}"
    );
    assert_eq!(
        answer.string(&["message"]),
        message,
        "case {case:?}: expected the message {message:?}, got {answer:?}"
    );
}

/// RULE 1 (above).
///
/// Rows span how many versions the image set holds and how much pixel data it held going
/// in; every row is retired the way a caller retires one — `DeleteImageSet` over HTTP, then
/// the clock landing it — and every read of it is then compared against the same read of an
/// identifier nothing ever minted.
#[tokio::test]
async fn a_retired_image_set_is_absent_to_every_read_of_it() {
    for (versions, frames) in [(1_u32, 0_usize), (2, 1), (3, 3)] {
        let case = format!("{versions} versions holding {frames} frames");
        let emulator = Emulator::new();
        let datastore_id = emulator
            .active_datastore("retired.reads", &format!("retired-reads-{versions}"))
            .await;
        // The image set under test, and a live one beside it that nothing deletes.
        let retired = seed_image_set(&emulator, &datastore_id, versions);
        let live = seed_image_set(&emulator, &datastore_id, versions);
        let (_, held_frames) = seed_image_set_with_frames(
            &emulator,
            &datastore_id,
            ImageSetState::Active,
            &(0..frames)
                .map(|index| SeedFrame {
                    transfer_syntax_uid: None,
                    pixel_data: pixel_data(index as u8, 4 * (index + 1)),
                })
                .collect::<Vec<_>>(),
        );

        let deleted = delete_image_set(&emulator, &datastore_id, &retired).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: expected HTTP 200 from DeleteImageSet, got {deleted:?}"
        );

        // The deletion LANDS on its own: what a client polling for it is waiting for is the
        // image set reading as absent, so that is the condition each row waits on.
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let answer = get_image_set(&emulator, &datastore_id, &retired, None).await;
            if answer.status == 404 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the deletion never made the image set absent, last answer \
                 {answer:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        for read in READS {
            let answer = read.make(&emulator, &datastore_id, &retired).await;
            assert_absent(&format!("{case}, {read:?}"), &answer, IMAGE_SET_ABSENT);
            // And answered exactly as the same read of an identifier nothing minted: a
            // retired image set is not reported in any other shape.
            let never_minted = read.make(&emulator, &datastore_id, &unheld_id()).await;
            assert_eq!(
                answer.body, never_minted.body,
                "case {case:?}, {read:?}: a retired image set must be answered as an identifier \
                 nothing minted, got {answer:?} against {never_minted:?}"
            );
        }
        // Its pixel data went with it, and the absence reported is the image SET's rather
        // than the frame's.
        for frame_id in held_frames.iter().chain(std::iter::once(&unheld_id())) {
            let answer = get_image_frame(&emulator, &datastore_id, &retired, frame_id).await;
            assert_absent(
                &format!("{case}, GetImageFrame of a retired image set"),
                &answer,
                IMAGE_SET_ABSENT,
            );
        }

        // The control: the live image set beside it is served throughout, so the refusals
        // above are about the deletion and not about the data store.
        let served = get_image_set(&emulator, &datastore_id, &live, None).await;
        assert_eq!(
            (served.status, served.string(&["imageSetState"])),
            (200, "ACTIVE".to_string()),
            "case {case:?}: expected the live image set beside it to be served, got {served:?}"
        );
    }
}

/// RULE 2 (above).
///
/// Rows span how many frames the image set holds (none, one, several) against the
/// well-formed identifiers a request can carry for one it does not hold: an identifier
/// nothing mints, one of all letters, one differing from a held frame's in its last
/// character, and a plausible hex id.
#[tokio::test]
async fn a_frame_an_image_set_does_not_hold_is_the_frames_own_absence() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("frame.absence", "frame-absence")
        .await;

    for frames in [0_usize, 1, 3] {
        let case = format!("an image set holding {frames} frames");
        let (image_set_id, held) = seed_image_set_with_frames(
            &emulator,
            &datastore_id,
            ImageSetState::Active,
            &(0..frames)
                .map(|index| SeedFrame {
                    transfer_syntax_uid: None,
                    pixel_data: pixel_data(index as u8 + 1, 4 * (index + 1)),
                })
                .collect::<Vec<_>>(),
        );

        // Well-formed `^[0-9a-z]{32}$` identifiers this image set holds nothing under.
        let mut unheld_ids = vec![
            unheld_id(),
            "z".repeat(32),
            "0f1e2d3c4b5a69788796a5b4c3d2e1f0".to_string(),
        ];
        if let Some(held_id) = held.first() {
            let mut neighbour = held_id.clone();
            neighbour.pop();
            neighbour.push(if held_id.ends_with('9') { '8' } else { '9' });
            unheld_ids.push(neighbour);
        }

        for frame_id in &unheld_ids {
            assert!(
                !held.contains(frame_id),
                "case {case:?}: the row must ask for a frame the image set does not hold, got \
                 {frame_id}"
            );
            let answer = get_image_frame(&emulator, &datastore_id, &image_set_id, frame_id).await;
            assert_absent(&case, &answer, IMAGE_FRAME_ABSENT);
            let message = answer.string(&["message"]);
            assert_ne!(
                message, IMAGE_SET_ABSENT,
                "case {case:?}: an absent frame of an image set that IS there must not be \
                 worded as the image set's own absence, got {answer:?}"
            );
            assert!(
                !message.contains(frame_id.as_str()) && !message.contains(image_set_id.as_str()),
                "case {case:?}: the sentence carries no identifier from the request, got \
                 {message:?}"
            );
        }

        // The control: every frame the image set DOES hold is still served afterwards, so
        // the refusals above refused the identifier and not the read.
        for (index, frame_id) in held.iter().enumerate() {
            let served = get_image_frame(&emulator, &datastore_id, &image_set_id, frame_id).await;
            assert_eq!(
                served.status, 200,
                "case {case:?} frame {index}: expected the held frame to be served, got \
                 {served:?}"
            );
        }
    }
}
