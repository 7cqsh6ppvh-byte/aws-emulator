// SPDX-License-Identifier: CC0-1.0

//! How MANY reads the write → snapshot → teardown → restore round trip of a cache cluster
//! costs a client, and what the restored cache serves at the endpoint it publishes.
//!
//! The rule under test: a change the clock owes a record is materialised by the FIRST call
//! that reads that record once the change has fallen due, so every stage of a flow costs the
//! client exactly ONE read past its due instant — never a second read, and never an unbounded
//! wait — while the call that STARTS a stage still answers with the transient status that
//! phase carries. The second half of the rule is about what the stages produced rather than
//! which status they reached: a snapshot captures the keyspace the source cache held when it
//! was taken and holds a copy of its own, so it outlives the cache it was taken of and a
//! cluster created from it serves those keys at the endpoint IT publishes.
//!
//! The flow driven here is the recorded durability round trip: a single-node cluster is
//! created and placed in the account's VPC, a client writes to the endpoint it published, a
//! snapshot is taken, the cluster is torn down until it stops resolving, and a new cluster is
//! created with `CreateCacheCluster$SnapshotName` ("seed the new cluster from an existing
//! snapshot") and read back. Its stages span what the bound generalises over — WHICH resource
//! a stage is about (cache cluster, snapshot), WHICH phase it is in (being created, being
//! taken, being removed, being restored) and whether the settled state is a STATUS or a
//! lookup that now faults — and the keys written span the SHAPE and SIZE of what a client
//! stores, because what has to survive the round trip is the bytes and not one payload.
//!
//! What this suite adds to its siblings: [`crate::snapshot_round_trip_convergence_bound`]
//! bounds the OTHER recorded flow (the copy-and-delete round trip) and lends this one its
//! read counter; [`crate::published_cache_endpoint_is_dialable`] drives this flow by polling
//! each wait out, which cannot state the bound; and
//! [`crate::first_read_sees_the_settled_state`] pins one stage at a time rather than stages
//! that follow one another.
//!
//! Nothing here sleeps and nothing polls: each stage's owed change is made due through the
//! store ([`crate::harness::release_pending_changes`]) and the reads that follow are counted,
//! so the count this suite asserts is the emulator's and not the host's. The control-plane
//! reads go over the wire through the same router the production emulator mounts, and every
//! RESP session is opened at the endpoint the control plane published, through the register of
//! the data planes this emulator serves — which is how a client inside the cache's VPC reaches
//! one.

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_group_params};
use crate::cache_data_plane::{command, node_endpoint, open_in_vpc, Resp, Session};
use crate::harness::{params, Emulator};
use crate::snapshot_round_trip_convergence_bound::{reads_to_converge, Settled, Stage};

/// The caches and the snapshot this flow is driven over.
const SOURCE: &str = "restore-bound-source";
const TARGET: &str = "restore-bound-target";
const SNAPSHOT: &str = "restore-bound-snap";

/// The cache subnet group the two clusters are placed in, which is what puts them in the
/// account's VPC and gives each node an endpoint of its own.
const SUBNET_GROUP: &str = "restore-bound-subnets";

/// The node type both clusters run on.
const NODE_TYPE: &str = "cache.t3.micro";

/// A key the source cache never held, so the restored cache's answer for it is the engine's
/// own miss rather than anything the restore invented.
const NEVER_WRITTEN: &str = "restore-bound-never-written";

/// What the client writes to the source cache: the rows differ along the SHAPE and SIZE of the
/// value, because what the snapshot has to carry is the bytes a client stored.
fn stored() -> Vec<(String, String)> {
    vec![
        ("plain".to_string(), "a value the client wrote".to_string()),
        // An empty value is a value: a key the source held with no bytes must come back held
        // rather than missing.
        ("empty".to_string(), String::new()),
        ("multi-byte".to_string(), "zürich-αβγ".to_string()),
        ("digits".to_string(), "40900".to_string()),
        // Far longer than one RESP frame's worth of the rows above.
        ("long".to_string(), "payload-".repeat(256)),
    ]
}

/// One `CreateCacheCluster` request for a single-node Redis cluster of this suite, placed in
/// the account's VPC and guarded by `security_group`.
fn placed(id: &str, security_group: &str, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut pairs = params(&[
        ("CacheClusterId", id),
        ("Engine", "redis"),
        ("CacheNodeType", NODE_TYPE),
        ("NumCacheNodes", "1"),
        ("CacheSubnetGroupName", SUBNET_GROUP),
        ("SecurityGroupIds.SecurityGroupId.1", security_group),
    ]);
    pairs.extend(params(extra));
    pairs
}

/// A RESP session on the node endpoint cluster `id` publishes, opened at exactly the address
/// and port the control plane reported for it.
async fn session_on(emulator: &Emulator, case: &str, id: &str) -> Session {
    let (address, port) = node_endpoint(emulator, case, id).await;
    open_in_vpc(emulator, case, &address, &port).await
}

