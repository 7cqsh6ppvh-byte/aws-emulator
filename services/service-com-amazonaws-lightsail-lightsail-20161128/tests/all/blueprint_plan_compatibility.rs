// SPDX-License-Identifier: CC0-1.0

//! `GetBlueprints` + `GetBundles` — the two published catalogs read TOGETHER: an
//! image the blueprint catalog publishes can be launched on a plan the plan
//! catalog publishes.
//!
//! Every case drives the service through the front door a client uses: `POST /`
//! with `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router.
//!
//! The rule under test comes from the two members that pair the catalogs.
//! `Bundle$supportedPlatforms` is documented "You can only launch a `WINDOWS`
//! bundle on a blueprint that supports the `WINDOWS` platform. `LINUX_UNIX`
//! blueprints require a `LINUX_UNIX` bundle", and `Blueprint$minPower` "The
//! minimum bundle power required to run this blueprint. `0` indicates that the
//! blueprint runs on all instance sizes" (`smithy_query(query="shape",
//! shape="Bundle,Blueprint")`). So for EVERY image the blueprint catalog
//! publishes, the plan catalog publishes at least one plan whose
//! `supportedPlatforms` carries that image's `platform` and whose `power` is at
//! least that image's `minPower` — otherwise the image is listed for a launch no
//! published plan can carry, and a client that resolves its plan by querying the
//! catalog finds no candidate.
//!
//! The cases are a table spanning what the rule generalises over — each
//! `platform`, each `type`, an image whose floor is `0` and images that publish a
//! higher one — plus the same rule asserted over whatever the two catalogs hold,
//! which is what catches an image or a plan family no table here writes out.
//!
//! The paged catalog walk is the sibling suite `published_catalog_text_and_links`'s
//! `listing`, reused rather than copied.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::instance_lifecycle::Emulator;
use crate::published_catalog_text_and_links::{image_of, listing, text};

/// The two values of the modelled `InstancePlatform` enum
/// (`smithy_query(query="shape",shape="InstancePlatform")`), written out here
/// rather than read off the crate so this suite pins them.
const LINUX_UNIX: &str = "LINUX_UNIX";
const WINDOWS: &str = "WINDOWS";

/// One published image and the plan it needs, as this rule reaches it.
///
/// SOURCE: the `platform` and `minPower` a recorded `GetBlueprints` answer reports
/// for these rows — the Windows images' floor of 500, the Windows SQL Server
/// application images' 2000, and the `0` the Linux/Unix images carry. The rows
/// differ along what the rule generalises over: both platforms, both `type`
/// values, the floor `0` and two higher floors.
struct Image {
    blueprint_id: &'static str,
    platform: &'static str,
    min_power: i64,
}

const IMAGES: &[Image] = &[
    Image {
        blueprint_id: "windows_server_2025",
        platform: WINDOWS,
        min_power: 500,
    },
    // An application image that installs a database engine beside the operating
    // system: its floor is higher than the bare Windows image's, so it needs a
    // larger plan of the same platform.
    Image {
        blueprint_id: "windows_server_2022_sql_2022_express",
        platform: WINDOWS,
        min_power: 2_000,
    },
    Image {
        blueprint_id: "amazon_linux_2023",
        platform: LINUX_UNIX,
        min_power: 0,
    },
    Image {
        blueprint_id: "wordpress",
        platform: LINUX_UNIX,
        min_power: 0,
    },
];

/// One published plan the issue's functional cross-check names: a size and the
/// platform it has to be sold on.
///
/// SOURCE: the `bundleId`, `instanceType` and `supportedPlatforms` a recorded
/// `GetBundles` answer reports. The rows span the plan table's two platforms and
/// its size range, from the smallest plan to the largest, including the large
/// tiers above `xlarge`.
const PLAN_SIZES: &[(&str, &str)] = &[
    ("nano", LINUX_UNIX),
    ("nano", WINDOWS),
    ("2xlarge", LINUX_UNIX),
    ("2xlarge", WINDOWS),
    ("8xlarge", WINDOWS),
    ("16xlarge", LINUX_UNIX),
    ("16xlarge", WINDOWS),
];

/// Every plan a default `GetBundles` walk reports.
async fn plan_catalog(emulator: &Emulator) -> Vec<Value> {
    listing(emulator, "GetBundles", "bundles", json!({})).await
}

/// Every image a `GetBlueprints` walk reports, retired entries included.
async fn image_catalog(emulator: &Emulator) -> Vec<Value> {
    listing(
        emulator,
        "GetBlueprints",
        "blueprints",
        json!({"includeInactive": true}),
    )
    .await
}

/// The platforms `plan` is sold on.
fn platforms_of(plan: &Value) -> Vec<String> {
    plan["supportedPlatforms"]
        .as_array()
        .unwrap_or_else(|| panic!("case {plan:?}: expected a supportedPlatforms array"))
        .iter()
        .map(|platform| {
            platform
                .as_str()
                .unwrap_or_else(|| panic!("case {plan:?}: expected platform strings"))
                .to_string()
        })
        .collect()
}

