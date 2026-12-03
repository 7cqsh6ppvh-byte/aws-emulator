// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH instance families a release's published catalog carries —
//! the membership and the LENGTH of `ListInstanceTypeDetails`'s answer, release by
//! release.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`]
//! and the per-operation call from the suite that owns the operation
//! ([`super::instance_type_catalog`]); this suite adds no second copy of either.
//!
//! The rule under test: a published instance-type catalog read reports the instance
//! families the service OFFERED ON the release the request names, each of them whole — so
//! a family the service added with a later wave of hardware appears in no earlier
//! release's listing, whichever generation group the catalog publishes that family in,
//! and the catalog of a release is the catalog of an earlier one less the sizes the
//! service has withdrawn plus the families that arrived in between. That makes the
//! listing's LENGTH a function of the release, not one global catalog trimmed by whatever
//! gates happen to be stated.
//!
//! The same scope governs every operation that pairs an instance type with a release, so
//! [`super::instance_type_engine_refusal`] holds the refusal each of these pairings is
//! answered with on the limits read, on a create and on an update, and
//! [`super::published_catalog_keying`] holds the per-generation keying of the listing
//! itself.

use std::collections::BTreeSet;

use super::domain_lifecycle::Emulator;
use super::instance_type_catalog::{family, instance_types, whole_listing, WITHDRAWN_SIZES};

/// One wave of hardware the service added to its catalog: the release it is offered
/// from, a release that predates it, and the instance FAMILIES the wave brought.
///
/// Source of the rows: the release scopes the service's own instance-type catalog states
/// per family (`crate::state::INSTANCE_TYPE_CATALOG`, read through the answers below
/// rather than imported), and the releases are the ones `ListVersions` advertises. The
/// first row is the wave the report that asked for this suite cited; the rest are waves it
/// did not cite, so no row is the only evidence for the rule.
const WAVES: [(&str, &str, &[&str]); 4] = [
    // The wave the service added beside the fifth generation of the hot-tier line: the
    // general-purpose, compute-optimized and memory-optimized families of that
    // generation, the burstable family that succeeded `t2`, and the two
    // instance-storage families of the same era — the NVMe-backed storage-optimized one
    // and the dense-HDD one.
    (
        "Elasticsearch_5.1",
        "Elasticsearch_2.3",
        &["c5", "d2", "i3", "m5", "r5", "t3"],
    ),
    // The warm tier's own hardware.
    ("Elasticsearch_6.8", "Elasticsearch_6.7", &["ultrawarm1"]),
    // The Graviton wave, every half of it: the EBS-backed and the NVMe-backed
    // memory-optimized families, the general-purpose and compute-optimized ones, the
    // burstable one, and the fourth generation of the storage-optimized line.
    (
        "Elasticsearch_7.9",
        "Elasticsearch_7.8",
        &[
            "c6g", "i4i", "im4gn", "m6g", "r6g", "r6gd", "r7g", "r7gd", "t4g",
        ],
    ),
    // The OpenSearch-optimized line, which no Elasticsearch release offers at all.
    ("OpenSearch_2.11", "Elasticsearch_7.10", &["or1"]),
];

/// The two oldest Elasticsearch releases the service still publishes, which predate every
/// wave in [`WAVES`].
const OLDEST_RELEASES: [&str; 2] = ["Elasticsearch_1.5", "Elasticsearch_2.3"];

/// The instance types one release's listing publishes, as a set.
async fn published_set(emulator: &Emulator, release: &str) -> BTreeSet<String> {
    instance_types(&whole_listing(emulator, release, "").await)
        .into_iter()
        .collect()
}

