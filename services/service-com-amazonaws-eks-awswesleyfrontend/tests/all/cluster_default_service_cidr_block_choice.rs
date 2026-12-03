// SPDX-License-Identifier: CC0-1.0

//! WHICH of the two documented blocks a cluster created without a
//! `kubernetesNetworkConfig.serviceIpv4Cidr` is assigned.
//!
//! RULE under test: "If you don't specify a block, Kubernetes assigns addresses from
//! either the `10.100.0.0/16` or `172.20.0.0/16` CIDR blocks" and such a block "doesn't
//! overlap with any CIDR block assigned to the VPC that you selected"
//! (`smithy_query(query="shape", shape="KubernetesNetworkConfigRequest")`, member
//! `serviceIpv4Cidr`) — the member names those two blocks in that order, and they sit in
//! different RFC 1918 private ranges, so the block a create that named none is assigned is
//! the FIRST of them whose private range the cluster's VPC does not draw from. A VPC whose
//! ranges this emulator can read nothing about leaves the choice open, which is the
//! preferred block.
//!
//! This suite drives the half that needs no VPC: the rule over a table of VPC address
//! spaces, and the end-to-end calls of an emulator with no Amazon EC2 beside it — where a
//! cluster's subnets resolve to no VPC at all, so nothing is known about its address space
//! and every such cluster is assigned the preferred block. The END-TO-END choice over a
//! real VPC is `core/router/tests/all/eks_cluster_default_service_cidr.rs`, which is where
//! a VPC can be created at all.
//!
//! `cluster_plane_reported_members.rs` asserts the member every call that reports a cluster
//! carries; this suite pins the two blocks, and WHICH of them a create is handed, to the
//! LITERAL values the member documents, so the block a cluster gets is the documented one
//! and not merely one of the pair.
//!
//! The end-to-end half drives the choice through the three calls that report a cluster's
//! network — the create that settles it, the describe that reads the record back, and the
//! delete that projects the record one last time — because the block is stored on the
//! cluster, not recomputed per response.
//!
//! The wire harness (`Answer`, `emulator`) is the shared one in `tests/all/wire.rs`;
//! the cluster drivers are `cluster_lifecycle`'s.

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    default_service_ipv4_cidr, SERVICE_IPV4_CIDR_BLOCKS,
};

use crate::cluster_lifecycle::{create, delete, describe, minimal_request};
use crate::wire::emulator;

/// The block a cluster whose VPC draws from no `10.0.0.0/8` range is assigned, which is
/// also the block the member names first.
const PREFERRED_BLOCK: &str = "10.100.0.0/16";

/// The other block the member documents: the one a cluster is assigned when its VPC draws
/// from the preferred block's own private range, and the one a cluster carries when its
/// request named it.
const FALLBACK_BLOCK: &str = "172.20.0.0/16";

// ---------------------------------------------------------------------------
// RULE: the service offers exactly the two blocks the member documents, in the
// order it names them.
// ---------------------------------------------------------------------------

