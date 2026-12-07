// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the cache node types a parameter group FAMILY reports a
//! node-type-scoped value for.
//!
//! The rule under test: a parameter whose value the cache node type fixes
//! publishes one `CacheNodeType`/`Value` pair per cache node type the family's
//! own engine LINE can run, so a node type family the service publishes only
//! from a later engine release onward is reported by the lines that reach that
//! release and by no line below it — which is why an older line's list is
//! narrower than a newer line's and the two can never be the same list.
//!
//! The releases are the node-type catalogue's own: the families it gates on an
//! engine version carry the floor `CacheNodeType`'s documentation states for
//! them — see [`GATED_NODE_TYPE_FAMILIES`] — and the families it gates on
//! nothing are reported by every line.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`], the parameter
//! scanners in [`crate::describe_cache_parameters`] and the engine-default
//! driver in [`crate::custom_group_parameter_catalog`]; only the HTTP status and
//! the XML body are inspected, so a list that was not projected from the
//! persisted catalog cannot pass. The tables below range over what the rule
//! generalises over — the ENGINE catalog, the family's version line (lines below
//! a floor, the line that reaches it and lines above it), the node type FAMILY
//! (each family the model gives a floor and families it gives none), the node
//! SIZE, the node-type-scoped parameter and the read that reports it (a family
//! default group, a group of one's own and the engine defaults of a family) — so
//! the one family and the one node type a recorded call happens to name are each
//! one row of many.

use std::collections::{BTreeMap, BTreeSet};

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::custom_group_parameter_catalog::engine_defaults;
use crate::describe_cache_parameters::{create_group, describe_ok, one, reported};
use crate::harness::{Emulator, Reply};
use crate::node_type_scoped_parameter_inventory::{published_node_types, scoped_parameters};

/// The cache node type families the node-type catalogue gates on an engine
/// version, as the prefix of their node type names.
///
/// Source: `CreateCacheClusterMessage$CacheNodeType`'s documentation, which
/// states for the M6g, R6g and T4g families that they are "available only for
/// Redis OSS engine version 5.0.6 onward and for Memcached engine version
/// 1.5.16 onward", and states no floor for any other family — which is the
/// reading `ops::list_allowed_node_type_modifications::NODE_TYPE_FAMILIES`
/// carries as `version_gated`. Written out here rather than read off that table
/// so a table that drifts fails this suite instead of agreeing with itself.
const GATED_NODE_TYPE_FAMILIES: [&str; 3] = ["cache.m6g.", "cache.r6g.", "cache.t4g."];

/// The published parameter group families whose engine line ends BELOW the
/// release the gated node type families need.
///
/// Source: the floors in [`GATED_NODE_TYPE_FAMILIES`] against each line's own
/// releases — the Memcached 1.4 line ends below Memcached 1.5.16, and the Redis
/// OSS lines up to and including 4 end below Redis OSS 5.0.6. Every other
/// published family's line reaches its engine's floor: Memcached 1.5 carries
/// 1.5.16 itself, and the Redis OSS 5 line carries 5.0.6.
const LINES_BELOW_THE_GATED_FLOOR: [&str; 5] = [
    "memcached1.4",
    "redis2.6",
    "redis2.8",
    "redis3.2",
    "redis4.0",
];

/// Whether `cache_node_type` belongs to one of the node type families the
/// catalogue gates on an engine version.
fn gated(cache_node_type: &str) -> bool {
    GATED_NODE_TYPE_FAMILIES
        .iter()
        .any(|prefix| cache_node_type.starts_with(prefix))
}

/// The cache node types `family` must report a node-type-scoped value for: the
/// node types the published node-type catalogue names, less the ones whose
/// family needs a release this family's line does not reach.
///
/// `pub(crate)` because the suites that assert the WHOLE list of one family read
/// the same expectation, and a second copy of it would be a second thing to keep
/// correct.
pub(crate) fn expected_node_types(family: &str) -> BTreeSet<String> {
    let below = LINES_BELOW_THE_GATED_FLOOR.contains(&family);
    published_node_types()
        .into_iter()
        .filter(|node_type| !(below && gated(node_type)))
        .collect()
}

