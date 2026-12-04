// SPDX-License-Identifier: CC0-1.0

//! The PAIRINGS an operating-system generation of a platform published, and the
//! ordinals `ListPlatformBranches` reports them under.
//!
//! The rule under test: for every `PlatformName`, the operation reports every
//! branch that platform published — each runtime pairing of each generation (a
//! servlet container with each JDK that generation shipped), the same pairings
//! on the second architecture the generation ran on, and the legacy container
//! types below them — and `BranchOrder` ("an ordinal number that designates the
//! order in which platform branches have been added to a platform", where "a
//! larger `BranchOrder` value designates a newer platform branch within the
//! platform") is the platform's own ordinal, so that
//!
//! * a pairing published on 32 bits is published on 64 bits of the same
//!   generation too, and the legacy container type of a generation repeats a
//!   pairing of that generation under a `Legacy - ` name;
//! * no branch of an older Amazon Linux generation outranks a branch of a newer
//!   one, which is what a client selecting "the newest branch of this platform"
//!   by `BranchOrder` reads.
//!
//! SOURCE of the rows below: Elastic Beanstalk's own published platform
//! inventory — the "Elastic Beanstalk supported platforms" and "Retired platform
//! branches" documents, which is what the real `ListPlatformBranches`
//! enumerates. Most rows are branches no divergence report cited (the 32-bit
//! pairings of the Amazon Linux generation, its oldest servlet container, and
//! the legacy container types below them), and the two invariants are asserted
//! over the WHOLE catalog the server reports, so they hold as it grows.
//!
//! The HTTP harness and the branch reader are [`crate::lifecycle`]'s and
//! [`crate::platform_branches`]', so this suite adds no second copy of either.

use std::collections::{BTreeMap, BTreeSet};

use crate::lifecycle::Emulator;
use crate::platform_branches::{
    branches, filter_params, full_catalog, list, of_platform, Branch, CatalogRow, LEGACY_PREFIX,
};

/// Pairings of the Tomcat platform's Amazon Linux 2 and Amazon Linux
/// generations, one row per shape of pairing: the oldest servlet container of a
/// generation paired with each JDK that generation shipped, the newest pairing
/// of the generation below it, a pairing on the second architecture, and a
/// legacy container type.
const PAIRING_ROWS: &[CatalogRow] = &[
    // The Amazon Linux 2 generation paired its servlet containers with the two
    // Corretto distributions it shipped, its oldest container included.
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 7 with Corretto 11 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11100,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 7 with Corretto 8 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11000,
        both_tiers: true,
    },
    // The Amazon Linux generation below it, which names the Java version rather
    // than the Corretto distribution: its newest pairings, a pairing of the
    // same container on the second architecture, and its oldest container.
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 8.5 with Java 8 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 10000,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 8 with Java 8 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9900,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 7 with Java 7 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9600,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 6 with Java 6 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9400,
        both_tiers: true,
    },
    // The legacy container types of that generation, which serve the web server
    // tier alone.
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Legacy - Tomcat 7 with Java 6 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9200,
        both_tiers: false,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Legacy - Tomcat 6 with Java 6 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8900,
        both_tiers: false,
    },
];

/// The Amazon Linux generations a branch name ends with, NEWEST FIRST — the
/// recency order a `BranchOrder` comparison between two generations must agree
/// with. The architecture is not a generation of its own, so it is stripped
/// before a branch is placed in one.
const AMAZON_LINUX_GENERATIONS: &[&str] = &["Amazon Linux 2023", "Amazon Linux 2", "Amazon Linux"];

/// The operating system `branch_name` names, with the architecture stripped:
/// `Amazon Linux` for both `64bit Amazon Linux` and `32bit Amazon Linux`.
fn operating_system(branch_name: &str) -> Option<&str> {
    let (_, operating_system) = branch_name.split_once(" running on ")?;
    Some(
        operating_system
            .strip_prefix("64bit ")
            .or_else(|| operating_system.strip_prefix("32bit "))
            .unwrap_or(operating_system),
    )
}

