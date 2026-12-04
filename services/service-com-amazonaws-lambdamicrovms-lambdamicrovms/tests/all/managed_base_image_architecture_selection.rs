// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for SELECTING an AWS-managed base-image generation by CPU
//! architecture through `ListManagedMicrovmImageVersions`.
//!
//! RULE: the architectures a published generation reports
//! (`ManagedMicrovmImageVersion$supportedCpuConfigurations`, one `{architecture}` entry
//! per architecture) are the ones AWS published that base IMAGE for — per (base image,
//! generation) catalogue metadata — and not the `Architecture` enum's value list; so a
//! client filtering the catalogue for an architecture is offered exactly the generations
//! whose base image publishes it, and nothing on an architecture AWS never published it
//! for.
//!
//! `supportedCpuConfigurations` targets `CpuConfigurationList` of
//! `CpuConfiguration{architecture @required Architecture}`, and `Architecture` names
//! `ARM_64` and `X86_64` (`smithy_query(query="closure",
//! operation="ListManagedMicrovmImageVersions",
//! model_path="services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/smithy-model/com-amazonaws-lambdamicrovms-lambdamicrovms.json")`),
//! which the crate carries as `ops::types::ARCHITECTURE_VALUES`. The model binds no
//! architecture set to any particular managed base image, so WHICH of those values an
//! image publishes is the catalogue's own published metadata.
//!
//! These tests take the view of the consumer that member exists for — a client picking a
//! base image for the architecture it will build and run on — over a SET of inputs: every
//! architecture the API models, every published base image and generation, both
//! identifier forms, two regions and repeated reads. The generation ids, the paging and
//! the status of this listing are the subject of `managed_base_image_generations` and
//! `managed_base_image_versions`; the wire harness (`emulator`, `call_in_region`, …) is
//! the one `microvm_lifecycle` owns.

use std::collections::BTreeSet;

use serde_json::Value;
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::ops::types::ARCHITECTURE_VALUES;
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::state::{
    managed_base_image_arn, published_managed_base_image_versions, MANAGED_BASE_IMAGE_IDS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::microvm_lifecycle::{as_uri_value, call_in_region, emulator, REGION};

/// `(base image id, the architectures the catalogue publishes that base image for)`.
///
/// Written out here from the recorded `ListManagedMicrovmImageVersions` of each
/// published base image — the Amazon Linux 2023 base image reports a single
/// `{architecture}` entry, the 64-bit ARM one, on every generation — rather than read
/// back from the table the service answers from, which would assert nothing about what
/// that table holds. Every value is one `Architecture` models
/// (`ARCHITECTURE_VALUES`), and an entry is asserted against for each id
/// `MANAGED_BASE_IMAGE_IDS` publishes.
const PUBLISHED_ARCHITECTURES: &[(&str, &[&str])] = &[("al2023-1", &["ARM_64"])];

/// The architectures [`PUBLISHED_ARCHITECTURES`] names for the base image `image_id`.
fn published_set(image_id: &str) -> BTreeSet<String> {
    PUBLISHED_ARCHITECTURES
        .iter()
        .find(|(published, _)| *published == image_id)
        .map(|(_, architectures)| {
            architectures
                .iter()
                .map(|architecture| (*architecture).to_string())
                .collect()
        })
        .unwrap_or_else(|| {
            panic!(
                "case {image_id:?}: every base image the catalogue publishes is named in this \
                 table"
            )
        })
}

/// One whole page of `GET
/// /2025-09-09/managed-microvm-images/{imageIdentifier}/versions`, signed for `region`,
/// as `(generation, the architectures that generation reports)` rows in the order served.
async fn served_architectures(
    router: &MultiServiceRouter,
    region: &str,
    identifier: &str,
    case: &str,
) -> Vec<(String, Vec<String>)> {
    let uri = format!(
        "/2025-09-09/managed-microvm-images/{}/versions",
        as_uri_value(identifier)
    );
    let (status, body) = call_in_region(router, region, "GET", &uri, None).await;
    assert_eq!(status, 200, "case {case}: expected 200, got {status} {body}");
    assert!(
        body["nextToken"].is_null(),
        "case {case}: the default page carries the whole published set, got {body}"
    );
    items(&body, case)
        .iter()
        .map(|item| {
            let version = item["imageVersion"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case}: every row carries its generation, got {item}")
                })
                .to_string();
            let architectures = item["supportedCpuConfigurations"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case}: generation {version:?} publishes a CpuConfiguration list, \
                         got {item}"
                    )
                })
                .iter()
                .map(|configuration| {
                    configuration["architecture"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case}: architecture is @required on CpuConfiguration, got \
                                 {configuration}"
                            )
                        })
                        .to_string()
                })
                .collect();
            (version, architectures)
        })
        .collect()
}

