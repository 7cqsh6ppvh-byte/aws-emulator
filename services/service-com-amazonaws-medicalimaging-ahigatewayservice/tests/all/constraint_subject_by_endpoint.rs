// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the SUBJECT a constraint refusal of a query-string member is
//! stated with, on each of the two endpoints this API is served on.
//!
//! RULE: a constraint violation on a value the request's QUERY STRING carried is stated by
//! the CONTROL-PLANE endpoint in the standard AWS subject form
//! `Value '<value>' at '<member>' failed to satisfy constraint: <requirement>`, and by the
//! DATA-PLANE endpoint — the operations the model marks with the `runtime-` endpoint host
//! prefix — as `<member> failed to satisfy constraint: <requirement>`, naming the member
//! alone. Either way the envelope is the AWS one (`1 validation error detected: `), the
//! requirement is the model's own bound, and the member path is the input member.
//!
//! Which operation belongs to which endpoint comes from the model
//! (`smithy_query(query="operation",operation="ListDatastores,ListImageSetVersions")`: the
//! image-set operations carry `endpoint.hostPrefix` `runtime-`, the data-store and import-job
//! operations carry none).
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the
//! endpoint, the operation, the constraint class (each end of a `@range`, a `@pattern`) and
//! the value the request put there. Every case drives real HTTP through the production
//! front door (`crate::datastore_lifecycle::Emulator`), so what is asserted is the wire
//! behaviour a `medical-imaging` SDK client sees.
//!
//! ## Why a seeded image set
//!
//! The data-plane rows address a real image set so that nothing but the constraint decides
//! the answer; it is seeded through the crate's public `state` module with the same
//! `ImageSet` the handlers hold (`crate::image_set_copy::seed_image_set`), because this
//! emulator's DICOM import is covered by its own issue.

use serde_json::{json, Value};

use crate::datastore_lifecycle::Emulator;
use crate::image_set_copy::{get_image_set, seed_image_set};
use crate::image_set_version_listing::list_versions;

/// The envelope one violation is stated in.
const ONE_VIOLATION: &str = "1 validation error detected: ";

/// Which endpoint the operation a row sends is served on, and so which subject its clause
/// carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    /// The data stores and the DICOM import jobs: the model gives them no endpoint host
    /// prefix, and their clause carries the standard `Value '<v>' at '<member>'` subject.
    ControlPlane,
    /// The image-set operations, which the model marks with the `runtime-` host prefix:
    /// their clause names the member alone.
    DataPlane,
}

/// One row of the subject table.
struct SubjectCase {
    case: String,
    endpoint: Endpoint,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    /// The input member the clause must name.
    member: &'static str,
    /// The requirement half of the clause, which is the model's own bound.
    requirement: String,
    /// The value the request put in that member.
    offending: String,
}

/// The clause `member` / `requirement` state on `endpoint`, with `offending` echoed only
/// where the endpoint echoes it.
fn expected_message(case: &SubjectCase) -> String {
    match case.endpoint {
        Endpoint::ControlPlane => format!(
            "{ONE_VIOLATION}Value '{}' at '{}' failed to satisfy constraint: {}",
            case.offending, case.member, case.requirement
        ),
        Endpoint::DataPlane => format!(
            "{ONE_VIOLATION}{} failed to satisfy constraint: {}",
            case.member, case.requirement
        ),
    }
}

/// The two ends of `maxResults`' published `@range` of 1..50, each with the requirement the
/// model states for it (`smithy_query(query="operation",operation="ListDatastores")`:
/// `maxResults` range min 1 max 50).
const MAX_RESULTS_VIOLATIONS: [(&str, &str); 4] = [
    ("0", "Member must have value greater than or equal to 1"),
    ("-3", "Member must have value greater than or equal to 1"),
    ("51", "Member must have value less than or equal to 50"),
    ("4096", "Member must have value less than or equal to 50"),
];

