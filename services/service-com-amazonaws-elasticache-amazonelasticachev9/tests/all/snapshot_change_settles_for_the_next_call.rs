// SPDX-License-Identifier: CC0-1.0

//! What a snapshot change this service has ALREADY carried out costs the call that
//! follows it.
//!
//! The rule under test: a transient phase is held past the call that started the
//! work so the refusals ElastiCache serves while that work is in flight stay
//! reachable, and a snapshot change that holds no other resource up — a COPY of a
//! stored snapshot, and the REMOVAL a `DeleteSnapshot` begins — is owed its settled
//! state from the call that answered it. That call still answers the transient
//! status it put the record in (`creating` for a copy, `deleting` for a removal),
//! and the very NEXT call reports the record as it then stands, so a client polling
//! on any cadence converges on its first look instead of paying a whole polling
//! interval per stage ([`state::SNAPSHOT_CHANGE_DONE_IN_CALL`]).
//!
//! The other half of the rule is its bound, and the last test here is what asserts
//! it: the snapshot being TAKEN keeps the service's transition span
//! ([`state::SNAPSHOT_TRANSITION`]), because its source cluster is `snapshotting`
//! for exactly that span and that status is what a delete of the cluster is refused
//! in. A fix that settled every snapshot change at its own call would leave that
//! refusal unreachable and fails there.
//!
//! The rows span what the rule generalises over — WHICH change (a copy, a removal),
//! WHAT the copied snapshot captured (a cache cluster, a replication group, a group
//! partitioned across shards, and so one `NodeSnapshot` per captured node or
//! several), and WHAT a copy is taken FROM (a snapshot, or a copy of one).
//!
//! Nothing here sleeps and nothing holds the clock for the stage under test: the
//! change the rule is about is read on the very next call, with no help from the
//! store, so what passes here is the emulator's own settling and not the host's
//! speed. A span this service does KEEP is reached by looking again
//! ([`crate::harness::poll_until`]), never by waiting a fixed time.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{params, poll_until, Emulator, Reply, REGION};

/// What a copied snapshot was taken OF, with the form pairs its source is created
/// with.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// A cache cluster: `CreateCacheCluster` with these pairs beside its id.
    CacheCluster(&'static [(&'static str, &'static str)]),
    /// A replication group: `CreateReplicationGroup` with these pairs beside its
    /// id and description.
    ReplicationGroup(&'static [(&'static str, &'static str)]),
}

/// One copy row: the source to snapshot, the snapshot taken of it, and the copy
/// made from that snapshot.
#[derive(Debug, Clone, Copy)]
struct CopyCase {
    case: &'static str,
    source_id: &'static str,
    source: Source,
    taken: &'static str,
    copied: &'static str,
    /// The copy of the copy, which asserts the rule holds whatever a copy was
    /// taken from.
    copied_again: &'static str,
    /// How many `NodeSnapshot`s the captured source projects — one per node the
    /// snapshot captured, which a copy carries over unchanged.
    node_snapshots: usize,
}

/// Create `id` as a cache cluster with `extra`, and look again until the clock has
/// made it `available`.
async fn settled_cluster(
    emulator: &Emulator,
    case: &str,
    id: &str,
    extra: &[(&str, &str)],
) -> Reply {
    let mut request = params(&[("CacheClusterId", id)]);
    request.extend(params(extra));
    let created = emulator.call("CreateCacheCluster", &request).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateCacheCluster for {id} must answer 200, got {} {}",
        created.status, created.body
    );
    poll_until(
        emulator,
        REGION,
        case,
        &format!("the cluster {id} settling at {}", state::STATUS_AVAILABLE),
        "DescribeCacheClusters",
        &params(&[("CacheClusterId", id), ("ShowCacheNodeInfo", "true")]),
        |reply| reply.text("CacheClusterStatus") == Some(state::STATUS_AVAILABLE),
    )
    .await
}

