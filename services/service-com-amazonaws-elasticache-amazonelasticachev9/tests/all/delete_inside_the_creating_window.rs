// SPDX-License-Identifier: CC0-1.0

//! That the state gate on `DeleteReplicationGroup` is reachable on the clock AS IT RUNS: the
//! two-call sequence a provisioning tool issues — create a replication group, then tear it
//! down without waiting for it — is refused, with NOTHING holding the transition back.
//!
//! The rule under test: a delete of a replication group is served only while every member
//! cache cluster the group is made of is in a state a delete may begin from (`available`); a
//! member in any other state — a group whose create the clock has not carried through being
//! the case here — is refused `InvalidReplicationGroupState` (HTTP 400) naming THAT member
//! cluster, nothing is mutated, and the same call is served once the clock has settled the
//! group.
//!
//! What the neighbouring suites state and what this one adds. The gate rows of
//! [`crate::replication_group_delete`] hold the change the clock owes out of reach
//! ([`crate::harness::HELD_OUT_OF_REACH`]) before the delete arrives, which keeps the WORDING
//! they assert independent of the host, and
//! [`crate::transient_phase_outlasts_the_next_call`] already drives ONE live-clock row of this
//! gate: a single-shape group created and then deleted as the very next call. What is left to
//! state is the rest of the class on the clock as it runs — that the refusal names the right
//! member for every SHAPE a group can have, that it names the member as the service STORES it
//! whatever case the request used, that the two members which change what a delete takes are
//! judged only AFTER the gate (so a delete carrying them is refused the same way and stores
//! nothing), and that the gate is a WINDOW: the identical delete, extras and all, is served
//! once the clock has settled the group. No row reaches into the store and nothing sleeps for
//! a span: the only wait is [`crate::harness::poll_until`], which looks again until the group
//! reports `available`.
//!
//! The table spans what the rule generalises over: the group's SHAPE (its only member, a
//! primary that has a replica, the first shard of a partitioned keyspace), the ENGINE and
//! encryption the create asks for, how the request SPELLS the id, and the two members that
//! change what a delete takes (`FinalSnapshotIdentifier`, `RetainPrimaryCluster`). Both halves
//! are one test because the second observes the window closing on the very groups the refused
//! deletes of the first had to leave alone.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{assert_refusal, params, poll_until, Emulator, Reply, REGION};

/// One row: the case, the id as the REQUEST spells it and as the service STORES it, the pairs
/// that create the group, the member cluster the refusal must name, and the extra pairs the
/// delete carries.
struct WindowCase {
    case: &'static str,
    requested_id: &'static str,
    stored_id: &'static str,
    create_extra: &'static [(&'static str, &'static str)],
    /// The member cluster the refusal names: the first member of the group's first shard,
    /// under the id ElastiCache derives from the group id (`<group>-00N`, and
    /// `<group>-000S-00N` once the keyspace is partitioned).
    member: &'static str,
    delete_extra: &'static [(&'static str, &'static str)],
}

/// The rows of this suite; see the module docs for the axis each one moves along.
fn cases() -> Vec<WindowCase> {
    vec![
        WindowCase {
            case: "a one-node Valkey group with in-transit encryption",
            requested_id: "window-lone-rg",
            stored_id: "window-lone-rg",
            create_extra: &[
                ("Engine", "valkey"),
                ("EngineVersion", "8.0"),
                ("CacheNodeType", "cache.t3.micro"),
                ("NumCacheClusters", "1"),
                ("TransitEncryptionEnabled", "true"),
            ],
            member: "window-lone-rg-001",
            delete_extra: &[],
        },
        WindowCase {
            case: "a primary that has a replica",
            requested_id: "window-pair-rg",
            stored_id: "window-pair-rg",
            create_extra: &[("NumCacheClusters", "2")],
            member: "window-pair-rg-001",
            delete_extra: &[],
        },
        WindowCase {
            case: "a partitioned keyspace",
            requested_id: "window-split-rg",
            stored_id: "window-split-rg",
            create_extra: &[("NumNodeGroups", "2"), ("ReplicasPerNodeGroup", "0")],
            member: "window-split-rg-0001-001",
            delete_extra: &[],
        },
        WindowCase {
            case: "an id the request spells in mixed case",
            requested_id: "Window-Mixed-RG",
            stored_id: "window-mixed-rg",
            create_extra: &[("ReplicasPerNodeGroup", "0")],
            member: "window-mixed-rg-001",
            delete_extra: &[],
        },
        WindowCase {
            case: "a delete that also asks for a final snapshot",
            requested_id: "window-snap-rg",
            stored_id: "window-snap-rg",
            create_extra: &[("ReplicasPerNodeGroup", "0")],
            member: "window-snap-rg-001",
            delete_extra: &[("FinalSnapshotIdentifier", FINAL_SNAPSHOT)],
        },
        WindowCase {
            case: "a delete that asks to retain the primary",
            requested_id: "window-retain-rg",
            stored_id: "window-retain-rg",
            create_extra: &[("ReplicasPerNodeGroup", "0")],
            member: "window-retain-rg-001",
            delete_extra: &[("RetainPrimaryCluster", "true")],
        },
    ]
}

