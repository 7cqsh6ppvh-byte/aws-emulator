// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the settings a cache engine RENAMED, as the catalog of
//! each version line publishes them.
//!
//! The rule under test: a family publishes every setting its own engine line
//! has, under the spelling that line's engine release uses — so a setting a
//! later release renamed is published by the older lines under its old name and
//! by the newer lines under its new one, exactly one spelling per family and
//! never neither. A renamed setting whose value the cache node type fixes is
//! reported in `CacheNodeTypeSpecificParameters` under either spelling, with the
//! same value per node type, because the rename changed the name and not the
//! value — for every node type both lines RUN, since the node types a line
//! reports are the ones it can run
//! ([`crate::node_type_availability_per_line`]).
//!
//! The second rule under test: the `MinimumEngineVersion` a family reports for a
//! setting older than its own line is the line's floor, and a floor is a release
//! that line really starts at — the release this service publishes for the line
//! (`state::patch_release`), not the `.0` of a line that never shipped one.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`] and the response
//! scanners in [`crate::describe_cache_parameters`]; only the HTTP status and the
//! XML body are inspected, so an answer that was not computed from the persisted
//! catalog cannot pass. The tables below range over the axes the rule
//! generalises over — the renamed SETTING (three kinds: a node-type-scoped
//! bound, a plain number and an enumeration), the engine RELEASE that renamed
//! it, every published family of that engine (so both sides of each rename are
//! covered, including the families no recorded call names), the GROUP the
//! catalog is read through (a family default and one created from the same
//! family) and the node TYPE — so the one family a recorded call happens to name
//! is one row of many.

use std::collections::{BTreeMap, BTreeSet};

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::describe_cache_parameters::{create_group, describe_ok, one, reported};
use crate::harness::Emulator;
use crate::node_type_availability_per_line::expected_node_types;

/// One renamed setting: the spelling the engine used before the rename, the
/// spelling it uses after it, the release the setting was INTRODUCED at, the
/// release that RENAMED it, and whether the cache node type fixes its value.
///
/// Source: the engine's own rename of its replica terminology in Redis OSS 5.0
/// and of its compact collection encodings in Redis OSS 7.0 — the releases this
/// crate's catalog records the withdrawals at (`state::WITHDRAWN_PARAMETERS`) —
/// together with the release each setting arrived at (the engine's
/// configuration reference: the output buffers a replica is held to come with
/// the oldest published line, the write quorum with the 2.8 line, the read-only
/// disconnect with 2.8.23 and the hash encoding bound with the oldest line).
/// The rows cover a setting of each kind the catalog carries: a bound whose
/// value the node type fixes, a plain number, an enumeration, and a collection
/// encoding bound that is not about replication at all, so the rule is asserted
/// on more than the one rename the recorded calls walk.
const RENAMED: [(&str, &str, &str, &str, bool); 7] = [
    (
        "client-output-buffer-limit-slave-hard-limit",
        "client-output-buffer-limit-replica-hard-limit",
        "2.6.13",
        "5.0.0",
        true,
    ),
    (
        "client-output-buffer-limit-slave-soft-limit",
        "client-output-buffer-limit-replica-soft-limit",
        "2.6.13",
        "5.0.0",
        true,
    ),
    (
        "client-output-buffer-limit-slave-soft-seconds",
        "client-output-buffer-limit-replica-soft-seconds",
        "2.6.13",
        "5.0.0",
        false,
    ),
    (
        "min-slaves-to-write",
        "min-replicas-to-write",
        "2.8.6",
        "5.0.0",
        false,
    ),
    (
        "min-slaves-max-lag",
        "min-replicas-max-lag",
        "2.8.6",
        "5.0.0",
        false,
    ),
    (
        "close-on-slave-write",
        "close-on-replica-write",
        "2.8.23",
        "5.0.0",
        false,
    ),
    (
        "hash-max-ziplist-entries",
        "hash-max-listpack-entries",
        "2.6.13",
        "7.0.0",
        false,
    ),
];

/// The families whose catalog draws on the Redis OSS-compatible engine, oldest
/// line first — every published one, so both sides of every rename above are
/// asserted on.
fn redis_families() -> Vec<&'static str> {
    state::FAMILY_LINES
        .iter()
        .filter(|(family, _, _, _)| state::family_engine(family) != "memcached")
        .map(|(family, _, _, _)| *family)
        .collect()
}

/// The line floor of `family` (`state::FAMILY_LINES`).
fn line_floor(family: &str) -> &'static str {
    state::FAMILY_LINES
        .iter()
        .find(|(name, _, _, _)| *name == family)
        .map(|(_, _, _, floor)| *floor)
        .unwrap_or_else(|| panic!("case {family}: a published family names its line floor"))
}

/// Whether `family`'s line is at or above the engine release `version`.
fn line_covers(family: &str, version: &str) -> bool {
    let (_, line, _) = state::family_line(family)
        .unwrap_or_else(|| panic!("case {family}: a published family names its line"));
    state::version_rank(version) <= line
}

