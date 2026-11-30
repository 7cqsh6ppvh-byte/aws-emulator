// SPDX-License-Identifier: CC0-1.0

//! How MANY reads a multi-stage snapshot flow costs a client before it has converged.
//!
//! The rule under test: a change the clock owes a record is materialised by the FIRST call
//! that reads that record once the change has fallen due, so every stage of a flow costs the
//! client exactly ONE read past its due instant — never a second read, and never an
//! unbounded wait. The call that starts a stage still answers with the transient status that
//! phase carries, which is what keeps the lifecycle gates of that phase reachable
//! ([`crate::transient_phase_outlasts_the_next_call`]); what this suite adds is the BOUND
//! over stages that follow one another, which a suite polling each wait out
//! ([`crate::lifecycle_convergence`]) cannot state. A settling path that materialised an
//! owed change only for the call AFTER the one that observed it would still converge there,
//! and fails here.
//!
//! The flow driven here is the recorded snapshot round trip of a single-node cache cluster,
//! the longest chain of stages this service has: the cluster is created, a snapshot is taken
//! of it, the snapshot is copied, the source is deleted, the copy is deleted and the cluster
//! is torn down. The rows span what the rule generalises over — WHICH resource a stage is
//! about (cache cluster, snapshot, snapshot copy), WHICH phase it is in (being created,
//! being copied, being removed) and whether the settled state is a STATUS, a record that has
//! dropped out of its reader's page, or a lookup that now faults — and each stage's read
//! also asserts what the stage must have produced: a snapshot that records the cluster it
//! was taken from with one `NodeSnapshot` per node of it, a copy that is an independent
//! snapshot recording the SAME source cluster, and a copy that outlives the snapshot it was
//! copied from.
//!
//! Nothing here sleeps and nothing waits: each stage's owed change is made due through the
//! store ([`crate::harness::release_pending_changes`]) and the reads that follow are counted,
//! so the count this suite asserts is the emulator's and not the host's.
//!
//! [`Stage`] and [`reads_to_converge`] are `pub(crate)`: the OTHER recorded flow whose stages
//! follow one another — a cache written to, snapshotted, torn down and restored
//! ([`crate::snapshot_restore_round_trip_convergence_bound`]) — is bounded the same way, and
//! drives its stages through this counter rather than carrying a second copy of it.

use crate::harness::{params, release_pending_changes, Emulator, Reply};

/// The cluster every stage below acts on, and the snapshots taken of it.
const CLUSTER: &str = "bounded-round-trip";
const SOURCE: &str = "bounded-round-trip-source";
const COPY: &str = "bounded-round-trip-copy";

/// How many reads a stage is given before this suite calls it unconverged.
///
/// One is what a settling path that materialises an owed change for the call that OBSERVES
/// it needs; the slack is here so a path that needs a later call fails on the count below
/// with what each read answered, rather than on a single read's assertion.
const MAX_READS: usize = 4;

