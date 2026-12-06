// SPDX-License-Identifier: CC0-1.0

//! The in-transit encryption MODE a cache resource resolves to, and the network
//! family it resolves to beside it.
//!
//! `ReplicationGroup$TransitEncryptionMode` and `CacheCluster$TransitEncryptionMode`
//! are part of the resource's state rather than request-only settings
//! (`smithy_query(query="shape",shape="ReplicationGroup")`): a resource that
//! encrypts in transit reports which of `TransitEncryptionMode`'s two values
//! (`smithy_query(query="shape",shape="TransitEncryptionMode")`: `preferred |
//! required`) it runs, so a client knows whether it may still connect in clear
//! text, and a resource that does not encrypt in transit reports none.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts; the tables span the axes the rule generalises over (whether
//! encryption is on, whether the request named a mode, the engine, the resource
//! kind, the shard and replica counts).

use crate::harness::{
    params, poll_replication_group_available, poll_until, Emulator, Reply, REGION, TEST_NODE_TYPE,
};

/// One replication-group row: the case name, the group id, the form pairs sent
/// beside the id, the mode the settled group must report, and its member
/// clusters.
struct GroupCase {
    case: &'static str,
    id: &'static str,
    extra: &'static [(&'static str, &'static str)],
    mode: Option<&'static str>,
    members: &'static [&'static str],
}

/// The network family a request that named none resolves to, which is the first
/// of `NetworkType`'s values
/// (`smithy_query(query="shape",shape="NetworkType")`: `ipv4 | ipv6 |
/// dual_stack`) and the only one reachable without an IPv6-capable subnet.
const RESOLVED_NETWORK_TYPE: &str = "ipv4";

/// Create one replication group with `ReplicationGroupId`, a description, a node
/// type and whatever else `extra` names.
async fn create_group(emulator: &Emulator, id: &str, extra: &[(&str, &str)]) -> Reply {
    let mut pairs = params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "an emulated replication group"),
        ("CacheNodeType", TEST_NODE_TYPE),
    ]);
    pairs.extend(params(extra));
    emulator.call("CreateReplicationGroup", &pairs).await
}

/// Describe one member cluster by id, asserting the read itself succeeded.
async fn describe_member(emulator: &Emulator, case: &str, id: &str) -> Reply {
    let reply = emulator
        .call("DescribeCacheClusters", &params(&[("CacheClusterId", id)]))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the member cluster {id} must be described, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// Assert `reply` reports `expected` for the in-transit encryption mode at
/// `path`, naming the case and the actual value.
fn assert_mode(case: &str, source: &str, reply: &Reply, path: &str, expected: Option<&str>) {
    assert_eq!(
        reply.text(path),
        expected,
        "case {case:?}: {source} must report {path} as {expected:?}, got {:?}",
        reply.text(path)
    );
}

#[tokio::test]
async fn a_replication_group_reports_the_in_transit_encryption_mode_it_resolved() {
    // The axis: whether in-transit encryption is on at all, whether the request
    // named a mode, the engine, and how many shards and replicas the group holds
    // — the recorded case (encryption on, no mode named) is one row.
    let cases = [
        GroupCase {
            case: "no in-transit encryption asked for",
            id: "mode-off-rg",
            extra: &[],
            mode: None,
            members: &["mode-off-rg-001"],
        },
        GroupCase {
            case: "in-transit encryption explicitly off",
            id: "mode-false-rg",
            extra: &[("TransitEncryptionEnabled", "false")],
            mode: None,
            members: &["mode-false-rg-001"],
        },
        GroupCase {
            case: "in-transit encryption on with no mode named",
            id: "mode-default-rg",
            extra: &[("TransitEncryptionEnabled", "true")],
            mode: Some("required"),
            members: &["mode-default-rg-001"],
        },
        GroupCase {
            case: "in-transit encryption on with the migration mode named",
            id: "mode-preferred-rg",
            extra: &[
                ("TransitEncryptionEnabled", "true"),
                ("TransitEncryptionMode", "preferred"),
            ],
            mode: Some("preferred"),
            members: &["mode-preferred-rg-001"],
        },
        GroupCase {
            case: "in-transit encryption on, another engine and a replica",
            id: "mode-valkey-rg",
            extra: &[
                ("Engine", "valkey"),
                ("TransitEncryptionEnabled", "true"),
                ("NumCacheClusters", "2"),
            ],
            mode: Some("required"),
            members: &["mode-valkey-rg-001", "mode-valkey-rg-002"],
        },
        GroupCase {
            case: "in-transit encryption on and the keyspace partitioned",
            id: "mode-sharded-rg",
            extra: &[
                ("TransitEncryptionEnabled", "true"),
                ("NumNodeGroups", "2"),
                ("ReplicasPerNodeGroup", "0"),
            ],
            mode: Some("required"),
            members: &["mode-sharded-rg-0001-001", "mode-sharded-rg-0002-001"],
        },
    ];

    let emulator = Emulator::new();
    for case in &cases {
        let created = create_group(&emulator, case.id, case.extra).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: the create must answer 200, got {} {}",
            case.case, created.status, created.body
        );
        // The mode is resolved AT CREATE, so the answer that reports the group
        // `creating` already carries it.
        assert_mode(
            case.case,
            "the create",
            &created,
            "ReplicationGroup/TransitEncryptionMode",
            case.mode,
        );
    }

    for case in &cases {
        // Only the clock carries a created group to `available`, so this looks
        // again until it is there rather than waiting a span.
        let settled = poll_replication_group_available(&emulator, case.case, case.id).await;
        assert_mode(
            case.case,
            "a later describe of the settled group",
            &settled,
            "ReplicationGroup/TransitEncryptionMode",
            case.mode,
        );
        // The other setting the service resolves for a group whose request named
        // none: the network family it runs on.
        assert_eq!(
            settled.text("ReplicationGroup/NetworkType"),
            Some(RESOLVED_NETWORK_TYPE),
            "case {:?}: the settled group must report the resolved network type, got {:?}",
            case.case,
            settled.text("ReplicationGroup/NetworkType")
        );
        // A member cluster carries the group's settings, so the mode is the same
        // one read through the cluster's own projection.
        for member in case.members {
            let described = describe_member(&emulator, case.case, member).await;
            assert_mode(
                case.case,
                "the member cluster",
                &described,
                "CacheCluster/TransitEncryptionMode",
                case.mode,
            );
        }
    }
}

