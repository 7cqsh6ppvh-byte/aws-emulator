// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the cache node types a node-type-scoped parameter
//! publishes a value for.
//!
//! The rule under test: a parameter whose value the cache node type fixes is
//! reported in `CacheNodeTypeSpecificParameters` — never among the plain
//! `Parameters`, which carry one value each — with one
//! `CacheNodeType`/`Value` pair for every cache node type the family's own
//! engine line can run, each pair computed from that node type's published
//! capacity. The node types are the ones the published node-type catalogue
//! names (see [`published_node_types`]) that the line reaches the release of,
//! which is [`crate::node_type_availability_per_line`] and whose expectation
//! this suite reads from there. Two catalogs that name a subset of those node
//! types do not gate the list: the reserved-cache-node offering catalog prices
//! some of them, and the parameter's own `AllowedValues` bounds what a customer
//! may SET it to, so a node type whose published capacity sits above that range
//! still reports it.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`] and the response
//! scanners in [`crate::describe_cache_parameters`]; only the HTTP status and
//! the XML body are inspected, so an answer that was not computed from the
//! persisted catalog cannot pass. The tables below range over the axes the rule
//! generalises over — the ENGINE catalog behind the family, the family's
//! generation, the group the catalog is read through (a family default, a
//! cluster-mode-on default and a group of one's own), the node-type-scoped
//! PARAMETER, and the node TYPE (its family and its size) — so the one family
//! and the one node type a recorded call happens to name are each one row of
//! many.

use std::collections::BTreeSet;

use service_com_amazonaws_elasticache_amazonelasticachev9::ops::list_allowed_node_type_modifications as catalogue;
use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::describe_cache_parameters::{create_group, describe_ok, numeric_terms, one, reported};
use crate::harness::Emulator;
use crate::node_type_availability_per_line::expected_node_types;

/// The families this suite reads the catalog of: both engine catalogs (Memcached
/// and the Redis OSS-compatible one) and the generations whose node-type-scoped
/// row sets differ — the two output-buffer limits arrive with the Redis OSS 5
/// line and the client-buffer one with the 7 line, so each published row set is
/// covered.
///
/// A node-type-scoped value is the NODE TYPE's, not the group's, so the test
/// reads each family through all of its groups — its default, its
/// cluster-mode-on default where it publishes one, and one created from it —
/// which is what holds the created-group path to the same rule.
const FAMILIES: [&str; 6] = [
    "memcached1.4",
    "memcached1.6",
    "redis5.0",
    "redis6.x",
    "redis7",
    "valkey9",
];

/// The node types the reserved-cache-node offering catalog does NOT price,
/// with the value each node-type-scoped parameter publishes for them.
///
/// Source: the per-node-type capacity this service publishes
/// (`state::NODE_TYPE_CAPACITIES`, transcribed from the ElastiCache
/// node-type-specific parameter tables) and the share each parameter is of it —
/// `maxmemory` the whole capacity in bytes, `max_cache_memory` the same
/// capacity in mebibytes, the replication output-buffer hard limit a tenth of
/// it, `num_threads` one per vCPU. These two node types are exactly the ones
/// the offering catalog leaves unstocked, so they are the rows that fail when
/// the published list is taken from that catalog instead of from the capacity
/// table, and neither is a node type the other suites assert on.
const UNPRICED_NODE_TYPES: [(&str, &str, &str); 8] = [
    ("cache.m4.10xlarge", "maxmemory", "166047252480"),
    (
        "cache.m4.10xlarge",
        "client-output-buffer-limit-replica-hard-limit",
        "16604725248",
    ),
    ("cache.m4.10xlarge", "max_cache_memory", "158355"),
    ("cache.m4.10xlarge", "num_threads", "40"),
    ("cache.r4.16xlarge", "maxmemory", "437021573120"),
    (
        "cache.r4.16xlarge",
        "client-output-buffer-limit-replica-hard-limit",
        "43702157312",
    ),
    ("cache.r4.16xlarge", "max_cache_memory", "416776"),
    ("cache.r4.16xlarge", "num_threads", "64"),
];