#[test]
fn the_offered_blocks_are_the_two_documented_ones_preferred_first() {
    let documented = [PREFERRED_BLOCK, FALLBACK_BLOCK];
    assert_eq!(
        SERVICE_IPV4_CIDR_BLOCKS,
        documented.as_slice(),
        "case \"the documented pair\": the assignable blocks must be {documented:?} with the \
         preferred one first, got {SERVICE_IPV4_CIDR_BLOCKS:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: the block a create that named none is handed is the documented one whose
// private range the VPC does not draw from.
// ---------------------------------------------------------------------------

#[test]
fn the_assigned_block_avoids_the_private_range_the_vpc_draws_from() {
    // (case, the VPC's associated CIDR blocks, the block such a cluster is assigned) —
    // the rows differ along which private range the VPC draws from, how many ranges it
    // has, how wide they are, and whether anything is known about them at all. The three
    // private ranges are the member's own
    // (`smithy_query(query="shape", shape="KubernetesNetworkConfigRequest")`: "within one
    // of the following private IP address blocks: 10.0.0.0/8, 172.16.0.0/12, or
    // 192.168.0.0/16").
    let rows: &[(&str, &[&str], &str)] = &[
        ("a VPC nothing is known about", &[], PREFERRED_BLOCK),
        ("the default VPC's range", &["172.31.0.0/16"], PREFERRED_BLOCK),
        ("a VPC that IS the other block", &["172.20.0.0/16"], PREFERRED_BLOCK),
        ("a VPC at the edge of the /12", &["172.16.0.0/16"], PREFERRED_BLOCK),
        ("a VPC in the third private range", &["192.168.0.0/16"], PREFERRED_BLOCK),
        ("a VPC in the ten range", &["10.0.0.0/16"], FALLBACK_BLOCK),
        ("a VPC that IS the preferred block", &["10.100.0.0/16"], FALLBACK_BLOCK),
        ("a narrow VPC inside the preferred block", &["10.100.8.0/22"], FALLBACK_BLOCK),
        ("a VPC at the top of the ten range", &["10.255.0.0/16"], FALLBACK_BLOCK),
        (
            "a VPC whose SECOND range is in the ten one",
            &["192.168.0.0/16", "10.7.0.0/16"],
            FALLBACK_BLOCK,
        ),
        (
            "a VPC drawing from both ranges, which excludes both blocks",
            &["10.4.0.0/16", "172.19.0.0/16"],
            PREFERRED_BLOCK,
        ),
        (
            "a range outside every private one",
            &["203.0.113.0/24"],
            PREFERRED_BLOCK,
        ),
        ("a value that is no block at all", &["not-a-cidr"], PREFERRED_BLOCK),
    ];
    for (case, vpc_cidr_blocks, expected) in rows {
        let blocks: Vec<String> = vpc_cidr_blocks.iter().map(|&b| b.to_string()).collect();
        let assigned = default_service_ipv4_cidr(&blocks);
        assert_eq!(
            assigned, *expected,
            "case {case:?}: a VPC with {vpc_cidr_blocks:?} must be assigned {expected}, got \
             {assigned:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: the block is settled on the STORED cluster, so every call that reports
// that cluster's network reports the one block it was assigned.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_read_of_a_cluster_reports_the_block_its_create_assigned() {
    let router = emulator();

    // (case, the `kubernetesNetworkConfig` the create carries) — the rows differ
    // along the shapes a request can take while still naming NO block: the member
    // absent entirely, present but empty, carrying the IP family the block is for,
    // and carrying an unrelated sibling member. No Amazon EC2 is mounted beside this
    // service, so these clusters' subnets resolve to no VPC and the choice is open.
    let rows: Vec<(&str, serde_json::Value)> = vec![
        ("no kubernetesNetworkConfig at all", serde_json::Value::Null),
        ("an empty kubernetesNetworkConfig", serde_json::json!({})),
        ("the ipv4 family and no block", serde_json::json!({ "ipFamily": "ipv4" })),
        (
            "a sibling member and no block",
            serde_json::json!({ "elasticLoadBalancing": { "enabled": false } }),
        ),
    ];

    for (index, (case, network)) in rows.iter().enumerate() {
        let name = format!("default-block-{index}");
        let mut body = minimal_request(&name);
        if !network.is_null() {
            body["kubernetesNetworkConfig"] = network.clone();
        }

        let created = create(&router, &body).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the create must be served, got {created:?} ({})",
            created.message()
        );
        let expected = serde_json::json!(PREFERRED_BLOCK);
        for (call, reported) in [
            (
                "CreateCluster",
                created.cluster()["kubernetesNetworkConfig"]["serviceIpv4Cidr"].clone(),
            ),
            (
                "DescribeCluster",
                describe(&router, &name).await.cluster()["kubernetesNetworkConfig"]
                    ["serviceIpv4Cidr"]
                    .clone(),
            ),
            (
                "DeleteCluster",
                delete(&router, &name).await.cluster()["kubernetesNetworkConfig"]
                    ["serviceIpv4Cidr"]
                    .clone(),
            ),
        ] {
            assert_eq!(
                reported, expected,
                "case {case:?}: {call} must report {expected:?}, got {reported:?}"
            );
        }
    }
}