/// RULE (above), over both endpoints.
#[tokio::test]
async fn a_query_members_clause_carries_the_subject_its_endpoint_states() {
    let emulator = Emulator::new();
    let datastore_id = emulator
        .active_datastore("subject.store", "subject-store")
        .await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, 1);

    let mut rows: Vec<SubjectCase> = Vec::new();
    for (offending, requirement) in MAX_RESULTS_VIOLATIONS {
        // The control plane: the two listings the model binds `maxResults` to on it.
        rows.push(SubjectCase {
            case: format!("ListDatastores with maxResults={offending}"),
            endpoint: Endpoint::ControlPlane,
            method: "GET",
            uri: format!("/datastore?maxResults={offending}"),
            body: None,
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
        rows.push(SubjectCase {
            case: format!("ListDICOMImportJobs with maxResults={offending}"),
            endpoint: Endpoint::ControlPlane,
            method: "GET",
            uri: format!(
                "/listDICOMImportJobs/datastore/{datastore_id}?maxResults={offending}"
            ),
            body: None,
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
        // The data plane: the same member, the same bound, the other subject.
        rows.push(SubjectCase {
            case: format!("ListImageSetVersions with maxResults={offending}"),
            endpoint: Endpoint::DataPlane,
            method: "POST",
            uri: format!(
                "/datastore/{datastore_id}/imageSet/{image_set_id}/listImageSetVersions\
                 ?maxResults={offending}"
            ),
            body: None,
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
        rows.push(SubjectCase {
            case: format!("SearchImageSets with maxResults={offending}"),
            endpoint: Endpoint::DataPlane,
            method: "POST",
            uri: format!("/datastore/{datastore_id}/searchImageSets?maxResults={offending}"),
            body: Some(json!({})),
            member: "maxResults",
            requirement: requirement.to_string(),
            offending: offending.to_string(),
        });
    }
    // Another constraint class on another query member of the data plane: `version` outside
    // `ImageSetExternalVersionId`'s `@pattern`, quoted without the anchors the model spells
    // it with.
    for offending in ["v1", "1.0"] {
        rows.push(SubjectCase {
            case: format!("GetImageSet with version={offending}"),
            endpoint: Endpoint::DataPlane,
            method: "POST",
            uri: format!(
                "/datastore/{datastore_id}/imageSet/{image_set_id}/getImageSet\
                 ?version={offending}"
            ),
            body: None,
            member: "versionId",
            requirement: r"Member must satisfy regular expression pattern: \d+".to_string(),
            offending: offending.to_string(),
        });
    }

    for row in &rows {
        let answer = emulator.call(row.method, &row.uri, row.body.clone()).await;
        let case = &row.case;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected HTTP 400 ValidationException, got {answer:?}"
        );
        let message = answer.string(&["message"]);
        assert_eq!(
            message,
            expected_message(row),
            "case {case:?}: expected the message {:?}, got {message:?}",
            expected_message(row)
        );
        // The halves of the rule on their own, so a rewording cannot satisfy the equality
        // above by accident: the data plane names the member and echoes nothing of the
        // value, the control plane states the subject the standard clause carries.
        match row.endpoint {
            Endpoint::DataPlane => assert!(
                !message.contains("Value ") && !message.contains(row.offending.as_str()),
                "case {case:?}: a data-plane clause must name the member alone, got {message:?}"
            ),
            Endpoint::ControlPlane => assert!(
                message.contains(&format!("Value '{}' at '{}'", row.offending, row.member)),
                "case {case:?}: a control-plane clause must carry the standard subject, got \
                 {message:?}"
            ),
        }
    }

    // The controls: each published bound of `maxResults` is ACCEPTED on both endpoints, and
    // a numeric `version` is served — so every row above refused what lies outside the
    // constraint rather than the member itself.
    for accepted in ["1", "50"] {
        let listed = emulator
            .list_datastores(&format!("maxResults={accepted}"))
            .await;
        assert_eq!(
            listed.status, 200,
            "control ListDatastores maxResults={accepted}: expected the published bound to be \
             accepted, got {listed:?}"
        );
        let versions = list_versions(
            &emulator,
            &datastore_id,
            &image_set_id,
            &format!("maxResults={accepted}"),
        )
        .await;
        assert_eq!(
            versions.status, 200,
            "control ListImageSetVersions maxResults={accepted}: expected the published bound \
             to be accepted, got {versions:?}"
        );
    }
    let served = get_image_set(&emulator, &datastore_id, &image_set_id, Some("1")).await;
    assert_eq!(
        served.status, 200,
        "control: expected a numeric version to be served, got {served:?}"
    );
}