/// The value each node-type-scoped parameter publishes for a node type the
/// offering catalog DOES price, as `(node type, parameter, value)`.
///
/// Source: the same published capacity and the same shares as
/// [`UNPRICED_NODE_TYPES`], on two node types of different families and sizes
/// that the recorded calls this suite's rule comes from do not quote — so the
/// DERIVATION is pinned by literals here, not only by the two node types the
/// price list used to leave out. `maxmemory` is cache.r5.2xlarge's whole
/// 56763875328-byte capacity, the replication output buffer a tenth of it and
/// the client output buffers a twentieth, each rounded to the nearest byte;
/// `max_cache_memory` is cache.t3.small's 1471026299-byte capacity in
/// mebibytes and `num_threads` its two vCPUs.
const PRICED_NODE_TYPE_SHARES: [(&str, &str, &str); 7] = [
    ("cache.r5.2xlarge", "maxmemory", "56763875328"),
    (
        "cache.r5.2xlarge",
        "client-output-buffer-limit-replica-hard-limit",
        "5676387533",
    ),
    (
        "cache.r5.2xlarge",
        "client-output-buffer-limit-replica-soft-limit",
        "5676387533",
    ),
    ("cache.r5.2xlarge", "maxmemory-clients", "2838193766"),
    ("cache.r5.2xlarge", "max_cache_memory", "54134"),
    ("cache.t3.small", "max_cache_memory", "1403"),
    ("cache.t3.small", "num_threads", "2"),
];

/// The family whose catalog publishes `parameter`: the Memcached one for the
/// parameters only that engine has, the Redis OSS-compatible one otherwise.
fn family_of(parameter: &str) -> &'static str {
    match parameter {
        "max_cache_memory" | "num_threads" => "memcached1.6",
        _ => "redis7",
    }
}

/// Every cache node type this service publishes — the list a node-type-scoped
/// parameter must carry a value for.
///
/// Read off the node-type CATALOGUE (`catalogue::NODE_TYPE_FAMILIES`, which
/// `CacheNodeType`'s own documentation is transcribed into and which every
/// operation that persists a node type is validated against) rather than off
/// the capacity table the reader projects, so a capacity table naming fewer
/// node types than the service publishes fails here instead of agreeing with
/// itself. The data-tiering family the catalogue holds apart is not among them:
/// it is published through `DataTieringEnabled` on a replication group rather
/// than among the families a cluster is created and scaled across.
///
/// `pub(crate)` for the reason the response scanners are: the suite that
/// asserts this list against the published capacities
/// ([`crate::published_node_type_capacities`]) needs the same list, and a
/// second copy of it would be a second thing to keep correct.
pub(crate) fn published_node_types() -> BTreeSet<String> {
    catalogue::NODE_TYPE_FAMILIES
        .iter()
        .flat_map(|family| {
            family
                .sizes
                .iter()
                .map(move |size| format!("{}.{size}", family.prefix))
        })
        .collect()
}

/// The node-type-scoped parameters `family` publishes, read off the persisted
/// catalog so the rule is asserted on every one of them rather than on a list
/// written down twice.
///
/// `pub(crate)` for the reason [`published_node_types`] is: the suite that
/// asserts the per-LINE coverage of that list
/// ([`crate::node_type_availability_per_line`]) reads the same parameters, and a
/// second copy of this reader would be a second thing to keep correct.
pub(crate) fn scoped_parameters(family: &str) -> Vec<String> {
    state::family_default_parameters(family)
        .unwrap_or_else(|| panic!("case {family}: a published family has a catalog"))
        .values()
        .filter(|parameter| parameter.is_node_type_specific())
        .map(|parameter| parameter.name.clone())
        .collect()
}

#[tokio::test]
async fn every_published_node_type_carries_a_value_in_every_node_type_scoped_parameter() {
    let emulator = Emulator::new();

    for (index, family) in FAMILIES.into_iter().enumerate() {
        // The node types the family's own line runs, which is every node type
        // the catalogue publishes for a line that reaches each one's release.
        let published = expected_node_types(family);
        // The three groups of one family: its default, its cluster-mode-on
        // default where it publishes one, and one created from it.
        let own = format!("node-type-rule-{index}");
        create_group(&emulator, &own, family).await;
        let mut groups = vec![format!("default.{family}"), own];
        if state::family_publishes_cluster_mode(family) {
            groups.push(format!("default.{family}.cluster.on"));
        }
        let scoped = scoped_parameters(family);
        assert!(
            !scoped.is_empty(),
            "case {family}: a published family publishes the parameters its node type fixes"
        );
        for group in &groups {
            let reply = describe_ok(&emulator, group, &[("MaxRecords", "100")]).await;
            let rows = reported(&reply);
            for parameter in &scoped {
                let case = format!("{group}/{parameter}");
                let row = one(&reply, &case, parameter);
                assert!(
                    row.node_type_specific,
                    "case {case}: a value the node type fixes is reported in the \
                     node-type-specific list, got {row:?}"
                );
                let reported_pairs = row.node_type_values();
                let node_types: BTreeSet<String> = reported_pairs
                    .iter()
                    .map(|(node_type, _)| node_type.clone())
                    .collect();
                assert_eq!(
                    node_types,
                    published,
                    "case {case}: expected a value for every published node type, got {:?}",
                    reported_pairs
                );
                assert_eq!(
                    reported_pairs.len(),
                    published.len(),
                    "case {case}: every node type is reported once, got {reported_pairs:?}"
                );
                for (node_type, value) in &reported_pairs {
                    let number: i64 = value.parse().unwrap_or_else(|_| {
                        panic!("case {case}/{node_type}: expected a number, got {value:?}")
                    });
                    assert!(
                        number > 0,
                        "case {case}/{node_type}: a node type fixes a positive value, got {value}"
                    );
                }
                // The other list carries one value per parameter, so a value the
                // node type fixes is not in it.
                assert!(
                    !rows
                        .iter()
                        .any(|other| !other.node_type_specific && &other.name == parameter),
                    "case {case}: a node-type-scoped parameter carries no single value, got {}",
                    reply.body
                );
            }
        }
    }
}

