// SPDX-License-Identifier: CC0-1.0

//! `DeleteProtection`, and the addresses a cache's published endpoints and URLs lead back to.
//!
//! RULE 1: every projection of a cache cluster and of a replication group — the create that
//! mints it, the read that reports it, the modify and the delete acknowledgement — carries
//! that resource's own delete-protection flag, read off the record rather than answered as a
//! constant; a resource created without asking for protection is created unprotected. The
//! member is absent from this crate's model snapshot, so it is declared from the overlay
//! beside it (`smithy-model/local-additions.json`), and the last test here pins that
//! declaration against the snapshot shape by shape.
//!
//! RULE 2: a published ENDPOINT and a URL this service hands back lead back to this
//! emulator — an endpoint is the address of the socket the core opened for the cache, or, for
//! a cache this emulator serves no wire of its own for, an address of that ENDPOINT's own in
//! the loopback block, and the client-download page is rooted at the endpoint this emulator
//! is reached at. A client that dials or fetches one stays inside the emulator instead of
//! being sent to a host it does not own, which is what a name in ElastiCache's zone — or a
//! label of this service's composed onto a zone of this emulator's, which no resolver here
//! answers — would be.
//!
//! The rows span what each rule generalises over: the KIND of cache (a Memcached cluster,
//! which this emulator serves no wire for, a Valkey / Redis OSS cluster, which gets a socket
//! of its own, a replication group whose keyspace is partitioned and one whose is not), the
//! node and shard counts, and — for rule 1 — whether the resource is protected and WHICH
//! projection is read.
//!
//! Every assertion goes over the wire through [`crate::harness`], through the same router
//! the production emulator mounts. The protected half is set on the stored record, because
//! no request this service's model declares asks for protection: what is under test is that
//! the member REPORTS the record's own flag, which a constant could not do.

use serde_json::Value;
use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{is_own_host, params, settle_pending_changes, Emulator, Reply};

/// The model snapshot this crate is generated from, embedded at compile time so the local
/// declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json"
));

/// The overlay model the local declaration is generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shapes the overlay restates in order to add a member to them, with the one member
/// each of them adds.
const LOCAL_MEMBERS: &[(&str, &str)] = &[
    ("com.amazonaws.elasticache#CacheCluster", "DeleteProtection"),
    (
        "com.amazonaws.elasticache#ReplicationGroup",
        "DeleteProtection",
    ),
];

/// One cluster row: the cache it creates, and whether its record is then protected.
struct ClusterRow {
    case: &'static str,
    id: &'static str,
    /// The form pairs sent beside `CacheClusterId`.
    extra: &'static [(&'static str, &'static str)],
    protected: bool,
    /// Whether this emulator serves the cache a wire of its own — so whether its endpoints
    /// are its SOCKET's address (several endpoints of one cache sharing it, told apart by
    /// their ports) or an address of their own in the loopback block.
    serves_data_plane: bool,
}

/// The axis: the engine (which decides whether this emulator serves the cache a wire of its
/// own), the node count, and whether the stored cluster is protected.
const CLUSTER_ROWS: &[ClusterRow] = &[
    ClusterRow {
        case: "an unprotected valkey cluster",
        id: "protection-valkey-open",
        extra: &[("Engine", "valkey")],
        protected: false,
        serves_data_plane: true,
    },
    ClusterRow {
        case: "a protected valkey cluster",
        id: "protection-valkey-held",
        extra: &[("Engine", "valkey")],
        protected: true,
        serves_data_plane: true,
    },
    ClusterRow {
        case: "a protected memcached cluster of two nodes",
        id: "protection-memcached-held",
        extra: &[("Engine", "memcached"), ("NumCacheNodes", "2")],
        protected: true,
        serves_data_plane: false,
    },
    ClusterRow {
        case: "an unprotected memcached cluster on a port of its own",
        id: "protection-memcached-open",
        extra: &[("Engine", "memcached"), ("Port", "11222")],
        protected: false,
        serves_data_plane: false,
    },
];

/// One group row: the group it creates, and whether its record is then protected.
struct GroupRow {
    case: &'static str,
    id: &'static str,
    extra: &'static [(&'static str, &'static str)],
    protected: bool,
}