/// Create `id` as a replication group with `extra`, and look again until the clock
/// has made it `available`.
async fn settled_group(emulator: &Emulator, case: &str, id: &str, extra: &[(&str, &str)]) -> Reply {
    let mut request = params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "a snapshotted group"),
    ]);
    request.extend(params(extra));
    let created = emulator.call("CreateReplicationGroup", &request).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateReplicationGroup for {id} must answer 200, got {} {}",
        created.status, created.body
    );
    poll_until(
        emulator,
        REGION,
        case,
        &format!("the group {id} settling at {}", state::STATUS_AVAILABLE),
        "DescribeReplicationGroups",
        &params(&[("ReplicationGroupId", id)]),
        |reply| reply.text("ReplicationGroup/Status") == Some(state::STATUS_AVAILABLE),
    )
    .await
}

/// Take the snapshot `name` of a row's source and look again until the clock has
/// made it `available` — the span this service KEEPS, so it is waited out here
/// rather than settled by the call that follows.
async fn settled_snapshot(emulator: &Emulator, case: &CopyCase, name: &str) {
    let mut request = params(&[("SnapshotName", name)]);
    request.extend(match case.source {
        Source::CacheCluster(_) => params(&[("CacheClusterId", case.source_id)]),
        Source::ReplicationGroup(_) => params(&[("ReplicationGroupId", case.source_id)]),
    });
    let taken = emulator.call("CreateSnapshot", &request).await;
    assert_eq!(
        taken.status, 200,
        "case {:?}: CreateSnapshot for {name} must answer 200, got {} {}",
        case.case, taken.status, taken.body
    );
    poll_until(
        emulator,
        REGION,
        case.case,
        &format!("the snapshot {name} settling at {}", state::STATUS_AVAILABLE),
        "DescribeSnapshots",
        &params(&[("SnapshotName", name)]),
        |reply| reply.text("Snapshot/SnapshotStatus") == Some(state::STATUS_AVAILABLE),
    )
    .await;
}

/// Copy `source` to `target`, assert the copy's own answer carries the transient
/// status, and answer with the reply of the VERY NEXT call — a `DescribeSnapshots`
/// for the copy, made with no help from the clock.
async fn copy_then_read_once(
    emulator: &Emulator,
    case: &str,
    source: &str,
    target: &str,
) -> Reply {
    let copied = emulator
        .call(
            "CopySnapshot",
            &params(&[("SourceSnapshotName", source), ("TargetSnapshotName", target)]),
        )
        .await;
    assert_eq!(
        copied.status, 200,
        "case {case:?}: CopySnapshot {source} -> {target} must answer 200, got {} {}",
        copied.status, copied.body
    );
    assert_eq!(
        copied.text("Snapshot/SnapshotStatus"),
        Some(state::STATUS_CREATING),
        "case {case:?}: the call that copies a snapshot must answer {:?}, got {:?} in {}",
        state::STATUS_CREATING,
        copied.text("Snapshot/SnapshotStatus"),
        copied.body
    );
    emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", target)]))
        .await
}