#[tokio::test]
async fn a_node_type_the_offering_catalog_does_not_price_still_reports_its_value() {
    let emulator = Emulator::new();

    let priced: BTreeSet<&str> = state::OFFERING_NODE_TYPES
        .iter()
        .map(|(node_type, _)| *node_type)
        .collect();
    for (node_type, parameter, expected) in UNPRICED_NODE_TYPES {
        let family = family_of(parameter);
        let case = format!("{family}/{parameter}/{node_type}");
        assert!(
            !priced.contains(node_type),
            "case {case}: this row is about a node type the offering catalog leaves unstocked, \
             which it no longer does"
        );
        let reply = describe_ok(&emulator, &format!("default.{family}"), &[]).await;
        let row = one(&reply, &case, parameter);
        let value = row
            .node_type_values()
            .into_iter()
            .find(|(reported_type, _)| reported_type == node_type)
            .map(|(_, value)| value);
        assert_eq!(
            value.as_deref(),
            Some(expected),
            "case {case}: expected the published value {expected}, got {value:?}"
        );
    }
}

#[tokio::test]
async fn a_node_type_scoped_value_is_the_share_the_parameter_is_of_the_published_capacity() {
    let emulator = Emulator::new();

    // Both halves of the rule's derivation on node types the price list DOES
    // stock, so the shares are pinned by literals and not only by the two node
    // types this fix brought back into the list.
    for (node_type, parameter, expected) in PRICED_NODE_TYPE_SHARES {
        let family = family_of(parameter);
        let case = format!("{family}/{parameter}/{node_type}");
        let reply = describe_ok(&emulator, &format!("default.{family}"), &[]).await;
        let row = one(&reply, &case, parameter);
        let value = row
            .node_type_values()
            .into_iter()
            .find(|(reported_type, _)| reported_type == node_type)
            .map(|(_, value)| value);
        assert_eq!(
            value.as_deref(),
            Some(expected),
            "case {case}: expected the published value {expected}, got {value:?}"
        );
    }
}

#[tokio::test]
async fn the_range_a_parameter_bounds_a_setting_to_does_not_gate_what_a_node_type_fixes() {
    let emulator = Emulator::new();

    // `max_cache_memory` publishes "1-100000" as the range a customer may set it
    // in, while the capacity of the largest published node types is more
    // megabytes than that: the range bounds a SETTING, so the catalog still
    // publishes what those node types fix.
    //
    // Source for the range: `state::family_default_parameters("memcached1.6")`,
    // the published Memcached catalog this service seeds.
    let reply = describe_ok(&emulator, "default.memcached1.6", &[]).await;
    let row = one(&reply, "memcached1.6", "max_cache_memory");
    let allowed = row
        .field("AllowedValues")
        .expect("the published catalog bounds this parameter")
        .to_string();
    let terms = numeric_terms(&allowed)
        .unwrap_or_else(|| panic!("case memcached1.6: expected a numeric range, got {allowed:?}"));
    let covered = |value: &str| -> bool {
        let number: f64 = value.parse().unwrap_or_default();
        terms.iter().any(|term| term.covers(number))
    };
    let reported_pairs = row.node_type_values();
    let outside: Vec<&(String, String)> = reported_pairs
        .iter()
        .filter(|(_, value)| !covered(value))
        .collect();
    assert!(
        !outside.is_empty(),
        "case memcached1.6: the published capacity of the largest node types is above the range \
         {allowed} a setting is held to, got {reported_pairs:?}"
    );
    // The range is a real range all the same: the smaller node types sit inside
    // it, so what the rule says is that the range bounds a SETTING and not what
    // a node type fixes.
    let inside: Vec<&(String, String)> = reported_pairs
        .iter()
        .filter(|(_, value)| covered(value))
        .collect();
    assert!(
        !inside.is_empty(),
        "case memcached1.6: the published range {allowed} covers the smaller node types, got \
         {reported_pairs:?}"
    );
}
