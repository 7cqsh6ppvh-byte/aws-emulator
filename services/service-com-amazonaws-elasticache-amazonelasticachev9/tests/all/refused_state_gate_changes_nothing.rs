// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the state GATES a replication group, a Global datastore
//! and an open migration are guarded by.
//!
//! The rule under test: a call a resource's state gate refuses is answered with
//! the fault the model binds for that resource and that action — that fault's
//! HTTP status and its `awsQuery` code — carrying the sentence this service
//! words for that fault class, whose variable parts are read off the request and
//! off the stored record and from nowhere else; and the refusal WRITES NOTHING,
//! so it is answered the same way when it is sent again, the guarded resource
//! and everything it holds are left exactly as they were, and the very call the
//! gate refused is served once the work its status stood for is done.
//!
//! Two scopes are stated up front. A `StartMigration` into a group the clock
//! has settled back while the migration it carries is still open is NOT one of
//! these rows: that start conflicts with the open migration rather than with the
//! group's status, which is the dedicated already-under-migration fault the
//! model binds for the operation (pinned by `crate::start_migration`), so the
//! migration rows here hold the group where its STATUS is what refuses them. And
//! a Global datastore delete is refused on the datastore's status BEFORE the
//! members it still has are read, which the last test is about.
//!
//! The four gates below are the ones a client meets while a resource of this
//! service is busy: a delete of a group one of whose member clusters is busy, a
//! delete of a Global datastore that is still settling a change of its own, a
//! second start of a migration into a group that is applying the first, and a
//! failover of a shard the group does not have. The tables span what each gate
//! generalises over — WHICH work the member cluster is busy with, which status
//! the datastore carries and how it came to carry it, how the group is
//! partitioned, and which id names no shard of it — so no single recorded
//! request is what makes them pass.
//!
//! Every assertion goes over the wire through the same router the production
//! emulator mounts. Two things are reached through the store: the DUE INSTANT of
//! a change the clock already owes ([`hold_pending_changes`] /
//! [`release_pending_changes`] / [`settle_pending_changes`]), so a row that
//! meets a gate inside a transient phase does not depend on how fast the host
//! runs, and the open migration a group carries, which `ReplicationGroup` models
//! no member for. The statuses, the records and every answer are the handlers'
//! own.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{
    assert_refusal, hold_pending_changes, params, poll_until, release_pending_changes,
    settle_pending_changes, Emulator, Reply, REGION,
};

/// AWS's wire code for `InvalidReplicationGroupStateFault` (`awsQueryError` code
/// `InvalidReplicationGroupState`, HTTP 400), as the model binds it.
const GROUP_STATE_FAULT: &str = "InvalidReplicationGroupState";

/// AWS's wire code for `InvalidGlobalReplicationGroupStateFault`
/// (`awsQueryError` code `InvalidGlobalReplicationGroupState`, HTTP 400).
const DATASTORE_STATE_FAULT: &str = "InvalidGlobalReplicationGroupState";

/// AWS's wire code for `NodeGroupNotFoundFault` (`awsQueryError` code
/// `NodeGroupNotFoundFault`, HTTP 404).
const NODE_GROUP_NOT_FOUND_FAULT: &str = "NodeGroupNotFoundFault";

/// AWS's sentence for a group delete held up by one of its MEMBER clusters,
/// written out here rather than read off the service, so a change to the wording
/// this service answers with fails these tests. Its one variable part is the
/// member cluster that holds the delete up, which comes from the group's own
/// membership and not from the request.
fn member_state_sentence(member: &str) -> String {
    format!("Cache cluster {member} is not in a valid state to be deleted.")
}

/// AWS's sentence for a Global datastore delete refused on the datastore's own
/// status: its one variable part is that status, and nothing else is in it.
fn datastore_state_sentence(status: &str) -> String {
    format!("Cannot delete a global replication group in {status} state")
}

/// AWS's sentence for a shard the group a request named does not hold: both
/// variable parts are the request's own, and there is no trailing stop.
fn node_group_not_found_sentence(node_group_id: &str, replication_group_id: &str) -> String {
    format!("Node group {node_group_id} was not found for replication group {replication_group_id}")
}

