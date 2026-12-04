// SPDX-License-Identifier: CC0-1.0

//! End-to-end test for DISCOVERING the AWS-managed base-image catalogue by CPU
//! architecture across BOTH of its readers: `ListManagedMicrovmImages` (the images) and
//! `ListManagedMicrovmImageVersions` (each image's generations and the architectures it
//! publishes them for).
//!
//! RULE: the architectures a published generation reports are per (base image,
//! generation) catalogue metadata held in the ONE table both listings answer from, so the
//! selection a client arrives at by walking the catalogue — the images, then each image's
//! generations — is the same selection however the pages are cut, and it is narrower than
//! the `Architecture` enum's value list wherever AWS built an image for fewer
//! architectures than the API names.
//!
//! What the published set IS for each base image — the absolute expectation, written out
//! from the recorded listing — is the subject of `managed_base_image_architecture_selection`
//! and `managed_base_image_generations`; this suite adds the dimensions those do not
//! cover: the image-level reader and the page cuts, asserted as an invariance so the two
//! readers of the one table cannot be made to disagree. The wire harness (`emulator`,
//! `call`, …) is the one `microvm_lifecycle` owns, and `page_items` the one
//! `image_build_read_path` owns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::ops::types::ARCHITECTURE_VALUES;
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::state::{
    managed_base_image_arn, MANAGED_BASE_IMAGE_IDS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::image_build_read_path::page_items;
use crate::microvm_lifecycle::{as_uri_value, call, emulator, REGION};

/// How many pages a walk of this catalogue may take at the smallest page size the model
/// admits: one per entry of a catalogue this small, with room to spare, so a listing that
/// never stops handing back a token fails the case instead of looping.
const PAGE_BOUND: usize = 16;

/// The `(imageArn, generation)` pairs offered on one architecture.
type OfferedGenerations = BTreeSet<(String, String)>;

/// What a walk of the catalogue offers per architecture.
type SelectionByArchitecture = BTreeMap<String, OfferedGenerations>;

/// The query string a page of a walk is asked for: the page size the row fixes and the
/// token the previous page handed back.
fn page_query(max_results: Option<usize>, token: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(size) = max_results {
        parts.push(format!("maxResults={size}"));
    }
    if let Some(token) = token {
        parts.push(format!("nextToken={token}"));
    }
    parts.join("&")
}

/// Every page of the listing at `path`, walked to the end at the page size `max_results`,
/// as the `items` they carried in order. The walk is capped at [`PAGE_BOUND`] pages, so a
/// listing that never stops handing back a token fails the case instead of looping.
async fn walk(
    router: &MultiServiceRouter,
    path: &str,
    max_results: Option<usize>,
    case: &str,
) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..=PAGE_BOUND {
        let suffix = page_query(max_results, token.as_deref());
        let uri = match suffix.is_empty() {
            true => path.to_string(),
            false => format!("{path}?{suffix}"),
        };
        let (status, body) = call(router, "GET", &uri, None).await;
        assert_eq!(status, 200, "case {case}: expected 200, got {status} {body}");
        rows.extend(page_items(&body, case));
        token = body["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert!(
        token.is_none(),
        "case {case}: the walk must end with no nextToken, got {token:?}"
    );
    rows
}

/// The selection a client walking the whole catalogue at page size `max_results` arrives
/// at: for every architecture a generation publishes, the `(imageArn, generation)` pairs
/// offered on it.
async fn selection_by_architecture(
    router: &MultiServiceRouter,
    max_results: Option<usize>,
    case: &str,
) -> SelectionByArchitecture {
    let images = walk(
        router,
        "/2025-09-09/managed-microvm-images",
        max_results,
        case,
    )
    .await;

    // The image-level reader publishes the catalogue's images: the selection below is a
    // walk of that answer, so it is only as complete as this is.
    let served: BTreeSet<String> = images
        .iter()
        .map(|item| item["imageArn"].as_str().unwrap_or_default().to_string())
        .collect();
    let expected: BTreeSet<String> = MANAGED_BASE_IMAGE_IDS
        .iter()
        .map(|image_id| managed_base_image_arn(REGION, image_id))
        .collect();
    assert_eq!(
        served, expected,
        "case {case}: the image-level listing publishes the catalogue's images, got {served:?}"
    );

    let mut selection: SelectionByArchitecture = BTreeMap::new();
    for image_arn in &served {
        let rows = walk(
            router,
            &format!(
                "/2025-09-09/managed-microvm-images/{}/versions",
                as_uri_value(image_arn)
            ),
            max_results,
            case,
        )
        .await;
        assert!(
            !rows.is_empty(),
            "case {case}: {image_arn} publishes at least one generation"
        );
        for item in rows {
            let version = item["imageVersion"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: every row carries its generation, got {item}"))
                .to_string();
            assert_eq!(
                item["imageArn"].as_str(),
                Some(image_arn.as_str()),
                "case {case}: a row carries the image it was read for, got {item}"
            );
            for entry in item["supportedCpuConfigurations"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!("case {case}: a row publishes a CpuConfigurationList, got {item}")
                })
            {
                let architecture = entry["architecture"].as_str().unwrap_or_else(|| {
                    panic!("case {case}: architecture is @required on CpuConfiguration, got {entry}")
                });
                // `CpuConfiguration` models the one member, so an entry is exactly it.
                assert_eq!(
                    entry,
                    &json!({"architecture": architecture}),
                    "case {case}: a CpuConfiguration carries that member alone, got {entry}"
                );
                assert!(
                    ARCHITECTURE_VALUES.contains(&architecture),
                    "case {case}: {architecture:?} is not a modelled Architecture \
                     ({ARCHITECTURE_VALUES:?})"
                );
                selection
                    .entry(architecture.to_string())
                    .or_default()
                    .insert((image_arn.clone(), version.clone()));
            }
        }
    }
    selection
}

/// RULE: the selection a client discovers by walking both readers of the catalogue does
/// not depend on how the pages are cut, and the architectures it offers are the images'
/// own — so a modelled architecture no published image was built for is offered no
/// generation at any page size.
#[tokio::test]
async fn discovering_the_catalogue_by_architecture_is_the_same_selection_at_every_page_cut() {
    let router = emulator();

    // Rows: the page cuts the model's `maxResults` range admits around this catalogue —
    // the default whole page, one row per page, and a size above the whole set.
    let cuts: [Option<usize>; 3] = [None, Some(1), Some(50)];
    let mut walked: Vec<(String, SelectionByArchitecture)> = Vec::new();
    for cut in cuts {
        let case = format!("maxResults={cut:?}");
        let selection = selection_by_architecture(&router, cut, &case).await;
        assert!(
            !selection.is_empty(),
            "case {case}: the catalogue offers a generation on some architecture"
        );
        walked.push((case, selection));
    }

    let (first_case, first) = walked
        .first()
        .expect("the row table holds at least one page cut");
    for (case, selection) in &walked {
        assert_eq!(
            selection, first,
            "case {case}: the selection is the catalogue's, not the page cut's — {first_case} \
             discovered {first:?}, this cut {selection:?}"
        );
    }

    // The offered architectures are each image's published metadata, so they are narrower
    // than the value list the API models: a modelled architecture is offered nothing.
    let offered: BTreeSet<&str> = first.keys().map(String::as_str).collect();
    assert!(
        ARCHITECTURE_VALUES
            .iter()
            .any(|architecture| !offered.contains(architecture)),
        "the catalogue offers each image's own architectures, narrower than the modelled \
         {ARCHITECTURE_VALUES:?}, got {offered:?}"
    );
}
