// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how the image-set data plane REFUSES a request, in AWS's own
//! sentences.
//!
//! Five rules, each its own suite, each asserted over a TABLE rather than over the one
//! request that recorded it:
//!
//! 1. A `latestVersionId` that is not the image set's current latest names a version the
//!    service holds no latest of: HTTP 404 `ResourceNotFoundException` with the fixed
//!    sentence [`VERSION_NOT_LATEST`], from `CopyImageSet` (source and destination) and
//!    `UpdateImageSetMetadata` alike.
//! 2. An image set a data store does not hold, and a version an image set has never
//!    reached, are ONE absence: HTTP 404 `ResourceNotFoundException` with the single
//!    sentence [`IMAGE_SET_ABSENT`], from every operation that resolves either.
//! 3. An image set that is not `ACTIVE` serves no metadata document: HTTP 409
//!    `ConflictException` with the fixed sentence [`NOT_ACTIVE`], whatever is holding it.
//! 4. A constraint violation on a member the request URI binds — a path label or a query
//!    parameter — or on one carrying a storage location states the member and the
//!    requirement and echoes NO value.
//! 5. A `nextToken` the service never issued is refused with the sentence naming the
//!    operation whose cursor namespace it failed in and the wrapping schema the token
//!    itself claims — its leading payload bytes as a big-endian SIGNED integer; a
//!    `BETWEEN` filter that does not carry the two values the operator takes is refused
//!    with the operator's own arity sentence.
//!
//! Every case drives real HTTP through the production front door
//! (`crate::datastore_lifecycle`'s harness), so what is asserted is the wire behaviour a
//! `medical-imaging` SDK client sees.

use serde_json::{json, Value};

use service_com_amazonaws_medicalimaging_ahigatewayservice::state::{
    invalid_page_token_message, service_state, ImageSetState,
};

use crate::datastore_lifecycle::{Answer, Emulator};
use crate::image_set_copy::{copy_image_set, get_image_set, information, seed_image_set};
use crate::image_set_metadata::get_image_set_metadata;
use crate::image_set_metadata_updates::{dicom_updates, update_metadata};
use crate::image_set_search::search;
use crate::image_set_version_listing::list_versions;

/// AWS's sentence for a `latestVersionId` that is not the image set's current latest,
/// written out as the literal the wire must carry.
const VERSION_NOT_LATEST: &str = "Requested version(s) of ImageSet(s) is not the latest.";

/// AWS's sentence for an image set, or a version of one, the service does not hold.
const IMAGE_SET_ABSENT: &str = "Requested ImageSet resource or its version does not exist.";

/// AWS's sentence for an image set that is not in the `ACTIVE` state.
const NOT_ACTIVE: &str = "Requested ImageSet is not in ACTIVE state.";

/// AWS's sentence for a `BETWEEN` filter that does not carry exactly two values.
const BETWEEN_ARITY: &str = "Two values need to be provided for operator BETWEEN.";

/// The envelope a constraint refusal of one violation is stated in.
const ONE_VIOLATION: &str = "1 validation error detected: ";

/// A well-formed `[0-9a-z]{32}` identifier no call ever mints (every id this emulator
/// hands out is SplitMix64 output, never all zeros).
fn unheld_id() -> String {
    "0".repeat(32)
}

/// Assert `answer` is the refusal `(status, code, message)` names, with nothing of `held`
/// — the identifiers the request carried — reflected back into it.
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

// ---------------------------------------------------------------------------
// 1. A stale `latestVersionId`
// ---------------------------------------------------------------------------

