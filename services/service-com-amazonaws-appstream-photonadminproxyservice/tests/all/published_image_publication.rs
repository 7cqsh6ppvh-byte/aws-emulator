// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a PUBLICATION of the base-image catalog states: the instants
//! each published image carries, the recipe revision's own release, the GPU driver its
//! release batch was built with, and the Windows Server 2016 families the catalog
//! publishes.
//!
//! Every case drives the real awsJson1_1 front door through the shared
//! [`Emulator`](crate::stack_fleet_lifecycle::Emulator) harness, so what is exercised is
//! the dispatch → deserialize → handle → serialize walk.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than over one
//! recorded request:
//!
//! * a published base image carries its OWN publish instants: a release batch is cut on
//!   the day its images' names carry and its images are built one after another
//!   afterwards, so no two images of a batch report one `CreatedTime`, each falls after
//!   that day at sub-second precision, and the released date and the creation stamp are
//!   two instants of one publication rather than one value reported twice;
//! * the recipe revision an image was built from has a release of its OWN: it was released
//!   before the images built from it, at day granularity, and every image built from one
//!   revision reports that one instant — so a revision that served more than one
//!   publication is reported identically by both, which the image's own release date can
//!   never state;
//! * an accelerated image states the NVIDIA GRID driver release its batch was built with,
//!   every accelerated image of one batch states the same one, and an image with no such
//!   driver states no software metadata at all;
//! * the catalog publishes the Windows Server 2016 families — the general-purpose image and
//!   one per graphics accelerator — so a read addressing one of them by name or by ARN is
//!   ANSWERED with that image rather than refused.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::images::{catalog, describe, published_image_arn, reported_names};
use crate::published_image_batches::{batch_of, batches, instant, midnight_of, name_of};
use crate::stack_fleet_lifecycle::Emulator;

/// The graphics accelerators the catalog publishes an accelerated base image per, each
/// paired with the `InstanceFamily` token such an image reports
/// (`GRAPHICS_ACCELERATORS` in `src/state/images.rs`, the tokens AWS's accelerated
/// base-image names carry after `Graphics-`).
const ACCELERATORS: &[(&str, &str)] = &[
    ("G4dn", "GRAPHICS_G4"),
    ("G5", "GRAPHICS_G5"),
    ("G6", "GRAPHICS_G6"),
    ("G7", "GRAPHICS_G7"),
    ("NV", "GRAPHICS_NV"),
];

/// The operating-system token AWS's Windows Server 2016 base images are named with, and the
/// `PlatformType` they report (`smithy_query(query="shape", shape="PlatformType")`:
/// `WINDOWS_SERVER_2016` is one of its values).
const WINDOWS_SERVER_2016_TOKEN: &str = "WinServer2016";
const WINDOWS_SERVER_2016_PLATFORM: &str = "WINDOWS_SERVER_2016";

/// Release batches the catalog publishes, `MM-DD-YYYY` as a published name carries the
/// date (`PUBLISHED_RELEASE_BATCHES` in `src/state/images.rs`): the oldest of the snapshot,
/// one in between, and the newest — so a row that walks them spans the whole list.
const BATCH_DATES: &[&str] = &["06-17-2024", "02-11-2025", "04-16-2026", "09-22-2026"];

/// The GRID driver release the catalog publishes for its two newest batches
/// (`PUBLISHED_RELEASE_BATCHES` in `src/state/images.rs`, which carries the driver release
/// per batch), written as the member's `@pattern ^[0-9]+(\.[0-9]+){1,2}$` admits.
const NEWEST_GRID_DRIVER: &str = "595.91.07";

/// The batches that publish that driver release, and one older batch whose published images
/// state no driver at all.
const BATCHES_WITH_THE_NEWEST_DRIVER: &[&str] = &["08-31-2026", "09-22-2026"];
const BATCH_WITHOUT_A_DRIVER: &str = "11-10-2025";

/// The accelerator a published name carries after `Graphics-`, and `None` for a
/// general-purpose image.
fn accelerator_of(name: &str) -> Option<String> {
    name.strip_prefix("AppStream-Graphics-")
        .and_then(|tail| tail.split('-').next())
        .map(str::to_string)
}

/// One image the catalog must publish, read through the front door by name.
async fn published(emulator: &Emulator, case: &str, name: &str) -> Value {
    let (images, _) = describe(emulator, case, json!({ "Names": [name] })).await;
    assert_eq!(
        reported_names(&images),
        vec![name.to_string()],
        "case {case:?}: expected exactly the published image {name:?}, got {images:?}"
    );
    images[0].clone()
}

