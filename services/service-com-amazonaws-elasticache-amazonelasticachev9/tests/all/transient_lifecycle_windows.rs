// SPDX-License-Identifier: CC0-1.0

//! That the transient lifecycle phase a call puts a resource in is OBSERVABLE to the
//! client that issued it, and that the state gate belonging to that phase refuses inside
//! it with the modelled fault, its `awsQuery` code and its sentence.
//!
//! The rule under test: while this service still owes a resource the transition a call
//! scheduled, every read of that resource reports the transient status the record carries
//! (a report waits an outstanding change out before it answers, so what is asserted here is
//! a change the clock has NOT made due),
//! each operation the model gates on that resource's state is refused with its state fault
//! — naming the resource the request addressed and the status the store holds for it — and
//! the refusal leaves the resource exactly where it was; once the transition falls due the
//! same operation is accepted, and once a teardown's removal falls due the resource's own
//! reader answers its not-found fault.
//!
//! Why this is a suite of its own: a window a client cannot observe makes every lifecycle
//! state gate of the service unreachable. A caller that creates a cluster and reboots it,
//! applies a change and polls for it, or deletes a cache and polls for the record to go,
//! is then told the resource is ready the instant the create returns and has a mutation
//! AWS refuses accepted — and the retry-until-available loop every SDK waiter and every
//! provisioning tool is built out of is never exercised. The companions
//! [`crate::transient_phase_outlasts_the_next_call`] (the SPAN out-lasts the next request)
//! and [`crate::first_read_sees_the_settled_state`] (the settled value is reported once it
//! falls due) assert the two halves this one joins: the gates themselves.
//!
//! Nothing here sleeps for a span or asserts on the wall clock. Each row holds the change
//! the clock owes out of reach ([`hold_pending_changes`]) once the call that started the
//! work has answered, so neither the transient status it then reads over the wire nor what
//! the GATE answers depends on how fast the host runs, and reaches the settled resource by
//! looking again until it is there ([`poll_until`]) rather than by waiting a fixed time.

use crate::harness::{
    assert_refusal, hold_pending_changes, params, poll_until, release_pending_changes, Emulator,
    Reply, REGION, TEST_NODE_TYPE,
};

/// How ElastiCache refuses a reboot of a cluster whose state does not admit one: the
/// sentence states the rule — the states a reboot IS accepted in — and then names the
/// cluster the request addressed and the state the store holds for it.
///
/// Written out here rather than taken from the service, so the row asserts the sentence a
/// client reads rather than whatever the handler happens to format. The accepted set is the
/// one the operation's own refusal publishes; `CacheCluster$CacheClusterStatus` documents
/// the value list the variable part is drawn from
/// (`smithy_query(query="doc",shape="CacheCluster",member="CacheClusterStatus")`:
/// "available, creating, deleted, deleting, incompatible-network, modifying, rebooting
/// cluster nodes, restore-failed, or snapshotting").
fn reboot_refusal(cluster: &str, status: &str) -> String {
    format!(
        "Can only reboot cache clusters with state in: available, incompatible-parameters, \
         snapshotting. Cluster {cluster} has state: {status}."
    )
}

/// Read `action` again until it reports `want` at `path`, and answer with that reply.
async fn poll_status(
    emulator: &Emulator,
    case: &str,
    action: &str,
    request: &[(String, String)],
    path: &str,
    want: &'static str,
) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        &format!("{action} reporting {want:?} at {path}"),
        action,
        request,
        move |reply| reply.text(path) == Some(want),
    )
    .await
}

/// Read `action` again until it is refused, and answer with that refusal.
async fn poll_until_refused(
    emulator: &Emulator,
    case: &str,
    action: &str,
    request: &[(String, String)],
) -> Reply {
    poll_until(
        emulator,
        REGION,
        case,
        &format!("{action} answering the resource's not-found fault"),
        action,
        request,
        |reply| reply.status != 200,
    )
    .await
}

/// Assert `action` was accepted, and answer with the reply.
async fn accepted(
    emulator: &Emulator,
    case: &str,
    action: &str,
    request: &[(String, String)],
) -> Reply {
    let reply = emulator.call(action, request).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {action} must answer 200, got {} {}",
        reply.status, reply.body
    );
    reply
}