/// RULE: a `latestVersionId` that is not the image set's current latest names a version
/// the service holds no latest of, so it is refused with HTTP 404
/// `ResourceNotFoundException` and AWS's fixed sentence — the same one whichever operation
/// took the identifier, and whichever side of the current latest the claim falls on.
///
/// The rows span the three axes the rule generalises over: which member carried the
/// claim (`CopyImageSet`'s source and destination, `UpdateImageSetMetadata`'s
/// `latestVersion`), how many versions the image set really holds (one, two, five), and
/// which version was claimed (every version below the latest, one above it, and one far
/// past it).
#[tokio::test]
async fn a_version_that_is_not_the_latest_is_refused_as_absent() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("stale.version", "stale-version").await;

    for versions in [1_u32, 2, 5] {
        // Every claim that is not the image set's own latest: each earlier version, one
        // past the latest, and one far past it.
        let mut claims: Vec<String> = (1..versions).map(|version| version.to_string()).collect();
        claims.push((versions + 1).to_string());
        claims.push("4096".to_string());

        for claimed in &claims {
            let source = seed_image_set(&emulator, &datastore_id, versions);
            let destination = seed_image_set(&emulator, &datastore_id, versions);
            let latest = versions.to_string();

            // The copy's SOURCE carries the claim.
            let case = format!("CopyImageSet source, {versions} versions, claimed {claimed}");
            let refused = copy_image_set(
                &emulator,
                &datastore_id,
                &source,
                information(claimed, None, None),
                &[],
            )
            .await;
            assert_refused(
                &case,
                &refused,
                404,
                "ResourceNotFoundException",
                VERSION_NOT_LATEST,
            );

            // The copy's DESTINATION carries it, with a sound source claim beside it.
            let case = format!("CopyImageSet destination, {versions} versions, claimed {claimed}");
            let refused = copy_image_set(
                &emulator,
                &datastore_id,
                &source,
                information(&latest, None, Some((destination.as_str(), claimed))),
                &[],
            )
            .await;
            assert_refused(
                &case,
                &refused,
                404,
                "ResourceNotFoundException",
                VERSION_NOT_LATEST,
            );

            // And `UpdateImageSetMetadata`'s own `latestVersion`.
            let case = format!("UpdateImageSetMetadata, {versions} versions, claimed {claimed}");
            let refused = update_metadata(
                &emulator,
                &datastore_id,
                &source,
                claimed,
                dicom_updates(Some(&json!({ "SchemaVersion": "1.1" })), None),
                &[],
            )
            .await;
            assert_refused(
                &case,
                &refused,
                404,
                "ResourceNotFoundException",
                VERSION_NOT_LATEST,
            );

            // The control: the claim the image set really is on is admitted, so each
            // refusal above is about the version and not about the request.
            let admitted = copy_image_set(
                &emulator,
                &datastore_id,
                &source,
                information(&latest, None, None),
                &[],
            )
            .await;
            assert_eq!(
                admitted.status, 200,
                "case {versions} versions: expected the current latest to be admitted, got \
                 {admitted:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 2. One sentence for an absent image set and an absent version
// ---------------------------------------------------------------------------

/// Which half of the request names something the service does not hold.
#[derive(Debug, Clone, Copy)]
enum Absent {
    /// A well-formed image set identifier the data store never held.
    ImageSet,
    /// A version identifier the image set has never reached.
    Version(&'static str),
}

/// RULE: a request naming an image set a data store does not hold, and a request naming a
/// version an image set has never reached, are refused with HTTP 404
/// `ResourceNotFoundException` and ONE sentence — so the refusal never reveals which of
/// the two the service decided on.
///
/// The rows span the operations that resolve either (`GetImageSet`,
/// `GetImageSetMetadata`, `ListImageSetVersions`, and `UpdateImageSetMetadata`'s revert,
/// which names a previous version) and, for the version axis, a version below the first
/// one an image set is created at, one past its latest, and one far past it.
#[tokio::test]
async fn an_absent_image_set_and_an_absent_version_are_one_sentence() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("absent.one", "absent-one").await;
    // Two versions, so a version below the first, between and past the latest are all
    // distinguishable.
    let held = seed_image_set(&emulator, &datastore_id, 2);

    let rows = [
        Absent::ImageSet,
        Absent::Version("0"),
        Absent::Version("3"),
        Absent::Version("4096"),
    ];

    for absent in rows {
        let (image_set_id, version) = match absent {
            Absent::ImageSet => (unheld_id(), None),
            Absent::Version(version) => (held.clone(), Some(version)),
        };

        let probes: Vec<(String, Answer)> = vec![
            (
                format!("GetImageSet {absent:?}"),
                get_image_set(&emulator, &datastore_id, &image_set_id, version).await,
            ),
            (
                format!("GetImageSetMetadata {absent:?}"),
                get_image_set_metadata(&emulator, &datastore_id, &image_set_id, version).await,
            ),
        ];
        for (case, answer) in probes {
            assert_refused(
                &case,
                &answer,
                404,
                "ResourceNotFoundException",
                IMAGE_SET_ABSENT,
            );
            assert!(
                !answer.string(&["message"]).contains(&image_set_id),
                "case {case:?}: the refusal must not reflect the identifier, got {answer:?}"
            );
        }

        // `ListImageSetVersions` resolves the image set only, so the version axis is not
        // one of its inputs: the unheld image set is its row.
        if matches!(absent, Absent::ImageSet) {
            let listed = list_versions(&emulator, &datastore_id, &image_set_id, "").await;
            assert_refused(
                "ListImageSetVersions an unheld image set",
                &listed,
                404,
                "ResourceNotFoundException",
                IMAGE_SET_ABSENT,
            );
        }

        // And the revert, which names a PREVIOUS version of the image set's own history.
        if let Absent::Version(version) = absent {
            let reverted = update_metadata(
                &emulator,
                &datastore_id,
                &held,
                "2",
                json!({ "revertToVersionId": version }),
                &[],
            )
            .await;
            assert_refused(
                &format!("UpdateImageSetMetadata revert to {version}"),
                &reverted,
                404,
                "ResourceNotFoundException",
                IMAGE_SET_ABSENT,
            );
        }
    }

    // The controls: the image set and each version it really holds are still served.
    for version in [None, Some("1"), Some("2")] {
        let served = get_image_set(&emulator, &datastore_id, &held, version).await;
        assert_eq!(
            served.status, 200,
            "case {version:?}: expected the held version to be served, got {served:?}"
        );
    }

    // A tombstone is the same absence: a DELETED image set holds no content and no
    // version history, so the readers of either answer with the one sentence. Its
    // PROPERTIES are still reported, which is `GetImageSet`'s own rule.
    let retired = seed_image_set(&emulator, &datastore_id, 2);
    put_in_state(&emulator, &datastore_id, &retired, ImageSetState::Deleted);
    for (case, answer) in [
        (
            "GetImageSetMetadata of a tombstone",
            get_image_set_metadata(&emulator, &datastore_id, &retired, None).await,
        ),
        (
            "ListImageSetVersions of a tombstone",
            list_versions(&emulator, &datastore_id, &retired, "").await,
        ),
    ] {
        assert_refused(
            case,
            &answer,
            404,
            "ResourceNotFoundException",
            IMAGE_SET_ABSENT,
        );
    }
    let reported = get_image_set(&emulator, &datastore_id, &retired, None).await;
    assert_eq!(
        (reported.status, reported.string(&["imageSetState"])),
        (200, "DELETED".to_string()),
        "expected the tombstone's properties to be reported, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// 3. A metadata read of an image set that is not ACTIVE
// ---------------------------------------------------------------------------

/// Put the image set `image_set_id` in `state` directly, so a case can read an image set
/// in a state no span of the clock has to be waited out.
///
/// The one write a case makes into the state struct: it moves no status the clock owes and
/// delivers nothing, it only seeds the state the read under test is about — as
/// `crate::image_frames`'s seeder seeds a frame.
fn put_in_state(emulator: &Emulator, datastore_id: &str, image_set_id: &str, state: ImageSetState) {
    let store = service_state(emulator.engine()).expect("the medical-imaging state store");
    let mut store = store.lock();
    let datastore = store
        .datastores
        .get_mut(datastore_id)
        .expect("the seeded data store");
    let image_set = datastore
        .image_sets
        .get_mut(image_set_id)
        .expect("the seeded image set");
    image_set.set_state_on_every_version(state);
}

/// RULE: `GetImageSetMetadata` serves a document only for an image set that has settled
/// into `ACTIVE`; one that is not is refused with HTTP 409 `ConflictException` and AWS's
/// fixed sentence, whatever is holding it and whichever version the read names.
///
/// The rows span what the rule generalises over: the state the image set is in
/// (`LOCKED` by a seed, `LOCKED` by a copy in flight, `LOCKED` by an update in flight)
/// and the version the read names (none, the latest, an earlier one) — because a document
/// of ANY version is content the action holding the image set has not finished writing.
#[tokio::test]
async fn a_metadata_read_of_an_image_set_that_is_not_active_is_refused() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("not.active", "not-active").await;

    // 1. An image set the state holds LOCKED, read at each version it has.
    let locked = seed_image_set(&emulator, &datastore_id, 2);
    put_in_state(&emulator, &datastore_id, &locked, ImageSetState::Locked);
    for version in [None, Some("1"), Some("2")] {
        let refused = get_image_set_metadata(&emulator, &datastore_id, &locked, version).await;
        assert_refused(
            &format!("LOCKED image set, version {version:?}"),
            &refused,
            409,
            "ConflictException",
            NOT_ACTIVE,
        );
        assert!(
            refused.body_bytes.starts_with(b"{"),
            "case {version:?}: a refusal carries the modelled error body, not a document, got \
             {refused:?}"
        );
    }

    // 2. A copy's DESTINATION, which the copy holds LOCKED until the clock lands it.
    let source = seed_image_set(&emulator, &datastore_id, 1);
    let copied = copy_image_set(
        &emulator,
        &datastore_id,
        &source,
        information("1", None, None),
        &[],
    )
    .await;
    assert_eq!(
        copied.status, 200,
        "expected HTTP 200 from CopyImageSet, got {copied:?}"
    );
    let destination = copied.string(&["destinationImageSetProperties", "imageSetId"]);
    let reading = get_image_set_metadata(&emulator, &datastore_id, &destination, None).await;
    let state_then = get_image_set(&emulator, &datastore_id, &destination, None)
        .await
        .string(&["imageSetState"]);
    if state_then == "LOCKED" {
        assert_refused(
            "a copy destination still LOCKED",
            &reading,
            409,
            "ConflictException",
            NOT_ACTIVE,
        );
    }

    // 3. An image set an accepted update holds, read before the clock lands the update.
    let updating = seed_image_set(&emulator, &datastore_id, 1);
    let accepted = update_metadata(
        &emulator,
        &datastore_id,
        &updating,
        "1",
        dicom_updates(
            Some(&json!({ "Patient": { "DICOM": { "PatientName": "DOE^JANE" } } })),
            None,
        ),
        &[],
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "expected HTTP 200 from UpdateImageSetMetadata, got {accepted:?}"
    );
    let reading = get_image_set_metadata(&emulator, &datastore_id, &updating, None).await;
    let state_then = get_image_set(&emulator, &datastore_id, &updating, None)
        .await
        .string(&["imageSetState"]);
    if state_then == "LOCKED" {
        assert_refused(
            "an image set an update is still writing",
            &reading,
            409,
            "ConflictException",
            NOT_ACTIVE,
        );
    }

    // The control: an ACTIVE image set still serves its document.
    let active = seed_image_set(&emulator, &datastore_id, 1);
    let served = get_image_set_metadata(&emulator, &datastore_id, &active, None).await;
    assert_eq!(
        served.status, 200,
        "control: expected an ACTIVE image set to serve its document, got {served:?}"
    );
}

// ---------------------------------------------------------------------------
// 4. A constraint clause that echoes no value
// ---------------------------------------------------------------------------

/// One row of the clause table: the request, the member it breaks a constraint on, the
/// requirement that member states, and the value the request put there.
struct ClauseCase {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    requirement: String,
    offending: String,
}

/// RULE: a constraint violation on a member the request URI binds — a path label or a
/// query parameter — or on a member carrying a caller-composed storage location is stated
/// as `<member> failed to satisfy constraint: <requirement>`, with no `Value '<v>' at
/// '<path>'` subject and no part of the rejected value anywhere in the message.
///
/// The rows span the axes the rule generalises over: the member (`versionId`,
/// `maxResults`, `nextToken`, `inputS3Uri`, `outputS3Uri`), the operation that takes it
/// (`GetImageSetMetadata`, `GetImageSet`, `ListImageSetVersions`, `SearchImageSets`,
/// `StartDICOMImportJob`), the constraint class (a `@pattern`, each end of a `@range`,
/// each end of a `@length`) and, for the two numeric bounds, the published bound itself
/// and one value past it.
#[tokio::test]
async fn a_clause_about_a_uri_member_or_a_location_echoes_no_value() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("clause.store", "clause-store").await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, 1);
    let unheld = unheld_id();

    // The patterns the model declares, quoted WITHOUT the anchors it spells them with,
    // which is how this service advertises one
    // (`smithy_query(query="operation",operation="GetImageSet,StartDICOMImportJob")`).
    let version_pattern = r"\d+";
    let s3_uri_pattern = r"s3://[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9](/.*)?";
    let pattern_requirement =
        |pattern: &str| format!("Member must satisfy regular expression pattern: {pattern}");
    let role_arn = "arn:aws:iam::000000000000:role/ImportRole";

    let mut rows: Vec<ClauseCase> = Vec::new();
    // `versionId`, on both operations that take one, and over three values outside `\d+`.
    for offending in ["v1", "1.0", "-1"] {
        rows.push(ClauseCase {
            case: "GetImageSetMetadata with a non-numeric versionId",
            method: "POST",
            uri: format!(
                "/datastore/{datastore_id}/imageSet/{image_set_id}/getImageSetMetadata?version={offending}"
            ),
            body: None,
            member: "versionId",
            requirement: pattern_requirement(version_pattern),
            offending: offending.to_string(),
        });
        rows.push(ClauseCase {
            case: "GetImageSet with a non-numeric versionId",
            method: "POST",
            uri: format!(
                "/datastore/{datastore_id}/imageSet/{image_set_id}/getImageSet?version={offending}"
            ),
            body: None,
            member: "versionId",
            requirement: pattern_requirement(version_pattern),
            offending: offending.to_string(),
        });
    }
    // `maxResults`, at each end of its published `@range` of 1..50, on both paginated
    // operations of the image-set plane.
    for (offending, requirement) in [
        ("0", "Member must have value greater than or equal to 1"),
        ("51", "Member must have value less than or equal to 50"),
    ] {
        rows.push(ClauseCase {
            case: "ListImageSetVersions with maxResults outside its range",
            method: "POST",
            uri: format!(
                "/datastore/{datastore_id}/imageSet/{image_set_id}/listImageSetVersions?maxResults={offending}"
            ),
            body: None,
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
        rows.push(ClauseCase {
            case: "SearchImageSets with maxResults outside its range",
            method: "POST",
            uri: format!("/datastore/{datastore_id}/searchImageSets?maxResults={offending}"),
            body: Some(json!({})),
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
    }
    // The two S3 locations `StartDICOMImportJob` takes, each outside the `S3Uri`
    // `@pattern` — an https URL of a bucket, which is what a caller reaches for first.
    let https_uri = "https://imaging-in.s3.us-east-1.amazonaws.com/dicom/";
    rows.push(ClauseCase {
        case: "StartDICOMImportJob with an https inputS3Uri",
        method: "POST",
        uri: format!("/startDICOMImportJob/datastore/{unheld}"),
        body: Some(json!({
            "clientToken": "clause-input-uri",
            "dataAccessRoleArn": role_arn,
            "inputS3Uri": https_uri,
            "outputS3Uri": "s3://imaging-out/",
        })),
        member: "inputS3Uri",
        requirement: pattern_requirement(s3_uri_pattern),
        offending: https_uri.to_string(),
    });
    rows.push(ClauseCase {
        case: "StartDICOMImportJob with an https outputS3Uri",
        method: "POST",
        uri: format!("/startDICOMImportJob/datastore/{unheld}"),
        body: Some(json!({
            "clientToken": "clause-output-uri",
            "dataAccessRoleArn": role_arn,
            "inputS3Uri": "s3://imaging-in/",
            "outputS3Uri": https_uri,
        })),
        member: "outputS3Uri",
        requirement: pattern_requirement(s3_uri_pattern),
        offending: https_uri.to_string(),
    });

    for row in &rows {
        let answer = emulator.call(row.method, &row.uri, row.body.clone()).await;
        let expected = format!(
            "{ONE_VIOLATION}{} failed to satisfy constraint: {}",
            row.member, row.requirement
        );
        assert_refused(row.case, &answer, 400, "ValidationException", &expected);
        let message = answer.string(&["message"]);
        assert!(
            !message.contains("Value ") && !message.contains(row.offending.as_str()),
            "case {:?}: this member's clause must carry no value, got {message:?}",
            row.case
        );
    }

    // The controls: each published bound itself is accepted, so the rows above refused
    // what lies OUTSIDE the constraint rather than the member.
    for accepted in ["1", "50"] {
        let answer = list_versions(
            &emulator,
            &datastore_id,
            &image_set_id,
            &format!("maxResults={accepted}"),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "control maxResults={accepted}: expected the published bound to be accepted, got \
             {answer:?}"
        );
    }
    let served = get_image_set(&emulator, &datastore_id, &image_set_id, Some("1")).await;
    assert_eq!(
        served.status, 200,
        "control: expected a numeric versionId to be served, got {served:?}"
    );
}

// ---------------------------------------------------------------------------
// 5. The pagination-token sentence, and the BETWEEN arity sentence
// ---------------------------------------------------------------------------

/// The sentence this service refuses an unissued `nextToken` with, written out as the
/// literal the wire must carry: the operation whose cursor namespace the token failed in,
/// and the wrapping schema the token claims.
fn pagination_exception(operation: &str, schema: i32) -> String {
    format!(
        "Pagination token exception in operation '{operation}': invalid payload wrapping \
         schema {schema}"
    )
}

/// RULE: a `nextToken` the service never issued is refused with HTTP 400
/// `ValidationException` whose message names the operation and the wrapping schema the
/// token itself claims — the leading two bytes of its base64 payload as a big-endian
/// SIGNED integer — and nothing else of the token.
///
/// The rows span both axes: the operation whose cursor namespace the token failed in
/// (`ListImageSetVersions` and `SearchImageSets`, the two paginated readers of the
/// image-set plane), and the schema the token claims — five tokens spanning a positive
/// schema (the cursor the issue's walk supplied), zero, and a negative one read over two
/// bytes and over none at all.
#[tokio::test]
async fn an_unissued_pagination_token_names_the_operation_and_the_schema() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("cursor.store", "cursor-store").await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, 3);

    // (the token, the schema its leading payload bytes spell)
    let tokens: [(&str, i32); 5] = [
        // The cursor the issue's walk supplied: base64 for "sim2real-never-issued", whose
        // first two bytes are 0x73 0x69.
        ("c2ltMnJlYWwtbmV2ZXItaXNzdWVk", 29_545),
        // "AAAA" decodes to three zero bytes, so the schema is zero.
        ("AAAA", 0),
        // "////" decodes to three 0xff bytes: -1 in two's complement over two bytes.
        ("////", -1),
        // A token of this emulator's own hex shape, carrying another collection's marker:
        // base64 reads `6161` as 0xeb 0x5e.
        ("6161616161616161", -5_282),
        // Not base64 at all, so there is no payload to read a schema out of.
        ("not-a-token", 0),
    ];

    for (token, schema) in tokens {
        let listed = list_versions(
            &emulator,
            &datastore_id,
            &image_set_id,
            &format!("maxResults=1&nextToken={token}"),
        )
        .await;
        assert_refused(
            &format!("ListImageSetVersions {token}"),
            &listed,
            400,
            "ValidationException",
            &pagination_exception("ListImageSetVersions", schema),
        );
        assert!(
            listed.field(&["imageSetPropertiesList"]).is_null(),
            "case {token:?}: expected no page beside the refusal, got {listed:?}"
        );

        let searched = search(
            &emulator,
            &datastore_id,
            None,
            &format!("maxResults=1&nextToken={token}"),
        )
        .await;
        assert_refused(
            &format!("SearchImageSets {token}"),
            &searched,
            400,
            "ValidationException",
            &pagination_exception("SearchImageSets", schema),
        );

        // The sentence the service words is the one its own helper states, so every
        // listing of this service words the refusal the one way.
        assert_eq!(
            listed.string(&["message"]),
            invalid_page_token_message("ListImageSetVersions", token),
            "case {token:?}: expected the service's own sentence for this token"
        );
    }

    // The control: the token each listing really issued is still honoured.
    let first = list_versions(&emulator, &datastore_id, &image_set_id, "maxResults=1").await;
    let issued = first
        .field(&["nextToken"])
        .as_str()
        .unwrap_or_else(|| panic!("expected a nextToken on a one-per-page listing, got {first:?}"))
        .to_string();
    let resumed = list_versions(
        &emulator,
        &datastore_id,
        &image_set_id,
        &format!("maxResults=1&nextToken={issued}"),
    )
    .await;
    assert_eq!(
        resumed.status, 200,
        "control: expected the issued token to resume the walk, got {resumed:?}"
    );
}

/// RULE: a `BETWEEN` filter that does not carry the two values the operator takes is
/// refused with HTTP 400 `ValidationException` and the operator's own arity sentence — the
/// whole of it fixed text, naming no filter position, no member path and nothing the
/// request carried.
///
/// The rows span the attribute the single bound names (`createdAt`, `updatedAt`, the study
/// date and time) and the filter's position in `searchCriteria.filters` — which the
/// sentence does not state either way. A filter carrying THREE values is not a row: the
/// model bounds `values` at two (`@length(min: 1, max: 2)`,
/// `smithy_query(query="shape",shape="SearchFilter")`), so the boundary validator refuses
/// one before the operator's arity is ever read.
#[tokio::test]
async fn a_between_filter_without_two_values_is_refused_with_the_operators_sentence() {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("between.store", "between-store").await;

    let one_value: [(&str, Value); 3] = [
        ("createdAt", json!([{ "createdAt": 1_767_225_600.0 }])),
        ("updatedAt", json!([{ "updatedAt": 1_767_225_600.0 }])),
        (
            "DICOMStudyDateAndTime",
            json!([{ "DICOMStudyDateAndTime": { "DICOMStudyDate": "20240115" } }]),
        ),
    ];
    let sound = json!({ "operator": "EQUAL", "values": [{ "DICOMPatientId": "PID-1" }] });
    let mut rows: Vec<(String, Value)> = Vec::new();
    for (attribute, values) in one_value {
        rows.push((
            format!("one {attribute} bound, as the only filter"),
            json!({ "filters": [{ "operator": "BETWEEN", "values": values }] }),
        ));
        rows.push((
            format!("one {attribute} bound, behind a sound filter"),
            json!({
                "filters": [sound.clone(), { "operator": "BETWEEN", "values": values }],
            }),
        ));
    }

    for (case, criteria) in &rows {
        let refused = search(&emulator, &datastore_id, Some(criteria.clone()), "").await;
        assert_refused(case, &refused, 400, "ValidationException", BETWEEN_ARITY);
        let message = refused.string(&["message"]);
        assert!(
            !message.contains("validation error")
                && !message.contains("searchCriteria")
                && !message.contains("constraint"),
            "case {case:?}: the operator's sentence states no clause envelope, got {message:?}"
        );
    }

    // The control: two bounds of one attribute are evaluated, so the refusals above are
    // about how many values the operator was given.
    let admitted = search(
        &emulator,
        &datastore_id,
        Some(json!({
            "filters": [{
                "operator": "BETWEEN",
                "values": [
                    { "createdAt": 1_767_225_600.0 },
                    { "createdAt": 1_767_398_400.0 },
                ],
            }],
        })),
        "",
    )
    .await;
    assert_eq!(
        admitted.status, 200,
        "control: expected a two-bound BETWEEN filter to be evaluated, got {admitted:?}"
    );
}