/// The architecture `branch_name` is published for, when it names one.
fn architecture(branch_name: &str) -> Option<&str> {
    let (_, operating_system) = branch_name.split_once(" running on ")?;
    ["64bit", "32bit"]
        .into_iter()
        .find(|bits| operating_system.starts_with(&format!("{bits} ")))
}

/// The runtime pairing `branch_name` states: everything ahead of the operating
/// system it runs on, e.g. `Tomcat 7 with Java 6` — the part a generation
/// publishes once per architecture.
fn pairing(branch_name: &str) -> Option<&str> {
    branch_name
        .split_once(" running on ")
        .map(|(pairing, _)| pairing)
}

/// The index of the Amazon Linux generation `branch_name` belongs to, newest
/// first, or `None` for a branch of another operating system.
fn generation_rank(branch_name: &str) -> Option<usize> {
    let operating_system = operating_system(branch_name)?;
    AMAZON_LINUX_GENERATIONS
        .iter()
        .position(|generation| *generation == operating_system)
}

#[tokio::test]
async fn each_pairing_a_generation_published_is_reported_with_its_own_ordinal() {
    let emulator = Emulator::new();

    for row in PAIRING_ROWS {
        let case = row.branch_name;
        let reported = of_platform(&emulator, row.platform_name).await;
        let branch = reported
            .iter()
            .find(|branch| branch.branch_name == row.branch_name)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the platform {:?} to publish this pairing, got {:?}",
                    row.platform_name,
                    reported
                        .iter()
                        .map(|branch| branch.branch_name.clone())
                        .collect::<Vec<String>>()
                )
            });
        assert_eq!(
            branch.branch_order, row.branch_order,
            "case {case:?}: expected BranchOrder {}, got {}",
            row.branch_order, branch.branch_order
        );
        assert_eq!(
            branch.lifecycle_state, row.lifecycle_state,
            "case {case:?}: expected LifecycleState {:?}, got {:?}",
            row.lifecycle_state, branch.lifecycle_state
        );
        assert_eq!(
            branch.supported_tiers,
            row.expected_tiers(),
            "case {case:?}: unexpected SupportedTierList, got {:?}",
            branch.supported_tiers
        );
    }
}

#[tokio::test]
async fn a_published_pairing_resolves_through_a_branch_name_filter() {
    let emulator = Emulator::new();

    // The branch name is the identifier a client passes back to the service, so
    // every row is resolvable by it — one case per row.
    for row in PAIRING_ROWS {
        let case = row.branch_name;
        let params = filter_params(0, "BranchName", "=", &[row.branch_name.to_string()]);
        let answer = list(&emulator, &params).await;
        let reported = branches(&answer, case);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected exactly the branch this name identifies, got {:?}",
            reported
                .iter()
                .map(|branch| branch.key())
                .collect::<Vec<String>>()
        );
        let branch = &reported[0];
        assert_eq!(
            (
                branch.platform_name.as_str(),
                branch.branch_name.as_str(),
                branch.branch_order
            ),
            (row.platform_name, row.branch_name, row.branch_order),
            "case {case:?}: expected the catalog entry of this pairing, got {branch:?}"
        );
    }
}

#[tokio::test]
async fn a_pairing_published_on_32_bits_is_published_on_64_bits_of_its_generation() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    // Every 32-bit branch the catalog holds is a case, so the rule spans each
    // platform and generation that published the second architecture.
    let thirty_two: Vec<&Branch> = catalog
        .iter()
        .filter(|branch| architecture(&branch.branch_name) == Some("32bit"))
        .collect();
    assert!(
        thirty_two.len() >= 10,
        "case \"32bit\": expected the 32-bit branches of the catalog, got {:?}",
        thirty_two
            .iter()
            .map(|branch| branch.key())
            .collect::<Vec<String>>()
    );

    for branch in thirty_two {
        let case = branch.key();
        let published = catalog.iter().any(|other| {
            other.platform_name == branch.platform_name
                && architecture(&other.branch_name) == Some("64bit")
                && operating_system(&other.branch_name) == operating_system(&branch.branch_name)
                && pairing(&other.branch_name) == pairing(&branch.branch_name)
        });
        assert!(
            published,
            "case {case:?}: a pairing published on 32 bits is published on 64 bits of the same \
             generation too, got {:?}",
            catalog
                .iter()
                .filter(|other| other.platform_name == branch.platform_name)
                .map(|other| other.branch_name.clone())
                .collect::<Vec<String>>()
        );
    }
}