/// AWS's sentence for a `StartMigration` the group's status does not admit: the
/// statuses a start IS accepted in, with neither the group nor the status it
/// carries in it.
///
/// This is the STATUS gate, which is what a group applying a start it was just
/// given meets. A group the clock has settled back while the migration it
/// carries is still open is another class — the start conflicts with the open
/// migration rather than with the group's status, which is the dedicated
/// `ReplicationGroupAlreadyUnderMigrationFault` the model binds for this
/// operation, pinned by `crate::start_migration` — so no row here holds a group
/// there.
const START_STATE_SENTENCE: &str =
    "Replication group must be in available or migrating status to start migration.";

/// The Region a datastore's SECONDARY member is created in: a Global datastore
/// spans Regions, so its secondary is a replication group of another one.
const SECONDARY_REGION: &str = "us-west-2";

/// Create one replication group and carry the create the clock owes it through
/// at once, so a row meets a SETTLED group without waiting the span out.
async fn settled_group(emulator: &Emulator, case: &str, id: &str, extra: &[(&str, &str)]) {
    let created = create_group_in(emulator, REGION, id, extra).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the group a row needs must be creatable, got {} {}",
        created.status, created.body
    );
    settle_pending_changes(emulator);
    let described = describe_group(emulator, id).await;
    assert_eq!(
        (described.status, described.text("ReplicationGroup/Status")),
        (200, Some(state::STATUS_AVAILABLE)),
        "case {case:?}: the group a row needs must settle at {:?}, got {} {}",
        state::STATUS_AVAILABLE,
        described.status,
        described.body
    );
}

/// `CreateReplicationGroup` for one group in `region`, answering the create's
/// own reply — the call that also ASSOCIATES a secondary, when the request names
/// the Global datastore it joins.
async fn create_group_in(
    emulator: &Emulator,
    region: &str,
    id: &str,
    extra: &[(&str, &str)],
) -> Reply {
    let mut pairs = params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "a state-gate row"),
    ]);
    pairs.extend(params(extra));
    emulator
        .call_in(region, "CreateReplicationGroup", &pairs)
        .await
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

/// `DescribeCacheClusters` for one member cluster id.
async fn describe_cluster(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call("DescribeCacheClusters", &params(&[("CacheClusterId", id)]))
        .await
}

/// `DeleteReplicationGroup` for one group id.
async fn delete_group(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call(
            "DeleteReplicationGroup",
            &params(&[("ReplicationGroupId", id)]),
        )
        .await
}

/// `TestFailover` on one shard of one group.
async fn test_failover(emulator: &Emulator, id: &str, node_group_id: &str) -> Reply {
    emulator
        .call(
            "TestFailover",
            &params(&[
                ("ReplicationGroupId", id),
                ("NodeGroupId", node_group_id),
            ]),
        )
        .await
}

/// `StartMigration` into one group from the one source endpoint `source`.
///
/// `awsQuery` indexes a wrapped list's elements from 1 beneath the `member`
/// segment, which is the layout the AWS SDKs send.
async fn start_migration(emulator: &Emulator, id: &str, source: (&str, i32)) -> Reply {
    let (address, port) = source;
    emulator
        .call(
            "StartMigration",
            &params(&[
                ("ReplicationGroupId", id),
                ("CustomerNodeEndpointList.member.1.Address", address),
                (
                    "CustomerNodeEndpointList.member.1.Port",
                    port.to_string().as_str(),
                ),
            ]),
        )
        .await
}