#[tokio::test]
async fn every_published_image_carries_its_own_publish_instants() {
    let emulator = Emulator::in_region("us-west-2");
    let batches = batches(&emulator).await;

    // Rows: every release batch the catalog publishes. The images of one batch are built
    // one after another, so each carries its own instant: no two images of a batch — and
    // no two of the whole catalog — report one `CreatedTime`.
    let mut over_the_catalog: BTreeMap<u64, String> = BTreeMap::new();
    for (batch, images) in &batches {
        let midnight = midnight_of(batch);
        let mut of_the_batch: BTreeSet<u64> = BTreeSet::new();
        for image in images {
            let name = name_of(image);
            let case = format!("{batch:?} {name}");
            let created = instant(image, "CreatedTime");
            let release = instant(image, "PublicBaseImageReleasedDate");

            assert!(
                created > midnight,
                "case {case:?}: an image is built after the day its name carries \
                 ({midnight}), got {created}"
            );
            assert!(
                created.fract() != 0.0,
                "case {case:?}: a publish instant is stamped at sub-second precision, \
                 got {created}"
            );
            assert!(
                release < created && created - release < 1.0,
                "case {case:?}: the released date and the creation stamp are two instants \
                 of one publication, got {release} and {created}"
            );

            // `f64` keys cannot be compared for identity in a set, so each instant is
            // keyed by its millisecond count, the precision the catalog stamps it at.
            let millis = (created * 1_000.0).round() as u64;
            assert!(
                of_the_batch.insert(millis),
                "case {case:?}: no two images of a batch share one CreatedTime, got {created}"
            );
            if let Some(other) = over_the_catalog.insert(millis, name.clone()) {
                panic!("case {case:?}: {other:?} already reports CreatedTime {created}");
            }
        }
        assert_eq!(
            of_the_batch.len(),
            images.len(),
            "case {batch:?}: every image of the batch states its own instant, got {} of {}",
            of_the_batch.len(),
            images.len()
        );
    }
    assert!(
        over_the_catalog.len() > 1,
        "case \"the published catalog\": the catalog publishes more than one image, got {}",
        over_the_catalog.len()
    );
}

#[tokio::test]
async fn the_recipe_revision_an_image_was_built_from_has_a_release_of_its_own() {
    let emulator = Emulator::in_region("ap-southeast-2");
    let batches = batches(&emulator).await;

    // Rows: every release batch. The revision a batch's images were built from was
    // released before them, at day granularity, and every image of the batch reports that
    // one instant — the revision's, not the image's own.
    let mut per_batch: BTreeMap<(String, String, String), f64> = BTreeMap::new();
    for (batch, images) in &batches {
        for image in images {
            let case = format!("{batch:?} {}", name_of(image));
            let recipe = instant(image, "appStreamRecipeReleaseTimestamp");
            let release = instant(image, "PublicBaseImageReleasedDate");
            assert!(
                recipe < release,
                "case {case:?}: a recipe revision is released before the image built from \
                 it, got {recipe} and {release}"
            );
            assert_eq!(
                recipe % 86_400.0,
                0.0,
                "case {case:?}: a recipe revision is released on a day, got {recipe}"
            );
            let known = *per_batch.entry(batch.clone()).or_insert(recipe);
            assert_eq!(
                known, recipe,
                "case {case:?}: every image built from one revision reports its release, \
                 got {recipe} and {known}"
            );
        }
    }

    // A revision serves every publication until the next one is released, so the catalog
    // carries one instant shared by more than one batch — which a value derived from the
    // batch's own date could never report.
    let shared: BTreeSet<u64> = per_batch
        .values()
        .map(|instant| (instant * 1_000.0).round() as u64)
        .collect();
    assert!(
        shared.len() < per_batch.len(),
        "case \"the published catalog\": a recipe revision serves more than one batch, so \
         two batches report one release, got {per_batch:?}"
    );

    // And the revision a batch was built from came out of an earlier publication, so the
    // instant lags the batch's own day rather than tracking it.
    let lagging: Vec<&(String, String, String)> = per_batch
        .iter()
        .filter(|(batch, recipe)| **recipe < midnight_of(batch))
        .map(|(batch, _)| batch)
        .collect();
    assert!(
        lagging.len() > 1,
        "case \"the published catalog\": a batch is built from the revision an earlier \
         publication released, got {per_batch:?}"
    );
}