/// Assert `reply` reports `name` settled at `available`, carrying the source
/// identity and the captured nodes `case` expects of it.
fn assert_settled_copy(case: &CopyCase, reply: &Reply, name: &str) {
    assert_eq!(
        reply.status, 200,
        "case {:?}: the call after the copy must answer 200 for {name}, got {} {}",
        case.case, reply.status, reply.body
    );
    assert_eq!(
        reply.text("Snapshot/SnapshotStatus"),
        Some(state::STATUS_AVAILABLE),
        "case {:?}: the FIRST call after the copy must report {name} {:?}, got {:?} in {}",
        case.case,
        state::STATUS_AVAILABLE,
        reply.text("Snapshot/SnapshotStatus"),
        reply.body
    );
    assert_eq!(
        reply.text("Snapshot/SnapshotName"),
        Some(name),
        "case {:?}: the copy must be reported under {name}, got {:?} in {}",
        case.case,
        reply.text("Snapshot/SnapshotName"),
        reply.body
    );
    // A copy records the source the snapshot it was taken from recorded: "copying
    // does not retake the snapshot".
    let (cluster_id, group_id) = match case.source {
        Source::CacheCluster(_) => (Some(case.source_id), None),
        Source::ReplicationGroup(_) => (None, Some(case.source_id)),
    };
    assert_eq!(
        reply.text("Snapshot/CacheClusterId"),
        cluster_id,
        "case {:?}: the copy must record CacheClusterId {cluster_id:?}, got {:?} in {}",
        case.case,
        reply.text("Snapshot/CacheClusterId"),
        reply.body
    );
    assert_eq!(
        reply.text("Snapshot/ReplicationGroupId"),
        group_id,
        "case {:?}: the copy must record ReplicationGroupId {group_id:?}, got {:?} in {}",
        case.case,
        reply.text("Snapshot/ReplicationGroupId"),
        reply.body
    );
    assert_eq!(
        reply.all("NodeSnapshot/CacheNodeId").len(),
        case.node_snapshots,
        "case {:?}: the copy must carry the source's {} NodeSnapshot(s), got {:?} in {}",
        case.case,
        case.node_snapshots,
        reply.all("NodeSnapshot/CacheNodeId"),
        reply.body
    );
}

#[tokio::test]
async fn a_copy_is_settled_for_the_call_that_follows_it() {
    // The axis: what the copied snapshot captured, and so how many nodes a copy of
    // it carries over — one per node of a cache cluster, one per shard of a
    // replication group (its primary).
    let rows = [
        CopyCase {
            case: "a single-node cache cluster's snapshot",
            source_id: "settling-cluster",
            source: Source::CacheCluster(&[
                ("Engine", "redis"),
                ("CacheNodeType", "cache.t4g.micro"),
                ("NumCacheNodes", "1"),
                ("SnapshotRetentionLimit", "0"),
            ]),
            taken: "settling-cluster-snap",
            copied: "settling-cluster-copy",
            copied_again: "settling-cluster-copy-again",
            node_snapshots: 1,
        },
        CopyCase {
            case: "a replication group's snapshot",
            source_id: "settling-group",
            source: Source::ReplicationGroup(&[
                ("Engine", "redis"),
                ("CacheNodeType", "cache.t3.micro"),
                ("NumCacheClusters", "2"),
            ]),
            taken: "settling-group-snap",
            copied: "settling-group-copy",
            copied_again: "settling-group-copy-again",
            node_snapshots: 1,
        },
        CopyCase {
            case: "a snapshot of a group partitioned across three shards",
            source_id: "settling-shards",
            source: Source::ReplicationGroup(&[
                ("Engine", "valkey"),
                ("CacheNodeType", "cache.m7g.large"),
                ("NumNodeGroups", "3"),
                ("ReplicasPerNodeGroup", "1"),
            ]),
            taken: "settling-shards-snap",
            copied: "settling-shards-copy",
            copied_again: "settling-shards-copy-again",
            node_snapshots: 3,
        },
    ];

    for case in rows {
        let emulator = Emulator::new();
        match case.source {
            Source::CacheCluster(extra) => {
                settled_cluster(&emulator, case.case, case.source_id, extra).await;
            }
            Source::ReplicationGroup(extra) => {
                settled_group(&emulator, case.case, case.source_id, extra).await;
            }
        }
        settled_snapshot(&emulator, &case, case.taken).await;

        let read = copy_then_read_once(&emulator, case.case, case.taken, case.copied).await;
        assert_settled_copy(&case, &read, case.copied);

        // And a copy OF a copy: whatever a copy was taken from, the record the copy
        // call wrote is settled for the call that follows it.
        let read_again =
            copy_then_read_once(&emulator, case.case, case.copied, case.copied_again).await;
        assert_settled_copy(&case, &read_again, case.copied_again);

        // Nothing the copies settled took the source away: a copy is a record
        // beside the one it was taken from.
        let listed = emulator.call("DescribeSnapshots", &params(&[])).await;
        let mut reported = listed.all("Snapshot/SnapshotName");
        reported.sort_unstable();
        let mut expected = vec![case.taken, case.copied, case.copied_again];
        expected.sort_unstable();
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?} to be held at once, got {}",
            case.case, listed.body
        );
    }
}