/// One row of the rule: a family, a cache node type, and whether that family
/// reports a node-type-scoped value for it.
///
/// The rows cover each node type family the catalogue gates, at several sizes,
/// on lines below the floor, on the line that reaches it and on lines above it,
/// in both engine catalogs — and node type families the catalogue gates on
/// nothing, including the later Arm generations it does not gate, which every
/// line reports.
const COVERAGE: [(&str, &str, bool); 24] = [
    // The Memcached floor: the 1.4 line is below it, the 1.5 line reaches it.
    ("memcached1.4", "cache.m6g.large", false),
    ("memcached1.4", "cache.r6g.16xlarge", false),
    ("memcached1.4", "cache.t4g.micro", false),
    ("memcached1.4", "cache.m7g.2xlarge", true),
    ("memcached1.4", "cache.m5.large", true),
    ("memcached1.4", "cache.c1.xlarge", true),
    ("memcached1.5", "cache.m6g.large", true),
    ("memcached1.5", "cache.t4g.micro", true),
    ("memcached1.6", "cache.r7g.16xlarge", true),
    // The Redis OSS floor: the lines up to 4 are below it, the 5 line reaches
    // it, and the lines above it keep the node types.
    ("redis2.6", "cache.m6g.large", false),
    ("redis2.6", "cache.r6g.large", false),
    ("redis2.6", "cache.t4g.small", false),
    ("redis2.6", "cache.m7g.16xlarge", true),
    ("redis2.6", "cache.r7g.xlarge", true),
    ("redis2.6", "cache.m4.large", true),
    ("redis2.6", "cache.r4.16xlarge", true),
    ("redis2.8", "cache.t4g.medium", false),
    ("redis3.2", "cache.m6g.8xlarge", false),
    ("redis4.0", "cache.r6g.2xlarge", false),
    ("redis4.0", "cache.t3.medium", true),
    ("redis5.0", "cache.m6g.large", true),
    ("redis5.0", "cache.r7g.16xlarge", true),
    ("redis6.x", "cache.t4g.micro", true),
    ("valkey9", "cache.m7g.large", true),
];

/// The node types every node-type-scoped row of `reply` reports a value for,
/// asserting all of those rows report the same list.
fn reported_node_types(case: &str, reply: &Reply) -> BTreeSet<String> {
    let rows: Vec<_> = reported(reply)
        .into_iter()
        .filter(|row| row.node_type_specific)
        .collect();
    assert!(
        !rows.is_empty(),
        "case {case}: a published family reports the parameters its node type fixes, got {}",
        reply.body
    );
    let mut lists: Vec<(String, BTreeSet<String>)> = Vec::new();
    for row in &rows {
        lists.push((
            row.name.clone(),
            row.node_type_values()
                .into_iter()
                .map(|(node_type, _)| node_type)
                .collect(),
        ));
    }
    let (first_name, first) = lists.first().cloned().expect("the rows are not empty");
    for (name, list) in &lists {
        assert_eq!(
            list, &first,
            "case {case}/{name}: every node-type-scoped row of one family covers the same node \
             types as {first_name}, got {list:?}"
        );
    }
    first
}