/// The `items` of one page.
fn items(body: &Value, case: &str) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: items is a list, got {body}"))
        .clone()
}

/// RULE: a client filtering the published catalogue for an architecture is offered
/// exactly the generations whose base image AWS published for that architecture — so an
/// architecture the API models but no published base image was built for offers nothing.
#[tokio::test]
async fn the_catalogue_offers_a_generation_only_on_an_architecture_its_base_image_publishes() {
    let router = emulator();
    let mut offered_anywhere: BTreeSet<String> = BTreeSet::new();

    // Rows: every architecture the API models, filtered over every generation of every
    // published base image — the architecture the catalogue publishes its images for and
    // the ones it does not alike.
    for architecture in ARCHITECTURE_VALUES {
        let mut offered: Vec<String> = Vec::new();
        let mut expected: Vec<String> = Vec::new();

        for image_id in MANAGED_BASE_IMAGE_IDS {
            let case = format!("{architecture:?} of {image_id:?}");
            let published = published_set(image_id);
            for (version, served) in served_architectures(&router, REGION, image_id, &case).await {
                offered_anywhere.extend(served.iter().cloned());
                if served.iter().any(|value| value == architecture) {
                    offered.push(format!("{image_id}@{version}"));
                }
                if published.contains(*architecture) {
                    expected.push(format!("{image_id}@{version}"));
                }
            }
        }

        offered.sort();
        expected.sort();
        assert_eq!(
            offered, expected,
            "case {architecture:?}: a client filtering the catalogue for this architecture is \
             offered the generations whose base image publishes it, got {offered:?}"
        );
    }

    // The column is the IMAGE's published metadata, not the modelled value list: the API
    // names an architecture no generation the catalogue publishes is offered on.
    assert!(
        ARCHITECTURE_VALUES
            .iter()
            .any(|architecture| !offered_anywhere.contains(*architecture)),
        "the catalogue publishes each image's own architectures, narrower than the modelled \
         {ARCHITECTURE_VALUES:?}, got {offered_anywhere:?}"
    );
}

/// RULE: the architecture set is published metadata of the (base image, generation), so
/// every read reports the same SET — once per architecture, whichever identifier form
/// addresses the image, in whatever region it is read, and however often.
#[tokio::test]
async fn a_generations_published_architecture_set_is_the_same_set_on_every_read() {
    let router = emulator();

    for image_id in MANAGED_BASE_IMAGE_IDS {
        let expected = published_set(image_id);
        assert!(
            !expected.is_empty(),
            "case {image_id:?}: a published base image is built for at least one architecture"
        );
        for architecture in &expected {
            assert!(
                ARCHITECTURE_VALUES.contains(&architecture.as_str()),
                "case {image_id:?}: {architecture:?} is not a modelled Architecture \
                 ({ARCHITECTURE_VALUES:?})"
            );
        }
        let published = published_managed_base_image_versions(image_id);

        // Rows: how the image is ADDRESSED and where it is read — by catalogue id and by
        // its AWS-owned ARN, in two regions, each read twice over, because none of that
        // is what the published architecture set depends on.
        for region in [REGION, "us-east-1"] {
            for identifier in [
                (*image_id).to_string(),
                managed_base_image_arn(region, image_id),
            ] {
                for read in 0..2 {
                    let case = format!("{identifier:?} in {region:?}, read {read}");
                    let rows = served_architectures(&router, region, &identifier, &case).await;
                    assert_eq!(
                        rows.len(),
                        published.len(),
                        "case {case}: every published generation is on the page, got {rows:?}"
                    );
                    for (version, served) in rows {
                        let served_set: BTreeSet<String> = served.iter().cloned().collect();
                        assert_eq!(
                            served_set.len(),
                            served.len(),
                            "case {case}: generation {version:?} reports each architecture once, \
                             got {served:?}"
                        );
                        assert_eq!(
                            served_set, expected,
                            "case {case}: generation {version:?} reports the set its base image \
                             was published for, got {served:?}"
                        );
                    }
                }
            }
        }
    }
}