/// The final snapshot the one row that asks for one names; it must not exist while the delete
/// that would take it is refused.
const FINAL_SNAPSHOT: &str = "window-snap-rg-final";

/// `CreateReplicationGroup` for one row.
async fn create_group(emulator: &Emulator, row: &WindowCase) -> Reply {
    let mut pairs = params(&[
        ("ReplicationGroupId", row.requested_id),
        (
            "ReplicationGroupDescription",
            "a group deleted before it settles",
        ),
    ]);
    pairs.extend(params(row.create_extra));
    emulator.call("CreateReplicationGroup", &pairs).await
}

/// `DeleteReplicationGroup` for one row, as the request spells the id.
async fn delete_group(emulator: &Emulator, row: &WindowCase) -> Reply {
    let mut pairs = params(&[("ReplicationGroupId", row.requested_id)]);
    pairs.extend(params(row.delete_extra));
    emulator.call("DeleteReplicationGroup", &pairs).await
}

/// `DescribeReplicationGroups` for one group id.
async fn describe_group(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call(
            "DescribeReplicationGroups",
            &params(&[("ReplicationGroupId", id)]),
        )
        .await
}

#[tokio::test]
async fn a_delete_issued_straight_after_the_create_is_refused_naming_the_member_cluster() {
    let emulator = Emulator::new();
    let rows = cases();

    // Phase one: per row, the create and the delete that follows it with nothing in between,
    // which is the sequence this suite exists for. The groups are created one after another
    // and none of them is waited for here, so the spans their creates owe overlap.
    for row in &rows {
        let created = create_group(&emulator, row).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: the create must answer 200, got {} {}",
            row.case, created.status, created.body
        );
        assert_eq!(
            created.text("ReplicationGroup/Status"),
            Some(state::STATUS_CREATING),
            "case {:?}: the create must answer with the group being created, got {:?} in {}",
            row.case,
            created.text("ReplicationGroup/Status"),
            created.body
        );
        assert!(
            created.all("MemberClusters/ClusterId").contains(&row.member),
            "case {:?}: the create must report {} among the group's members, got {:?}",
            row.case,
            row.member,
            created.all("MemberClusters/ClusterId")
        );

        let refused = delete_group(&emulator, row).await;
        assert_refusal(
            row.case,
            &refused,
            400,
            "InvalidReplicationGroupState",
            &format!(
                "Cache cluster {} is not in a valid state to be deleted.",
                row.member
            ),
        );

        // A refused delete takes nothing: the group still resolves and no teardown of it has
        // begun. The status itself is the clock's — the group is `creating` until the span
        // falls due and `available` after it — so what is asserted here is that the refusal
        // moved it to neither `deleting` nor out of the store.
        let still = describe_group(&emulator, row.stored_id).await;
        assert_eq!(
            still.status, 200,
            "case {:?}: the refused delete must leave the group resolving, got {} {}",
            row.case, still.status, still.body
        );
        assert_ne!(
            still.text("ReplicationGroup/Status"),
            Some(state::STATUS_DELETING),
            "case {:?}: the refused delete must not have begun a teardown, got {}",
            row.case,
            still.body
        );
    }

    // The final snapshot the one row asked for is not taken either: a refused delete writes
    // no snapshot under the name it named.
    let absent = emulator
        .call(
            "DescribeSnapshots",
            &params(&[("SnapshotName", FINAL_SNAPSHOT)]),
        )
        .await;
    assert_eq!(
        (absent.status, absent.all("Snapshot/SnapshotName")),
        (200, Vec::new()),
        "case a refused delete's final snapshot: {FINAL_SNAPSHOT} must not be stored, got {} {}",
        absent.status,
        absent.body
    );

    // Phase two: the gate is a WINDOW. Once the clock has settled each group — reached by
    // looking again, never by waiting a fixed time — the very same delete, extra members and
    // all, is served and answers the group going away.
    for row in &rows {
        poll_until(
            &emulator,
            REGION,
            row.case,
            "the group settling at available",
            "DescribeReplicationGroups",
            &params(&[("ReplicationGroupId", row.stored_id)]),
            |reply| reply.text("ReplicationGroup/Status") == Some(state::STATUS_AVAILABLE),
        )
        .await;
        let deleted = delete_group(&emulator, row).await;
        assert_eq!(
            (deleted.status, deleted.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_DELETING)),
            "case {:?}: the settled group must be deletable, got {} {}",
            row.case,
            deleted.status,
            deleted.body
        );
    }

    // And the snapshot that delete asked for is stored, which is what says the extra member
    // was acceptable all along and the refusal above was the state gate's own.
    let taken = emulator
        .call(
            "DescribeSnapshots",
            &params(&[("SnapshotName", FINAL_SNAPSHOT)]),
        )
        .await;
    assert_eq!(
        (taken.status, taken.text("Snapshot/SnapshotName")),
        (200, Some(FINAL_SNAPSHOT)),
        "case a served delete's final snapshot: {FINAL_SNAPSHOT} must be stored, got {} {}",
        taken.status,
        taken.body
    );
}
