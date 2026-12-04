// SPDX-License-Identifier: CC0-1.0

//! What `UpdateImageSetMetadata` answers a request whose metadata updates ask for other
//! than ONE thing.
//!
//! RULE: `updateImageSetMetadataUpdates` targets the `MetadataUpdates` union, whose two
//! members are the two things an update can ask for, and the model states the arity rule on
//! the members themselves: "You must provide either `revertToVersionId` or `DICOMUpdates` in
//! your request. A `ValidationException` error is thrown if both parameters are provided at
//! the same time"
//! (`smithy_query(query="shape",shape="MetadataUpdates",member="revertToVersionId")`). So a
//! request that sets BOTH members is refused 400 `ValidationException` in the words AWS
//! HealthImaging words that rule in, one that sets NEITHER is refused the same way for the
//! other half of the rule, and both refusals leave the image set exactly as they found it —
//! same version, same state. A request that sets exactly one member is not refused by this
//! rule at all.
//!
//! The rows vary what the rule generalises over: which of the two members carries what, the
//! ORDER the body sets them in, and the forms a body with no member of the union takes
//! (empty, and one that names something the union does not declare).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_medicalimaging_ahigatewayservice::state::IMAGE_SET_UPDATE_DELAY;

use crate::datastore_lifecycle::{Answer, Emulator};
use crate::image_set_copy::get_image_set;
use crate::image_set_metadata_updates::{
    dicom_updates_raw, seed_image_set, seeded_tags, update_metadata, STUDY_UID,
};

/// The error code every refusal below carries: the modelled `ValidationException`, which
/// `UpdateImageSetMetadata` declares with `@httpError(400)`.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// What AWS HealthImaging answers a request that asked for BOTH a metadata write and a
/// revert. Written out here rather than imported from the crate, so the sentence a client
/// reads is pinned by this suite and not by the code that produces it.
const BOTH_PROVIDED: &str = "The revertToVersionId and DICOMUpdates parameters cannot both \
                             be provided in a single action. Please set one parameter to \
                             null and try again.";

/// What it answers a request whose metadata updates asked for NEITHER — the other half of
/// the same rule, in the words the model states it in.
const NEITHER_PROVIDED: &str = "You must provide either revertToVersionId or DICOMUpdates \
                                in your request.";

/// One attribute document an update can carry, as the member's own bytes. A blob member is
/// base64 inside a JSON body, which the crate's own payload builder does.
fn writing(patient_name: &str) -> Value {
    dicom_updates_raw(
        Some(&json!({ "Patient": { "DICOM": { "PatientName": patient_name } } }).to_string()),
        None,
    )
}

/// The same for a removal document.
fn removing() -> Value {
    dicom_updates_raw(
        None,
        Some(&json!({ "Patient": { "DICOM": { "PatientSex": null } } }).to_string()),
    )
}

/// `updates` with `revertToVersionId` set as well, which is a request asking for two
/// things.
fn also_reverting(mut updates: Value, version_id: &str) -> Value {
    updates["revertToVersionId"] = json!(version_id);
    updates
}

/// One row of the arity table: the payload, and the sentence the refusal carries.
struct ArityCase {
    case: &'static str,
    /// The `updateImageSetMetadataUpdates` payload, exactly as the body carries it.
    payload: Value,
    expected_message: &'static str,
}

/// The rows: three ways to set both members (which member carries what, and the order the
/// body sets them in) and two ways to set none.
fn arity_cases() -> Vec<ArityCase> {
    vec![
        ArityCase {
            case: "attributes to write beside a revert",
            payload: also_reverting(writing("BOTH^WRITE"), "1"),
            expected_message: BOTH_PROVIDED,
        },
        ArityCase {
            case: "attributes to remove beside a revert",
            payload: also_reverting(removing(), "1"),
            expected_message: BOTH_PROVIDED,
        },
        ArityCase {
            case: "a revert named before the attributes",
            payload: {
                // The same two members, in the other order: the refusal is the rule's, not
                // a consequence of which member the body happened to carry first.
                let mut payload = json!({ "revertToVersionId": "1" });
                payload["DICOMUpdates"] = writing("BOTH^REVERT-FIRST")["DICOMUpdates"].clone();
                payload
            },
            expected_message: BOTH_PROVIDED,
        },
        ArityCase {
            case: "no member at all",
            payload: json!({}),
            expected_message: NEITHER_PROVIDED,
        },
        ArityCase {
            case: "only a member the union does not declare",
            payload: json!({ "notAMetadataUpdate": "1" }),
            expected_message: NEITHER_PROVIDED,
        },
    ]
}