/// One standalone-cluster row: the case name, the cluster id, the form pairs
/// sent beside the id, and the mode the cluster must report.
type ClusterCase = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
);

#[tokio::test]
async fn a_standalone_cache_cluster_reports_the_mode_the_service_resolved() {
    // `CreateCacheCluster` has no member for the mode at all, so whatever a
    // cluster that encrypts in transit reports is resolved by the service. The
    // axis: whether encryption is on, and the port the cluster runs on.
    let cases: [ClusterCase; 3] = [
        ("no in-transit encryption asked for", "mode-plain-cc", &[], None),
        (
            "in-transit encryption explicitly off",
            "mode-off-cc",
            &[("TransitEncryptionEnabled", "false"), ("Port", "6380")],
            None,
        ),
        (
            "in-transit encryption on",
            "mode-on-cc",
            &[("TransitEncryptionEnabled", "true")],
            Some("required"),
        ),
    ];

    let emulator = Emulator::new();
    for (case, id, extra, mode) in cases {
        let mut pairs = params(&[("Engine", "redis"), ("NumCacheNodes", "1")]);
        pairs.extend(params(extra));
        let request = {
            let mut request = crate::harness::cluster_create_params(id, &[]);
            request.extend(pairs);
            request
        };
        let created = emulator.call("CreateCacheCluster", &request).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the create must answer 200, got {} {}",
            created.status, created.body
        );
        assert_mode(
            case,
            "the create",
            &created,
            "CacheCluster/TransitEncryptionMode",
            mode,
        );
        let settled = poll_until(
            &emulator,
            REGION,
            case,
            &format!("the cluster {id} settling at available"),
            "DescribeCacheClusters",
            &params(&[("CacheClusterId", id)]),
            |reply| reply.text("CacheClusterStatus") == Some("available"),
        )
        .await;
        assert_mode(
            case,
            "a later describe of the settled cluster",
            &settled,
            "CacheCluster/TransitEncryptionMode",
            mode,
        );
    }
}

#[tokio::test]
async fn the_mode_follows_the_setting_a_modify_leaves_the_group_with() {
    let emulator = Emulator::new();
    let id = "mode-modify-rg";
    let case = "a modify that moves the in-transit encryption setting";
    let created = create_group(&emulator, id, &[("TransitEncryptionEnabled", "true")]).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the create must answer 200, got {} {}",
        created.status, created.body
    );
    poll_replication_group_available(&emulator, case, id).await;

    // Step one of the documented client migration: both encrypted and
    // unencrypted connections are allowed, so the group reports `preferred`.
    let migrating = emulator
        .call(
            "ModifyReplicationGroup",
            &params(&[
                ("ReplicationGroupId", id),
                ("TransitEncryptionMode", "preferred"),
                ("ApplyImmediately", "true"),
            ]),
        )
        .await;
    assert_eq!(
        migrating.status, 200,
        "case {case:?}: the modify must answer 200, got {} {}",
        migrating.status, migrating.body
    );
    assert_mode(
        case,
        "the modify",
        &migrating,
        "ReplicationGroup/TransitEncryptionMode",
        Some("preferred"),
    );
    let settled = poll_replication_group_available(&emulator, case, id).await;
    assert_mode(
        case,
        "a later describe",
        &settled,
        "ReplicationGroup/TransitEncryptionMode",
        Some("preferred"),
    );

    // Turning in-transit encryption off leaves nothing for a mode to describe.
    let plain = emulator
        .call(
            "ModifyReplicationGroup",
            &params(&[
                ("ReplicationGroupId", id),
                ("TransitEncryptionEnabled", "false"),
                ("ApplyImmediately", "true"),
            ]),
        )
        .await;
    assert_eq!(
        plain.status, 200,
        "case {case:?}: disabling in-transit encryption must answer 200, got {} {}",
        plain.status, plain.body
    );
    assert_mode(
        case,
        "the modify that disabled encryption",
        &plain,
        "ReplicationGroup/TransitEncryptionMode",
        None,
    );
    let settled = poll_replication_group_available(&emulator, case, id).await;
    assert_mode(
        case,
        "a later describe of the unencrypted group",
        &settled,
        "ReplicationGroup/TransitEncryptionMode",
        None,
    );
    let member = describe_member(&emulator, case, &format!("{id}-001")).await;
    assert_mode(
        case,
        "the member cluster of the unencrypted group",
        &member,
        "CacheCluster/TransitEncryptionMode",
        None,
    );
}
