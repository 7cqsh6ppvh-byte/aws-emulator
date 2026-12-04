// SPDX-License-Identifier: CC0-1.0

//! What becomes of an RBAC user group's ASSOCIATIONS when the resource on the other end of
//! one ceases to exist.
//!
//! RULE: a resource whose removal this service has carried through is gone from every read of
//! the account — so every OTHER record that reported it stops reporting it, and every gate
//! that was held by it stops holding. A user group reports the replication groups and the
//! serverless caches it is associated to (`UserGroup$ReplicationGroups`,
//! `UserGroup$ServerlessCaches`) and `DeleteUserGroup` refuses a group an attached resource
//! still grants access through, so a user group whose resource has been torn down reports it
//! no longer and can itself be deleted. The other half of the rule is the window before that:
//! while the resource still EXISTS the association stands and the gate holds.
//!
//! The rows span what the rule generalises over: WHICH kind of resource the association names
//! (a replication group, a serverless cache), HOW it was attached (named by the create, added
//! by a later `ModifyReplicationGroup`), how many shards the group's keyspace is partitioned
//! over (one, three — the cluster-mode shape), and WHICH call takes the resource away
//! (`DeleteReplicationGroup`, `DeleteServerlessCache`, a `DeleteGlobalReplicationGroup` that
//! does not retain its primary).
//!
//! And because the removal is owed by the CLOCK rather than by a reader, the last test holds it
//! for a client that makes no call about the resource at all: whichever user-group call arrives
//! first once the removal is due — the report, or the delete the association was holding — is
//! the one that must resolve the resource to nothing.
//!
//! Every assertion goes over the wire through the same router the production emulator mounts.
//! Nothing here waits a fixed time for a status: the due instant of the change the clock owes
//! is released and the condition is looked for again through the shared poll helper.

use crate::harness::{
    assert_refusal, params, poll_until, release_pending_changes, settle_pending_changes, Emulator,
    Reply, REGION, TEST_NODE_TYPE,
};

/// The status a settled user group reports, which is what makes it deletable.
const USER_GROUP_ACTIVE: &str = "active";

/// What the resource an association names is, how it is attached, and what takes it away.
enum Resource {
    /// A replication group the CREATE attached, with `shards` node groups.
    GroupAttachedAtCreate { shards: usize },
    /// A replication group a later `ModifyReplicationGroup` attached.
    GroupAttachedByModify,
    /// A replication group that is the primary of a Global datastore, taken away by the
    /// delete of that datastore rather than by a delete of its own.
    DatastorePrimary {
        /// `GlobalReplicationGroupIdSuffix`, and the id the datastore is then stored under.
        suffix: &'static str,
        datastore: &'static str,
    },
    /// A serverless cache, which carries at most one user group of its own.
    ServerlessCache,
}

/// One row: the user group, the resource attached to it, and where that association is
/// reported.
struct Row {
    case: &'static str,
    /// The `UserGroupId` this row attaches and then frees.
    group: &'static str,
    /// The resource's own identifier.
    resource: &'static str,
    kind: Resource,
    /// The element the user group reports this kind of association at.
    reported_at: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "an unpartitioned replication group the create attached",
        group: "assoc-one-shard-group",
        resource: "assoc-one-shard-rg",
        kind: Resource::GroupAttachedAtCreate { shards: 1 },
        reported_at: "ReplicationGroups/member",
    },
    // The issue's own shape: a cluster-mode group whose keyspace is partitioned over three
    // shards, torn down with every member cluster it is made of.
    Row {
        case: "a cluster-mode replication group of three shards",
        group: "assoc-three-shard-group",
        resource: "assoc-three-shard-rg",
        kind: Resource::GroupAttachedAtCreate { shards: 3 },
        reported_at: "ReplicationGroups/member",
    },
    Row {
        case: "a replication group a later modify attached",
        group: "assoc-modified-group",
        resource: "assoc-modified-rg",
        kind: Resource::GroupAttachedByModify,
        reported_at: "ReplicationGroups/member",
    },
    Row {
        case: "a replication group taken away with its Global datastore",
        group: "assoc-datastore-group",
        resource: "assoc-datastore-rg",
        kind: Resource::DatastorePrimary {
            suffix: "assoc",
            datastore: "ldgnf-assoc",
        },
        reported_at: "ReplicationGroups/member",
    },
    Row {
        case: "a serverless cache",
        group: "assoc-serverless-group",
        resource: "assoc-serverless-cache",
        kind: Resource::ServerlessCache,
        reported_at: "ServerlessCaches/member",
    },
];