#[tokio::test]
async fn a_legacy_container_type_repeats_a_pairing_of_its_own_generation() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    // Every legacy container type published for an Amazon Linux generation is a
    // case: the `Legacy - ` name distinguishes the first stacks of a pairing
    // from the branch of the same pairing above them, so the pairing itself is
    // published twice rather than being a runtime of its own.
    let legacy: Vec<&Branch> = catalog
        .iter()
        .filter(|branch| {
            branch.branch_name.starts_with(LEGACY_PREFIX) && generation_rank(&branch.branch_name).is_some()
        })
        .collect();
    assert!(
        legacy.len() >= 4,
        "case \"legacy\": expected the legacy container types of the Amazon Linux generations, \
         got {legacy:?}"
    );

    for branch in legacy {
        let case = branch.key();
        let repeated = branch
            .branch_name
            .strip_prefix(LEGACY_PREFIX)
            .unwrap_or(&branch.branch_name);
        let twin = catalog.iter().find(|other| {
            other.platform_name == branch.platform_name && other.branch_name == repeated
        });
        let twin = twin.unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the generation to publish {repeated:?} as well, got {:?}",
                catalog
                    .iter()
                    .filter(|other| other.platform_name == branch.platform_name)
                    .map(|other| other.branch_name.clone())
                    .collect::<Vec<String>>()
            )
        });
        // The legacy stacks are the OLDEST branches of the pairing, and they
        // predate the worker tier, so they serve the web server tier alone.
        assert!(
            branch.branch_order < twin.branch_order,
            "case {case:?}: expected the legacy container type ({}) below the branch it repeats \
             ({}), got {}",
            branch.branch_order,
            twin.branch_order,
            branch.branch_order
        );
        assert_eq!(
            branch.supported_tiers,
            vec!["WebServer/Standard".to_string()],
            "case {case:?}: expected the web server tier alone, got {:?}",
            branch.supported_tiers
        );
    }
}

#[tokio::test]
async fn no_branch_of_an_older_amazon_linux_generation_outranks_a_newer_one() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    // The branches of each platform, grouped by the Amazon Linux generation
    // they run on — read off the catalog itself, so every platform publishing
    // more than one generation is a case and the rule holds as it grows.
    let mut by_platform: BTreeMap<&str, BTreeMap<usize, Vec<&Branch>>> = BTreeMap::new();
    for branch in &catalog {
        if let Some(rank) = generation_rank(&branch.branch_name) {
            by_platform
                .entry(branch.platform_name.as_str())
                .or_default()
                .entry(rank)
                .or_default()
                .push(branch);
        }
    }
    let covered: BTreeSet<&str> = by_platform
        .iter()
        .filter(|(_, generations)| generations.len() > 1)
        .map(|(platform, _)| *platform)
        .collect();
    assert!(
        covered.len() >= 5,
        "case \"generations\": expected several platforms publishing more than one Amazon Linux \
         generation, got {covered:?}"
    );

    for (platform, generations) in &by_platform {
        // A generation is compared with the one directly below it, which makes
        // the whole run ordered by transitivity.
        for (newer, older) in generations.keys().zip(generations.keys().skip(1)) {
            let case = format!("{platform}: {} over {}", AMAZON_LINUX_GENERATIONS[*newer], AMAZON_LINUX_GENERATIONS[*older]);
            let lowest_newer = generations[newer]
                .iter()
                .map(|branch| branch.branch_order)
                .min()
                .expect("a generation holds at least one branch");
            for branch in &generations[older] {
                assert!(
                    branch.branch_order <= lowest_newer,
                    "case {case:?}: expected no branch of the older generation to outrank the \
                     newer one ({lowest_newer}), got {:?} at {}",
                    branch.branch_name,
                    branch.branch_order
                );
            }
        }
    }
}
