// SPDX-License-Identifier: CC0-1.0

//! End-to-end test for the two published cache-node-type catalogs agreeing.
//!
//! The rule under test: every cache node type the reserved-cache-node offering
//! catalog prices carries a published capacity, so a node type a client can
//! reserve is one it can also read the node-type-scoped parameters of. The
//! converse does NOT hold and is not asserted here: the price list stocks a
//! subset of the published node types and does not decide which of them have
//! parameters, which is [`crate::node_type_scoped_parameter_inventory`].
//!
//! Both lists are read through the wire catalogs that publish them — the
//! offering catalog through `DescribeReservedCacheNodesOfferings`, the
//! node-type-scoped values through `DescribeCacheParameters` — so a price list
//! that drifts onto a node type the parameter catalog knows nothing about fails
//! here instead of being served to a client as a node type with no parameters.

use std::collections::BTreeSet;

use crate::describe_cache_parameters::{describe_ok, reported};
use crate::harness::{params, Emulator};

#[tokio::test]
async fn every_priced_node_type_is_a_node_type_the_parameter_catalog_publishes() {
    let emulator = Emulator::new();

    // The node types a node-type-scoped parameter reports, read off the wire.
    let reply = describe_ok(&emulator, "default.redis7", &[("MaxRecords", "100")]).await;
    let published: BTreeSet<String> = reported(&reply)
        .iter()
        .filter(|row| row.node_type_specific)
        .flat_map(|row| {
            row.node_type_values()
                .into_iter()
                .map(|(node_type, _)| node_type)
        })
        .collect();
    assert!(
        !published.is_empty(),
        "case redis7: the catalog publishes node-type-scoped values, got {}",
        reply.body
    );

    let offerings = emulator
        .call(
            "DescribeReservedCacheNodesOfferings",
            &params(&[("MaxRecords", "100")]),
        )
        .await;
    assert_eq!(
        offerings.status, 200,
        "case offerings: must succeed, got {} {}",
        offerings.status, offerings.body
    );
    let priced: BTreeSet<String> = offerings
        .all("ReservedCacheNodesOffering/CacheNodeType")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert!(
        !priced.is_empty(),
        "case offerings: the catalog prices node types, got {}",
        offerings.body
    );
    let unpublished: Vec<&String> = priced
        .iter()
        .filter(|node_type| !published.contains(*node_type))
        .collect();
    assert!(
        unpublished.is_empty(),
        "case offerings: every priced node type must carry a published capacity, got \
         {unpublished:?}"
    );
}
