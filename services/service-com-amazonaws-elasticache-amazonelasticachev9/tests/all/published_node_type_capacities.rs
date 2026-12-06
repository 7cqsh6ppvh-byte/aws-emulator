// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests binding the cache node types a node-type-scoped parameter
//! reports to the node types this service PUBLISHES.
//!
//! The rule under test: the node types a parameter whose value the cache node
//! type fixes reports a value for are every one the service's published
//! node-type catalogue names — every family of
//! `catalogue::NODE_TYPE_FAMILIES`, which `CacheNodeType`'s own documentation
//! is transcribed into and which every operation that persists a node type is
//! validated against, in both generations, at each size that family names — and
//! each value is that node type's published capacity or the share of it the
//! parameter is. So a node type a request may persist is one a parameter read
//! reports the capacity of: the two published lists cannot name different node
//! types, and the capacity table cannot agree with itself about a shorter
//! inventory. The data-tiering family is the catalogue's one exception — it is
//! published through a member of its own (`DataTieringEnabled`) rather than
//! among the families a cluster is created and scaled across — so it is not
//! among the node types a family's catalog reports.
//!
//! The coverage of that list across the families, groups and scoped parameters
//! is [`crate::node_type_scoped_parameter_inventory`], whose
//! `published_node_types` this suite shares: what is asserted HERE is the
//! identity of the two published lists, the derivation on node types across the
//! catalogue's families and sizes, and the ordering invariant over the whole
//! catalogue.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts, reusing the harness in [`crate::harness`] and the response
//! scanners in [`crate::describe_cache_parameters`]; only the HTTP status and
//! the XML body are inspected, so an answer that was not computed from the
//! persisted catalog cannot pass.

use std::collections::BTreeSet;

use service_com_amazonaws_elasticache_amazonelasticachev9::ops::list_allowed_node_type_modifications as catalogue;

use crate::describe_cache_parameters::{describe_ok, one, reported};
use crate::harness::{params, Emulator, Reply};
use crate::node_type_scoped_parameter_inventory::published_node_types;

/// One expected value, as `(family, parameter, node type, value)`.
///
/// Source: the node type's published capacity (`state::NODE_TYPE_CAPACITIES`,
/// the per-node-type memory the ElastiCache node-type-specific parameter tables
/// publish) and the share each parameter is of it — `maxmemory` the whole
/// capacity in bytes, `max_cache_memory` the same capacity in mebibytes, the
/// replication output-buffer limit a tenth of it, the client output buffers a
/// twentieth, `num_threads` one per vCPU. The rows spread over the families and
/// sizes the catalogue names — the previous generations (C1, M1, M2, M3, R3,
/// T1), the largest sizes of the current ones (M5, R5, M6g, R7g) and a
/// burstable size — so the node type a recorded call happens to quote is one
/// row of many rather than the whole table.
const PUBLISHED_VALUES: [(&str, &str, &str, &str); 12] = [
    ("redis7", "maxmemory", "cache.t1.micro", "142606336"),
    ("redis7", "maxmemory", "cache.m1.large", "7025459200"),
    ("redis7", "maxmemory", "cache.m2.4xlarge", "70883737600"),
    ("redis7", "maxmemory", "cache.r3.4xlarge", "126458265600"),
    ("redis7", "maxmemory", "cache.r5.24xlarge", "683856963174"),
    ("redis7", "maxmemory", "cache.r7g.8xlarge", "227636150272"),
    (
        "redis7",
        "client-output-buffer-limit-replica-hard-limit",
        "cache.m6g.16xlarge",
        "22575769190",
    ),
    (
        "redis7",
        "maxmemory-clients",
        "cache.t2.medium",
        "173067469",
    ),
    (
        "memcached1.6",
        "max_cache_memory",
        "cache.m3.2xlarge",
        "28600",
    ),
    (
        "memcached1.6",
        "max_cache_memory",
        "cache.m5.24xlarge",
        "321865",
    ),
    ("memcached1.4", "num_threads", "cache.c1.xlarge", "8"),
    ("memcached1.4", "num_threads", "cache.m1.medium", "1"),
];

