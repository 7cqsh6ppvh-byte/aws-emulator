// SPDX-License-Identifier: CC0-1.0

//! What a client that waits for a lifecycle status PAYS for the wait.
//!
//! The rule under test: a report of this service answers the state the clock owes the
//! records at the instant it answers, waiting out a change the clock has ALREADY scheduled
//! within the transition span — so the ONE read a client takes after the mutating call
//! reports the settled state, and a client polling on an interval of its own never pays
//! that interval for a transition. The other half of the rule is asserted here too: the
//! mutating call itself still answers with the transient status that phase carries, and the
//! state gate that phase closes still refuses the mutation issued straight after it, so the
//! span is not zero — only a REPORT waits it out. A report does not wait for a change the
//! clock has NOT scheduled within that span: a record held in its transient phase is
//! reported as the status it carries, which is what bounds the wait.
//!
//! Why this is a suite of its own: a client written against AWS waits for a status by
//! polling the matching report on an AWS-sized interval (tens of seconds). A report that
//! answered the transient status while the change it is waiting for was already scheduled
//! would cost that client its whole interval per transition, so a flow chaining several of
//! them — create a cache, back it up, copy the backup, delete both, tear the cache down —
//! would take minutes and be indistinguishable from a resource that never settles. What
//! this suite counts is READS, not seconds: one read per stage, which is a property of the
//! emulator and not of how fast the host runs.
//!
//! Nothing here sleeps, polls or touches the store except where the bound on the wait is
//! the subject ([`crate::harness::hold_pending_changes`]). Its companions are
//! [`crate::transient_phase_outlasts_the_next_call`] (the span out-lasts the next MUTATING
//! call) and [`crate::snapshot_round_trip_convergence_bound`] (the same stages counted from
//! the due instant the store is driven to).

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{
    assert_refusal, hold_pending_changes, params, Emulator, Reply, TEST_NODE_TYPE,
};

