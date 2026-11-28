// SPDX-License-Identifier: CC0-1.0

//! WHICH of the two documented blocks a cluster created without a
//! `kubernetesNetworkConfig.serviceIpv4Cidr` is assigned.
//!
//! RULE under test: "If you don't specify a block, Kubernetes assigns addresses from
//! either the `10.100.0.0/16` or `172.20.0.0/16` CIDR blocks"
//! (`smithy_query(query="shape", shape="KubernetesNetworkConfigRequest")`, member
//! `serviceIpv4Cidr`) — the member names those two blocks in that order, and the
//! constraint it states for a block a CALLER names, "Doesn't overlap with any CIDR
//! block assigned to the VPC that you selected", is what decides between them: the
//! cluster is assigned the FIRST of the two that overlaps none of its VPC's ranges,
//! so the second is reached only when the first would collide with that VPC.
//!
//! `cluster_plane_reported_members.rs` asserts the same choice through the service's
//! own ordering constant, which holds whichever way that constant is written; this
//! suite pins the two blocks, and the DIRECTION of the preference between them, to
//! the LITERAL values the member documents, so the block a cluster is handed is the
//! documented one and not merely one of the pair. The row set spanning the ways a
//! VPC range can collide with a block stays there, in one place.
//!
//! The end-to-end half drives the choice through the three calls that report a
//! cluster's network — the create that settles it, the describe that reads the record
//! back, and the delete that projects the record one last time — because the block is
//! stored on the cluster, not recomputed per response. No VPC range rules anything out
//! here (this crate mounts no Amazon EC2), which is exactly the case the preference
//! decides; the half where a VPC's ranges do rule a block out is
//! `core/router/tests/all/eks_cluster_default_service_cidr.rs`.
//!
//! The wire harness (`Answer`, `emulator`) is the shared one in `tests/all/wire.rs`;
//! the cluster drivers are `cluster_lifecycle`'s.

use service_com_amazonaws_eks_awswesleyfrontend::state::{
    default_service_ipv4_cidr, SERVICE_IPV4_CIDR_BLOCKS,
};

use crate::cluster_lifecycle::{create, delete, describe, minimal_request};
use crate::wire::emulator;

/// The block the member documents first, and the one a cluster whose VPC leaves it
/// free is assigned.
const PREFERRED_BLOCK: &str = "10.100.0.0/16";

/// The other block the member documents: what a cluster gets when
/// [`PREFERRED_BLOCK`] overlaps a range of the VPC it is created in.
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
// RULE: the assigned block is the first of the two that overlaps none of the
// VPC's ranges — so the fallback is reached only on a collision with the
// preferred one.
// ---------------------------------------------------------------------------

#[test]
fn the_fallback_block_is_assigned_only_when_the_preferred_one_overlaps_the_vpc() {
    // These rows carry the DIRECTION of the preference, each expected block written
    // out literally: which of the two a VPC's ranges collide with decides, and a
    // collision with the fallback alone leaves the preferred block standing. How a
    // range can collide (equal to a block, containing it, contained in it, the second
    // of several ranges, a value that is no block at all) is spanned by the row set in
    // `cluster_plane_reported_members.rs`, which is kept in terms of the service's own
    // ordering rather than repeated here.
    let rows: Vec<(&str, Vec<String>, &str)> = vec![
        ("a VPC nothing reported a range for", vec![], PREFERRED_BLOCK),
        (
            "a VPC in another private range altogether",
            vec!["192.168.0.0/16".to_string()],
            PREFERRED_BLOCK,
        ),
        (
            "a VPC that collides with the fallback block only",
            vec!["172.20.0.0/16".to_string()],
            PREFERRED_BLOCK,
        ),
        (
            "a VPC that collides with the preferred block only",
            vec!["10.100.0.0/16".to_string()],
            FALLBACK_BLOCK,
        ),
        (
            "ranges that collide with both blocks, where there is no third to assign",
            vec!["10.0.0.0/8".to_string(), "172.16.0.0/12".to_string()],
            PREFERRED_BLOCK,
        ),
    ];

    for (case, vpc_cidr_blocks, expected) in rows {
        let assigned = default_service_ipv4_cidr(&vpc_cidr_blocks);
        assert_eq!(
            assigned, expected,
            "case {case:?}: expected {expected} for the VPC ranges {vpc_cidr_blocks:?}, got \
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
    // and carrying an unrelated sibling member.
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
