// SPDX-License-Identifier: CC0-1.0

//! That the transient lifecycle window a call opens is observable to the read that FOLLOWS
//! it with NOTHING holding the clock back — the two-call sequence every SDK waiter, every
//! teardown loop and every provisioning tool issues against the real service.
//!
//! The rule under test: a lifecycle transition this service owes a resource — a create's
//! `creating`, an immediate change's `modifying`, a delete's `deleting` and the removal
//! behind it — falls due a fixed, NON-ZERO span after the call that scheduled it
//! ([`state::CLUSTER_TRANSITION`]) and is materialised only once that instant has passed, so
//! the next request a client sends reports the resource in the transient phase that call put
//! it in; for a delete, the record still resolves at all. The companion suites
//! [`crate::transient_lifecycle_windows`] and [`crate::transient_phase_outlasts_the_next_call`]
//! hold the owed change out of reach before the read that observes the phase — which is what
//! keeps the GATES they assert independent of the host — so the half they cannot state is the
//! one here: that the span out-lasts the read that follows it, for a report and not only for
//! the mutation gates.
//!
//! Why that half is worth a suite: a span shorter than one request round trip, or a report
//! that settles an outstanding change before answering, closes every window before the
//! client's first poll. The resource then reads ready the instant its create returns, a
//! deleted name resolves to nothing on the first poll instead of to a record in `deleting`,
//! and every lifecycle state gate of this service is unreachable even though the gates
//! themselves refuse correctly. A client cannot then tell "the work has begun" from "this
//! call never took effect for this name".
//!
//! Nothing here sleeps for a span or asserts on the wall clock, and no row manipulates the
//! store: a status the clock owes is reached by looking again
//! ([`crate::harness::poll_until`], whose deadline is generous), never by waiting a fixed
//! time, and the resources a row needs settled are started together so their spans overlap.

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::harness::{params, poll_until, Emulator, Reply, REGION, TEST_NODE_TYPE};

/// Assert `action` was accepted, and answer with the reply.
async fn accepted(emulator: &Emulator, case: &str, action: &str, request: &[(String, String)]) -> Reply {
    let reply = emulator.call(action, request).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {action} must answer 200, got {} {}",
        reply.status, reply.body
    );
    reply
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