/// What the one read taken after a stage's mutating call must answer.
#[derive(Debug, Clone, Copy)]
enum Settled {
    /// The resource reports `value` under `path`.
    Reports {
        path: &'static str,
        value: &'static str,
    },
    /// The resource has gone from a reader that answers a name it holds nothing for with an
    /// empty page: nothing is reported under `path` any more.
    GoneFromPage { path: &'static str },
    /// The resource has gone from a reader that faults for a name it holds nothing for.
    Gone { status: u16, code: &'static str },
}

/// One stage: the call that starts work on a resource, the transient status its own answer
/// carries, and the single read that follows it.
struct Stage {
    case: &'static str,
    start: &'static str,
    start_request: Vec<(String, String)>,
    /// Where the starting call's answer carries the resource's status, and the transient
    /// value it must report there.
    transient_path: &'static str,
    transient: &'static str,
    /// The report issued after it, and the request it is made with.
    read: &'static str,
    read_request: Vec<(String, String)>,
    settled: Settled,
    /// What that one read must also report, as (element suffix, value) pairs — what the
    /// stage produced rather than which status it reached.
    reports: Vec<(&'static str, &'static str)>,
    /// How many `NodeSnapshot`s the read must carry, for a stage about a snapshot.
    node_snapshots: Option<usize>,
}

/// Drive one stage: the mutating call, then ONE report.
///
/// The mutating call's own answer must carry the transient status, and the single read that
/// follows it must report the settled state — no second read, no sleep, nothing written to
/// the store.
async fn assert_one_read_settles(emulator: &Emulator, stage: &Stage) -> Reply {
    let started = emulator.call(stage.start, &stage.start_request).await;
    assert_eq!(
        started.status, 200,
        "case {:?}: {} must answer 200, got {} {}",
        stage.case, stage.start, started.status, started.body
    );
    assert_eq!(
        started.text(stage.transient_path),
        Some(stage.transient),
        "case {:?}: {} must answer with the transient status {:?}, got {:?} in {}",
        stage.case,
        stage.start,
        stage.transient,
        started.text(stage.transient_path),
        started.body
    );

    let read = emulator.call(stage.read, &stage.read_request).await;
    match stage.settled {
        Settled::Reports { path, value } => {
            assert_eq!(
                (read.status, read.text(path)),
                (200, Some(value)),
                "case {:?}: the ONE {} taken after {} must report {value:?} at {path}, got {} \
                 {}",
                stage.case,
                stage.read,
                stage.start,
                read.status,
                read.body
            );
        }
        Settled::GoneFromPage { path } => {
            assert_eq!(
                read.status, 200,
                "case {:?}: {} must answer 200, got {} {}",
                stage.case, stage.read, read.status, read.body
            );
            assert!(
                read.all(path).is_empty(),
                "case {:?}: the ONE {} taken after {} must report no {path}, got {}",
                stage.case,
                stage.read,
                stage.start,
                read.body
            );
        }
        Settled::Gone { status, code } => {
            assert_eq!(
                (read.status, read.error_code()),
                (status, code),
                "case {:?}: the ONE {} taken after {} must answer {status} {code}, got {} {}",
                stage.case,
                stage.read,
                stage.start,
                read.status,
                read.body
            );
        }
    }
    for (path, value) in &stage.reports {
        assert_eq!(
            read.text(path),
            Some(*value),
            "case {:?}: that read must report {path} {value:?}, got {:?} in {}",
            stage.case,
            read.text(path),
            read.body
        );
    }
    if let Some(expected) = stage.node_snapshots {
        assert_eq!(
            read.all("NodeSnapshot/CacheNodeId").len(),
            expected,
            "case {:?}: that read must carry {expected} NodeSnapshot(s), got {}",
            stage.case,
            read.body
        );
    }
    read
}

#[tokio::test]
async fn one_read_after_a_create_reports_the_resource_ready() {
    let emulator = Emulator::new();

    // The axis: WHICH resource was created, and so which reader a client waits on and which
    // settled status that resource's own status member documents for a resource that is
    // ready — `available` for a cache cluster, a replication group and a serverless cache,
    // `active` for a user group.
    let stages = [
        Stage {
            case: "a cache cluster",
            start: "CreateCacheCluster",
            start_request: params(&[
                ("CacheClusterId", "one-read-cluster"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            transient_path: "CacheClusterStatus",
            transient: state::STATUS_CREATING,
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "one-read-cluster")]),
            settled: Settled::Reports {
                path: "CacheClusterStatus",
                value: state::STATUS_AVAILABLE,
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "a replication group",
            start: "CreateReplicationGroup",
            start_request: params(&[
                ("ReplicationGroupId", "one-read-group"),
                ("ReplicationGroupDescription", "one read, no interval"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
            ]),
            transient_path: "ReplicationGroup/Status",
            transient: state::STATUS_CREATING,
            read: "DescribeReplicationGroups",
            read_request: params(&[("ReplicationGroupId", "one-read-group")]),
            settled: Settled::Reports {
                path: "ReplicationGroup/Status",
                value: state::STATUS_AVAILABLE,
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "a serverless cache",
            start: "CreateServerlessCache",
            start_request: params(&[
                ("ServerlessCacheName", "one-read-serverless"),
                ("Engine", "valkey"),
            ]),
            transient_path: "ServerlessCache/Status",
            transient: state::SERVERLESS_STATUS_CREATING,
            read: "DescribeServerlessCaches",
            read_request: params(&[("ServerlessCacheName", "one-read-serverless")]),
            settled: Settled::Reports {
                path: "Status",
                value: state::SERVERLESS_STATUS_AVAILABLE,
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "a user group",
            start: "CreateUserGroup",
            start_request: params(&[
                ("UserGroupId", "one-read-rbac"),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
            transient_path: "Status",
            transient: state::STATUS_CREATING,
            read: "DescribeUserGroups",
            read_request: params(&[("UserGroupId", "one-read-rbac")]),
            settled: Settled::Reports {
                path: "Status",
                value: state::USER_STATUS_ACTIVE,
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
    ];

    for stage in &stages {
        assert_one_read_settles(&emulator, stage).await;
    }
}

#[tokio::test]
async fn the_whole_snapshot_round_trip_costs_one_read_per_stage() {
    let emulator = Emulator::new();
    let cluster = "round-trip-cache";
    let source = "round-trip-source";
    let copy = "round-trip-copy";

    // The flow a client drives, in order: every stage's starting call depends on the
    // previous stage having settled, so what this asserts is the cost of the WHOLE walk and
    // not of one leg. The axis within it: WHICH resource a stage is about (cache cluster,
    // snapshot, snapshot copy), WHICH phase it is in (being created, copied, removed) and
    // whether the settled state is a status, a record gone from a page or a lookup that
    // faults.
    let stages = [
        Stage {
            case: "the single-node cluster being created",
            start: "CreateCacheCluster",
            start_request: params(&[
                ("CacheClusterId", cluster),
                ("Engine", "redis"),
                ("CacheNodeType", "cache.t4g.micro"),
                ("NumCacheNodes", "1"),
                ("SnapshotRetentionLimit", "0"),
            ]),
            transient_path: "CacheClusterStatus",
            transient: state::STATUS_CREATING,
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", cluster)]),
            settled: Settled::Reports {
                path: "CacheClusterStatus",
                value: state::STATUS_AVAILABLE,
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "a backup being taken of it",
            start: "CreateSnapshot",
            start_request: params(&[("CacheClusterId", cluster), ("SnapshotName", source)]),
            transient_path: "SnapshotStatus",
            transient: state::STATUS_CREATING,
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", source)]),
            settled: Settled::Reports {
                path: "SnapshotStatus",
                value: state::STATUS_AVAILABLE,
            },
            // A snapshot of a cluster records the cluster it was taken from, with one node
            // snapshot per node of it — one, for a single-node cluster.
            reports: vec![("Snapshot/CacheClusterId", cluster)],
            node_snapshots: Some(1),
        },
        Stage {
            case: "that backup being copied",
            start: "CopySnapshot",
            start_request: params(&[("SourceSnapshotName", source), ("TargetSnapshotName", copy)]),
            transient_path: "SnapshotStatus",
            transient: state::STATUS_CREATING,
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", copy)]),
            settled: Settled::Reports {
                path: "SnapshotStatus",
                value: state::STATUS_AVAILABLE,
            },
            // The copy is a second snapshot of the SAME source cluster, carrying the node
            // snapshots the source captured: copying does not retake the backup.
            reports: vec![
                ("Snapshot/CacheClusterId", cluster),
                ("Snapshot/SnapshotName", copy),
            ],
            node_snapshots: Some(1),
        },
        Stage {
            case: "the source backup being deleted",
            start: "DeleteSnapshot",
            start_request: params(&[("SnapshotName", source)]),
            transient_path: "SnapshotStatus",
            transient: state::STATUS_DELETING,
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", source)]),
            settled: Settled::GoneFromPage {
                path: "Snapshot/SnapshotName",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "the copy being deleted",
            start: "DeleteSnapshot",
            start_request: params(&[("SnapshotName", copy)]),
            transient_path: "SnapshotStatus",
            transient: state::STATUS_DELETING,
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", copy)]),
            settled: Settled::GoneFromPage {
                path: "Snapshot/SnapshotName",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "the cluster being torn down",
            start: "DeleteCacheCluster",
            start_request: params(&[("CacheClusterId", cluster)]),
            transient_path: "CacheClusterStatus",
            transient: state::STATUS_DELETING,
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", cluster)]),
            settled: Settled::Gone {
                status: 404,
                code: "CacheClusterNotFound",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
    ];

    for stage in &stages[..3] {
        assert_one_read_settles(&emulator, stage).await;
    }

    // Both snapshots are there at once: a copy is a second snapshot, not a second view of
    // the one it was taken from.
    let listed = emulator.call("DescribeSnapshots", &params(&[])).await;
    let names = listed.all("Snapshot/SnapshotName");
    for name in [source, copy] {
        assert!(
            names.contains(&name),
            "case {name:?}: both snapshots must be reported at once, got {names:?}"
        );
    }

    assert_one_read_settles(&emulator, &stages[3]).await;

    // And the copy outlives its source: deleting the snapshot a copy was taken from takes
    // nothing away from the copy.
    let survivor = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", copy)]))
        .await;
    assert_eq!(
        (survivor.status, survivor.text("SnapshotStatus")),
        (200, Some(state::STATUS_AVAILABLE)),
        "case {copy:?}: the copy must outlive the deletion of its source, still available, \
         got {} {}",
        survivor.status,
        survivor.body
    );
    assert_eq!(
        survivor.text("Snapshot/CacheClusterId"),
        Some(cluster),
        "case {copy:?}: the survivor still records the cluster it was taken from, got {:?} in \
         {}",
        survivor.text("Snapshot/CacheClusterId"),
        survivor.body
    );
    assert_eq!(
        survivor.all("NodeSnapshot/CacheNodeId").len(),
        1,
        "case {copy:?}: the survivor still carries the source's one NodeSnapshot, got {}",
        survivor.body
    );

    for stage in &stages[4..] {
        assert_one_read_settles(&emulator, stage).await;
    }
}

/// One gate row: the call that starts work on a fresh resource, the mutation issued straight
/// after it, and the refusal that mutation must be answered with.
struct Gate {
    case: &'static str,
    start: &'static str,
    start_request: Vec<(String, String)>,
    refused: &'static str,
    refused_request: Vec<(String, String)>,
    code: &'static str,
    message: String,
}

#[tokio::test]
async fn the_span_a_report_waits_out_still_closes_the_gate_on_the_next_mutation() {
    let emulator = Emulator::new();

    // The axis: WHICH gate the transient phase closes, over the resources whose create
    // leaves the resource not ready. No read comes between the two calls: a MUTATION waits
    // for nothing, so it meets the phase the create opened — which is what a report waiting
    // that phase out must not change.
    let rows = [
        Gate {
            case: "a backup of a cluster that is still being created",
            start: "CreateCacheCluster",
            start_request: params(&[
                ("CacheClusterId", "gate-while-creating"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            refused: "CreateSnapshot",
            refused_request: params(&[
                ("SnapshotName", "gate-while-creating-snap"),
                ("CacheClusterId", "gate-while-creating"),
            ]),
            code: "InvalidCacheClusterState",
            // AWS states the requirement a backup has of its source cluster, naming no value
            // of the request.
            message: "Cluster must be in available state in order to create a snapshot."
                .to_string(),
        },
        Gate {
            case: "a modify of a group that is still being created",
            start: "CreateReplicationGroup",
            start_request: params(&[
                ("ReplicationGroupId", "gate-while-group-creating"),
                ("ReplicationGroupDescription", "a group not ready to change"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
            ]),
            refused: "ModifyReplicationGroup",
            refused_request: params(&[
                ("ReplicationGroupId", "gate-while-group-creating"),
                ("ReplicationGroupDescription", "nope"),
                ("ApplyImmediately", "true"),
            ]),
            code: "InvalidReplicationGroupState",
            // AWS states the state a modify requires and names neither the group nor the
            // status it carries.
            message: "Replication group must be in available state to modify.".to_string(),
        },
        Gate {
            case: "a membership change to a user group that is still being created",
            start: "CreateUserGroup",
            start_request: params(&[
                ("UserGroupId", "gate-while-rbac-creating"),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
            refused: "ModifyUserGroup",
            refused_request: params(&[
                ("UserGroupId", "gate-while-rbac-creating"),
                ("UserIdsToRemove.member.1", "default"),
            ]),
            code: "InvalidUserGroupState",
            // The refusal names the group the request addressed and the status it carries,
            // then the status a change admits.
            message: format!(
                "User group gate-while-rbac-creating has status {}. Only {} user groups can \
                 be modified.",
                state::STATUS_CREATING,
                state::USER_STATUS_ACTIVE
            ),
        },
    ];

    for row in &rows {
        let started = emulator.call(row.start, &row.start_request).await;
        assert_eq!(
            started.status, 200,
            "case {:?}: {} must answer 200, got {} {}",
            row.case, row.start, started.status, started.body
        );
        let refused = emulator.call(row.refused, &row.refused_request).await;
        assert_refusal(row.case, &refused, 400, row.code, &row.message);
    }
}

#[tokio::test]
async fn a_report_does_not_wait_for_a_change_the_clock_has_not_scheduled() {
    let emulator = Emulator::new();

    // The bound on the wait: a report waits out a change the clock has already made due
    // within the transition span and nothing else, so a record whose due instant lies
    // beyond it is reported as the status it carries. The axis: WHICH phase is held —
    // a resource being created, and one on its way out.
    let created = emulator
        .call(
            "CreateCacheCluster",
            &params(&[
                ("CacheClusterId", "held-creating"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the cluster must be created, got {} {}",
        created.status, created.body
    );
    hold_pending_changes(&emulator);
    let held = emulator
        .call(
            "DescribeCacheClusters",
            &params(&[("CacheClusterId", "held-creating")]),
        )
        .await;
    assert_eq!(
        (held.status, held.text("CacheClusterStatus")),
        (200, Some(state::STATUS_CREATING)),
        "case a cluster whose change is held beyond the span: the read must report {:?} \
         rather than wait for it, got {} {}",
        state::STATUS_CREATING,
        held.status,
        held.body
    );

    // The other phase: a cache on its way out is still reported, `deleting`, while its
    // removal is held beyond the span.
    let cache = emulator
        .call(
            "CreateServerlessCache",
            &params(&[
                ("ServerlessCacheName", "held-deleting"),
                ("Engine", "valkey"),
            ]),
        )
        .await;
    assert_eq!(
        cache.status, 200,
        "the serverless cache must be created, got {} {}",
        cache.status, cache.body
    );
    let ready = emulator
        .call(
            "DescribeServerlessCaches",
            &params(&[("ServerlessCacheName", "held-deleting")]),
        )
        .await;
    assert_eq!(
        ready.text("Status"),
        Some(state::SERVERLESS_STATUS_AVAILABLE),
        "the cache must read back ready, got {}",
        ready.body
    );
    let deleted = emulator
        .call(
            "DeleteServerlessCache",
            &params(&[("ServerlessCacheName", "held-deleting")]),
        )
        .await;
    assert_eq!(
        deleted.text("ServerlessCache/Status"),
        Some(state::SERVERLESS_STATUS_DELETING),
        "the delete must answer with the cache on its way out, got {}",
        deleted.body
    );
    hold_pending_changes(&emulator);
    let leaving = emulator
        .call(
            "DescribeServerlessCaches",
            &params(&[("ServerlessCacheName", "held-deleting")]),
        )
        .await;
    assert_eq!(
        (leaving.status, leaving.text("Status")),
        (200, Some(state::SERVERLESS_STATUS_DELETING)),
        "case a removal held beyond the span: the read must report {:?} rather than wait for \
         it, got {} {}",
        state::SERVERLESS_STATUS_DELETING,
        leaving.status,
        leaving.body
    );
}
