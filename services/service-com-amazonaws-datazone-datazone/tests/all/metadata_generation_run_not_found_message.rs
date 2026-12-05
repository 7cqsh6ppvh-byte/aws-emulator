// SPDX-License-Identifier: CC0-1.0

//! The `ResourceNotFoundException` a call that resolves a METADATA GENERATION RUN by its
//! identifier is refused with, when the domain holds no such run.
//!
//! The rule under test: a run the domain does not hold is a miss worded with the service's
//! own fixed sentence for its metadata-generation surface — the same 404 answer whatever
//! well-formed identifier the request carried, whether or not the domain ever issued a
//! run, and for every operation that addresses a run by id. The sentence carries no
//! variable part, so nothing from the request or the store may appear in it.
//!
//! The rows differ along what the rule generalises over: the shape of the well-formed
//! identifier (a made-up token, the shortest and the longest the pattern admits, one built
//! only from the pattern's punctuation, and an identifier of the same length as an issued
//! run's id), whether the domain has ever issued a run, and which operation resolves the
//! run.

use crate::harness::Emulator;
use crate::metadata_generation_runs::{asset, cancel, start};
use serde_json::{json, Value};

/// The sentence the service answers a metadata generation run it cannot find with,
/// recorded from AWS. Fixed text with no variable part, so it is written out here rather
/// than built from the case.
const RECORDED_NOT_FOUND_MESSAGE: &str = "Requested prediction cannot be found in domain";

/// Identifiers that SATISFY `MetadataGenerationRunIdentifier`'s modelled pattern,
/// `^[a-zA-Z0-9_-]{1,36}$` (smithy_query shape="MetadataGenerationRunIdentifier"), and
/// that no run carries: the shortest the pattern admits, the longest, one of only
/// punctuation the pattern allows, a made-up word, and the zero-padded length of the ids
/// this service mints.
fn well_formed_unknown_ids() -> Vec<(&'static str, String)> {
    vec![
        ("the shortest identifier the pattern admits", "a".to_string()),
        ("the longest identifier the pattern admits", "z".repeat(36)),
        ("only the punctuation the pattern allows", "_-_-_-".to_string()),
        ("a made-up word", "nosuchprediction".to_string()),
        ("zeroes to an issued id's length", "0".repeat(14)),
    ]
}

#[tokio::test]
async fn a_run_no_domain_holds_is_refused_with_the_recorded_sentence() {
    let dz = Emulator::new();

    // One domain that has NEVER issued a run, and one that has: the miss is the same in
    // both, so the answer cannot depend on what the domain happens to hold.
    let fresh = dz.available_domain("prediction-miss-fresh").await;
    let used = dz.available_domain("prediction-miss-used").await;
    let project = dz.project(&used, "prediction owner").await;
    let target = asset(
        &dz,
        &used,
        &project,
        "generated asset",
        "amazon.datazone.GlueTableAssetType",
    )
    .await;
    let target_id = target
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let started = start(
        &dz,
        &used,
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": target_id },
            "types": ["BUSINESS_NAMES"],
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's run: expected 200, got {} {:?}",
        started.status, started.body
    );
    let issued = started.s("id");

    for (domain_label, domain) in [("a domain with no runs", &fresh), ("a domain that issued a run", &used)] {
        for (id_label, identifier) in well_formed_unknown_ids() {
            assert_ne!(
                identifier, issued,
                "case {id_label:?}: the fixture must not hand out the identifier under test"
            );
            // Every operation that resolves a run BY ID answers the same miss: the cancel
            // the recording exercises, and the read beside it.
            let canceled = cancel(&dz, domain, &identifier).await;
            assert_eq!(
                (
                    canceled.status,
                    canceled.error_code.clone(),
                    canceled.s("message")
                ),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    RECORDED_NOT_FOUND_MESSAGE.to_string()
                ),
                "case {domain_label:?}/{id_label:?}: canceling {identifier:?} must answer the recorded miss, got {} {:?}",
                canceled.status,
                canceled.body
            );
            let read = dz
                .call(
                    "GET",
                    &format!("/v2/domains/{domain}/metadata-generation-runs/{identifier}"),
                    None,
                )
                .await;
            assert_eq!(
                (read.status, read.error_code.clone(), read.s("message")),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    RECORDED_NOT_FOUND_MESSAGE.to_string()
                ),
                "case {domain_label:?}/{id_label:?}: reading {identifier:?} must answer the recorded miss, got {} {:?}",
                read.status,
                read.body
            );
        }
    }

    // And the run the domain DOES hold is still served, so the miss above is about the
    // identifier and not about the operation refusing everything.
    let held = dz
        .call(
            "GET",
            &format!("/v2/domains/{used}/metadata-generation-runs/{issued}"),
            None,
        )
        .await;
    assert_eq!(
        held.status, 200,
        "the issued run {issued:?} must still be served, got {} {:?}",
        held.status, held.body
    );
}