/// Read `action` again until the name stops resolving, and answer with that refusal.
async fn poll_until_gone(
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

/// One window row: the call that opens the window, where its own answer carries the
/// resource's status, and the read issued straight after it — which must report the same
/// transient status, because the change the clock owes is still outstanding when it answers.
struct Window {
    case: &'static str,
    start: &'static str,
    start_request: Vec<(String, String)>,
    /// Where the starting call's answer carries the resource's status.
    start_status_path: &'static str,
    read: &'static str,
    read_request: Vec<(String, String)>,
    /// Where the read reports the resource's status.
    read_status_path: &'static str,
    transient: &'static str,
}

/// Drive one row: the starting call, then the read that follows it on the clock as it runs.
async fn assert_the_next_read_is_inside_the_window(emulator: &Emulator, row: &Window) {
    let started = accepted(emulator, row.case, row.start, &row.start_request).await;
    assert_eq!(
        started.text(row.start_status_path),
        Some(row.transient),
        "case {:?}: {} must answer with the resource {:?}, got {:?} in {}",
        row.case,
        row.start,
        row.transient,
        started.text(row.start_status_path),
        started.body
    );

    let read = emulator.call(row.read, &row.read_request).await;
    assert_eq!(
        read.status, 200,
        "case {:?}: the {} issued straight after {} must still resolve the resource, got {} {}",
        row.case, row.read, row.start, read.status, read.body
    );
    assert_eq!(
        read.text(row.read_status_path),
        Some(row.transient),
        "case {:?}: the {} issued straight after {} must report {:?}, got {:?} in {}",
        row.case,
        row.read,
        row.start,
        row.transient,
        read.text(row.read_status_path),
        read.body
    );
}

#[tokio::test]
async fn the_read_that_follows_a_create_is_inside_the_creating_window() {
    let emulator = Emulator::new();

    // The axis: WHICH resource was created, and so which reader reports it and which
    // transient value that resource's own status member carries while it is not ready.
    let rows = [
        Window {
            case: "a cache cluster that has just been created",
            start: "CreateCacheCluster",
            start_request: params(&[
                ("CacheClusterId", "unheld-cluster"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            start_status_path: "CacheClusterStatus",
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "unheld-cluster")]),
            read_status_path: "CacheClusterStatus",
            transient: state::STATUS_CREATING,
        },
        Window {
            case: "a replication group that has just been created",
            start: "CreateReplicationGroup",
            start_request: params(&[
                ("ReplicationGroupId", "unheld-group"),
                ("ReplicationGroupDescription", "a group read back at once"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheClusters", "1"),
                ("AutomaticFailoverEnabled", "false"),
            ]),
            start_status_path: "ReplicationGroup/Status",
            read: "DescribeReplicationGroups",
            read_request: params(&[("ReplicationGroupId", "unheld-group")]),
            read_status_path: "ReplicationGroup/Status",
            transient: state::STATUS_CREATING,
        },
        Window {
            case: "a serverless cache that has just been created",
            start: "CreateServerlessCache",
            start_request: params(&[
                ("ServerlessCacheName", "unheld-serverless"),
                ("Engine", "valkey"),
            ]),
            start_status_path: "ServerlessCache/Status",
            read: "DescribeServerlessCaches",
            read_request: params(&[("ServerlessCacheName", "unheld-serverless")]),
            read_status_path: "Status",
            transient: state::SERVERLESS_STATUS_CREATING,
        },
        Window {
            case: "a user group that has just been created",
            start: "CreateUserGroup",
            start_request: params(&[
                ("UserGroupId", "unheld-rbac"),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
            start_status_path: "Status",
            read: "DescribeUserGroups",
            read_request: params(&[("UserGroupId", "unheld-rbac")]),
            read_status_path: "Status",
            transient: state::STATUS_CREATING,
        },
    ];

    for row in &rows {
        assert_the_next_read_is_inside_the_window(&emulator, row).await;
    }
}

#[tokio::test]
async fn every_freshly_created_user_group_is_still_creating_to_the_read_that_follows_it() {
    let emulator = Emulator::new();

    // The axis here is REPETITION rather than the resource: the window belongs to each
    // create, so a client that creates several groups in a row meets every one of them
    // being created — not just whichever one it happened to read first.
    let ids: Vec<String> = (1..=5).map(|nth| format!("unheld-rbac-{nth}")).collect();
    for id in &ids {
        let case = format!("the {id} create");
        let created = accepted(
            &emulator,
            &case,
            "CreateUserGroup",
            &params(&[
                ("UserGroupId", id),
                ("Engine", "redis"),
                ("UserIds.member.1", "default"),
            ]),
        )
        .await;
        assert_eq!(
            created.text("Status"),
            Some(state::STATUS_CREATING),
            "case {case:?}: CreateUserGroup must answer {:?}, got {:?} in {}",
            state::STATUS_CREATING,
            created.text("Status"),
            created.body
        );
        let read = emulator
            .call("DescribeUserGroups", &params(&[("UserGroupId", id)]))
            .await;
        assert_eq!(
            read.text("Status"),
            Some(state::STATUS_CREATING),
            "case {case:?}: the DescribeUserGroups issued straight after the create must \
             report {:?}, got {:?} in {}",
            state::STATUS_CREATING,
            read.text("Status"),
            read.body
        );
    }

    // Each window closes on its own: every group settles at the status its creation owes it.
    for id in &ids {
        poll_status(
            &emulator,
            &format!("the {id} create"),
            "DescribeUserGroups",
            &params(&[("UserGroupId", id)]),
            "Status",
            state::USER_STATUS_ACTIVE,
        )
        .await;
    }
}

#[tokio::test]
async fn the_read_that_follows_an_immediate_change_is_inside_the_modifying_window() {
    let emulator = Emulator::new();
    let case = "a scale-out applied immediately";
    let cluster = "unheld-scale-out";
    let read = params(&[("CacheClusterId", cluster)]);
    // A node-count change is a Memcached change: a Redis cluster of this kind runs one node.
    accepted(
        &emulator,
        case,
        "CreateCacheCluster",
        &params(&[
            ("CacheClusterId", cluster),
            ("Engine", "memcached"),
            ("CacheNodeType", TEST_NODE_TYPE),
            ("NumCacheNodes", "1"),
        ]),
    )
    .await;
    poll_status(
        &emulator,
        case,
        "DescribeCacheClusters",
        &read,
        "CacheClusterStatus",
        state::STATUS_AVAILABLE,
    )
    .await;

    assert_the_next_read_is_inside_the_window(
        &emulator,
        &Window {
            case,
            start: "ModifyCacheCluster",
            start_request: params(&[
                ("CacheClusterId", cluster),
                ("NumCacheNodes", "2"),
                ("ApplyImmediately", "true"),
            ]),
            start_status_path: "CacheClusterStatus",
            read: "DescribeCacheClusters",
            read_request: read.clone(),
            read_status_path: "CacheClusterStatus",
            transient: state::STATUS_MODIFYING,
        },
    )
    .await;

    // The window closes on the change the client asked for, not on the one it started from.
    let settled = poll_status(
        &emulator,
        case,
        "DescribeCacheClusters",
        &read,
        "CacheClusterStatus",
        state::STATUS_AVAILABLE,
    )
    .await;
    assert_eq!(
        settled.text("NumCacheNodes"),
        Some("2"),
        "case {case:?}: the settled cluster must hold the node count the modify asked for, \
         got {:?} in {}",
        settled.text("NumCacheNodes"),
        settled.body
    );
}

/// One teardown row: a resource to settle first, the delete that begins to take it away, and
/// the reader that must still resolve it in `deleting` straight after that call and answer
/// the resource's not-found fault once the removal falls due.
struct Teardown {
    case: &'static str,
    create: &'static str,
    create_request: Vec<(String, String)>,
    read: &'static str,
    read_request: Vec<(String, String)>,
    read_status_path: &'static str,
    available: &'static str,
    delete: &'static str,
    delete_request: Vec<(String, String)>,
    /// Where the DELETE's own answer carries the resource's status.
    delete_status_path: &'static str,
    deleting: &'static str,
    /// The `awsQuery` code the reader answers once the name is gone; the sentence each one
    /// carries is the subject of [`crate::transient_lifecycle_windows`].
    not_found_code: &'static str,
}

#[tokio::test]
async fn the_read_that_follows_a_delete_is_inside_the_deleting_window() {
    let emulator = Emulator::new();

    // The axis: WHICH resource a delete only BEGINS to take away — a cache cluster, a
    // replication group, a serverless cache — and so which reader reports the record while
    // the teardown runs and which not-found fault that name answers afterwards.
    let rows = [
        Teardown {
            case: "a cache cluster on its way out",
            create: "CreateCacheCluster",
            create_request: params(&[
                ("CacheClusterId", "unheld-doomed-cluster"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheNodes", "1"),
            ]),
            read: "DescribeCacheClusters",
            read_request: params(&[("CacheClusterId", "unheld-doomed-cluster")]),
            read_status_path: "CacheClusterStatus",
            available: state::STATUS_AVAILABLE,
            delete: "DeleteCacheCluster",
            delete_request: params(&[("CacheClusterId", "unheld-doomed-cluster")]),
            delete_status_path: "CacheClusterStatus",
            deleting: state::STATUS_DELETING,
            not_found_code: "CacheClusterNotFound",
        },
        Teardown {
            case: "a replication group on its way out",
            create: "CreateReplicationGroup",
            create_request: params(&[
                ("ReplicationGroupId", "unheld-doomed-group"),
                ("ReplicationGroupDescription", "a group polled on its way out"),
                ("Engine", "redis"),
                ("CacheNodeType", TEST_NODE_TYPE),
                ("NumCacheClusters", "1"),
                ("AutomaticFailoverEnabled", "false"),
            ]),
            read: "DescribeReplicationGroups",
            read_request: params(&[("ReplicationGroupId", "unheld-doomed-group")]),
            read_status_path: "ReplicationGroup/Status",
            available: state::STATUS_AVAILABLE,
            delete: "DeleteReplicationGroup",
            delete_request: params(&[("ReplicationGroupId", "unheld-doomed-group")]),
            delete_status_path: "ReplicationGroup/Status",
            deleting: state::STATUS_DELETING,
            not_found_code: "ReplicationGroupNotFoundFault",
        },
        Teardown {
            case: "a serverless cache on its way out",
            create: "CreateServerlessCache",
            create_request: params(&[
                ("ServerlessCacheName", "unheld-doomed-serverless"),
                ("Engine", "valkey"),
            ]),
            read: "DescribeServerlessCaches",
            read_request: params(&[("ServerlessCacheName", "unheld-doomed-serverless")]),
            read_status_path: "Status",
            available: state::SERVERLESS_STATUS_AVAILABLE,
            delete: "DeleteServerlessCache",
            delete_request: params(&[("ServerlessCacheName", "unheld-doomed-serverless")]),
            delete_status_path: "ServerlessCache/Status",
            deleting: state::SERVERLESS_STATUS_DELETING,
            not_found_code: "ServerlessCacheNotFoundFault",
        },
    ];

    // Every resource is started before any of them is waited for, so the spans their
    // creations owe overlap instead of being waited out one after another.
    for row in &rows {
        accepted(&emulator, row.case, row.create, &row.create_request).await;
    }
    for row in &rows {
        poll_status(
            &emulator,
            row.case,
            row.read,
            &row.read_request,
            row.read_status_path,
            row.available,
        )
        .await;
    }

    for row in &rows {
        assert_the_next_read_is_inside_the_window(
            &emulator,
            &Window {
                case: row.case,
                start: row.delete,
                start_request: row.delete_request.clone(),
                start_status_path: row.delete_status_path,
                read: row.read,
                read_request: row.read_request.clone(),
                read_status_path: row.read_status_path,
                transient: row.deleting,
            },
        )
        .await;
    }

    // The window is a window: once the removal the delete owes falls due, the same name
    // answers the resource's own not-found fault.
    for row in &rows {
        let gone = poll_until_gone(&emulator, row.case, row.read, &row.read_request).await;
        assert_eq!(
            (gone.status, gone.error_code()),
            (404, row.not_found_code),
            "case {:?}: once the teardown completes {} must answer 404 {}, got {} {}",
            row.case,
            row.read,
            row.not_found_code,
            gone.status,
            gone.body
        );
    }
}
