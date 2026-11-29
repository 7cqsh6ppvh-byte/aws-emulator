// SPDX-License-Identifier: CC0-1.0

//! WHICH of the two documented blocks a cluster created without a
//! `kubernetesNetworkConfig.serviceIpv4Cidr` is assigned.
//!
//! RULE under test: "If you don't specify a block, Kubernetes assigns addresses from
//! either the `10.100.0.0/16` or `172.20.0.0/16` CIDR blocks"
//! (`smithy_query(query="shape", shape="KubernetesNetworkConfigRequest")`, member
//! `serviceIpv4Cidr`) — the member names those two blocks in that order and makes the
//! choice between them a property of neither the request nor the network the cluster is
//! placed in, so a create that named no block is assigned the FIRST of them. The VPC's
//! own address space bounds only a block a CALLER names ("Doesn't overlap with any CIDR
//! block assigned to the VPC that you selected"), which `cluster_admission_rules` drives:
//! a service range is internal to Kubernetes rather than allocated out of the VPC, so a
//! cluster the service placed is not moved onto the other block by it.
//!
//! WHICH block that is comes from the recorded answers of this service's own wire units
//! (`eks-ekscc-traj-lenient-scalar-coercion`,
//! `eks-ekscc-traj-reference-create-retry-and-delete`): `10.100.0.0/16`, on the create and
//! on the delete echo alike.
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

/// The block every cluster that named none is assigned, which is also the block the member
/// names first.
const PREFERRED_BLOCK: &str = "10.100.0.0/16";

/// The other block the member documents: a cluster carries it only because its own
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
// RULE: the block a create that named none is handed is the first of the two,
// written out literally here so the direction cannot drift.
// ---------------------------------------------------------------------------

#[test]
fn a_create_that_names_no_block_is_handed_the_preferred_one() {
    let assigned = default_service_ipv4_cidr();
    assert_eq!(
        assigned, PREFERRED_BLOCK,
        "case \"a create naming no block\": expected {PREFERRED_BLOCK}, got {assigned:?}"
    );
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
