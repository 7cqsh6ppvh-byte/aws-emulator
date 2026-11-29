// SPDX-License-Identifier: CC0-1.0

//! The ORDINAL BANDS and the branch membership `ListPlatformBranches` publishes
//! for the generations behind a platform's current branches.
//!
//! The rule under test: for each `PlatformName` the operation reports every
//! branch that platform published — each generation of the operating system it
//! ran on, each VARIANT family of a generation (the application server a Ruby
//! branch is served behind, the base image a preconfigured-Docker branch shipped
//! in), the second architecture a generation published, and the legacy container
//! type below them — under the branch name the service publishes, and
//! `BranchOrder` ("a larger `BranchOrder` value designates a newer platform
//! branch within the platform") is issued per platform so that
//!
//! * a band steps DOWN by one hundred within itself, and the next band opens one
//!   THOUSAND below the lowest ordinal of the band above it, so consecutive
//!   ordinals of one platform are never further than a band apart;
//! * the branches a generation published on its second architecture, and its
//!   legacy container type, continue that generation's own band, so the legacy
//!   container type is the oldest branch the platform publishes;
//! * the list a `PlatformName` filter reports is in descending `BranchOrder`.
//!
//! SOURCE of the rows below: Elastic Beanstalk's own published platform
//! inventory — the "Elastic Beanstalk supported platforms" and "Retired platform
//! branches" documents, which is what the real `ListPlatformBranches`
//! enumerates. Most rows are branches no divergence report cited (the Corretto
//! generation of Java, the oldest PHP runtime on both architectures, the whole
//! Passenger family of Ruby down to its oldest runtime, the Amazon Linux 2
//! Tomcat pairings), and the invariants are asserted over the WHOLE catalog the
//! server reports, so they hold as it grows.
//!
//! The HTTP harness and the branch reader are [`crate::lifecycle`]'s and
//! [`crate::platform_branches`]', so this suite adds no second copy of either.

use std::collections::BTreeMap;

use crate::lifecycle::Emulator;
use crate::platform_branches::{
    branches, filter_params, full_catalog, list, of_platform, Branch, CatalogRow,
    BRANCH_ORDER_STEP,
};

/// The widest step a platform's ordinals take: one BAND, which is what a new
/// generation or variant family opens below the one above it.
const BRANCH_ORDER_BAND: i32 = 10 * BRANCH_ORDER_STEP;

/// The prefix the legacy container type of a generation carries — the first
/// Elastic Beanstalk stacks of a platform, published before the branch naming
/// the runtime version took over.
const LEGACY_PREFIX: &str = "Legacy - ";

/// Branches of the deepest generations the five runtime platforms publish, one
/// row per shape of band: a generation's own branches, the second architecture
/// of a generation, a variant family of one generation, and a legacy container
/// type.
const BAND_ROWS: &[CatalogRow] = &[
    // Java: the Amazon Linux generation, a band below the Amazon Linux 2 one
    // (whose oldest branch is the `Corretto 8` row here).
    CatalogRow {
        platform_name: "Java",
        branch_name: "Corretto 8 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 9900,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Java",
        branch_name: "Java 8 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8900,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Java",
        branch_name: "Java 7 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8800,
        both_tiers: true,
    },
    // PHP: the oldest runtime of the Amazon Linux generation on both
    // architectures, and the legacy container type of the same runtime below
    // them, which predates the worker tier and so serves the web server tier
    // alone.
    CatalogRow {
        platform_name: "PHP",
        branch_name: "PHP 5.3 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9100,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "PHP",
        branch_name: "PHP 5.3 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9000,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "PHP",
        branch_name: "Legacy - PHP 5.3 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8900,
        both_tiers: false,
    },
    CatalogRow {
        platform_name: "PHP",
        branch_name: "Legacy - PHP 5.3 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8800,
        both_tiers: false,
    },
    // Python: the 32-bit branches continue the band of the Amazon Linux
    // generation, and the preconfigured-Docker runtime is a variant family of
    // its own, a band below, published on both base images it ran on.
    CatalogRow {
        platform_name: "Python",
        branch_name: "Python 2.7 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9600,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Python",
        branch_name: "Python 2.6 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9500,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Python",
        branch_name: "Preconfigured Docker - Python 3.4 running on 64bit Debian",
        lifecycle_state: "Retired",
        branch_order: 8500,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Python",
        branch_name: "Preconfigured Docker - Python 3.4 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8400,
        both_tiers: true,
    },
    // Ruby: the Passenger family of the Amazon Linux generation, a band below
    // the Puma family of the same generation, down to the runtimes that
    // predate the Puma split and the 32-bit branches of those runtimes.
    CatalogRow {
        platform_name: "Ruby",
        branch_name: "Puma with Ruby 2.0 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 9400,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Ruby",
        branch_name: "Passenger with Ruby 2.6 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 8400,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Ruby",
        branch_name: "Passenger with Ruby 2.0 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 7800,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Ruby",
        branch_name: "Passenger with Ruby 1.9.3 running on 64bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 7700,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Ruby",
        branch_name: "Passenger with Ruby 1.8.7 running on 32bit Amazon Linux",
        lifecycle_state: "Retired",
        branch_order: 7400,
        both_tiers: true,
    },
    // Tomcat: the Amazon Linux 2 generation, which paired each servlet
    // container with the Corretto distribution it ran on.
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 9 with Corretto 11 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11500,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 9 with Corretto 8 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11400,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 8.5 with Corretto 11 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11300,
        both_tiers: true,
    },
    CatalogRow {
        platform_name: "Tomcat",
        branch_name: "Tomcat 8.5 with Corretto 8 running on 64bit Amazon Linux 2",
        lifecycle_state: "Retired",
        branch_order: 11200,
        both_tiers: true,
    },
];