/// Create the user group `id`, holding the built-in `default` user a group "needs to contain",
/// and leave it settled — a group still coming up is not one a serverless cache may be
/// attached to, and not one a delete admits.
async fn active_user_group(emulator: &Emulator, case: &str, id: &str) {
    let created = emulator
        .call(
            "CreateUserGroup",
            &params(&[
                ("UserGroupId", id),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateUserGroup {id} must answer 200, got {} {}",
        created.status, created.body
    );
    settle_pending_changes(emulator);
    let described = emulator
        .call("DescribeUserGroups", &params(&[("UserGroupId", id)]))
        .await;
    assert_eq!(
        described.text("member/Status"),
        Some(USER_GROUP_ACTIVE),
        "case {case:?}: the user group {id} must be active before it is attached, got {}",
        described.body
    );
}

/// `DescribeUserGroups` for one user group.
async fn user_group_report(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .call("DescribeUserGroups", &params(&[("UserGroupId", id)]))
        .await
}

/// Create the replication group `id`, attached to the user groups `attach` names, and look
/// again until it reports `available`.
///
/// `shards` is how many node groups its keyspace is partitioned over: more than one is a
/// cluster-mode group, which is made of one member cache cluster per shard.
async fn available_group(
    emulator: &Emulator,
    case: &str,
    id: &str,
    shards: usize,
    attach: Option<&str>,
) {
    let mut pairs = params(&[
        ("ReplicationGroupId", id),
        ("ReplicationGroupDescription", "an RBAC-attached group"),
        ("Engine", "redis"),
        ("CacheNodeType", TEST_NODE_TYPE),
        // RBAC replaces the password a client would otherwise authenticate with, so a group
        // a user group governs carries encryption in transit.
        ("TransitEncryptionEnabled", "true"),
    ]);
    match shards {
        1 => pairs.extend(params(&[("NumCacheClusters", "1")])),
        many => pairs.extend(params(&[
            ("ClusterMode", "enabled"),
            ("NumNodeGroups", &many.to_string()),
            ("ReplicasPerNodeGroup", "0"),
        ])),
    }
    if let Some(group) = attach {
        pairs.extend(params(&[("UserGroupIds.member.1", group)]));
    }
    let created = emulator.call("CreateReplicationGroup", &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateReplicationGroup {id} must answer 200, got {} {}",
        created.status, created.body
    );
    poll_until(
        emulator,
        REGION,
        case,
        "the replication group reaching available",
        "DescribeReplicationGroups",
        &params(&[("ReplicationGroupId", id)]),
        |reply| reply.text("ReplicationGroup/Status") == Some("available"),
    )
    .await;
}

/// Stand up the resource of `row`, attached to the row's user group, and leave it in the
/// status a delete of it is admitted from.
async fn attached_resource(emulator: &Emulator, row: &Row) {
    match row.kind {
        Resource::GroupAttachedAtCreate { shards } => {
            available_group(emulator, row.case, row.resource, shards, Some(row.group)).await;
        }
        Resource::GroupAttachedByModify => {
            available_group(emulator, row.case, row.resource, 1, None).await;
            let modified = emulator
                .call(
                    "ModifyReplicationGroup",
                    &params(&[
                        ("ReplicationGroupId", row.resource),
                        ("UserGroupIdsToAdd.member.1", row.group),
                        ("ApplyImmediately", "true"),
                    ]),
                )
                .await;
            assert_eq!(
                modified.status, 200,
                "case {:?}: the attach must answer 200, got {} {}",
                row.case, modified.status, modified.body
            );
            poll_until(
                emulator,
                REGION,
                row.case,
                "the attached replication group settling at available",
                "DescribeReplicationGroups",
                &params(&[("ReplicationGroupId", row.resource)]),
                |reply| reply.text("ReplicationGroup/Status") == Some("available"),
            )
            .await;
        }
        Resource::DatastorePrimary { suffix, datastore } => {
            available_group(emulator, row.case, row.resource, 1, Some(row.group)).await;
            let created = emulator
                .call(
                    "CreateGlobalReplicationGroup",
                    &params(&[
                        ("GlobalReplicationGroupIdSuffix", suffix),
                        ("PrimaryReplicationGroupId", row.resource),
                        ("GlobalReplicationGroupDescription", "the datastore"),
                    ]),
                )
                .await;
            assert_eq!(
                created.status, 200,
                "case {:?}: CreateGlobalReplicationGroup must answer 200, got {} {}",
                row.case, created.status, created.body
            );
            poll_until(
                emulator,
                REGION,
                row.case,
                "the datastore settling",
                "DescribeGlobalReplicationGroups",
                &params(&[("GlobalReplicationGroupId", datastore)]),
                |reply| {
                    reply.text("GlobalReplicationGroup/Status") == Some("primary-only")
                        || reply.text("GlobalReplicationGroup/Status") == Some("available")
                },
            )
            .await;
        }
        Resource::ServerlessCache => {
            let created = emulator
                .call(
                    "CreateServerlessCache",
                    &params(&[
                        ("ServerlessCacheName", row.resource),
                        ("Engine", "redis"),
                        ("UserGroupId", row.group),
                    ]),
                )
                .await;
            assert_eq!(
                created.status, 200,
                "case {:?}: CreateServerlessCache must answer 200, got {} {}",
                row.case, created.status, created.body
            );
            poll_until(
                emulator,
                REGION,
                row.case,
                "the serverless cache reaching available",
                "DescribeServerlessCaches",
                &params(&[("ServerlessCacheName", row.resource)]),
                |reply| reply.text("member/Status") == Some("available"),
            )
            .await;
        }
    }
}

/// Take the resource of `row` away and look again until it stops resolving, which is when the
/// service has carried its removal through.
async fn remove_resource(emulator: &Emulator, row: &Row) {
    let (action, request, read, read_request) = match row.kind {
        Resource::DatastorePrimary { datastore, .. } => (
            "DeleteGlobalReplicationGroup",
            params(&[
                ("GlobalReplicationGroupId", datastore),
                ("RetainPrimaryReplicationGroup", "false"),
            ]),
            "DescribeReplicationGroups",
            params(&[("ReplicationGroupId", row.resource)]),
        ),
        Resource::ServerlessCache => (
            "DeleteServerlessCache",
            params(&[("ServerlessCacheName", row.resource)]),
            "DescribeServerlessCaches",
            params(&[("ServerlessCacheName", row.resource)]),
        ),
        _ => (
            "DeleteReplicationGroup",
            params(&[("ReplicationGroupId", row.resource)]),
            "DescribeReplicationGroups",
            params(&[("ReplicationGroupId", row.resource)]),
        ),
    };
    let deleted = emulator.call(action, &request).await;
    assert_eq!(
        deleted.status, 200,
        "case {:?}: {action} must answer 200, got {} {}",
        row.case, deleted.status, deleted.body
    );
    // The removal is what the CLOCK owes from the call that asked for it: its due instant is
    // released rather than waited out, and the absence is then looked for again.
    release_pending_changes(emulator);
    let gone = poll_until(
        emulator,
        REGION,
        row.case,
        "the resource ceasing to exist",
        read,
        &read_request,
        |reply| reply.status != 200,
    )
    .await;
    assert_eq!(
        gone.status, 404,
        "case {:?}: a removed resource must be refused the modelled not-found, got {} {}",
        row.case, gone.status, gone.body
    );
}

/// How `DeleteUserGroup` refuses a group an attached resource still grants access through.
fn still_associated(group: &str, resource: &str) -> String {
    format!(
        "User group {group} is associated with {resource}; it must be disassociated before it \
         can be deleted."
    )
}

#[tokio::test]
async fn a_user_group_stops_reporting_and_holding_a_resource_that_has_ceased_to_exist() {
    let emulator = Emulator::new();
    for row in ROWS {
        active_user_group(&emulator, row.case, row.group).await;
        attached_resource(&emulator, row).await;

        // While the resource exists, both ends of the association are in force: the user
        // group reports it, and the delete of that user group is refused for it.
        let attached = user_group_report(&emulator, row.group).await;
        assert!(
            attached.all(row.reported_at).contains(&row.resource),
            "case {:?}: the user group must report {} at {}, got {}",
            row.case,
            row.resource,
            row.reported_at,
            attached.body
        );
        let refused = emulator
            .call("DeleteUserGroup", &params(&[("UserGroupId", row.group)]))
            .await;
        assert_refusal(
            row.case,
            &refused,
            400,
            "InvalidUserGroupState",
            &still_associated(row.group, row.resource),
        );

        remove_resource(&emulator, row).await;

        // The resource is gone, so the association is: the user group reports it no longer.
        let freed = user_group_report(&emulator, row.group).await;
        assert_eq!(
            freed.status, 200,
            "case {:?}: DescribeUserGroups must answer 200, got {} {}",
            row.case, freed.status, freed.body
        );
        assert!(
            !freed.all(row.reported_at).contains(&row.resource),
            "case {:?}: the user group must not report {}, a resource the account no longer \
             has, got {}",
            row.case,
            row.resource,
            freed.body
        );
        assert_eq!(
            freed.text("member/Status"),
            Some(USER_GROUP_ACTIVE),
            "case {:?}: the user group itself must still be active, got {}",
            row.case,
            freed.body
        );

        // And the gate that association held is lifted: the user group can be deleted.
        let deleted = emulator
            .call("DeleteUserGroup", &params(&[("UserGroupId", row.group)]))
            .await;
        assert_eq!(
            (deleted.status, deleted.text("Status")),
            (200, Some("deleting")),
            "case {:?}: the user group must be deletable once its resource is gone, got {} {}",
            row.case,
            deleted.status,
            deleted.body
        );
    }
}

#[tokio::test]
async fn only_the_association_the_removed_resource_held_is_freed() {
    // The other half of the rule: a removal frees the association that WENT and no other, so
    // a second user group attached to a second replication group reports it still and is
    // still held back by it.
    let emulator = Emulator::new();
    let rows = [
        ("the group whose resource is removed", "pair-gone-group", "pair-gone-rg"),
        ("the group whose resource stays", "pair-kept-group", "pair-kept-rg"),
    ];
    for (case, group, resource) in rows {
        active_user_group(&emulator, case, group).await;
        available_group(&emulator, case, resource, 1, Some(group)).await;
    }

    let (removed_case, removed_group, removed_resource) = rows[0];
    remove_resource(
        &emulator,
        &Row {
            case: removed_case,
            group: removed_group,
            resource: removed_resource,
            kind: Resource::GroupAttachedAtCreate { shards: 1 },
            reported_at: "ReplicationGroups/member",
        },
    )
    .await;

    let freed = user_group_report(&emulator, removed_group).await;
    assert!(
        freed.all("ReplicationGroups/member").is_empty(),
        "case {removed_case:?}: the user group must report no replication group, got {}",
        freed.body
    );
    let deleted = emulator
        .call("DeleteUserGroup", &params(&[("UserGroupId", removed_group)]))
        .await;
    assert_eq!(
        deleted.status, 200,
        "case {removed_case:?}: the freed user group must be deletable, got {} {}",
        deleted.status, deleted.body
    );

    let (kept_case, kept_group, kept_resource) = rows[1];
    let kept = user_group_report(&emulator, kept_group).await;
    assert_eq!(
        kept.all("ReplicationGroups/member"),
        vec![kept_resource],
        "case {kept_case:?}: the other user group must still report {kept_resource}, got {}",
        kept.body
    );
    let still_refused = emulator
        .call("DeleteUserGroup", &params(&[("UserGroupId", kept_group)]))
        .await;
    assert_refusal(
        kept_case,
        &still_refused,
        400,
        "InvalidUserGroupState",
        &still_associated(kept_group, kept_resource),
    );
}

/// Which user-group call is the ONLY one made once the removal of the attached replication
/// group has fallen due: the report, and the delete that the association was holding.
const FIRST_CALL: &[(&str, bool)] = &[
    ("the report is the first call once the removal is due", true),
    ("the delete is the first call once the removal is due", false),
];

#[tokio::test]
async fn a_user_group_call_materialises_the_removal_of_its_resource_itself() {
    // The removal is owed by the CLOCK — due at that instant whether or not anybody called —
    // so whichever call of this service arrives first once it is due is the one that must
    // resolve the resource to nothing. Here that call is about the USER GROUP alone: no read
    // of a replication group happens between the due instant and the assertion, so a surface
    // that only reported what another operation had already materialised fails here.
    //
    // Each row gets a store of its own, because a call made for one row would otherwise be
    // the call that materialised the other row's removal.
    for (case, report_first) in FIRST_CALL {
        let emulator = Emulator::new();
        let group = "sole-call-group";
        let resource = "sole-call-rg";
        active_user_group(&emulator, case, group).await;
        available_group(&emulator, case, resource, 1, Some(group)).await;

        let deleted = emulator
            .call(
                "DeleteReplicationGroup",
                &params(&[("ReplicationGroupId", resource)]),
            )
            .await;
        assert_eq!(
            (deleted.status, deleted.text("ReplicationGroup/Status")),
            (200, Some("deleting")),
            "case {case:?}: the delete must answer the group going away, got {} {}",
            deleted.status,
            deleted.body
        );
        // Only the due INSTANT is moved; nothing has observed the removal yet.
        release_pending_changes(&emulator);

        if *report_first {
            let freed = user_group_report(&emulator, group).await;
            assert!(
                freed.all("ReplicationGroups/member").is_empty(),
                "case {case:?}: the first DescribeUserGroups once the removal is due must \
                 report no replication group, got {}",
                freed.body
            );
        }
        let answered = emulator
            .call("DeleteUserGroup", &params(&[("UserGroupId", group)]))
            .await;
        assert_eq!(
            (answered.status, answered.text("Status")),
            (200, Some("deleting")),
            "case {case:?}: DeleteUserGroup must not be held by a replication group the \
             account no longer has, got {} {}",
            answered.status,
            answered.body
        );
    }
}