/// The axis: the engine, the cluster mode and the shard or replica count, and whether the
/// stored group is protected.
const GROUP_ROWS: &[GroupRow] = &[
    GroupRow {
        case: "an unprotected group of one shard",
        id: "protection-group-open",
        extra: &[("Engine", "redis"), ("NumCacheClusters", "1")],
        protected: false,
    },
    GroupRow {
        case: "a protected group with a replica",
        id: "protection-group-held",
        extra: &[("Engine", "redis"), ("NumCacheClusters", "2")],
        protected: true,
    },
    GroupRow {
        case: "a protected group whose keyspace is partitioned",
        id: "protection-group-sharded",
        extra: &[
            ("Engine", "valkey"),
            ("ClusterMode", "enabled"),
            ("NumNodeGroups", "2"),
            ("ReplicasPerNodeGroup", "0"),
        ],
        protected: true,
    },
];

/// Assert `reply` reports `expected` at `path`.
fn assert_reports(case: &str, where_from: &str, reply: &Reply, path: &str, expected: &str) {
    assert_eq!(
        reply.text(path),
        Some(expected),
        "case {case:?} ({where_from}): {path} must report {expected:?}, got {:?} in {}",
        reply.text(path),
        reply.body
    );
}

/// Write `protected` onto the stored cluster `id`, which is where every projection of it
/// reads the flag from.
fn hold_cluster_protected(emulator: &Emulator, case: &str, id: &str, protected: bool) {
    emulator.with_state(|store| {
        let cluster = store
            .cache_clusters
            .get_mut(id)
            .unwrap_or_else(|| panic!("case {case:?}: {id} must be a stored cluster"));
        cluster.delete_protection = protected;
    });
}

/// Write `protected` onto the stored replication group `id`; see
/// [`hold_cluster_protected`].
fn hold_group_protected(emulator: &Emulator, case: &str, id: &str, protected: bool) {
    emulator.with_state(|store| {
        let group = store
            .replication_groups
            .get_mut(id)
            .unwrap_or_else(|| panic!("case {case:?}: {id} must be a stored group"));
        group.delete_protection = protected;
    });
}

#[tokio::test]
async fn every_projection_of_a_cache_cluster_reports_its_own_delete_protection_flag() {
    let emulator = Emulator::new();
    for row in CLUSTER_ROWS {
        let pairs = crate::harness::cluster_create_params(row.id, row.extra);
        let created = emulator.call("CreateCacheCluster", &pairs).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateCacheCluster must answer 200, got {} {}",
            row.case, created.status, created.body
        );
        // A created cluster is UNPROTECTED whatever the request said: the member reports the
        // flag the create resolved for it.
        assert_reports(
            row.case,
            "create",
            &created,
            "CacheCluster/DeleteProtection",
            "false",
        );

        // The status the clock owes the cluster is carried through, so the reads below are
        // of a settled cluster without waiting out the span.
        settle_pending_changes(&emulator);
        hold_cluster_protected(&emulator, row.case, row.id, row.protected);
        let expected = row.protected.to_string();

        let described = emulator
            .call(
                "DescribeCacheClusters",
                &params(&[("CacheClusterId", row.id), ("ShowCacheNodeInfo", "true")]),
            )
            .await;
        assert_reports(
            row.case,
            "describe",
            &described,
            "CacheCluster/DeleteProtection",
            &expected,
        );

        // A modify answers with the cluster it changed, which is the same projection.
        let modified = emulator
            .call(
                "ModifyCacheCluster",
                &params(&[
                    ("CacheClusterId", row.id),
                    ("PreferredMaintenanceWindow", "tue:04:00-tue:05:00"),
                ]),
            )
            .await;
        assert_reports(
            row.case,
            "modify",
            &modified,
            "CacheCluster/DeleteProtection",
            &expected,
        );

        // And the delete acknowledgement, which is a projection of the cluster as it leaves.
        // A cluster that is PROTECTED is not one to tear down — ElastiCache keeps a
        // delete-protected resource — so the flag is lowered first and the acknowledgement
        // reports what the record then holds.
        hold_cluster_protected(&emulator, row.case, row.id, false);
        settle_pending_changes(&emulator);
        let deleted = emulator
            .call("DeleteCacheCluster", &params(&[("CacheClusterId", row.id)]))
            .await;
        assert_eq!(
            deleted.status, 200,
            "case {:?}: DeleteCacheCluster must answer 200, got {} {}",
            row.case, deleted.status, deleted.body
        );
        assert_reports(
            row.case,
            "delete",
            &deleted,
            "CacheCluster/DeleteProtection",
            "false",
        );
    }
}