#[tokio::test]
async fn an_accelerated_image_states_the_driver_release_its_batch_was_built_with() {
    let emulator = Emulator::in_region("us-west-2");
    let by_name: BTreeMap<String, Value> = catalog(&emulator)
        .await
        .into_iter()
        .map(|image| (name_of(&image), image))
        .collect();

    // Rows: the batches that publish a GRID driver release, and one that publishes none.
    // The driver is published per batch, so every accelerated image of a batch states the
    // same release whatever its operating system and accelerator, and a general-purpose
    // image of the same batch states no software metadata at all.
    let driver_of = |image: &Value| -> Option<String> {
        image
            .get("ImageSoftwareMetadata")
            .and_then(|metadata| metadata["nvidiaGridDriverVersion"].as_str())
            .map(str::to_string)
    };
    for date in BATCHES_WITH_THE_NEWEST_DRIVER {
        for os in ["RHEL8", "RockyLinux8", "WinServer2016"] {
            for (accelerator, _) in ACCELERATORS {
                let name = format!("AppStream-Graphics-{accelerator}-{os}-{date}");
                let image = by_name
                    .get(&name)
                    .unwrap_or_else(|| panic!("case {name:?}: the catalog must publish it"));
                assert_eq!(
                    driver_of(image).as_deref(),
                    Some(NEWEST_GRID_DRIVER),
                    "case {name:?}: expected the batch's driver {NEWEST_GRID_DRIVER:?}, \
                     got {image}"
                );
            }
            let name = format!("AppStream-{os}-{date}");
            let image = by_name
                .get(&name)
                .unwrap_or_else(|| panic!("case {name:?}: the catalog must publish it"));
            assert!(
                driver_of(image).is_none(),
                "case {name:?}: an image with no GRID driver installed states no software \
                 metadata, got {image}"
            );
        }
    }
    for (accelerator, _) in ACCELERATORS {
        let name = format!("AppStream-Graphics-{accelerator}-RHEL8-{BATCH_WITHOUT_A_DRIVER}");
        let image = by_name
            .get(&name)
            .unwrap_or_else(|| panic!("case {name:?}: the catalog must publish it"));
        assert!(
            driver_of(image).is_none(),
            "case {name:?}: a batch that publishes no driver release states none on its \
             images, got {image}"
        );
    }

    // Every image of the catalog that states a driver states one of the modelled form:
    // `@length 1..32` and `@pattern ^[0-9]+(\.[0-9]+){1,2}$`
    // (`smithy_query(query="shape", shape="ImageSoftwareMetadata")`).
    for (name, image) in &by_name {
        let Some(version) = driver_of(image) else {
            continue;
        };
        let fields: Vec<&str> = version.split('.').collect();
        assert!(
            (2..=3).contains(&fields.len())
                && (1..=32).contains(&version.len())
                && fields.iter().all(|field| !field.is_empty()
                    && field.chars().all(|digit| digit.is_ascii_digit())),
            "case {name:?}: expected a driver version of the modelled form, got {version:?}"
        );
        assert!(
            accelerator_of(name).is_some(),
            "case {name:?}: only an accelerated image carries a GRID driver, got {image}"
        );
    }
}

#[tokio::test]
async fn the_catalog_publishes_the_windows_server_2016_families() {
    let region = "us-west-2";
    let emulator = Emulator::in_region(region);

    // Rows: the general-purpose Windows Server 2016 image and one per graphics
    // accelerator, under every batch below. Each is a read AWS answers with the image —
    // by name and by the ARN the catalog reports — and not with a refusal.
    for date in BATCH_DATES {
        let rows: Vec<(String, Option<&str>)> = ::std::iter::once((
            format!("AppStream-{WINDOWS_SERVER_2016_TOKEN}-{date}"),
            None,
        ))
        .chain(ACCELERATORS.iter().map(|(accelerator, family)| {
            (
                format!("AppStream-Graphics-{accelerator}-{WINDOWS_SERVER_2016_TOKEN}-{date}"),
                Some(*family),
            )
        }))
        .collect();

        for (name, family) in rows {
            let case = format!("{name} by name");
            let image = published(&emulator, &case, &name).await;
            let expected_family = family
                .map(str::to_string)
                .unwrap_or_else(|| "GENERAL_PURPOSE".to_string());
            let members: Vec<(&str, Value)> = vec![
                ("Platform", json!(WINDOWS_SERVER_2016_PLATFORM)),
                ("Visibility", json!("PUBLIC")),
                ("State", json!("AVAILABLE")),
                ("ImageBuilderSupported", json!(true)),
                ("InstanceFamily", json!(expected_family)),
                ("SupportedInstanceTypeGroups", json!([])),
            ];
            for (member, expected) in members {
                assert_eq!(
                    image[member], expected,
                    "case {case:?}: expected {member} {expected}, got {image}"
                );
            }
            assert_eq!(
                batch_of(&name),
                batch_of(image["Name"].as_str().unwrap_or_default()),
                "case {case:?}: the image reports the batch its name carries, got {image}"
            );

            let case = format!("{name} by ARN");
            let arn = published_image_arn(region, &name);
            let (images, _) = describe(&emulator, &case, json!({ "Arns": [arn.clone()] })).await;
            assert_eq!(
                images.first().and_then(|image| image["Arn"].as_str()),
                Some(arn.as_str()),
                "case {case:?}: expected the image under {arn:?}, got {images:?}"
            );
        }
    }

    // The whole catalog read reports them too, so a client that enumerates rather than
    // addresses them finds the platform's images as well.
    let enumerated: Vec<String> = reported_names(&catalog(&emulator).await)
        .into_iter()
        .filter(|name| name.contains(WINDOWS_SERVER_2016_TOKEN))
        .collect();
    assert!(
        enumerated.len() >= BATCH_DATES.len() * (ACCELERATORS.len() + 1),
        "case \"the published catalog\": every batch publishes the Windows Server 2016 \
         families, got {enumerated:?}"
    );
}