/// The source endpoints the migration the stored group `id` carries reads from.
///
/// `ReplicationGroup` models no member for an open migration, so this is the one
/// thing a row about one reads out of the store the handlers read.
fn stored_migration_sources(emulator: &Emulator, id: &str) -> Vec<(String, i32)> {
    emulator.with_state(|store| {
        store
            .replication_groups
            .get(id)
            .and_then(|group| group.migration.as_ref())
            .map(|migration| {
                migration
                    .source_endpoints
                    .iter()
                    .map(|endpoint| (endpoint.address.clone(), endpoint.port))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// `DescribeGlobalReplicationGroups` for one datastore, with its members.
async fn describe_datastore(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call(
            "DescribeGlobalReplicationGroups",
            &params(&[
                ("GlobalReplicationGroupId", id),
                ("ShowMemberInfo", "true"),
            ]),
        )
        .await
}

/// `DeleteGlobalReplicationGroup` for one datastore, retaining its primary or
/// not as the row asks.
async fn delete_datastore(emulator: &Emulator, id: &str, retain_primary: bool) -> Reply {
    emulator
        .call(
            "DeleteGlobalReplicationGroup",
            &params(&[
                ("GlobalReplicationGroupId", id),
                (
                    "RetainPrimaryReplicationGroup",
                    if retain_primary { "true" } else { "false" },
                ),
            ]),
        )
        .await
}

/// The WORK a row makes one member cluster of a group busy with, each of it
/// started through the operation a client starts it with.
#[derive(Debug, Clone, Copy)]
enum MemberWork {
    /// A manual snapshot of that member (`CreateSnapshot`).
    Snapshot,
    /// Its nodes restarting (`RebootCacheCluster`).
    Reboot,
    /// The replica a scale-out is still provisioning (`IncreaseReplicaCount`).
    ScaleOut,
}

/// Start `work` on the member cluster `member` of the group `id` over the wire,
/// and answer the status that member then carries.
async fn start_member_work(
    emulator: &Emulator,
    case: &str,
    work: MemberWork,
    id: &str,
    member: &str,
) -> &'static str {
    let snapshot_name = format!("{id}-gate");
    let (action, pairs, busy): (&str, Vec<(String, String)>, &'static str) = match work {
        MemberWork::Snapshot => (
            "CreateSnapshot",
            params(&[
                ("SnapshotName", snapshot_name.as_str()),
                ("CacheClusterId", member),
            ]),
            state::STATUS_SNAPSHOTTING,
        ),
        MemberWork::Reboot => (
            "RebootCacheCluster",
            params(&[
                ("CacheClusterId", member),
                // "A node ID is a numeric identifier (0001, 0002, etc.)", and a
                // member cluster of a replication group holds the one node.
                ("CacheNodeIdsToReboot.member.1", "0001"),
            ]),
            state::STATUS_REBOOTING_NODES,
        ),
        MemberWork::ScaleOut => (
            "IncreaseReplicaCount",
            params(&[
                ("ReplicationGroupId", id),
                ("NewReplicaCount", "2"),
                ("ApplyImmediately", "true"),
            ]),
            state::STATUS_CREATING,
        ),
    };
    let started = emulator.call(action, &pairs).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: the {action} a row needs must be accepted, got {} {}",
        started.status, started.body
    );
    busy
}

#[tokio::test]
async fn a_delete_refused_for_a_member_cluster_names_it_twice_and_takes_nothing() {
    // The axis: WHAT the member cluster is busy with — a manual snapshot of it,
    // its nodes restarting, a replica a scale-out is still provisioning — and
    // WHICH member of the group that is, since the sentence's one variable part
    // is read off the group's membership rather than derived from the group id.
    // The group's OWN status is part of the row because the member is judged
    // first: a group whose status stands for work its nodes are still doing is
    // refused for the node doing it rather than for itself.
    type Row = (
        &'static str,
        &'static str,
        MemberWork,
        &'static str,
        &'static str,
    );
    let rows: [Row; 3] = [
        (
            "the replica a manual snapshot is being taken of",
            "snapshot-gate",
            MemberWork::Snapshot,
            "snapshot-gate-002",
            state::STATUS_AVAILABLE,
        ),
        (
            "the primary whose nodes are restarting",
            "reboot-gate",
            MemberWork::Reboot,
            "reboot-gate-001",
            state::STATUS_AVAILABLE,
        ),
        (
            "the replica a scale-out is still provisioning",
            "scaleout-gate",
            MemberWork::ScaleOut,
            "scaleout-gate-003",
            state::STATUS_MODIFYING,
        ),
    ];

    for (case, id, work, member, group_status) in rows {
        let emulator = Emulator::new();
        settled_group(&emulator, case, id, &[("NumCacheClusters", "2")]).await;

        let busy = start_member_work(&emulator, case, work, id, member).await;
        // The work the member is busy with is held out of reach, so the gate is
        // met while it really is busy whatever the host is doing.
        hold_pending_changes(&emulator);
        let held = describe_cluster(&emulator, member).await;
        assert_eq!(
            held.text("CacheCluster/CacheClusterStatus"),
            Some(busy),
            "case {case:?}: {member} must be reported {busy:?}, got {} {}",
            held.status,
            held.body
        );

        // THE RULE: the group's state fault, naming the member that holds the
        // delete up — and it is the SAME answer the second time, because the
        // first refusal wrote nothing.
        let sentence = member_state_sentence(member);
        for attempt in ["the first delete", "the same delete again"] {
            let refused = delete_group(&emulator, id).await;
            assert_refusal(
                &format!("{case}, {attempt}"),
                &refused,
                400,
                GROUP_STATE_FAULT,
                &sentence,
            );
        }

        // The group is left exactly as it was: one group, still available, with
        // every member cluster it had.
        let described = describe_group(&emulator, id).await;
        assert_eq!(
            (
                described.status,
                described.text("ReplicationGroup/Status"),
                described.all("ReplicationGroup/ReplicationGroupId")
            ),
            (200, Some(group_status), vec![id]),
            "case {case:?}: the refused delete must leave exactly the group it refused, got {} {}",
            described.status,
            described.body
        );
        let members = described.all("MemberClusters/ClusterId");
        assert!(
            members.contains(&member),
            "case {case:?}: the group must still hold {member}, got {members:?}"
        );

        // The work is carried through by the CLOCK, and then the very call the
        // gate refused is served: the sentence stated a status to wait out.
        release_pending_changes(&emulator);
        poll_until(
            &emulator,
            REGION,
            case,
            &format!("the member cluster {member} reaching available"),
            "DescribeCacheClusters",
            &params(&[("CacheClusterId", member)]),
            |reply| reply.text("CacheCluster/CacheClusterStatus") == Some(state::STATUS_AVAILABLE),
        )
        .await;
        let deleted = delete_group(&emulator, id).await;
        assert_eq!(
            (deleted.status, deleted.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_DELETING)),
            "case {case:?}: the delete must be served once the member is settled, got {} {}",
            deleted.status,
            deleted.body
        );
    }
}

#[tokio::test]
async fn a_second_start_refused_on_the_groups_status_leaves_the_open_migration_as_it_was() {
    // The axis: how the group is partitioned, and which source endpoint each
    // request names — the second request reads from ANOTHER endpoint, so a gate
    // that let it through would show up in the endpoints the stored migration
    // reads from.
    type Row = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
        (&'static str, i32),
        (&'static str, i32),
    );
    let rows: [Row; 2] = [
        (
            "one shard",
            "migration-gate-one",
            &[
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            ("203.0.113.10", 6379),
            ("203.0.113.11", 6380),
        ),
        (
            "two shards",
            "migration-gate-two",
            &[
                ("NumNodeGroups", "2"),
                ("ReplicasPerNodeGroup", "1"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            ("198.51.100.20", 6379),
            ("198.51.100.21", 7000),
        ),
    ];

    for (case, id, extra, accepted_source, other_source) in rows {
        let emulator = Emulator::new();
        settled_group(&emulator, case, id, extra).await;
        // The other side of the gate, built before anything is held: a settled
        // group that carries no migration takes exactly the request the rows
        // below are refused, so the gate reports a rule rather than a refusal
        // this suite made unconditional.
        let idle = format!("{id}-idle");
        settled_group(&emulator, case, &idle, extra).await;

        let started = start_migration(&emulator, id, accepted_source).await;
        assert_eq!(
            (started.status, started.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_MODIFYING)),
            "case {case:?}: the first start must be accepted and leave the group applying it, \
             got {} {}",
            started.status,
            started.body
        );
        // Applying the start is work the service carries out after the call, so
        // it is held out of reach: the rows below meet a group that is really
        // applying it.
        hold_pending_changes(&emulator);

        // THE RULE: the group's state fault, worded for the statuses a start is
        // accepted in — not the dedicated already-under-migration shape — and
        // the same answer the second time.
        for attempt in ["the second start", "the same start again"] {
            let refused = start_migration(&emulator, id, other_source).await;
            assert_refusal(
                &format!("{case}, {attempt}"),
                &refused,
                400,
                GROUP_STATE_FAULT,
                START_STATE_SENTENCE,
            );
        }

        // Nothing was written: the open migration still reads from the endpoint
        // the ACCEPTED start named, and the group is still applying that start.
        let sources = stored_migration_sources(&emulator, id);
        assert_eq!(
            sources,
            vec![(accepted_source.0.to_string(), accepted_source.1)],
            "case {case:?}: the refused start must leave the open migration's sources alone, \
             got {sources:?}"
        );
        let described = describe_group(&emulator, id).await;
        assert_eq!(
            (described.status, described.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_MODIFYING)),
            "case {case:?}: the refused start must leave the group as the first left it, got {} {}",
            described.status,
            described.body
        );

        let served = start_migration(&emulator, &idle, other_source).await;
        assert_eq!(
            (served.status, served.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_MODIFYING)),
            "case {case:?}: a settled group carrying no migration must take the same start, \
             got {} {}",
            served.status,
            served.body
        );
        assert_eq!(
            stored_migration_sources(&emulator, &idle),
            vec![(other_source.0.to_string(), other_source.1)],
            "case {case:?}: the served start must record the sources IT named, got {:?}",
            stored_migration_sources(&emulator, &idle)
        );
    }
}

#[tokio::test]
async fn a_failover_of_a_shard_the_group_does_not_have_is_refused_and_spends_nothing() {
    // The axis: how many shards the group has, and the FORM of the id that names
    // no shard of it — the shard after the last one, a far higher one, and the
    // unpadded spelling of one the group does have (`NodeGroupId` is `@length`
    // 1-4 with `@pattern ^\d+$`, so each of these is a value the model admits).
    type Row = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
        &'static str,
    );
    let rows: [Row; 4] = [
        (
            "one shard, the second asked for",
            "shard-gate-next",
            &[
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            "0002",
        ),
        (
            "one shard, a far higher one asked for",
            "shard-gate-high",
            &[
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            "9999",
        ),
        (
            "one shard, asked for unpadded",
            "shard-gate-short",
            &[
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            "1",
        ),
        (
            "two shards, the third asked for",
            "shard-gate-two",
            &[
                ("NumNodeGroups", "2"),
                ("ReplicasPerNodeGroup", "1"),
                ("AutomaticFailoverEnabled", "true"),
            ],
            "0003",
        ),
    ];

    for (case, id, extra, asked) in rows {
        let emulator = Emulator::new();
        settled_group(&emulator, case, id, extra).await;
        let before = describe_group(&emulator, id).await;

        // THE RULE: the shard is resolved against the group's own node groups
        // before anything else, and an id it does not hold is the modelled
        // not-found fault naming the shard and the group the request asked
        // about — the same answer the second time.
        let sentence = node_group_not_found_sentence(asked, id);
        for attempt in ["the first call", "the same call again"] {
            let refused = test_failover(&emulator, id, asked).await;
            assert_refusal(
                &format!("{case}, {attempt}"),
                &refused,
                404,
                NODE_GROUP_NOT_FOUND_FAULT,
                &sentence,
            );
        }

        // Nothing was failed over: the group is still available, with the shards
        // it had and every member in the role it held.
        let after = describe_group(&emulator, id).await;
        assert_eq!(
            (after.status, after.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_AVAILABLE)),
            "case {case:?}: the refused failover must leave the group as it was, got {} {}",
            after.status,
            after.body
        );
        assert_eq!(
            (
                after.all("NodeGroup/NodeGroupId"),
                after.all("NodeGroupMember/CacheClusterId"),
                after.all("NodeGroupMember/CurrentRole")
            ),
            (
                before.all("NodeGroup/NodeGroupId"),
                before.all("NodeGroupMember/CacheClusterId"),
                before.all("NodeGroupMember/CurrentRole")
            ),
            "case {case:?}: the refused failover must leave the shards and the roles alone, \
             got {}",
            after.body
        );

        // And it spent nothing: a failover of a shard the group DOES have is
        // served straight afterwards, which the refused calls neither started
        // nor used up.
        let own = before
            .text("NodeGroup/NodeGroupId")
            .unwrap_or_else(|| panic!("case {case:?}: the group must report its own shard"));
        let served = test_failover(&emulator, id, own).await;
        assert_eq!(
            (served.status, served.text("ReplicationGroup/Status")),
            (200, Some(state::STATUS_MODIFYING)),
            "case {case:?}: the group's own shard must be failed over, got {} {}",
            served.status,
            served.body
        );
    }
}

/// How a row's Global datastore came to carry a status the delete does not
/// admit: straight out of the create, or out of a change of its own.
#[derive(Debug, Clone, Copy)]
enum DatastoreWork {
    Create,
    Modify,
}

#[tokio::test]
async fn a_delete_refused_on_the_datastores_status_leaves_it_and_its_member() {
    // The axis: the status the datastore carries and HOW it came to carry it —
    // a create the clock has not settled, and a change of its own the service
    // is working through — and whether the request asks for the primary to be
    // retained.
    type Row = (
        &'static str,
        &'static str,
        &'static str,
        DatastoreWork,
        &'static str,
        bool,
    );
    let rows: [Row; 2] = [
        (
            "a datastore the create has not settled",
            "datastore-gate-fresh",
            "freshgate",
            DatastoreWork::Create,
            state::STATUS_CREATING,
            true,
        ),
        (
            "a datastore working a change of its own through",
            "datastore-gate-changed",
            "changegate",
            DatastoreWork::Modify,
            state::STATUS_MODIFYING,
            false,
        ),
    ];

    for (case, primary, suffix, work, held, retain_primary) in rows {
        let emulator = Emulator::new();
        settled_group(
            &emulator,
            case,
            primary,
            &[
                ("CacheNodeType", "cache.m7g.large"),
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "true"),
            ],
        )
        .await;
        let created = emulator
            .call(
                "CreateGlobalReplicationGroup",
                &params(&[
                    ("GlobalReplicationGroupIdSuffix", suffix),
                    ("PrimaryReplicationGroupId", primary),
                ]),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the datastore a row needs must be creatable, got {} {}",
            created.status, created.body
        );
        let datastore = created
            .text("GlobalReplicationGroupId")
            .unwrap_or_else(|| panic!("case {case:?}: the create must report the stored id"))
            .to_string();
        if let DatastoreWork::Modify = work {
            settle_pending_changes(&emulator);
            let modified = emulator
                .call(
                    "ModifyGlobalReplicationGroup",
                    &params(&[
                        ("GlobalReplicationGroupId", datastore.as_str()),
                        ("ApplyImmediately", "true"),
                        ("AutomaticFailoverEnabled", "true"),
                    ]),
                )
                .await;
            assert_eq!(
                modified.status, 200,
                "case {case:?}: the change a row needs must be accepted, got {} {}",
                modified.status, modified.body
            );
        }
        // Whatever the datastore is working through is held out of reach, so the
        // gate is met in the status the row is about.
        hold_pending_changes(&emulator);
        let before = describe_datastore(&emulator, &datastore).await;
        assert_eq!(
            (before.status, before.text("GlobalReplicationGroup/Status")),
            (200, Some(held)),
            "case {case:?}: the datastore must be reported {held:?}, got {} {}",
            before.status,
            before.body
        );

        // THE RULE: the datastore's state fault, worded for the delete and
        // carrying the status the datastore is in as its one variable part —
        // and the same answer the second time.
        let sentence = datastore_state_sentence(held);
        for attempt in ["the first delete", "the same delete again"] {
            let refused = delete_datastore(&emulator, &datastore, retain_primary).await;
            assert_refusal(
                &format!("{case}, {attempt}"),
                &refused,
                400,
                DATASTORE_STATE_FAULT,
                &sentence,
            );
        }

        // Nothing was removed: the datastore still resolves, in the status it
        // was in, with the member it had.
        let after = describe_datastore(&emulator, &datastore).await;
        assert_eq!(
            (
                after.status,
                after.text("GlobalReplicationGroup/Status"),
                after.all("GlobalReplicationGroupMember/ReplicationGroupId")
            ),
            (200, Some(held), vec![primary]),
            "case {case:?}: the refused delete must leave the datastore and its member, got {} {}",
            after.status,
            after.body
        );

        // Once the change has settled, the very delete the gate refused is
        // served and the datastore stops resolving.
        release_pending_changes(&emulator);
        poll_until(
            &emulator,
            REGION,
            case,
            &format!("the Global datastore {datastore} settling at primary-only"),
            "DescribeGlobalReplicationGroups",
            &params(&[("GlobalReplicationGroupId", datastore.as_str())]),
            |reply| {
                reply.text("GlobalReplicationGroup/Status") == Some(state::STATUS_PRIMARY_ONLY)
            },
        )
        .await;
        let deleted = delete_datastore(&emulator, &datastore, retain_primary).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: the settled datastore must be deletable, got {} {}",
            deleted.status, deleted.body
        );
        let gone = describe_datastore(&emulator, &datastore).await;
        assert_eq!(
            (gone.status, gone.error_code()),
            (404, "GlobalReplicationGroupNotFoundFault"),
            "case {case:?}: the deleted datastore must stop resolving, got {} {}",
            gone.status,
            gone.body
        );
    }
}

#[tokio::test]
async fn a_delete_refused_while_a_secondary_is_associating_states_the_status_not_the_members() {
    // The case that decides the ORDER of the datastore's gates: the datastore
    // has a member the delete would have to take with it AND a transitional
    // status, and the status is what the refusal is about — the sentence states
    // the status the datastore comes out of by itself and names neither the
    // datastore nor the members it still has, so a client keying its retry on
    // that sentence is told to wait rather than to take the datastore apart.
    let case = "a secondary still associating";
    let primary = "assoc-gate-primary";
    let secondary = "assoc-gate-secondary";
    let emulator = Emulator::new();
    settled_group(
        &emulator,
        case,
        primary,
        &[
            ("CacheNodeType", "cache.m7g.large"),
            ("NumCacheClusters", "2"),
            ("AutomaticFailoverEnabled", "true"),
        ],
    )
    .await;
    let created = emulator
        .call(
            "CreateGlobalReplicationGroup",
            &params(&[
                ("GlobalReplicationGroupIdSuffix", "assocgate"),
                ("PrimaryReplicationGroupId", primary),
            ]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the datastore must be creatable, got {} {}",
        created.status, created.body
    );
    let datastore = created
        .text("GlobalReplicationGroupId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the stored id"))
        .to_string();
    settle_pending_changes(&emulator);

    // The secondary joins the datastore through the create of a replication
    // group of another Region that names it — the association itself.
    let joined = create_group_in(
        &emulator,
        SECONDARY_REGION,
        secondary,
        &[
            ("CacheNodeType", "cache.m7g.large"),
            ("NumCacheClusters", "2"),
            ("AutomaticFailoverEnabled", "true"),
            ("GlobalReplicationGroupId", datastore.as_str()),
        ],
    )
    .await;
    assert_eq!(
        joined.status, 200,
        "case {case:?}: the secondary must be able to join the datastore, got {} {}",
        joined.status, joined.body
    );
    // Working that association through is the datastore's own work, so it is
    // held out of reach: the delete below meets a datastore that really is
    // settling it, whatever the host is doing.
    hold_pending_changes(&emulator);
    let before = describe_datastore(&emulator, &datastore).await;
    assert_eq!(
        (
            before.status,
            before.text("GlobalReplicationGroup/Status"),
            before.all("GlobalReplicationGroupMember/ReplicationGroupId")
        ),
        (
            200,
            Some(state::STATUS_MODIFYING),
            vec![primary, secondary]
        ),
        "case {case:?}: the datastore must carry both members and the transitional status, \
         got {} {}",
        before.status,
        before.body
    );

    let sentence = datastore_state_sentence(state::STATUS_MODIFYING);
    for attempt in ["the first delete", "the same delete again"] {
        let refused = delete_datastore(&emulator, &datastore, true).await;
        assert_refusal(
            &format!("{case}, {attempt}"),
            &refused,
            400,
            DATASTORE_STATE_FAULT,
            &sentence,
        );
        let message = refused.error_message();
        assert!(
            !message.contains(datastore.as_str()) && !message.contains(secondary),
            "case {case:?}, {attempt}: the sentence names neither the datastore nor its members, \
             got {message:?}"
        );
    }

    // Both members are still associated, and the datastore is still settling.
    let after = describe_datastore(&emulator, &datastore).await;
    assert_eq!(
        (
            after.status,
            after.text("GlobalReplicationGroup/Status"),
            after.all("GlobalReplicationGroupMember/ReplicationGroupId")
        ),
        (
            200,
            Some(state::STATUS_MODIFYING),
            vec![primary, secondary]
        ),
        "case {case:?}: the refused delete must leave both members associated, got {} {}",
        after.status,
        after.body
    );
}