#[tokio::test]
async fn every_projection_of_a_replication_group_reports_its_own_delete_protection_flag() {
    let emulator = Emulator::new();
    for row in GROUP_ROWS {
        let mut pairs = params(&[
            ("ReplicationGroupId", row.id),
            ("ReplicationGroupDescription", "a group of this suite"),
        ]);
        pairs.extend(params(row.extra));
        let created = emulator.call("CreateReplicationGroup", &pairs).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateReplicationGroup must answer 200, got {} {}",
            row.case, created.status, created.body
        );
        assert_reports(
            row.case,
            "create",
            &created,
            "ReplicationGroup/DeleteProtection",
            "false",
        );

        settle_pending_changes(&emulator);
        hold_group_protected(&emulator, row.case, row.id, row.protected);
        let expected = row.protected.to_string();

        let described = emulator
            .call(
                "DescribeReplicationGroups",
                &params(&[("ReplicationGroupId", row.id)]),
            )
            .await;
        assert_reports(
            row.case,
            "describe",
            &described,
            "ReplicationGroup/DeleteProtection",
            &expected,
        );

        // A member cluster of the group is a cluster of the account, and reports a flag of
        // its own.
        for member in described.all("NodeGroupMember/CacheClusterId") {
            let read = emulator
                .call(
                    "DescribeCacheClusters",
                    &params(&[("CacheClusterId", member)]),
                )
                .await;
            assert_reports(
                row.case,
                "the member cluster",
                &read,
                "CacheCluster/DeleteProtection",
                "false",
            );
        }

        // The delete acknowledgement, which is a projection of the group as it leaves. A
        // group that is PROTECTED is not one to tear down, so the flag is lowered first and
        // the acknowledgement reports what the record then holds.
        hold_group_protected(&emulator, row.case, row.id, false);
        let deleted = emulator
            .call(
                "DeleteReplicationGroup",
                &params(&[("ReplicationGroupId", row.id)]),
            )
            .await;
        assert_eq!(
            deleted.status, 200,
            "case {:?}: DeleteReplicationGroup must answer 200, got {} {}",
            row.case, deleted.status, deleted.body
        );
        assert_reports(
            row.case,
            "delete",
            &deleted,
            "ReplicationGroup/DeleteProtection",
            "false",
        );
    }
}

#[tokio::test]
async fn the_endpoints_and_urls_a_cache_publishes_lead_back_to_this_emulator() {
    let emulator = Emulator::new();
    // The page this emulator reports, for the base it is reached at: these suites drive the
    // service in process, where it is served on no port at all, so what it publishes is
    // rooted at the loopback address the core binds its listeners on.
    let page = state::client_download_landing_page(::smithy_server_runtime::UNSERVED_URL_BASE);
    // Every address an endpoint this emulator serves no wire for is published at, so no two
    // of them are found wearing one address.
    let mut unserved: Vec<(String, String)> = Vec::new();

    for row in CLUSTER_ROWS {
        let pairs = crate::harness::cluster_create_params(row.id, row.extra);
        let created = emulator.call("CreateCacheCluster", &pairs).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateCacheCluster must answer 200, got {} {}",
            row.case, created.status, created.body
        );
        settle_pending_changes(&emulator);
        let described = emulator
            .call(
                "DescribeCacheClusters",
                &params(&[("CacheClusterId", row.id), ("ShowCacheNodeInfo", "true")]),
            )
            .await;
        assert_reports(
            row.case,
            "describe",
            &described,
            "CacheCluster/ClientDownloadLandingPage",
            &page,
        );
        let mut published = described.all("ConfigurationEndpoint/Address");
        published.extend(described.all("CacheNodes/CacheNode/Endpoint/Address"));
        assert!(
            !published.is_empty(),
            "case {:?}: a settled cluster publishes an endpoint, got {}",
            row.case,
            described.body
        );
        for address in published {
            assert_leads_back_here(row.case, "a cluster endpoint", address);
            // And where this emulator serves the cache no wire of its own, the address is
            // THIS endpoint's own: every endpoint of such a cache, and of every other such
            // cache of the account, is published at an address of its own, so a client handed
            // one reaches the endpoint it asked for. A cache this emulator DOES serve is
            // published at its socket's address, which its endpoints share by construction
            // and are told apart by their ports.
            if !row.serves_data_plane {
                assert_unpublished(row.case, "a cluster endpoint", address, &mut unserved);
            }
        }
        let _ = emulator
            .call("DeleteCacheCluster", &params(&[("CacheClusterId", row.id)]))
            .await;
    }

    for row in GROUP_ROWS {
        let mut pairs = params(&[
            ("ReplicationGroupId", row.id),
            ("ReplicationGroupDescription", "a group of this suite"),
        ]);
        pairs.extend(params(row.extra));
        let created = emulator.call("CreateReplicationGroup", &pairs).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateReplicationGroup must answer 200, got {} {}",
            row.case, created.status, created.body
        );
        settle_pending_changes(&emulator);
        let described = emulator
            .call(
                "DescribeReplicationGroups",
                &params(&[("ReplicationGroupId", row.id)]),
            )
            .await;
        let mut published = described.all("ConfigurationEndpoint/Address");
        published.extend(described.all("NodeGroup/PrimaryEndpoint/Address"));
        published.extend(described.all("NodeGroup/ReaderEndpoint/Address"));
        published.extend(described.all("NodeGroupMember/ReadEndpoint/Address"));
        assert!(
            !published.is_empty(),
            "case {:?}: a settled group publishes an endpoint, got {}",
            row.case,
            described.body
        );
        for address in published {
            assert_leads_back_here(row.case, "a group endpoint", address);
        }
    }

    // The addresses the unserved caches of the account published are as many as the endpoints
    // that reported them: the loop above would have panicked on a repeat, and this states the
    // count the rows expect (the two Memcached clusters: one configuration endpoint each,
    // plus two nodes and one node).
    assert_eq!(
        unserved.len(),
        5,
        "the unserved caches of the account publish one address per endpoint, got {unserved:?}"
    );
}