/// One removal row: which snapshot of the three this suite makes is deleted, and
/// which ones must still be reported afterwards.
#[derive(Debug, Clone, Copy)]
struct RemovalCase {
    case: &'static str,
    deleted: &'static str,
    left: &'static [&'static str],
}

#[tokio::test]
async fn a_removal_is_settled_for_the_call_that_follows_it() {
    let emulator = Emulator::new();
    let cluster = CopyCase {
        case: "the snapshots of one cluster",
        source_id: "removal-cluster",
        source: Source::CacheCluster(&[
            ("Engine", "redis"),
            ("CacheNodeType", "cache.t4g.micro"),
            ("NumCacheNodes", "1"),
        ]),
        taken: "removal-first",
        copied: "removal-first-copy",
        copied_again: "removal-second",
        node_snapshots: 1,
    };
    let Source::CacheCluster(extra) = cluster.source else {
        unreachable!("this suite's removal rows are driven over a cache cluster");
    };
    settled_cluster(&emulator, cluster.case, cluster.source_id, extra).await;
    settled_snapshot(&emulator, &cluster, cluster.taken).await;
    settled_snapshot(&emulator, &cluster, cluster.copied_again).await;
    let copy = copy_then_read_once(&emulator, cluster.case, cluster.taken, cluster.copied).await;
    assert_settled_copy(&cluster, &copy, cluster.copied);

    // The axis: WHICH record a delete takes away — a snapshot that was taken, a
    // copy of one, the last one left — and that it takes away exactly that one.
    let rows = [
        RemovalCase {
            case: "a snapshot a copy was taken from",
            deleted: "removal-first",
            left: &["removal-first-copy", "removal-second"],
        },
        RemovalCase {
            case: "the copy that outlived it",
            deleted: "removal-first-copy",
            left: &["removal-second"],
        },
        RemovalCase {
            case: "the last snapshot the account holds",
            deleted: "removal-second",
            left: &[],
        },
    ];

    for row in rows {
        let deleted = emulator
            .call("DeleteSnapshot", &params(&[("SnapshotName", row.deleted)]))
            .await;
        assert_eq!(
            deleted.status, 200,
            "case {:?}: DeleteSnapshot must answer 200, got {} {}",
            row.case, deleted.status, deleted.body
        );
        // The delete answers the record on its way out: "ElastiCache immediately
        // begins deleting the snapshot".
        assert_eq!(
            deleted.text("Snapshot/SnapshotStatus"),
            Some(state::STATUS_DELETING),
            "case {:?}: DeleteSnapshot must answer {:?}, got {:?} in {}",
            row.case,
            state::STATUS_DELETING,
            deleted.text("Snapshot/SnapshotStatus"),
            deleted.body
        );

        // The VERY NEXT call finds it gone, with no help from the clock: the
        // removal was owed from the call that asked for it.
        let gone = emulator
            .call("DescribeSnapshots", &params(&[("SnapshotName", row.deleted)]))
            .await;
        assert_eq!(
            gone.status, 200,
            "case {:?}: DescribeSnapshots must answer 200 for a name it holds nothing for, got \
             {} {}",
            row.case, gone.status, gone.body
        );
        assert!(
            gone.all("Snapshot/SnapshotName").is_empty(),
            "case {:?}: the FIRST call after the delete must report no {}, got {}",
            row.case,
            row.deleted,
            gone.body
        );

        // Exactly one record went: every other snapshot is still reported, and a
        // copy still reports what it captured.
        let listed = emulator.call("DescribeSnapshots", &params(&[])).await;
        let mut reported = listed.all("Snapshot/SnapshotName");
        reported.sort_unstable();
        let mut expected = row.left.to_vec();
        expected.sort_unstable();
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?} to be left, got {}",
            row.case, listed.body
        );
        if row.left.contains(&cluster.copied) {
            let survivor = emulator
                .call(
                    "DescribeSnapshots",
                    &params(&[("SnapshotName", cluster.copied)]),
                )
                .await;
            assert_settled_copy(&cluster, &survivor, cluster.copied);
        }
    }
}