/// The entries of a listing whose family is one of `families`.
fn of_families(listing: &BTreeSet<String>, families: &[&str]) -> BTreeSet<String> {
    listing
        .iter()
        .filter(|instance_type| families.contains(&family(instance_type)))
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_release_predating_a_wave_publishes_no_family_of_it() {
    let emulator = Emulator::new();

    // The oldest releases predate every wave, so each of their listings is read ONCE and
    // weighed against every wave below rather than re-read per family.
    let mut oldest_listings: Vec<(&str, BTreeSet<String>)> = Vec::new();
    for oldest in OLDEST_RELEASES {
        oldest_listings.push((oldest, published_set(&emulator, oldest).await));
    }

    for (arrived_in, predating, families) in WAVES {
        let later = published_set(&emulator, arrived_in).await;
        let earlier = published_set(&emulator, predating).await;
        for wave_family in families {
            // The premise of the row is read off the ANSWER: the release the wave
            // arrived in publishes the family, and it publishes SEVERAL sizes of it, so
            // the row is about a family and not about one sampled type.
            let sizes = of_families(&later, &[wave_family]);
            assert!(
                sizes.len() > 1,
                "case {wave_family} on {arrived_in}: expected the release the family \
                 arrived in to publish its sizes, got {sizes:?}"
            );
            // And the release that predates the wave publishes none of those sizes.
            let before = of_families(&earlier, &[wave_family]);
            assert!(
                before.is_empty(),
                "case {wave_family} on {predating}: expected a release predating the \
                 family to publish no size of it, got {before:?}"
            );
            for (oldest, listing) in &oldest_listings {
                let carried = of_families(listing, &[wave_family]);
                assert!(
                    carried.is_empty(),
                    "case {wave_family} on {oldest}: expected the oldest releases to \
                     publish no family the service added later, got {carried:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_releases_catalog_is_the_earlier_one_plus_the_wave_that_arrived() {
    let emulator = Emulator::new();

    // The LENGTH of a release's listing follows from the rule rather than from a figure
    // this suite writes down: the catalog of the release a wave arrived in is the catalog
    // of the release before it, less the sizes the service has withdrawn by then, plus
    // exactly the families the wave brought.
    for (arrived_in, predating, families) in WAVES {
        let case = format!("{predating} -> {arrived_in}");
        let earlier = published_set(&emulator, predating).await;
        let later = published_set(&emulator, arrived_in).await;
        let withdrawn: BTreeSet<String> = earlier
            .iter()
            .filter(|instance_type| WITHDRAWN_SIZES.contains(&instance_type.as_str()))
            .cloned()
            .collect();
        let arrived = of_families(&later, families);
        let expected: BTreeSet<String> = earlier
            .difference(&withdrawn)
            .cloned()
            .chain(arrived.iter().cloned())
            .collect();
        assert_eq!(
            later, expected,
            "case {case}: expected the earlier catalog less {withdrawn:?} plus the {} \
             sizes of the wave, got {} entries against {} expected",
            arrived.len(),
            later.len(),
            expected.len()
        );
        assert_eq!(
            later.len(),
            earlier.len() - withdrawn.len() + arrived.len(),
            "case {case}: expected the listing's length to follow the wave, got {} \
             entries from {} earlier, {} withdrawn and {} arrived",
            later.len(),
            earlier.len(),
            withdrawn.len(),
            arrived.len()
        );
    }
}

#[tokio::test]
async fn the_oldest_releases_publish_the_generations_of_their_own_era() {
    let emulator = Emulator::new();

    // Every family the waves above brought is absent from the oldest releases, so what
    // those releases publish is the generations of their own era — and that set is read
    // off the answer: each oldest release publishes the same families, several of them,
    // each whole.
    let mut eras: Vec<BTreeSet<String>> = Vec::new();
    for release in OLDEST_RELEASES {
        let listing = published_set(&emulator, release).await;
        let later: Vec<&str> = WAVES
            .into_iter()
            .flat_map(|(_, _, families)| families.iter().copied())
            .collect();
        let newer = of_families(&listing, &later);
        assert!(
            newer.is_empty(),
            "case {release}: expected an oldest release to publish nothing the service \
             added later, got {newer:?}"
        );
        let families: BTreeSet<&str> = listing
            .iter()
            .map(|instance_type| family(instance_type))
            .collect();
        assert!(
            families.len() > 3,
            "case {release}: expected the generations of the release's own era, got \
             {families:?}"
        );
        eras.push(
            listing
                .iter()
                .filter(|instance_type| !WITHDRAWN_SIZES.contains(&instance_type.as_str()))
                .cloned()
                .collect(),
        );
    }
    let [first, second] = <[BTreeSet<String>; 2]>::try_from(eras)
        .unwrap_or_else(|eras| panic!("case the oldest releases: expected both, got {eras:?}"));
    assert_eq!(
        first, second,
        "case the oldest releases: expected one era's catalog for both, got {} and {} \
         entries",
        first.len(),
        second.len()
    );
}