#[tokio::test]
async fn a_line_reports_the_node_types_it_can_run_and_no_others() {
    let emulator = Emulator::new();

    // The axes: the family's line, the node type family and size, the
    // node-type-scoped parameter, and the read that reports the list.
    let mut created: Vec<&str> = Vec::new();
    for (family, node_type, present) in COVERAGE {
        let own = format!("arm-floor-{}", family.replace('.', ""));
        if !created.contains(&family) {
            create_group(&emulator, &own, family).await;
            created.push(family);
        }
        for (read, reply) in [
            (
                "default group",
                describe_ok(
                    &emulator,
                    &format!("default.{family}"),
                    &[("MaxRecords", "100")],
                )
                .await,
            ),
            (
                "own group",
                describe_ok(&emulator, &own, &[("MaxRecords", "100")]).await,
            ),
            ("engine defaults", engine_defaults(&emulator, family).await),
        ] {
            for parameter in scoped_parameters(family) {
                let case = format!("{family}/{read}/{parameter}/{node_type}");
                let row = one(&reply, &case, &parameter);
                let value = row
                    .node_type_values()
                    .into_iter()
                    .find(|(reported_type, _)| reported_type == node_type)
                    .map(|(_, value)| value);
                assert_eq!(
                    value.is_some(),
                    present,
                    "case {case}: expected reported={present}, got {value:?}"
                );
                if present {
                    let number: i64 = value.as_deref().unwrap_or_default().parse().unwrap_or(0);
                    assert!(
                        number > 0,
                        "case {case}: a node type this line runs fixes a positive value, got \
                         {value:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn every_family_reports_exactly_the_node_types_its_line_runs() {
    let emulator = Emulator::new();

    // The whole list, on every published family rather than a sample of them,
    // through both reads that carry it.
    for family in state::PARAMETER_GROUP_FAMILIES {
        let expected = expected_node_types(family);
        assert!(
            !expected.is_empty(),
            "case {family}: every published line runs node types"
        );
        for (read, reply) in [
            (
                "default group",
                describe_ok(
                    &emulator,
                    &format!("default.{family}"),
                    &[("MaxRecords", "100")],
                )
                .await,
            ),
            ("engine defaults", engine_defaults(&emulator, family).await),
        ] {
            let case = format!("{family}/{read}");
            let reported_types = reported_node_types(&case, &reply);
            assert_eq!(
                reported_types, expected,
                "case {case}: expected the node types this line runs"
            );
        }
    }
}

#[tokio::test]
async fn a_newer_line_runs_every_node_type_an_older_line_of_its_engine_runs() {
    let emulator = Emulator::new();

    // The invariant behind the rule: a node type family is published from a
    // release ONWARD, so inside one engine catalog the lists only grow with the
    // line — a node type an older line reports is reported by every newer one,
    // and the value it fixes is the node type's own either way.
    //
    // One line's reading: the family and the value each node type it runs fixes.
    type Line = (String, BTreeMap<String, String>);
    let mut per_engine: BTreeMap<String, Vec<Line>> = BTreeMap::new();
    for family in state::PARAMETER_GROUP_FAMILIES {
        let reply = describe_ok(
            &emulator,
            &format!("default.{family}"),
            &[("MaxRecords", "100")],
        )
        .await;
        let case = format!("{family}/capacity");
        // The one parameter both engine catalogs publish a node's whole
        // capacity through differs by engine, so the row is picked by what the
        // family publishes rather than by name.
        let parameter = scoped_parameters(family)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case}: a published family has scoped parameters"));
        let row = one(&reply, &case, &parameter);
        let values: BTreeMap<String, String> = row.node_type_values().into_iter().collect();
        assert!(
            !values.is_empty(),
            "case {case}: a scoped row reports what the node types fix, got {row:?}"
        );
        per_engine
            .entry(state::family_engine(family).to_string())
            .or_default()
            .push((family.to_string(), values));
    }
    for (engine, families) in &per_engine {
        for window in families.windows(2) {
            let (older_family, older) = &window[0];
            let (newer_family, newer) = &window[1];
            let case = format!("{engine}/{older_family}->{newer_family}");
            let missing: Vec<&String> = older
                .keys()
                .filter(|node_type| !newer.contains_key(*node_type))
                .collect();
            assert!(
                missing.is_empty(),
                "case {case}: a newer line runs every node type an older one runs, got \
                 {missing:?} missing"
            );
            for (node_type, value) in older {
                assert_eq!(
                    newer.get(node_type),
                    Some(value),
                    "case {case}/{node_type}: a node type fixes its own value on either line"
                );
            }
        }
    }
}