#[tokio::test]
async fn the_snapshot_being_taken_still_outlasts_the_call_that_follows() {
    let emulator = Emulator::new();
    let case = "a backup in flight";
    let cluster = "held-cluster";
    settled_cluster(
        &emulator,
        case,
        cluster,
        &[
            ("Engine", "redis"),
            ("CacheNodeType", "cache.t4g.micro"),
            ("NumCacheNodes", "1"),
        ],
    )
    .await;

    let taken = emulator
        .call(
            "CreateSnapshot",
            &params(&[("SnapshotName", "held-snap"), ("CacheClusterId", cluster)]),
        )
        .await;
    assert_eq!(
        taken.status, 200,
        "case {case:?}: CreateSnapshot must answer 200, got {} {}",
        taken.status, taken.body
    );

    // The call that FOLLOWS still meets the backup in flight: this is the span the
    // service keeps, because the source cluster is busy for exactly it.
    let reading = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", "held-snap")]))
        .await;
    assert_eq!(
        reading.text("Snapshot/SnapshotStatus"),
        Some(state::STATUS_CREATING),
        "case {case:?}: the call after CreateSnapshot must still report {:?}, got {:?} in {}",
        state::STATUS_CREATING,
        reading.text("Snapshot/SnapshotStatus"),
        reading.body
    );
    let busy = emulator
        .call(
            "DescribeCacheClusters",
            &params(&[("CacheClusterId", cluster)]),
        )
        .await;
    assert_eq!(
        busy.text("CacheCluster/CacheClusterStatus"),
        Some(state::STATUS_SNAPSHOTTING),
        "case {case:?}: the cluster being snapshotted must report {:?}, got {:?} in {}",
        state::STATUS_SNAPSHOTTING,
        busy.text("CacheCluster/CacheClusterStatus"),
        busy.body
    );
    // And the refusal that window carries is reachable: a cluster whose backup is
    // in flight is in none of the states a delete is accepted in.
    let refused = emulator
        .call(
            "DeleteCacheCluster",
            &params(&[("CacheClusterId", cluster)]),
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidCacheClusterState"),
        "case {case:?}: a delete inside the snapshotting window must be refused, got {} {}",
        refused.status,
        refused.body
    );
    assert!(
        refused.error_message().contains(state::STATUS_SNAPSHOTTING),
        "case {case:?}: the refusal must name the state the cluster is in, got {:?}",
        refused.error_message()
    );

    // Once the backup is durable the cluster is free again and the same delete is
    // accepted, which is the property that refusal exists for.
    poll_until(
        &emulator,
        REGION,
        case,
        "the snapshot settling at available",
        "DescribeSnapshots",
        &params(&[("SnapshotName", "held-snap")]),
        |reply| reply.text("Snapshot/SnapshotStatus") == Some(state::STATUS_AVAILABLE),
    )
    .await;
    let accepted = emulator
        .call(
            "DeleteCacheCluster",
            &params(&[("CacheClusterId", cluster)]),
        )
        .await;
    assert_eq!(
        accepted.status, 200,
        "case {case:?}: the delete must be accepted once the backup is done, got {} {}",
        accepted.status, accepted.body
    );
}