#[tokio::test]
async fn each_line_publishes_the_spelling_its_own_engine_release_uses() {
    let emulator = Emulator::new();

    for (index, family) in redis_families().into_iter().enumerate() {
        // Both group kinds of one family: the default group the service
        // provides, and one created from the same family — the catalog is the
        // family's either way.
        let own = format!("renamed-spelling-{index}");
        create_group(&emulator, &own, family).await;
        for group in [format!("default.{family}"), own] {
            let reply = describe_ok(&emulator, &group, &[("MaxRecords", "100")]).await;
            let names: BTreeSet<String> = reported(&reply)
                .into_iter()
                .map(|parameter| parameter.name)
                .collect();
            for (before, after, introduced, renamed_at, _) in RENAMED {
                let case = format!("{group}/{before}->{after}");
                // A line that predates the setting itself publishes neither
                // spelling: there is nothing to publish yet.
                if !line_covers(family, introduced) {
                    for absent in [before, after] {
                        assert!(
                            !names.contains(absent),
                            "case {case}: a line below {introduced} publishes neither \
                             spelling, got {absent} among {names:?}"
                        );
                    }
                    continue;
                }
                // A line below the release that renamed the setting has the
                // setting under its old name; a line at or above it has the new
                // one. Either way exactly one of the two spellings is published.
                let (expected, withheld) = if line_covers(family, renamed_at) {
                    (after, before)
                } else {
                    (before, after)
                };
                assert!(
                    names.contains(expected),
                    "case {case}: a line that spells this setting {expected} publishes it, \
                     got {names:?}"
                );
                assert!(
                    !names.contains(withheld),
                    "case {case}: one spelling per family, so {withheld} is not published \
                     beside {expected}, got {names:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_renamed_node_type_scoped_setting_reports_the_same_values_under_either_spelling() {
    let emulator = Emulator::new();

    for (before, after, introduced, renamed_at, node_type_scoped) in RENAMED {
        if !node_type_scoped {
            continue;
        }
        // One family on each side of the rename, read through its default
        // group: the values a node type fixes are the same in both, because the
        // rename renamed the setting rather than changing what a node type
        // makes of it. The node types the two lines RUN need not be the same —
        // a node type family the service publishes from a later release onward
        // is reported by the lines that reach it and by no line below it — so
        // what is asserted across the rename is the value each node type both
        // lines run fixes.
        let mut seen: Vec<(String, BTreeMap<String, String>)> = Vec::new();
        for family in redis_families() {
            if !line_covers(family, introduced) {
                continue;
            }
            let case = format!("{family}/{before}->{after}");
            let name = if line_covers(family, renamed_at) {
                after
            } else {
                before
            };
            let reply = describe_ok(&emulator, &format!("default.{family}"), &[]).await;
            let row = one(&reply, &case, name);
            assert!(
                row.node_type_specific,
                "case {case}: a value the node type fixes is reported in the node-type-specific \
                 list, got {row:?}"
            );
            let values = row.node_type_values();
            let node_types: BTreeSet<&str> = values
                .iter()
                .map(|(node_type, _)| node_type.as_str())
                .collect();
            let line_runs = expected_node_types(family);
            let published: BTreeSet<&str> = line_runs.iter().map(String::as_str).collect();
            assert_eq!(
                node_types, published,
                "case {case}: expected a value for every node type this line runs, got {values:?}"
            );
            seen.push((case, values.into_iter().collect()));
        }
        let (first_case, first_values) = seen
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {before}: the published families are not empty"));
        for (case, values) in &seen {
            for (node_type, value) in values {
                if let Some(first) = first_values.get(node_type) {
                    assert_eq!(
                        value, first,
                        "case {case}/{node_type}: the same setting fixes the same value per node \
                         type as in {first_case}, got {value}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_setting_older_than_the_line_is_reported_at_a_floor_the_line_really_starts_at() {
    let emulator = Emulator::new();

    // The floor rows: each family whose line this service publishes an engine
    // version for, and the release that version stands for — a line named by
    // its line alone stands for the patch release behind it
    // (`state::patch_release`), which is the release the line starts at. Valkey
    // 7.2 is the row the recorded call exercises: its line starts at 7.2.6, a
    // release this service publishes, not at a 7.2.0 it never had.
    let floors: [(&str, &str, &str); 4] = [
        ("valkey7", "valkey", "7.2"),
        ("valkey9", "valkey", "9.0"),
        ("redis6.x", "redis", "6.0"),
        ("memcached1.6", "memcached", "1.6.6"),
    ];
    for (family, engine, line) in floors {
        let release = state::patch_release(engine, line);
        assert_eq!(
            line_floor(family),
            release,
            "case {family}: the line floor is the release this service publishes for {engine} \
             {line}, got {}",
            line_floor(family)
        );
        // And the wire agrees: every setting older than the line is reported
        // under that floor, so the floor a client reads is the floor the
        // catalog holds.
        let reply = describe_ok(&emulator, &format!("default.{family}"), &[("MaxRecords", "100")])
            .await;
        let rows = reported(&reply);
        assert!(
            !rows.is_empty(),
            "case {family}: a published family reports its catalog, got {}",
            reply.body
        );
        let mut at_the_floor = 0;
        for row in &rows {
            let version = row
                .field("MinimumEngineVersion")
                .unwrap_or_else(|| panic!("case {family}/{}: no version, got {row:?}", row.name));
            assert!(
                state::version_sort_key(version) >= state::version_sort_key(release),
                "case {family}/{}: expected a version at or above the line floor {release}, \
                 got {version}",
                row.name
            );
            if version == release {
                at_the_floor += 1;
            }
        }
        assert!(
            at_the_floor > 0,
            "case {family}: the settings older than the line are reported at the floor \
             {release}, got none of {} rows",
            rows.len()
        );
    }
}