/// One row of the creating-window table: the resource whose create leaves work owed, the
/// read that reports its status, the mutation that window gates, and the refusal that
/// mutation is answered with.
struct CreatingWindow {
    case: &'static str,
    create: &'static str,
    create_request: Vec<(String, String)>,
    read: &'static str,
    read_request: Vec<(String, String)>,
    /// Where the read reports the resource's status.
    status_path: &'static str,
    /// The status the create leaves the resource in, and the one the gate reports.
    transient: &'static str,
    /// The status the clock owes the resource once the create's work falls due.
    settled: &'static str,
    gated: &'static str,
    gated_request: Vec<(String, String)>,
    code: &'static str,
    message: String,
}

#[tokio::test]
async fn a_gated_mutation_is_refused_while_the_resource_is_still_being_created() {
    let emulator = Emulator::new();

    // The axis: WHICH resource is still being created, and so which state fault, code and
    // sentence the mutation issued inside that window is answered with. Each row is a
    // different gate (a reboot, a backup, a delete of a group, a delete of an RBAC group)
    // over a different resource, and every row's variable parts are read off the request it
    // sent and the status the store holds.
    let rows = [
        CreatingWindow {
            case: "a reboot of a cluster that is still being created",
            create: "CreateCacheCluster",
            create_request: params(&[
                ("CacheClusterId", "window-reboot"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "window-reboot")]),
            status_path: "CacheClusterStatus",
            transient: "creating",
            settled: "available",
            gated: "RebootCacheCluster",
            gated_request: params(&[
                ("CacheClusterId", "window-reboot"),
                ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
            ]),
            code: "InvalidCacheClusterState",
            message: reboot_refusal("window-reboot", "creating"),
        },
        CreatingWindow {
            case: "a snapshot of a cluster that is still being created",
            create: "CreateCacheCluster",
            create_request: params(&[
                ("CacheClusterId", "window-snapped"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "window-snapped")]),
            status_path: "CacheClusterStatus",
            transient: "creating",
            settled: "available",
            gated: "CreateSnapshot",
            gated_request: params(&[
                ("SnapshotName", "window-snap"),
                ("CacheClusterId", "window-snapped"),
            ]),
            code: "InvalidCacheClusterState",
            // The requirement a backup has of its source, stating the state it needs and
            // naming no value of the request.
            message: "Cluster must be in available state in order to create a snapshot.".to_string(),
        },
        CreatingWindow {
            case: "a delete of a replication group that is still being created",
            create: "CreateReplicationGroup",
            create_request: params(&[
                ("ReplicationGroupId", "window-group"),
                ("ReplicationGroupDescription", "a group deleted too early"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheClusters", "2"),
                ("AutomaticFailoverEnabled", "false"),
            ]),
            read: "DescribeReplicationGroups",
            read_request: params(&[("ReplicationGroupId", "window-group")]),
            status_path: "ReplicationGroup/Status",
            transient: "creating",
            settled: "available",
            gated: "DeleteReplicationGroup",
            gated_request: params(&[("ReplicationGroupId", "window-group")]),
            code: "InvalidReplicationGroupState",
            // Deleting a group deletes the clusters it is made of, so the member still
            // being provisioned is the resource the refusal names — and the member ids of
            // a group are the group's id with an ordinal suffix.
            message: "Cache cluster window-group-001 is not in a valid state to be deleted."
                .to_string(),
        },
        CreatingWindow {
            case: "a delete of a user group that is still being created",
            create: "CreateUserGroup",
            create_request: params(&[
                ("UserGroupId", "window-rbac"),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
            read: "DescribeUserGroups",
            read_request: params(&[("UserGroupId", "window-rbac")]),
            status_path: "Status",
            transient: "creating",
            settled: "active",
            gated: "DeleteUserGroup",
            gated_request: params(&[("UserGroupId", "window-rbac")]),
            code: "InvalidUserGroupState",
            // The group the request addressed, the status the store holds for it, and then
            // the statuses a delete admits — which is what a caller waiting to tear the
            // group down needs to know.
            message: "User group window-rbac has status creating. Only active or create-failed \
                      user groups can be deleted."
                .to_string(),
        },
    ];

    for row in &rows {
        let created = accepted(&emulator, row.case, row.create, &row.create_request).await;
        // The change the create left the clock owing is held out of reach from here: this
        // row is about the WINDOW that create opened, and a report answers once an
        // OUTSTANDING change has fallen due (`state::settled_report_instant`), so what the
        // reads below answer is asserted on a change the clock has not made due rather
        // than on how fast the host runs.
        hold_pending_changes(&emulator);
        let first = emulator.call(row.read, &row.read_request).await;
        assert_eq!(
            first.text(row.status_path),
            Some(row.transient),
            "case {:?}: the {} issued inside the window {} opened must report {:?}, got {:?} \
             in {}",
            row.case,
            row.read,
            row.create,
            row.transient,
            first.text(row.status_path),
            first.body
        );

        // The gate belonging to that window refuses with the modelled fault, naming the
        // resource the request addressed and the status the store holds for it.
        let refused = emulator.call(row.gated, &row.gated_request).await;
        assert_refusal(row.case, &refused, 400, row.code, &row.message);

        // A refusal changes nothing: the resource is still in the phase it was in, so a
        // client's retry loop sees the same status it polled before it tried.
        let after = emulator.call(row.read, &row.read_request).await;
        assert_eq!(
            after.text(row.status_path),
            Some(row.transient),
            "case {:?}: the refused {} must leave the resource {:?}, got {:?} in {} (create \
             answered {})",
            row.case,
            row.gated,
            row.transient,
            after.text(row.status_path),
            after.body,
            created.status
        );

        // Once the create's work falls due, the resource settles and the very same request
        // is accepted — the gate is about the phase, not about the request.
        release_pending_changes(&emulator);
        poll_status(
            &emulator,
            row.case,
            row.read,
            &row.read_request,
            row.status_path,
            row.settled,
        )
        .await;
        accepted(&emulator, row.case, row.gated, &row.gated_request).await;
    }
}

/// One row of the reboot table: how a cluster is put in `status`, and whether a reboot
/// issued while it holds that status is accepted.
struct RebootState {
    case: &'static str,
    cluster: &'static str,
    /// The engine the cluster runs, where the row's own call needs a particular one: a
    /// scale-out is a Memcached change (a Redis cluster runs one node), a backup a Redis
    /// one.
    engine: &'static str,
    /// Whether the cluster has to be settled `available` before the call below.
    from_available: bool,
    /// The call that puts the cluster in `status`, and its request.
    enter: &'static str,
    enter_request: Vec<(String, String)>,
    status: &'static str,
    /// Whether a reboot is one of the operations that status admits.
    reboot_accepted: bool,
}

#[tokio::test]
async fn the_reboot_gate_judges_the_state_the_cluster_is_actually_in() {
    let emulator = Emulator::new();

    // The axis: WHICH state the cluster is in when the reboot arrives — the variable part
    // of the refusal's sentence — spanning the phases this service's own calls put a
    // cluster in, and both of the reachable states the reboot's published rule accepts.
    let rows = [
        RebootState {
            case: "a cluster still being created",
            cluster: "reboot-creating",
            engine: "redis",
            from_available: false,
            enter: "CreateCacheCluster",
            enter_request: params(&[
                ("CacheClusterId", "reboot-creating"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            status: "creating",
            reboot_accepted: false,
        },
        RebootState {
            case: "a cluster carrying an immediate change",
            cluster: "reboot-modifying",
            engine: "memcached",
            from_available: true,
            enter: "ModifyCacheCluster",
            enter_request: params(&[
                ("CacheClusterId", "reboot-modifying"),
                ("NumCacheNodes", "2"),
                ("ApplyImmediately", "true"),
            ]),
            status: "modifying",
            reboot_accepted: false,
        },
        RebootState {
            case: "a cluster already rebooting from an earlier call",
            cluster: "reboot-twice",
            engine: "redis",
            from_available: true,
            enter: "RebootCacheCluster",
            enter_request: params(&[
                ("CacheClusterId", "reboot-twice"),
                ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
            ]),
            status: "rebooting cluster nodes",
            reboot_accepted: false,
        },
        RebootState {
            case: "a cluster on its way out",
            cluster: "reboot-deleting",
            engine: "redis",
            from_available: true,
            enter: "DeleteCacheCluster",
            enter_request: params(&[("CacheClusterId", "reboot-deleting")]),
            status: "deleting",
            reboot_accepted: false,
        },
        RebootState {
            case: "a cluster being snapshotted",
            cluster: "reboot-snapshotting",
            engine: "redis",
            from_available: true,
            enter: "CreateSnapshot",
            enter_request: params(&[
                ("SnapshotName", "reboot-snap"),
                ("CacheClusterId", "reboot-snapshotting"),
            ]),
            status: "snapshotting",
            reboot_accepted: true,
        },
    ];

    for row in &rows {
        let create = params(&[
            ("CacheClusterId", row.cluster),
            ("Engine", row.engine),
            ("CacheNodeType", TEST_NODE_TYPE),
            ("NumCacheNodes", "1"),
        ]);
        let read = params(&[("CacheClusterId", row.cluster)]);
        if row.from_available {
            accepted(&emulator, row.case, "CreateCacheCluster", &create).await;
            release_pending_changes(&emulator);
            poll_status(
                &emulator,
                row.case,
                "DescribeCacheClusters",
                &read,
                "CacheClusterStatus",
                "available",
            )
            .await;
        }
        accepted(&emulator, row.case, row.enter, &row.enter_request).await;
        // The phase is held where the row needs it, so what the gate answers is about the
        // STATUS and not about how fast this host runs.
        hold_pending_changes(&emulator);
        let described = emulator.call("DescribeCacheClusters", &read).await;
        assert_eq!(
            described.text("CacheClusterStatus"),
            Some(row.status),
            "case {:?}: the cluster must report {:?} after {}, got {:?} in {}",
            row.case,
            row.status,
            row.enter,
            described.text("CacheClusterStatus"),
            described.body
        );

        let reboot = params(&[
            ("CacheClusterId", row.cluster),
            ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
        ]);
        let rebooted = emulator.call("RebootCacheCluster", &reboot).await;
        if row.reboot_accepted {
            assert_eq!(
                rebooted.status, 200,
                "case {:?}: a reboot of a cluster in {:?} must be accepted, got {} {}",
                row.case, row.status, rebooted.status, rebooted.body
            );
        } else {
            assert_refusal(
                row.case,
                &rebooted,
                400,
                "InvalidCacheClusterState",
                &reboot_refusal(row.cluster, row.status),
            );
        }
        // Whatever the answer, the row leaves nothing held for the next one.
        release_pending_changes(&emulator);
    }
}

#[tokio::test]
async fn an_immediate_scale_out_is_observable_while_it_runs_and_converges_on_the_new_count() {
    let emulator = Emulator::new();
    let cluster = "scale-out";
    let read = params(&[("CacheClusterId", cluster)]);
    accepted(
        &emulator,
        "an immediate scale-out",
        "CreateCacheCluster",
        &params(&[
            ("CacheClusterId", cluster),
            ("Engine", "memcached"),
            ("CacheNodeType", TEST_NODE_TYPE),
            ("NumCacheNodes", "1"),
        ]),
    )
    .await;
    release_pending_changes(&emulator);
    poll_status(
        &emulator,
        "an immediate scale-out",
        "DescribeCacheClusters",
        &read,
        "CacheClusterStatus",
        "available",
    )
    .await;

    // A change asked for immediately takes the cluster out of `available`: the call that
    // starts the node work answers with the status the work put the cluster in.
    let modified = accepted(
        &emulator,
        "an immediate scale-out",
        "ModifyCacheCluster",
        &params(&[
            ("CacheClusterId", cluster),
            ("NumCacheNodes", "2"),
            ("ApplyImmediately", "true"),
        ]),
    )
    .await;
    assert_eq!(
        modified.text("CacheClusterStatus"),
        Some("modifying"),
        "ModifyCacheCluster(ApplyImmediately) must answer with the cluster modifying, got {:?} \
         in {}",
        modified.text("CacheClusterStatus"),
        modified.body
    );
    // The change the clock owes is held out of reach from here, so what a read answers
    // inside the window the change opened is about the WINDOW and not about how fast the
    // host runs: a report answers once an OUTSTANDING change has fallen due
    // (`state::settled_report_instant`).
    hold_pending_changes(&emulator);
    let polled = emulator.call("DescribeCacheClusters", &read).await;
    assert_eq!(
        polled.text("CacheClusterStatus"),
        Some("modifying"),
        "a poll inside the window an immediate change opened must report the cluster \
         modifying, got {:?} in {}",
        polled.text("CacheClusterStatus"),
        polled.body
    );

    // The window gates a reboot, and the refusal leaves the change running.
    let rebooted = emulator
        .call(
            "RebootCacheCluster",
            &params(&[
                ("CacheClusterId", cluster),
                ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
            ]),
        )
        .await;
    assert_refusal(
        "a reboot during an immediate scale-out",
        &rebooted,
        400,
        "InvalidCacheClusterState",
        &reboot_refusal(cluster, "modifying"),
    );
    let still = emulator.call("DescribeCacheClusters", &read).await;
    assert_eq!(
        still.text("CacheClusterStatus"),
        Some("modifying"),
        "the refused reboot must leave the cluster modifying, got {:?} in {}",
        still.text("CacheClusterStatus"),
        still.body
    );

    // The change the client asked for is what the cluster converges on, and the reboot it
    // was refused is then accepted.
    release_pending_changes(&emulator);
    let settled = poll_status(
        &emulator,
        "an immediate scale-out",
        "DescribeCacheClusters",
        &read,
        "CacheClusterStatus",
        "available",
    )
    .await;
    assert_eq!(
        settled.text("NumCacheNodes"),
        Some("2"),
        "the settled cluster must hold the node count the modify asked for, got {:?} in {}",
        settled.text("NumCacheNodes"),
        settled.body
    );
    accepted(
        &emulator,
        "an immediate scale-out",
        "RebootCacheCluster",
        &params(&[
            ("CacheClusterId", cluster),
            ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
        ]),
    )
    .await;
}

/// One row of the teardown table: the resource a delete only BEGINS to take away, the
/// status it reports while the teardown runs, and the not-found fault its own reader
/// answers once the removal falls due.
struct Teardown {
    case: &'static str,
    create: &'static str,
    create_request: Vec<(String, String)>,
    read: &'static str,
    read_request: Vec<(String, String)>,
    status_path: &'static str,
    available: &'static str,
    delete: &'static str,
    delete_request: Vec<(String, String)>,
    /// Where the DELETE's own answer carries the resource's status.
    delete_status_path: &'static str,
    deleting: &'static str,
    not_found_status: u16,
    not_found_code: &'static str,
    not_found_message: String,
    /// Another operation on the dead name, which answers the same fault; `None` where the
    /// reader above is the only one the row is about.
    also_refused: Option<(&'static str, Vec<(String, String)>)>,
}

#[tokio::test]
async fn a_teardown_is_observable_before_the_name_answers_its_not_found_fault() {
    let emulator = Emulator::new();

    // The axis: WHICH resource is being taken away — a cluster, a replication group, a
    // serverless cache — and so which status its reader reports while the teardown runs and
    // which not-found fault, code and sentence that name answers afterwards.
    let rows = [
        Teardown {
            case: "a cache cluster being taken away",
            create: "CreateCacheCluster",
            create_request: params(&[
                ("CacheClusterId", "gone-cluster"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "gone-cluster")]),
            status_path: "CacheClusterStatus",
            available: "available",
            delete: "DeleteCacheCluster",
            delete_request: params(&[("CacheClusterId", "gone-cluster")]),
            delete_status_path: "CacheClusterStatus",
            deleting: "deleting",
            not_found_status: 404,
            not_found_code: "CacheClusterNotFound",
            not_found_message: "CacheCluster not found: gone-cluster".to_string(),
            also_refused: Some((
                "RebootCacheCluster",
                params(&[
                    ("CacheClusterId", "gone-cluster"),
                    ("CacheNodeIdsToReboot.CacheNodeId.1", "0001"),
                ]),
            )),
        },
        Teardown {
            case: "a replication group being taken away",
            create: "CreateReplicationGroup",
            create_request: params(&[
                ("ReplicationGroupId", "gone-group"),
                ("ReplicationGroupDescription", "a group taken away again"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheClusters", "1"),
                ("AutomaticFailoverEnabled", "false"),
            ]),
            read: "DescribeReplicationGroups",
            read_request: params(&[("ReplicationGroupId", "gone-group")]),
            status_path: "ReplicationGroup/Status",
            available: "available",
            delete: "DeleteReplicationGroup",
            delete_request: params(&[("ReplicationGroupId", "gone-group")]),
            delete_status_path: "ReplicationGroup/Status",
            deleting: "deleting",
            not_found_status: 404,
            not_found_code: "ReplicationGroupNotFoundFault",
            not_found_message: "ReplicationGroup gone-group not found.".to_string(),
            also_refused: None,
        },
        Teardown {
            case: "a serverless cache being taken away",
            create: "CreateServerlessCache",
            create_request: params(&[
                ("ServerlessCacheName", "gone-serverless"),
                ("Engine", "valkey"),
            ]),
            read: "DescribeServerlessCaches",
            read_request: params(&[("ServerlessCacheName", "gone-serverless")]),
            status_path: "Status",
            available: "available",
            delete: "DeleteServerlessCache",
            delete_request: params(&[("ServerlessCacheName", "gone-serverless")]),
            delete_status_path: "ServerlessCache/Status",
            deleting: "deleting",
            not_found_status: 404,
            not_found_code: "ServerlessCacheNotFoundFault",
            not_found_message: "Serverless cache with name gone-serverless not found.".to_string(),
            also_refused: Some((
                "ModifyServerlessCache",
                params(&[
                    ("ServerlessCacheName", "gone-serverless"),
                    ("Description", "a change nothing holds a cache for"),
                ]),
            )),
        },
    ];

    for row in &rows {
        accepted(&emulator, row.case, row.create, &row.create_request).await;
        release_pending_changes(&emulator);
        poll_status(
            &emulator,
            row.case,
            row.read,
            &row.read_request,
            row.status_path,
            row.available,
        )
        .await;

        // The delete only BEGINS the teardown: it answers with the resource in its leaving
        // status, and a read taken while the removal is still OUTSTANDING reports the record
        // as it stands rather than the resource's absence — which is what lets a client log
        // what it took away, and tell "the delete has begun" from "this name was never
        // mine". The removal is held out of reach for that read, because a report answers
        // once an outstanding change has fallen due (`state::settled_report_instant`).
        let deleted = accepted(&emulator, row.case, row.delete, &row.delete_request).await;
        assert_eq!(
            deleted.text(row.delete_status_path),
            Some(row.deleting),
            "case {:?}: {} must answer with the resource {:?}, got {:?} in {}",
            row.case,
            row.delete,
            row.deleting,
            deleted.text(row.delete_status_path),
            deleted.body
        );
        hold_pending_changes(&emulator);
        let polled = emulator.call(row.read, &row.read_request).await;
        assert_eq!(
            (polled.status, polled.text(row.status_path)),
            (200, Some(row.deleting)),
            "case {:?}: the {} issued inside the teardown {} began must still report {:?}, \
             got {} {}",
            row.case,
            row.read,
            row.delete,
            row.deleting,
            polled.status,
            polled.body
        );

        // Only once the removal falls due is the name one the account does not hold, and
        // then every operation addressed to it answers that resource's not-found fault.
        release_pending_changes(&emulator);
        let missing = poll_until_refused(&emulator, row.case, row.read, &row.read_request).await;
        assert_refusal(
            row.case,
            &missing,
            row.not_found_status,
            row.not_found_code,
            &row.not_found_message,
        );
        if let Some((action, request)) = &row.also_refused {
            let refused = emulator.call(action, request).await;
            assert_refusal(
                row.case,
                &refused,
                row.not_found_status,
                row.not_found_code,
                &row.not_found_message,
            );
        }
    }
}