#[tokio::test]
async fn the_snapshot_restore_round_trip_converges_in_one_read_a_stage_and_restores_the_keyspace() {
    let emulator = Emulator::new();

    // The account's own subnets, the group the caches are placed in, and the security group
    // whose inbound rule admits the clients of their endpoints — the gate a connection to a
    // placed cache is read against ([`crate::cache_endpoint_security_group_gate`]).
    let subnets = account_subnet_ids(&emulator).await;
    let created = emulator
        .call(
            "CreateCacheSubnetGroup",
            &subnet_group_params(
                SUBNET_GROUP,
                "the subnets the caches of this suite sit in",
                &subnets[..2],
            ),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the cache subnet group must be created, got {} {}",
        created.status, created.body
    );
    let security_group = emulator.security_group_named("restore-bound-cache").await;
    emulator
        .authorize_tcp_ingress_from_anywhere(
            &security_group,
            ::service_com_amazonaws_elasticache_amazonelasticachev9::state::default_port("redis"),
        )
        .await;

    let mut reads = 0;

    // Stage 1: the source cluster is created and reaches `available` with its node reported,
    // which is where its endpoint is published.
    let source = Stage {
        case: "the single-node cluster being created",
        start: "CreateCacheCluster",
        start_request: placed(SOURCE, &security_group, &[]),
        transient_path: "CacheClusterStatus",
        transient: "creating",
        read: "DescribeCacheClusters",
        read_request: params(&[("CacheClusterId", SOURCE), ("ShowCacheNodeInfo", "true")]),
        settled: Settled::Reports {
            path: "CacheClusterStatus",
            value: "available",
        },
        reports: Vec::new(),
        node_snapshots: None,
    };
    reads += reads_to_converge(&emulator, &source).await;

    // What the client stores, written over the endpoint that read published.
    let values = stored();
    let mut writing = session_on(&emulator, "the source cluster", SOURCE).await;
    for (key, value) in &values {
        let stored = command("the source cluster", &mut writing, &["SET", key, value]).await;
        assert_eq!(
            stored,
            Resp::Status("OK".to_string()),
            "case {key:?}: the source cluster must take the write, got {stored:?}"
        );
    }

    // Stage 2: the snapshot of it, which records the cluster it was taken from with one node
    // snapshot per node of that cluster — one, for a single-node cluster.
    let snapshot = Stage {
        case: "a snapshot being taken of it",
        start: "CreateSnapshot",
        start_request: params(&[("CacheClusterId", SOURCE), ("SnapshotName", SNAPSHOT)]),
        transient_path: "SnapshotStatus",
        transient: "creating",
        read: "DescribeSnapshots",
        read_request: params(&[("SnapshotName", SNAPSHOT)]),
        settled: Settled::Reports {
            path: "SnapshotStatus",
            value: "available",
        },
        reports: vec![("Snapshot/CacheClusterId", SOURCE)],
        node_snapshots: Some(1),
    };
    reads += reads_to_converge(&emulator, &snapshot).await;

    // Stage 3: the source is torn down and stops resolving, which is what a client tearing a
    // cache down reads.
    let teardown = Stage {
        case: "the source cluster being torn down",
        start: "DeleteCacheCluster",
        start_request: params(&[("CacheClusterId", SOURCE)]),
        transient_path: "CacheClusterStatus",
        transient: "deleting",
        read: "DescribeCacheClusters",
        read_request: params(&[("CacheClusterId", SOURCE)]),
        settled: Settled::Gone {
            status: 404,
            code: "CacheClusterNotFound",
        },
        reports: Vec::new(),
        node_snapshots: None,
    };
    reads += reads_to_converge(&emulator, &teardown).await;

    // A snapshot outlives the cache it was taken of: the cluster is gone and the snapshot is
    // still reported, still `available`, still recording the cluster it captured.
    let outlived = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", SNAPSHOT)]))
        .await;
    assert_eq!(
        outlived.status, 200,
        "case the snapshot of a cluster that is gone: DescribeSnapshots must answer 200, got {} {}",
        outlived.status, outlived.body
    );
    for (path, value) in [
        ("SnapshotStatus", "available"),
        ("Snapshot/CacheClusterId", SOURCE),
    ] {
        assert_eq!(
            outlived.text(path),
            Some(value),
            "case the snapshot of a cluster that is gone: it must still report {path} {value:?}, \
             got {:?} in {}",
            outlived.text(path),
            outlived.body
        );
    }

    // Stage 4: the cluster seeded from that snapshot.
    let restored = Stage {
        case: "a cluster being restored from the snapshot",
        start: "CreateCacheCluster",
        start_request: placed(TARGET, &security_group, &[("SnapshotName", SNAPSHOT)]),
        transient_path: "CacheClusterStatus",
        transient: "creating",
        read: "DescribeCacheClusters",
        read_request: params(&[("CacheClusterId", TARGET), ("ShowCacheNodeInfo", "true")]),
        settled: Settled::Reports {
            path: "CacheClusterStatus",
            value: "available",
        },
        reports: Vec::new(),
        node_snapshots: None,
    };
    reads += reads_to_converge(&emulator, &restored).await;

    // And it serves what the source held, at the endpoint IT publishes.
    let mut reading = session_on(&emulator, "the restored cluster", TARGET).await;
    for (key, value) in &values {
        let read = command("the restored cluster", &mut reading, &["GET", key]).await;
        assert_eq!(
            read,
            Resp::Bulk(value.clone()),
            "case {key:?}: the restored cluster must serve the value the snapshot captured, got \
             {read:?}"
        );
    }
    let missing = command("the restored cluster", &mut reading, &["GET", NEVER_WRITTEN]).await;
    assert_eq!(
        missing,
        Resp::Nil,
        "case {NEVER_WRITTEN:?}: a key the snapshot never held must be absent from the restored \
         cluster, got {missing:?}"
    );

    // One read per stage: the whole round trip converges in a bounded number of reads, so a
    // client waiting each stage out waits for ONE look past its due instant.
    let stages = 4;
    assert_eq!(
        reads, stages,
        "case the recorded restore round trip: every stage must converge in ONE read past its \
         due instant, so its {stages} stages cost {stages} reads, got {reads}"
    );
}