/// The image set's latest version and state, which a refused update must not move.
async fn version_and_state(
    emulator: &Emulator,
    case: &str,
    datastore_id: &str,
    image_set_id: &str,
) -> (String, String) {
    let read = get_image_set(emulator, datastore_id, image_set_id, None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected HTTP 200 from GetImageSet, got {read:?}"
    );
    (
        read.string(&["latestVersionId"]),
        read.string(&["imageSetState"]),
    )
}

/// Poll `GetImageSet` until the image set is `ACTIVE` again, so the next case starts from
/// an image set no write is holding. Waits for the CONDITION, with room for a loaded host.
async fn settled(emulator: &Emulator, case: &str, datastore_id: &str, image_set_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (_, state) = version_and_state(emulator, case, datastore_id, image_set_id).await;
        if state == "ACTIVE" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the image set never returned to ACTIVE, last {state:?}"
        );
        tokio::time::sleep(IMAGE_SET_UPDATE_DELAY / 8).await;
    }
}

/// How long a poll waits for a change the CLOCK owes before giving up — generous, because
/// it bounds a hung emulator rather than the span this service promises.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// RULE (above): metadata updates that ask for both things, or for neither, are refused 400
/// `ValidationException` with the sentence that states the rule, and the image set is left
/// as it was.
#[tokio::test]
async fn metadata_updates_asking_for_other_than_one_thing_are_refused() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("arity.store", "arity-store-token")
        .await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, seeded_tags(STUDY_UID));

    for row in arity_cases() {
        let case = row.case;
        let before = version_and_state(&emulator, case, &datastore_id, &image_set_id).await;
        let refused = update_metadata(
            &emulator,
            &datastore_id,
            &image_set_id,
            &before.0,
            row.payload,
            &[],
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_code, VALIDATION_EXCEPTION,
            "case {case:?}: expected error code {VALIDATION_EXCEPTION}, got {refused:?}"
        );
        let message = refused.string(&["message"]);
        assert_eq!(
            message, row.expected_message,
            "case {case:?}: expected the refusal {:?}, got {message:?}",
            row.expected_message
        );
        let after = version_and_state(&emulator, case, &datastore_id, &image_set_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the refused update to leave the image set at \
             {before:?}, got {after:?}"
        );
    }
}

/// RULE (above): a request that sets exactly ONE member of the union is not refused by the
/// arity rule — whichever member it is. Both members are driven here, so neither refusal
/// above can be reached by a well-formed request.
#[tokio::test]
async fn metadata_updates_asking_for_one_thing_are_served() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("served.store", "served-store-token")
        .await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, seeded_tags(STUDY_UID));

    // The write: attributes alone, which lands the image set at its second version.
    let case = "attributes to write alone";
    let written = update_metadata(
        &emulator,
        &datastore_id,
        &image_set_id,
        "1",
        writing("ONE^WRITE"),
        &[],
    )
    .await;
    assert_arity_rule_silent(case, &written);
    assert_eq!(
        written.status, 200,
        "case {case:?}: expected HTTP 200 from an update that asked for one thing, got \
         {written:?}"
    );
    assert_eq!(
        written.string(&["latestVersionId"]),
        "2",
        "case {case:?}: expected the write to land a second version, got {written:?}"
    );
    settled(&emulator, case, &datastore_id, &image_set_id).await;

    // The revert: a version alone, which puts the first version's attributes back.
    let case = "a revert alone";
    let reverted = update_metadata(
        &emulator,
        &datastore_id,
        &image_set_id,
        "2",
        json!({ "revertToVersionId": "1" }),
        &[],
    )
    .await;
    assert_arity_rule_silent(case, &reverted);
    assert_eq!(
        reverted.status, 200,
        "case {case:?}: expected HTTP 200 from a revert that asked for one thing, got \
         {reverted:?}"
    );
}

/// Neither arity refusal was reached: a request that set exactly one member is answered on
/// its own merits.
fn assert_arity_rule_silent(case: &str, answer: &Answer) {
    let message = answer.string(&["message"]);
    for refusal in [BOTH_PROVIDED, NEITHER_PROVIDED] {
        assert_ne!(
            message, refusal,
            "case {case:?}: expected the arity rule not to answer a request that set one \
             member, got {answer:?}"
        );
    }
}