/// What the read taken after a stage's owed change has fallen due must answer.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Settled {
    /// The resource reports `value` under `path`.
    Reports {
        path: &'static str,
        value: &'static str,
    },
    /// The resource is gone from a reader that answers a name it holds nothing for with an
    /// empty page rather than a fault: nothing is reported under `path` any more.
    GoneFromPage { path: &'static str },
    /// The resource is gone from a reader that faults for a name it holds nothing for: the
    /// lookup answers this HTTP status and `awsQuery` error code.
    Gone { status: u16, code: &'static str },
}

impl Settled {
    /// Whether `reply` shows this settled state.
    fn reached(&self, reply: &Reply) -> bool {
        match *self {
            Settled::Reports { path, value } => {
                reply.status == 200 && reply.text(path) == Some(value)
            }
            Settled::GoneFromPage { path } => reply.status == 200 && reply.all(path).is_empty(),
            Settled::Gone { status, code } => reply.status == status && reply.error_code() == code,
        }
    }
}

/// One stage of the flow: the call that starts it, the transient status its own answer
/// carries, and what the reads that follow must come to report.
pub(crate) struct Stage {
    pub(crate) case: &'static str,
    pub(crate) start: &'static str,
    pub(crate) start_request: Vec<(String, String)>,
    /// Where the starting call's answer carries the resource's status, and the transient
    /// value it must report there.
    pub(crate) transient_path: &'static str,
    pub(crate) transient: &'static str,
    /// The read that follows, and the request it is made with.
    pub(crate) read: &'static str,
    pub(crate) read_request: Vec<(String, String)>,
    pub(crate) settled: Settled,
    /// What the read that converged must also report, as (element suffix, value) pairs —
    /// what the stage produced rather than which status it reached.
    pub(crate) reports: Vec<(&'static str, &'static str)>,
    /// How many `NodeSnapshot`s that read must carry, for a stage about a snapshot.
    pub(crate) node_snapshots: Option<usize>,
}

/// Drive one stage and answer with how many READS it took to observe the settled state.
pub(crate) async fn reads_to_converge(emulator: &Emulator, stage: &Stage) -> usize {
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

    // The change the clock owes falls due. The span itself is the subject of
    // [`crate::transient_phase_outlasts_the_next_call`]; what is asserted here is what the
    // reads past it cost.
    release_pending_changes(emulator);

    let mut answers: Vec<String> = Vec::new();
    for read_count in 1..=MAX_READS {
        let read = emulator.call(stage.read, &stage.read_request).await;
        if stage.settled.reached(&read) {
            for (path, value) in &stage.reports {
                assert_eq!(
                    read.text(path),
                    Some(*value),
                    "case {:?}: the read that converged must report {path} {value:?}, got {:?} \
                     in {}",
                    stage.case,
                    read.text(path),
                    read.body
                );
            }
            if let Some(expected) = stage.node_snapshots {
                assert_eq!(
                    read.all("NodeSnapshot/CacheNodeId").len(),
                    expected,
                    "case {:?}: the read that converged must carry {expected} NodeSnapshot(s), \
                     got {}",
                    stage.case,
                    read.body
                );
            }
            return read_count;
        }
        answers.push(format!("{} {}", read.status, read.body));
    }
    panic!(
        "case {:?}: {} never reported {:?} in {MAX_READS} reads past the due instant; the reads \
         answered {answers:?}",
        stage.case, stage.read, stage.settled
    );
}

#[tokio::test]
async fn every_stage_of_the_snapshot_round_trip_converges_in_one_read() {
    let emulator = Emulator::new();

    // The flow, in the order a client drives it. Each row's starting call depends on the
    // previous row having converged, which is what makes the total below the cost of the
    // whole round trip rather than of one stage.
    let stages = [
        Stage {
            case: "the single-node cluster being created",
            start: "CreateCacheCluster",
            start_request: params(&[
                ("CacheClusterId", CLUSTER),
                ("Engine", "redis"),
                ("CacheNodeType", "cache.t4g.micro"),
                ("NumCacheNodes", "1"),
                ("SnapshotRetentionLimit", "0"),
            ]),
            transient_path: "CacheClusterStatus",
            transient: "creating",
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", CLUSTER)]),
            settled: Settled::Reports {
                path: "CacheClusterStatus",
                value: "available",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "a snapshot being taken of it",
            start: "CreateSnapshot",
            start_request: params(&[("CacheClusterId", CLUSTER), ("SnapshotName", SOURCE)]),
            transient_path: "SnapshotStatus",
            transient: "creating",
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", SOURCE)]),
            settled: Settled::Reports {
                path: "SnapshotStatus",
                value: "available",
            },
            // A snapshot of a cluster records the cluster it was taken from, with one node
            // snapshot per node of it — one, for a single-node cluster.
            reports: vec![("Snapshot/CacheClusterId", CLUSTER)],
            node_snapshots: Some(1),
        },
        Stage {
            case: "that snapshot being copied",
            start: "CopySnapshot",
            start_request: params(&[("SourceSnapshotName", SOURCE), ("TargetSnapshotName", COPY)]),
            transient_path: "SnapshotStatus",
            transient: "creating",
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", COPY)]),
            settled: Settled::Reports {
                path: "SnapshotStatus",
                value: "available",
            },
            // The copy is a snapshot of the SAME source cluster, carrying the node snapshots
            // the source captured: copying does not retake the snapshot.
            reports: vec![
                ("Snapshot/CacheClusterId", CLUSTER),
                ("Snapshot/SnapshotName", COPY),
            ],
            node_snapshots: Some(1),
        },
        Stage {
            case: "the source snapshot being deleted",
            start: "DeleteSnapshot",
            start_request: params(&[("SnapshotName", SOURCE)]),
            transient_path: "SnapshotStatus",
            transient: "deleting",
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", SOURCE)]),
            settled: Settled::GoneFromPage {
                path: "Snapshot/SnapshotName",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "the copy being deleted",
            start: "DeleteSnapshot",
            start_request: params(&[("SnapshotName", COPY)]),
            transient_path: "SnapshotStatus",
            transient: "deleting",
            read: "DescribeSnapshots",
            read_request: params(&[("SnapshotName", COPY)]),
            settled: Settled::GoneFromPage {
                path: "Snapshot/SnapshotName",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
        Stage {
            case: "the cluster being torn down",
            start: "DeleteCacheCluster",
            start_request: params(&[("CacheClusterId", CLUSTER)]),
            transient_path: "CacheClusterStatus",
            transient: "deleting",
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", CLUSTER)]),
            settled: Settled::Gone {
                status: 404,
                code: "CacheClusterNotFound",
            },
            reports: Vec::new(),
            node_snapshots: None,
        },
    ];

    let mut reads = 0;
    for stage in &stages[..3] {
        reads += reads_to_converge(&emulator, stage).await;
    }

    // The two snapshots exist at once: a copy is a second snapshot, not a second view of the
    // one it was taken from.
    let listed = emulator.call("DescribeSnapshots", &params(&[])).await;
    let names = listed.all("Snapshot/SnapshotName");
    for name in [SOURCE, COPY] {
        assert!(
            names.contains(&name),
            "case {name:?}: both snapshots must be reported at once, got {names:?}"
        );
    }

    reads += reads_to_converge(&emulator, &stages[3]).await;

    // And the copy outlives its source: deleting the snapshot a copy was taken from takes
    // nothing away from the copy.
    let survivor = emulator
        .call("DescribeSnapshots", &params(&[("SnapshotName", COPY)]))
        .await;
    assert_eq!(
        survivor.status, 200,
        "case {COPY:?}: DescribeSnapshots must answer 200 for the surviving copy, got {} {}",
        survivor.status, survivor.body
    );
    assert_eq!(
        survivor.text("SnapshotStatus"),
        Some("available"),
        "case {COPY:?}: the copy must outlive the deletion of its source, still available, got \
         {:?} in {}",
        survivor.text("SnapshotStatus"),
        survivor.body
    );
    assert_eq!(
        survivor.text("Snapshot/CacheClusterId"),
        Some(CLUSTER),
        "case {COPY:?}: the survivor still records the cluster it was taken from, got {:?} in {}",
        survivor.text("Snapshot/CacheClusterId"),
        survivor.body
    );
    assert_eq!(
        survivor.all("NodeSnapshot/CacheNodeId").len(),
        1,
        "case {COPY:?}: the survivor still carries the source's one NodeSnapshot, got {}",
        survivor.body
    );

    for stage in &stages[4..] {
        reads += reads_to_converge(&emulator, stage).await;
    }

    // One read per stage: the whole round trip converges in a bounded number of reads, so a
    // client waiting each stage out waits for ONE look past its due instant.
    assert_eq!(
        reads,
        stages.len(),
        "case the recorded round trip: every stage must converge in ONE read past its due \
         instant, so its {} stages cost {} reads, got {reads}",
        stages.len(),
        stages.len()
    );
}
