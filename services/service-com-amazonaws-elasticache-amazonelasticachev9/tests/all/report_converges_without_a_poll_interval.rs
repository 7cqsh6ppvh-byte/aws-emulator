// SPDX-License-Identifier: CC0-1.0

//! What a REPORT of this service answers while the clock still owes a change, and how a
//! client reaches the settled state.
//!
//! The rule under test: a report answers the state the records are in AS OF NOW and waits for
//! nothing — so the ONE read a client takes straight after a mutating call still reports the
//! TRANSIENT status that call answered with, because the transition span out-lasts the next
//! request. The other half of the rule is asserted here too: the state gate that phase closes
//! refuses the mutation issued straight after the starting call, so the span is not zero. A
//! client reaches the settled state the way it does against the real service: by POLLING the
//! matching report until the status it waits for is the one answered.
//!
//! Why this is a suite of its own: a read that slept until an outstanding change fell due
//! would hide every transient phase from the caller — the status a create answers with would
//! be unobservable through the reader that reports it, and the refusals that phase carries
//! would be unreachable through a flow that reads before it acts. What this suite pins is that
//! a report is a pure observation of the clock: it neither advances a change nor waits for
//! one.
//!
//! Nothing here sleeps for a span: the transient half holds the outstanding change out of
//! reach ([`crate::harness::hold_pending_changes`]), and the settled half makes it due
//! ([`crate::harness::release_pending_changes`]) and looks again under a generous deadline
//! ([`crate::harness::poll_until`]). Its companions are
//! [`crate::transient_phase_outlasts_the_next_call`] (the span out-lasts the next MUTATING
//! call) and [`crate::first_read_sees_the_settled_state`] (the first read past a DUE change
//! reports the settled state).

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{
    assert_refusal, hold_pending_changes, params, poll_until, release_pending_changes, Emulator,
    Reply, REGION, TEST_NODE_TYPE,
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
/// carries, and what the report answers inside the span and once the clock has carried it.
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
    /// What the report must also carry once the stage has settled, as (element suffix, value)
    /// pairs — what the stage produced rather than which status it reached.
    reports: Vec<(&'static str, &'static str)>,
    /// How many `NodeSnapshot`s the settled read must carry, for a stage about a snapshot.
    node_snapshots: Option<usize>,
}

/// Drive one stage: the mutating call, then ONE report.
///
/// The mutating call's own answer must carry the transient status; the report taken while the
/// change the clock owes is still outstanding must NOT answer the settled state, because a
/// report waits for nothing; and once that change is made due, the report answers it.
async fn assert_the_report_shows_the_phase_then_settles(
    emulator: &Emulator,
    stage: &Stage,
) -> Reply {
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

    // The change is held out of reach, so what the report answers is about the rule and not
    // about how fast the host runs: a report of a record the clock still owes a change does
    // not answer the settled state.
    hold_pending_changes(emulator);
    let inside = emulator.call(stage.read, &stage.read_request).await;
    match stage.settled {
        Settled::Reports { path, value } => {
            assert_eq!(
                inside.status, 200,
                "case {:?}: {} must answer 200 inside the span, got {} {}",
                stage.case, stage.read, inside.status, inside.body
            );
            assert_ne!(
                inside.text(path),
                Some(value),
                "case {:?}: the {} taken inside the span must not report the settled \
                 {value:?} at {path}, got {}",
                stage.case,
                stage.read,
                inside.body
            );
        }
        Settled::GoneFromPage { path } => {
            assert!(
                !inside.all(path).is_empty(),
                "case {:?}: the {} taken inside the span must still report the resource at \
                 {path}, got {}",
                stage.case,
                stage.read,
                inside.body
            );
        }
        Settled::Gone { .. } => {
            assert_eq!(
                inside.status, 200,
                "case {:?}: the {} taken inside the span must still report the resource, got \
                 {} {}",
                stage.case, stage.read, inside.status, inside.body
            );
        }
    }

    // And once the clock has made the change due, the report answers the settled state —
    // looked for again until it holds, the way a client polls a status out.
    release_pending_changes(emulator);
    let read = match stage.settled {
        Settled::Reports { path, value } => {
            poll_until(
                emulator,
                REGION,
                stage.case,
                &format!("{} reporting {value:?} at {path}", stage.read),
                stage.read,
                &stage.read_request,
                |reply| reply.status == 200 && reply.text(path) == Some(value),
            )
            .await
        }
        Settled::GoneFromPage { path } => {
            poll_until(
                emulator,
                REGION,
                stage.case,
                &format!("{} reporting no {path}", stage.read),
                stage.read,
                &stage.read_request,
                |reply| reply.status == 200 && reply.all(path).is_empty(),
            )
            .await
        }
        Settled::Gone { status, code } => {
            poll_until(
                emulator,
                REGION,
                stage.case,
                &format!("{} answering {status} {code}", stage.read),
                stage.read,
                &stage.read_request,
                |reply| (reply.status, reply.error_code()) == (status, code),
            )
            .await
        }
    };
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
async fn a_report_inside_the_span_shows_the_phase_and_the_clock_settles_it() {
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
        assert_the_report_shows_the_phase_then_settles(&emulator, stage).await;
    }
}

#[tokio::test]
async fn the_whole_snapshot_round_trip_is_driven_stage_by_stage() {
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
        assert_the_report_shows_the_phase_then_settles(&emulator, stage).await;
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

    assert_the_report_shows_the_phase_then_settles(&emulator, &stages[3]).await;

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
        assert_the_report_shows_the_phase_then_settles(&emulator, stage).await;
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
async fn the_span_the_phase_holds_still_closes_the_gate_on_the_next_mutation() {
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
async fn a_report_answers_the_phase_a_record_is_in_rather_than_waiting_for_it() {
    let emulator = Emulator::new();

    // A report answers the record as it stands, so a record the clock still owes a change is
    // reported with the status it carries. The axis: WHICH phase is held — a resource being
    // created, and one on its way out.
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
        "case a cluster the clock still owes its transition: the read must report {:?} \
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
    // The cache has to be ready before it can be deleted, which it reaches by the clock: the
    // read is taken again until the status it owes is the one answered, under a deadline far
    // above the span.
    let ready = poll_until(
        &emulator,
        REGION,
        "the serverless cache settling at available",
        "DescribeServerlessCaches reporting the cache ready",
        "DescribeServerlessCaches",
        &params(&[("ServerlessCacheName", "held-deleting")]),
        |reply| reply.text("Status") == Some(state::SERVERLESS_STATUS_AVAILABLE),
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
        "case a removal the clock has not carried yet: the read must report {:?} rather than \
         wait for it, got {} {}",
        state::SERVERLESS_STATUS_DELETING,
        leaving.status,
        leaving.body
    );
}