/// An integer member of a reported entry, or a panic naming the case.
fn number(entry: &Value, member: &str) -> i64 {
    entry[member]
        .as_i64()
        .unwrap_or_else(|| panic!("case {entry:?}: expected an integer {member}"))
}

/// The plans `platform` can launch an image with floor `min_power` on: the plans
/// sold on that platform whose power meets the floor.
fn plans_for(plans: &[Value], platform: &str, min_power: i64) -> Vec<String> {
    plans
        .iter()
        .filter(|plan| platforms_of(plan).iter().any(|sold| sold == platform))
        .filter(|plan| number(plan, "power") >= min_power)
        .map(|plan| text(plan, "bundleId"))
        .collect()
}

/// RULE: an image the catalog publishes has a published plan it runs on — one sold
/// on its own platform whose power meets its floor.
#[tokio::test]
async fn every_published_image_has_a_published_plan_it_runs_on() {
    let emulator = Emulator::new();
    let plans = plan_catalog(&emulator).await;
    let images = image_catalog(&emulator).await;

    for want in IMAGES {
        let case = want.blueprint_id;
        let reported = image_of(&images, case);
        assert_eq!(
            text(&reported, "platform"),
            want.platform,
            "case {case}: expected the platform published for this image, got {reported:?}"
        );
        assert_eq!(
            number(&reported, "minPower"),
            want.min_power,
            "case {case}: expected the plan floor published for this image, got {reported:?}"
        );

        let candidates = plans_for(&plans, want.platform, want.min_power);
        assert!(
            !candidates.is_empty(),
            "case {case}: expected a published plan sold on {} with power at least {}, got none \
             of the {} published plans",
            want.platform,
            want.min_power,
            plans.len()
        );
    }

    // The same rule over whatever the two catalogs hold: no published image is
    // listed for a launch that no published plan can carry.
    for image in &images {
        let case = text(image, "blueprintId");
        let platform = text(image, "platform");
        let min_power = number(image, "minPower");
        let candidates = plans_for(&plans, &platform, min_power);
        assert!(
            !candidates.is_empty(),
            "case {case}: expected a published plan sold on {platform} with power at least \
             {min_power}, got none of the {} published plans",
            plans.len()
        );
    }
}

/// RULE: a plan is published per platform, so each size the plan table sells on a
/// platform is reported as a plan of that platform — the large tiers and the
/// Windows plans included — and each plan is sold on exactly one of the modelled
/// platforms.
#[tokio::test]
async fn the_plan_catalog_publishes_each_size_on_the_platform_it_is_sold_on() {
    let emulator = Emulator::new();
    let plans = plan_catalog(&emulator).await;

    for (size, platform) in PLAN_SIZES {
        let case = format!("{size} on {platform}");
        let sold: Vec<&Value> = plans
            .iter()
            .filter(|plan| text(plan, "instanceType") == *size)
            .filter(|plan| platforms_of(plan).iter().any(|value| value == platform))
            .collect();
        assert!(
            !sold.is_empty(),
            "case {case}: expected the plan table's {platform} column to publish this size, got \
             the ids {:?}",
            plans
                .iter()
                .map(|plan| text(plan, "bundleId"))
                .collect::<Vec<_>>()
        );
        for plan in sold {
            let id = text(plan, "bundleId");
            for member in ["power", "cpuCount", "diskSizeInGb", "transferPerMonthInGb"] {
                assert!(
                    number(plan, member) > 0,
                    "case {case}: expected the published {member} of plan {id}, got {plan:?}"
                );
            }
            assert!(
                plan["ramSizeInGb"].as_f64().is_some_and(|ram| ram > 0.0)
                    && plan["price"].as_f64().is_some_and(|price| price > 0.0),
                "case {case}: expected the published hardware and price of plan {id}, got {plan:?}"
            );
        }
    }

    // Catalog-wide: every plan names exactly one of the two modelled platforms, so
    // no row is sold on a platform the model does not have — and both platforms
    // are published, which a catalog missing one whole platform could not show.
    let mut published: BTreeSet<String> = BTreeSet::new();
    for plan in &plans {
        let case = text(plan, "bundleId");
        let platforms = platforms_of(plan);
        assert_eq!(
            platforms.len(),
            1,
            "case {case}: a plan is sold on one platform, got {platforms:?}"
        );
        let platform = platforms[0].clone();
        assert!(
            platform == LINUX_UNIX || platform == WINDOWS,
            "case {case}: expected one of the modelled platforms, got {platform:?}"
        );
        published.insert(platform);
    }
    assert_eq!(
        published,
        BTreeSet::from([LINUX_UNIX.to_string(), WINDOWS.to_string()]),
        "case the whole catalog: expected both published platforms to be reported, got \
         {published:?}"
    );
}