#[tokio::test]
async fn the_copy_and_delete_round_trip_costs_one_look_per_kept_span() {
    let emulator = Emulator::new();
    let case = "the copy-and-delete round trip";
    let cluster = "round-trip-cluster";
    let source = "round-trip-source";
    let copy = "round-trip-copy";
    let plan = CopyCase {
        case,
        source_id: cluster,
        source: Source::CacheCluster(&[
            ("Engine", "redis"),
            ("CacheNodeType", "cache.t4g.micro"),
            ("NumCacheNodes", "1"),
            ("SnapshotRetentionLimit", "0"),
        ]),
        taken: source,
        copied: copy,
        copied_again: "round-trip-unused",
        node_snapshots: 1,
    };
    let Source::CacheCluster(extra) = plan.source else {
        unreachable!("this round trip is driven over a cache cluster");
    };

    // The two spans this service KEEPS — a cluster being created and a snapshot
    // being taken — are waited out by looking again.
    settled_cluster(&emulator, case, cluster, extra).await;
    settled_snapshot(&emulator, &plan, source).await;

    // The three stages the rule is about cost ONE call each, taken straight after
    // the call that started them.
    let copied = copy_then_read_once(&emulator, case, source, copy).await;
    assert_settled_copy(&plan, &copied, copy);

    let both = emulator.call("DescribeSnapshots", &params(&[])).await;
    for name in [source, copy] {
        assert!(
            both.all("Snapshot/SnapshotName").contains(&name),
            "case {case:?}: both snapshots must be reported at once, got {}",
            both.body
        );
    }

    let deleted_source = emulator
        .call("DeleteSnapshot", &params(&[("SnapshotName", source)]))
        .await;
    assert_eq!(
        deleted_source.text("Snapshot/SnapshotStatus"),
        Some(state::STATUS_DELETING),
        "case {case:?}: the delete of the source must answer {:?}, got {:?} in {}",
        state::STATUS_DELETING,
        deleted_source.text("Snapshot/SnapshotStatus"),
        deleted_source.body
    );
    let survivor = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", copy)]))
        .await;
    // The copy outlives the snapshot it was taken from, and the source is gone to
    // that same next call.
    assert_settled_copy(&plan, &survivor, copy);
    let gone = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", source)]))
        .await;
    assert!(
        gone.all("Snapshot/SnapshotName").is_empty(),
        "case {case:?}: the source must be gone to the call after its delete, got {}",
        gone.body
    );

    let deleted_copy = emulator
        .call("DeleteSnapshot", &params(&[("SnapshotName", copy)]))
        .await;
    assert_eq!(
        deleted_copy.text("Snapshot/SnapshotStatus"),
        Some(state::STATUS_DELETING),
        "case {case:?}: the delete of the copy must answer {:?}, got {:?} in {}",
        state::STATUS_DELETING,
        deleted_copy.text("Snapshot/SnapshotStatus"),
        deleted_copy.body
    );
    let empty = emulator.call("DescribeSnapshots", &params(&[])).await;
    assert!(
        empty.all("Snapshot/SnapshotName").is_empty(),
        "case {case:?}: both removals must leave no snapshot held, got {}",
        empty.body
    );

    // And the teardown of the cluster, whose own window a client polls out.
    let torn_down = emulator
        .call(
            "DeleteCacheCluster",
            &params(&[("CacheClusterId", cluster)]),
        )
        .await;
    assert_eq!(
        torn_down.text("CacheCluster/CacheClusterStatus"),
        Some(state::STATUS_DELETING),
        "case {case:?}: the teardown must answer {:?}, got {:?} in {}",
        state::STATUS_DELETING,
        torn_down.text("CacheCluster/CacheClusterStatus"),
        torn_down.body
    );
    let absent = poll_until(
        &emulator,
        REGION,
        case,
        &format!("the cluster {cluster} stopping to resolve"),
        "DescribeCacheClusters",
        &params(&[("CacheClusterId", cluster)]),
        |reply| reply.status == 404,
    )
    .await;
    assert_eq!(
        absent.error_code(),
        "CacheClusterNotFound",
        "case {case:?}: the torn-down id must answer CacheClusterNotFound, got {}",
        absent.body
    );
}