/// Ask for the engine defaults of `family`, the other read that carries a
/// `CacheNodeTypeSpecificParameters` list.
async fn describe_defaults(emulator: &Emulator, family: &str) -> Reply {
    let reply = emulator
        .call(
            "DescribeEngineDefaultParameters",
            &params(&[
                ("CacheParameterGroupFamily", family),
                ("MaxRecords", "100"),
            ]),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {family}: DescribeEngineDefaultParameters must succeed, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// Every node type the node-type-scoped rows of `reply` report a value for.
fn reported_node_types(reply: &Reply, case: &str) -> BTreeSet<String> {
    let rows: Vec<_> = reported(reply)
        .into_iter()
        .filter(|row| row.node_type_specific)
        .collect();
    assert!(
        !rows.is_empty(),
        "case {case}: a published family reports the parameters its node type fixes, got {}",
        reply.body
    );
    rows.iter()
        .flat_map(|row| {
            row.node_type_values()
                .into_iter()
                .map(|(node_type, _)| node_type)
        })
        .collect()
}

#[tokio::test]
async fn the_node_types_a_parameter_read_reports_are_the_ones_the_catalogue_publishes() {
    let emulator = Emulator::new();
    let published = published_node_types();
    assert!(
        published.len() > 70,
        "the published catalogue holds every family the documentation names, got {} names",
        published.len()
    );

    // Both reads that carry the list, on both engine catalogs: a group's
    // effective parameters and the engine defaults of a family.
    let group = describe_ok(&emulator, "default.redis7", &[("MaxRecords", "100")]).await;
    let defaults = describe_defaults(&emulator, "memcached1.6").await;
    for (case, reply) in [
        ("default.redis7", &group),
        ("memcached1.6 engine defaults", &defaults),
    ] {
        let reported_types = reported_node_types(reply, case);
        assert_eq!(
            reported_types, published,
            "case {case}: the reported node types are the published catalogue's"
        );
        for node_type in &reported_types {
            assert!(
                catalogue::is_published_node_type(node_type),
                "case {case}/{node_type}: a reported node type is one a request may persist"
            );
        }
    }
}

#[tokio::test]
async fn a_node_type_reports_the_published_capacity_or_the_share_the_parameter_is_of_it() {
    let emulator = Emulator::new();

    for (family, parameter, node_type, expected) in PUBLISHED_VALUES {
        let case = format!("{family}/{parameter}/{node_type}");
        let reply = describe_ok(
            &emulator,
            &format!("default.{family}"),
            &[("MaxRecords", "100")],
        )
        .await;
        let row = one(&reply, &case, parameter);
        assert!(
            row.node_type_specific,
            "case {case}: a value the node type fixes is reported in the node-type-specific \
             list, got {row:?}"
        );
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
async fn the_value_rises_with_the_node_size_inside_every_published_family() {
    let emulator = Emulator::new();

    // The invariant over the WHOLE catalogue rather than a sample of it: inside
    // one node type family a bigger size never reports less than a smaller one,
    // so the values keep the ordering a caller picks a node type for. Read on
    // both engine catalogs, through the parameter each publishes for the node's
    // whole capacity.
    for (family, parameter) in [("redis7", "maxmemory"), ("memcached1.6", "max_cache_memory")] {
        let reply = describe_ok(
            &emulator,
            &format!("default.{family}"),
            &[("MaxRecords", "100")],
        )
        .await;
        let row = one(&reply, family, parameter);
        let pairs = row.node_type_values();
        for node_family in catalogue::NODE_TYPE_FAMILIES {
            let mut ladder: Vec<(u32, i64)> = Vec::new();
            for size in node_family.sizes {
                let name = format!("{}.{size}", node_family.prefix);
                let case = format!("{family}/{parameter}/{name}");
                let rank = catalogue::node_type_size_rank(&name)
                    .unwrap_or_else(|| panic!("case {case}: the catalogue names this size"));
                let (_, value) = pairs
                    .iter()
                    .find(|(node_type, _)| *node_type == name)
                    .unwrap_or_else(|| panic!("case {case}: expected a value, got {pairs:?}"));
                let number: i64 = value
                    .parse()
                    .unwrap_or_else(|_| panic!("case {case}: expected a number, got {value:?}"));
                ladder.push((rank, number));
            }
            ladder.sort_by_key(|(rank, _)| *rank);
            for pair in ladder.windows(2) {
                let (smaller_rank, smaller) = pair[0];
                let (bigger_rank, bigger) = pair[1];
                assert!(
                    smaller < bigger,
                    "case {family}/{parameter}/{}: the value must rise with the node size, got \
                     {smaller} at rank {smaller_rank} and {bigger} at rank {bigger_rank}",
                    node_family.prefix
                );
            }
        }
    }
}
