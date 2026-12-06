// SPDX-License-Identifier: CC0-1.0

//! What an AVAILABLE cache holds against a client tearing its network down.
//!
//! RULE: while a cache occupies a subnet of the account, every resource its placement rests on
//! is held: the cache subnet group it is placed in is the modelled `CacheSubnetGroupInUse`
//! refusal, the subnet its node sits in and the VPC and security group that subnet belongs to
//! are Amazon EC2's `DependencyViolation`, and a member cluster of a replication group is not a
//! cluster `DeleteCacheCluster` may take. So a client has to take the cache down first, and the
//! refusals say which resource is still held rather than letting a teardown half-succeed.
//!
//! The estate, the plumbing and the readers are
//! [`crate::ec2_elasticache_cache_subnet_group_pins_its_occupied_subnets`]'s: that suite asserts
//! the other half of the same pinning — the group's own membership cannot be modified off a
//! subnet a node occupies — so both halves read the placement out of the one harness and cannot
//! drift apart.
//!
//! The rows differ along which resource of the estate the teardown reaches for; each one is
//! answered while the SAME group is available, and each refusal leaves the resource there.

use std::time::Instant;

use crate::ec2_elasticache_cache_subnet_group_pins_its_occupied_subnets::{
    cache_interface_subnets, create_subnet_group, ec2_call, ec2_vpc, elasticache, emulator,
    NODE_TYPE, SETTLE_DEADLINE,
};
use crate::query_wire::element;

/// How often this suite looks again while it waits for something the CLOCK owes. Generous, and
/// bounded by a CONDITION rather than by a fixed time, so what it asserts does not depend on how
/// fast or how loaded the host is.
use crate::ec2_elasticache_cache_subnet_group_pins_its_occupied_subnets::LOOK_AGAIN_AFTER;

/// One row of the ElastiCache table: what the teardown reaches for, the operation it reaches
/// with, the form members naming it and the `awsQuery` error code that must refuse it.
type CacheRow<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], &'a str);

#[tokio::test]
async fn an_available_replication_group_holds_the_network_its_node_occupies() {
    let case = "an available one-node replication group in a two-subnet placement";
    let router = emulator();
    let vpc = ec2_vpc(&router, 78, &["us-east-1a", "us-east-1b"]).await;
    let group = "held-network-subnets";
    let replication_group = "held-network-rg";
    create_subnet_group(&router, case, group, &vpc.subnets).await;
    // A security group of the client's OWN, so the row about the group guarding the node is
    // about a group a client may delete at all: the VPC's default group is one EC2 removes
    // only with its VPC.
    let security_group = {
        let minted = ec2_call(
            &router,
            "CreateSecurityGroup",
            &[
                ("GroupName", "held-network-guard"),
                ("GroupDescription", "the group guarding a cache of this suite"),
                ("VpcId", vpc.id.as_str()),
            ],
        )
        .await;
        assert_eq!(
            minted.status, 200,
            "case {case:?}: the security group must be minted, got {} with {}",
            minted.status, minted.body
        );
        element(&minted.body, "groupId")
    };

    let created = elasticache(
        &router,
        "CreateReplicationGroup",
        &[
            ("ReplicationGroupId", replication_group),
            ("ReplicationGroupDescription", "a cache holding its network"),
            ("Engine", "valkey"),
            ("CacheNodeType", NODE_TYPE),
            ("NumCacheClusters", "1"),
            ("CacheSubnetGroupName", group),
            (
                "SecurityGroupIds.SecurityGroupId.1",
                security_group.as_str(),
            ),
        ],
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the replication group must be created, got {} with {}",
        created.status, created.body
    );

    // The node's interface is what occupies a subnet, so the suite waits for THAT condition
    // and then asks the teardown questions against the subnet EC2 reports it in.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let occupied = loop {
        let placed = cache_interface_subnets(&router, &vpc.id).await;
        if let [subnet] = placed.as_slice() {
            break subnet.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the node's interface must stand in one subnet of the VPC; EC2 \
             reports {placed:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    };
    let member = format!("{replication_group}-001");

    // THE RULE, one row per resource the placement rests on.
    let elasticache_rows: [CacheRow<'_>; 2] = [
        (
            "the cache subnet group the node is placed in",
            "DeleteCacheSubnetGroup",
            &[("CacheSubnetGroupName", group)],
            "CacheSubnetGroupInUse",
        ),
        (
            "the member cluster the group owns",
            "DeleteCacheCluster",
            &[("CacheClusterId", member.as_str())],
            "InvalidCacheClusterState",
        ),
    ];
    for (what, action, members, code) in elasticache_rows {
        let refused = elasticache(&router, action, members).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, code),
            "case {case:?}: {action} of {what} must be the {code} refusal, got {} with {}",
            refused.status,
            refused.body
        );
    }
    let ec2_rows: [(&str, &str, &str, &str); 3] = [
        (
            "the subnet the node sits in",
            "DeleteSubnet",
            "SubnetId",
            occupied.as_str(),
        ),
        (
            "the VPC that subnet belongs to",
            "DeleteVpc",
            "VpcId",
            vpc.id.as_str(),
        ),
        (
            "the security group guarding the node",
            "DeleteSecurityGroup",
            "GroupId",
            security_group.as_str(),
        ),
    ];
    for (what, action, member_name, value) in ec2_rows {
        let refused = ec2_call(&router, action, &[(member_name, value)]).await;
        assert_eq!(
            (refused.status, refused.error_code().as_str()),
            (400, "DependencyViolation"),
            "case {case:?}: {action} of {what} must be the DependencyViolation refusal, got {} \
             with {}",
            refused.status,
            refused.body
        );
    }

    // Each refusal left the resource where it was: the group still reads, and so do the subnet
    // and the VPC EC2 holds.
    let still_there = elasticache(
        &router,
        "DescribeCacheSubnetGroups",
        &[("CacheSubnetGroupName", group)],
    )
    .await;
    assert_eq!(
        still_there.status, 200,
        "case {case:?}: the refused cache subnet group must still be there, got {} with {}",
        still_there.status, still_there.body
    );
    let subnets = ec2_call(&router, "DescribeSubnets", &[("SubnetId.1", &occupied)]).await;
    assert_eq!(
        subnets.status, 200,
        "case {case:?}: the refused subnet must still be there, got {} with {}",
        subnets.status, subnets.body
    );
    let vpcs = ec2_call(&router, "DescribeVpcs", &[("VpcId.1", &vpc.id)]).await;
    assert_eq!(
        vpcs.status, 200,
        "case {case:?}: the refused VPC must still be there, got {} with {}",
        vpcs.status, vpcs.body
    );
}