/// Branch names NO platform publishes: a spelling of an application-server
/// variant the inventory does not use, a runtime an architecture never
/// published, and preview branches of a generation that published none. A
/// client holding one of these is holding a branch the service cannot resolve,
/// so the catalog must not report it.
const UNPUBLISHED_BRANCHES: &[&str] = &[
    "Passenger Standalone with Ruby 2.6 running on 64bit Amazon Linux",
    "Passenger Standalone with Ruby 2.0 running on 64bit Amazon Linux",
    "Python 3.4 running on 32bit Amazon Linux",
    "(BETA) Tomcat 8.5 with Corretto 11 running on 64bit Amazon Linux 2",
    "(BETA) Tomcat 8.5 with Corretto 8 running on 64bit Amazon Linux 2",
];

#[tokio::test]
async fn each_band_of_a_platform_is_reported_with_the_ordinal_it_was_issued() {
    let emulator = Emulator::new();

    for row in BAND_ROWS {
        let case = row.branch_name;
        let reported = of_platform(&emulator, row.platform_name).await;
        let branch = reported
            .iter()
            .find(|branch| branch.branch_name == row.branch_name)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the platform {:?} to publish this branch, got {:?}",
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
async fn a_published_branch_name_resolves_through_a_branch_name_filter() {
    let emulator = Emulator::new();

    // The branch name is the identifier a caller passes back to the service, so
    // every row of the inventory must be resolvable by it — one case per row.
    for row in BAND_ROWS {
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
            "case {case:?}: expected the catalog entry of this branch, got {branch:?}"
        );
    }
}

#[tokio::test]
async fn no_platform_publishes_a_branch_name_the_inventory_does_not_hold() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    for unpublished in UNPUBLISHED_BRANCHES {
        let case = *unpublished;
        assert!(
            !catalog
                .iter()
                .any(|branch| branch.branch_name == *unpublished),
            "case {case:?}: expected no platform to publish this branch name, got {:?}",
            catalog
                .iter()
                .filter(|branch| branch.branch_name == *unpublished)
                .map(|branch| branch.key())
                .collect::<Vec<String>>()
        );
        // The same name must not resolve through the filter the caller uses
        // either: a branch the inventory does not hold has no catalog entry.
        let params = filter_params(0, "BranchName", "=", &[(*unpublished).to_string()]);
        let answer = list(&emulator, &params).await;
        assert!(
            branches(&answer, case).is_empty(),
            "case {case:?}: expected an empty list for a branch name the inventory does not \
             hold, got body {}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_platform_issues_its_ordinals_in_bands_of_hundreds() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    // Every platform the catalog publishes is a case, read off the catalog
    // itself so the rule holds as the inventory grows.
    let mut by_platform: BTreeMap<&str, Vec<&Branch>> = BTreeMap::new();
    for branch in &catalog {
        by_platform
            .entry(branch.platform_name.as_str())
            .or_default()
            .push(branch);
    }
    assert!(
        by_platform.len() >= 5,
        "case \"catalog\": expected the published platforms, got {:?}",
        by_platform.keys().collect::<Vec<&&str>>()
    );

    for (platform, reported) in &by_platform {
        let case = *platform;
        // The list a PlatformName filter reports leads with the newest branch,
        // so the ordinals it carries never ascend.
        let orders: Vec<i32> = reported.iter().map(|branch| branch.branch_order).collect();
        for pair in orders.windows(2) {
            assert!(
                pair[0] >= pair[1],
                "case {case:?}: expected the branches in descending BranchOrder, got {pair:?} in \
                 {orders:?}"
            );
        }
        for branch in reported {
            assert!(
                branch.branch_order > 0 && branch.branch_order % BRANCH_ORDER_STEP == 0,
                "case {case:?}: expected the ordinal of {:?} to be issued in steps of \
                 {BRANCH_ORDER_STEP}, got {}",
                branch.branch_name,
                branch.branch_order
            );
        }
        // Consecutive ordinals of one platform are a step apart within a band
        // and a band apart across bands, so the inventory of a platform is one
        // run of bands with no branch stranded beyond the next one.
        let mut distinct: Vec<i32> = orders.clone();
        distinct.dedup();
        for pair in distinct.windows(2) {
            assert!(
                pair[0] - pair[1] <= BRANCH_ORDER_BAND,
                "case {case:?}: expected consecutive ordinals at most one band \
                 ({BRANCH_ORDER_BAND}) apart, got {} after {}",
                pair[1],
                pair[0]
            );
        }
    }
}

#[tokio::test]
async fn the_legacy_container_type_is_the_oldest_branch_of_its_platform() {
    let emulator = Emulator::new();
    let catalog = full_catalog(&emulator).await;

    // Every legacy branch the catalog holds is a case here, so the rule spans
    // each platform that published one.
    let legacy: Vec<&Branch> = catalog
        .iter()
        .filter(|branch| branch.branch_name.starts_with(LEGACY_PREFIX))
        .collect();
    assert!(
        legacy.len() >= 2,
        "case \"legacy\": expected the legacy container types of the catalog, got {legacy:?}"
    );

    for branch in legacy {
        let case = branch.key();
        assert_eq!(
            branch.lifecycle_state, "Retired",
            "case {case:?}: expected a retired legacy container type, got {:?}",
            branch.lifecycle_state
        );
        for other in &catalog {
            if other.platform_name != branch.platform_name
                || other.branch_name.starts_with(LEGACY_PREFIX)
            {
                continue;
            }
            assert!(
                other.branch_order > branch.branch_order,
                "case {case:?}: expected every branch of the platform to outrank its legacy \
                 container type ({}), got {:?} at {}",
                branch.branch_order,
                other.branch_name,
                other.branch_order
            );
        }
    }
}