/// Assert `address` is one this emulator answers at: a spelling of the interface the core
/// binds its listeners on — and never a host AWS publishes its own endpoints at.
fn assert_leads_back_here(case: &str, what: &str, address: &str) {
    use ::service_common::data_plane_addressing as addressing;
    assert!(
        !addressing::addresses_an_aws_endpoint(address),
        "case {case:?}: {what} must name no host of AWS's own, got {address:?}"
    );
    assert!(
        addressing::names_the_loopback_interface(address),
        "case {case:?}: {what} must name the interface this emulator answers on, got \
         {address:?}"
    );
    assert!(
        is_own_host(address),
        "case {case:?}: {what} must be an address this emulator answers at, got {address:?}"
    );
}

/// Assert no endpoint of the account is published at `address` yet, and record it.
///
/// A cache this emulator serves is published at its own socket's address, and one it serves
/// no wire for at an address of its own in the loopback block, so two endpoints of one
/// resource and the endpoints of two resources never collapse onto one address: a client
/// handed one reaches the endpoint it asked for.
fn assert_unpublished(case: &str, what: &str, address: &str, seen: &mut Vec<(String, String)>) {
    if let Some((other, taken)) = seen.iter().find(|(_, taken)| taken == address) {
        panic!(
            "case {case:?}: {what} is published at {address}, which {other:?} already \
             publishes ({taken})"
        );
    }
    seen.push((what.to_string(), address.to_string()));
}

#[tokio::test]
async fn the_overlay_restates_the_snapshot_and_adds_only_the_recorded_member() {
    let snapshot: Value = serde_json::from_str(SNAPSHOT).expect("the snapshot is JSON");
    let overlay: Value = serde_json::from_str(OVERLAY).expect("the overlay is JSON");
    for (shape_id, added) in LOCAL_MEMBERS {
        let snapshot_members = members_of(&snapshot, shape_id);
        let overlay_members = members_of(&overlay, shape_id);
        assert!(
            !snapshot_members.contains_key(*added),
            "{shape_id}: the snapshot now declares {added}, so the local declaration should \
             give way to the modelled shape"
        );
        assert!(
            overlay_members.contains_key(*added),
            "{shape_id}: the overlay must declare {added}, got {:?}",
            overlay_members.keys().collect::<Vec<_>>()
        );
        for (member, declared) in &snapshot_members {
            let restated = overlay_members.get(member).unwrap_or_else(|| {
                panic!("{shape_id}: the overlay must restate the member {member}")
            });
            assert_eq!(
                restated.get("target"),
                declared.get("target"),
                "{shape_id}: {member} must target what the snapshot targets, got {:?}",
                restated.get("target")
            );
        }
        assert_eq!(
            overlay_members.len(),
            snapshot_members.len() + 1,
            "{shape_id}: the overlay restates the snapshot's members and adds {added} \
             alone, got {:?}",
            overlay_members.keys().collect::<Vec<_>>()
        );
    }
}

/// The members `shape_id` declares in `model`, keyed by member name.
fn members_of(
    model: &Value,
    shape_id: &str,
) -> ::std::collections::BTreeMap<String, Value> {
    model
        .get("shapes")
        .and_then(|shapes| shapes.get(shape_id))
        .and_then(|shape| shape.get("members"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("{shape_id} must be a structure with members"))
        .iter()
        .map(|(name, member)| (name.clone(), member.clone()))
        .collect()
}
