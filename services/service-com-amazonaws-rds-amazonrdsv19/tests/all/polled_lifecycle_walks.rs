// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WALKS a client drives with nothing but a poll loop — the shape
//! every SDK waiter, CloudFormation deploy and backup runbook is written as.
//!
//! The rule under test: every status progression this service owes a resource — the one a
//! create, a modification, a delete or a copy starts — becomes due a BOUNDED span after the
//! call that started it, one span per dependency level, and is materialised by the next
//! REPORTING call; so a client that only re-reads a describe observes each published
//! intermediate status and then the terminal one, and the resource it arrives at is backed by
//! state of its own: a snapshot copy has its own identifier and ARN and outlives the snapshot
//! it was made from, and an instance restored from a snapshot serves, at the endpoint it
//! publishes, exactly what was committed before that snapshot was taken.
//!
//! Each walk below makes its waiting calls through [`crate::lifecycle_poll_loops::poll_until`]
//! — a REPORTING operation re-read until the condition holds — so nothing but a transition
//! this service's own clock owes can end it, and no step waits out a duration.
//!
//! Every control-plane call goes over the wire through `db_instances::emulator`, as a real
//! awsQuery form POST carrying the SigV4 credential scope the router keys on, and every
//! data-plane statement goes over the engine's own wire; the assertions read the XML the
//! emulator answered with, so a handler that computed nothing could not pass them.
//!
//! The tables span what the rule generalises over: for the custom DB cluster endpoint, both
//! Aurora wires, a cluster with a member instance and one with none, and every type in the
//! published `CustomEndpointType` list both as the type created and as the type modified to;
//! for the copy, both kinds of snapshot a copy can be made of, a copy made of a copy, and the
//! source deleted underneath; for the restore, both engine wires this emulator serves a data
//! plane for.

use service_com_amazonaws_rds_amazonrdsv19::state as st;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instance_engine_endpoint::{
    available_instance, endpoint_of, wire_login, Session, Wire, DATABASE, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, subtrees, text, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents, for the ARNs read below.
const ACCOUNT: &str = "000000000000";

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

// ---------------------------------------------------------------------------
// The estate a walk hangs off.
// ---------------------------------------------------------------------------

/// Create a DB cluster and, when the row names one, a member instance in it, then poll both
/// to `available` — the state a client is in before it creates a custom endpoint or takes a
/// cluster snapshot.
async fn available_cluster(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    engine: &str,
    member: Option<&str>,
) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBCluster",
            &params![
                "DBClusterIdentifier" => cluster,
                "Engine" => engine,
                "MasterUsername" => MASTER_USER,
                "MasterUserPassword" => MASTER_PASSWORD,
                "BackupRetentionPeriod" => 1,
            ],
        )
        .await,
    );
    if let Some(member) = member {
        expect_ok(
            case,
            call(
                router,
                "CreateDBInstance",
                &params![
                    "DBInstanceIdentifier" => member,
                    "Engine" => engine,
                    "DBInstanceClass" => "db.r6g.large",
                    "DBClusterIdentifier" => cluster,
                ],
            )
            .await,
        );
    }
    let read = params!["DBClusterIdentifier" => cluster];
    poll_until(
        case,
        "the cluster reaching available",
        || call(router, "DescribeDBClusters", &read),
        |status, body| {
            status == 200
                && optional_text(body, "Status").as_deref()
                    == Some(st::DB_CLUSTER_STATUS_AVAILABLE)
        },
    )
    .await;
    if let Some(member) = member {
        let read = params!["DBInstanceIdentifier" => member];
        poll_until(
            case,
            "the cluster member reaching available",
            || call(router, "DescribeDBInstances", &read),
            |status, body| {
                status == 200
                    && optional_text(body, "DBInstanceStatus").as_deref()
                        == Some(st::DB_INSTANCE_STATUS_AVAILABLE)
            },
        )
        .await;
    }
}

// ---------------------------------------------------------------------------
// Walk 1: the custom DB cluster endpoint, created, modified and deleted.
// ---------------------------------------------------------------------------

/// One row of the custom-endpoint walk: the cluster it hangs off, the type the create asks
/// for and the type the modification switches it to.
struct EndpointRow {
    case: &'static str,
    cluster: &'static str,
    engine: &'static str,
    /// The member instance the cluster is given, `None` for a cluster served by itself.
    member: Option<&'static str>,
    endpoint: &'static str,
    created_as: &'static str,
    modified_to: &'static str,
}

/// The rows, whose `created_as` / `modified_to` values together cover the published
/// `CustomEndpointType` list (`st::CUSTOM_ENDPOINT_TYPES`), which the walk asserts.
const ENDPOINT_ROWS: &[EndpointRow] = &[
    EndpointRow {
        case: "a reader endpoint widened to every member",
        cluster: "emu-plw-mysql",
        engine: "aurora-mysql",
        member: Some("emu-plw-mysql-writer"),
        endpoint: "emu-plw-mysql-reader",
        created_as: "READER",
        modified_to: "ANY",
    },
    EndpointRow {
        case: "an any-member endpoint narrowed to the reader role",
        cluster: "emu-plw-postgres",
        engine: "aurora-postgresql",
        member: None,
        endpoint: "emu-plw-postgres-any",
        created_as: "ANY",
        modified_to: "READER",
    },
    EndpointRow {
        case: "a writer endpoint turned into a reader one, beside an endpoint already there",
        cluster: "emu-plw-mysql",
        engine: "aurora-mysql",
        member: Some("emu-plw-mysql-writer"),
        endpoint: "emu-plw-mysql-writer-ep",
        created_as: "WRITER",
        modified_to: "READER",
    },
];

/// The one endpoint `identifier` names in the report, `None` when the report carries none.
async fn reported_endpoint(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Option<String> {
    let body = expect_ok(
        case,
        call(
            router,
            "DescribeDBClusterEndpoints",
            &params!["DBClusterEndpointIdentifier" => identifier],
        )
        .await,
    );
    subtrees(&body, "DBClusterEndpointList").into_iter().next()
}

/// Poll `DescribeDBClusterEndpoints` until the endpoint reports `status`, and answer with the
/// report it settled on.
async fn endpoint_at(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    status: &str,
) -> String {
    let read = params!["DBClusterEndpointIdentifier" => identifier];
    let (body, _) = poll_until(
        case,
        &format!("the endpoint reaching {status}"),
        || call(router, "DescribeDBClusterEndpoints", &read),
        |http_status, body| {
            http_status == 200
                && subtrees(body, "DBClusterEndpointList")
                    .first()
                    .is_some_and(|endpoint| {
                        optional_text(endpoint, "Status").as_deref() == Some(status)
                    })
        },
    )
    .await;
    subtrees(&body, "DBClusterEndpointList")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the settled report must carry {identifier}"))
}

/// Rule: a custom endpoint walks its published status progression — an accepted create, an
/// accepted modification and an accepted delete each answer the transient status they stored,
/// and the next reads report the terminal one — so a client polling only
/// `DescribeDBClusterEndpoints` gets through create → modify → delete and sees the identifier
/// released at the end.
#[tokio::test]
async fn the_custom_endpoint_walk_converges_by_polling_the_report_alone() {
    let router = emulator();
    // Every type the walk drives is one the model publishes, and between them the rows cover
    // that whole list — so this table spans the class rather than one recorded value.
    let mut covered: Vec<&str> = Vec::new();
    for row in ENDPOINT_ROWS {
        for named in [row.created_as, row.modified_to] {
            assert!(
                st::CUSTOM_ENDPOINT_TYPES.contains(&named),
                "case {:?}: {named} must be a published custom endpoint type, the list is {:?}",
                row.case,
                st::CUSTOM_ENDPOINT_TYPES
            );
            if !covered.contains(&named) {
                covered.push(named);
            }
        }
    }
    assert_eq!(
        covered.len(),
        st::CUSTOM_ENDPOINT_TYPES.len(),
        "the rows must cover every published custom endpoint type, covered {covered:?} of {:?}",
        st::CUSTOM_ENDPOINT_TYPES
    );

    let mut standing: Vec<&str> = Vec::new();
    for row in ENDPOINT_ROWS {
        if !standing.contains(&row.cluster) {
            available_cluster(&router, row.case, row.cluster, row.engine, row.member).await;
            standing.push(row.cluster);
        }

        // 1. The create is answered `creating` with the type it was asked for, and the
        //    endpoint reaches `available` with no further call.
        let created = expect_ok(
            row.case,
            call(
                &router,
                "CreateDBClusterEndpoint",
                &params![
                    "DBClusterEndpointIdentifier" => row.endpoint,
                    "DBClusterIdentifier" => row.cluster,
                    "EndpointType" => row.created_as,
                ],
            )
            .await,
        );
        assert_eq!(
            text(&created, "Status"),
            st::DB_CLUSTER_ENDPOINT_STATUS_CREATING,
            "case {:?}: an accepted create answers the status it stored, got {created}",
            row.case
        );
        let up = endpoint_at(
            &router,
            row.case,
            row.endpoint,
            st::DB_CLUSTER_ENDPOINT_STATUS_AVAILABLE,
        )
        .await;
        for (member, expected) in [
            ("DBClusterEndpointIdentifier", row.endpoint),
            ("DBClusterIdentifier", row.cluster),
            ("EndpointType", st::DB_CLUSTER_ENDPOINT_TYPE_CUSTOM),
            ("CustomEndpointType", row.created_as),
        ] {
            assert_eq!(
                optional_text(&up, member).as_deref(),
                Some(expected),
                "case {:?}: expected {member} to be {expected:?} once available, got {up}",
                row.case
            );
        }
        let address = text(&up, "Endpoint");
        assert!(
            !address.is_empty(),
            "case {:?}: an available custom endpoint publishes an address to dial, got {up}",
            row.case
        );
        assert_eq!(
            optional_text(&up, "DBClusterEndpointArn").as_deref(),
            Some(
                format!(
                    "arn:aws:rds:{REGION}:{ACCOUNT}:cluster-endpoint:{}",
                    row.endpoint
                )
                .as_str()
            ),
            "case {:?}: expected the endpoint's own ARN, got {up}",
            row.case
        );

        // 2. The modification is answered `modifying`, and the next reads report it
        //    `available` carrying the type that was asked for.
        let modified = expect_ok(
            row.case,
            call(
                &router,
                "ModifyDBClusterEndpoint",
                &params![
                    "DBClusterEndpointIdentifier" => row.endpoint,
                    "EndpointType" => row.modified_to,
                ],
            )
            .await,
        );
        assert_eq!(
            text(&modified, "Status"),
            st::DB_CLUSTER_ENDPOINT_STATUS_MODIFYING,
            "case {:?}: an accepted modification answers the status it stored, got {modified}",
            row.case
        );
        let settled = endpoint_at(
            &router,
            row.case,
            row.endpoint,
            st::DB_CLUSTER_ENDPOINT_STATUS_AVAILABLE,
        )
        .await;
        assert_eq!(
            optional_text(&settled, "CustomEndpointType").as_deref(),
            Some(row.modified_to),
            "case {:?}: the applied modification is what every later read reports, got {settled}",
            row.case
        );
        assert_eq!(
            optional_text(&settled, "Endpoint").as_deref(),
            Some(address.as_str()),
            "case {:?}: a modified endpoint keeps the address a client already holds, got \
             {settled}",
            row.case
        );

        // 3. The delete is answered `deleting`, and the endpoint then leaves the report —
        //    which is the signal a client waits for, the describe declaring no fault for an
        //    identifier it holds no endpoint under (its only modelled error is
        //    DBClusterNotFoundFault). The operations that DO act on the endpoint are refused
        //    the modelled endpoint-not-found fault once it is gone.
        let deleted = expect_ok(
            row.case,
            call(
                &router,
                "DeleteDBClusterEndpoint",
                &params!["DBClusterEndpointIdentifier" => row.endpoint],
            )
            .await,
        );
        assert_eq!(
            text(&deleted, "Status"),
            st::DB_CLUSTER_ENDPOINT_STATUS_DELETING,
            "case {:?}: an accepted delete answers the status it stored, got {deleted}",
            row.case
        );
        let read = params!["DBClusterEndpointIdentifier" => row.endpoint];
        poll_until(
            row.case,
            "the deleted endpoint leaving the report",
            || call(&router, "DescribeDBClusterEndpoints", &read),
            |status, body| status == 200 && subtrees(body, "DBClusterEndpointList").is_empty(),
        )
        .await;
        expect_error(
            row.case,
            call(
                &router,
                "ModifyDBClusterEndpoint",
                &params![
                    "DBClusterEndpointIdentifier" => row.endpoint,
                    "EndpointType" => row.created_as,
                ],
            )
            .await,
            400,
            "DBClusterEndpointNotFoundFault",
        );
        // And the identifier is free again: the same create is accepted and converges once
        // more, so the walk a client repeats is not blocked by the endpoint it deleted.
        expect_ok(
            row.case,
            call(
                &router,
                "CreateDBClusterEndpoint",
                &params![
                    "DBClusterEndpointIdentifier" => row.endpoint,
                    "DBClusterIdentifier" => row.cluster,
                    "EndpointType" => row.created_as,
                ],
            )
            .await,
        );
        endpoint_at(
            &router,
            row.case,
            row.endpoint,
            st::DB_CLUSTER_ENDPOINT_STATUS_AVAILABLE,
        )
        .await;
        assert!(
            reported_endpoint(&router, row.case, row.endpoint)
                .await
                .is_some(),
            "case {:?}: the re-created endpoint must be reported again",
            row.case
        );
    }
}

// ---------------------------------------------------------------------------
// Walk 2: the snapshot copy round trip.
// ---------------------------------------------------------------------------

/// The two kinds of snapshot a copy can be made of, with the operations and members each
/// kind names them by.
struct SnapshotKind {
    case: &'static str,
    /// `CreateDBSnapshot` / `CreateDBClusterSnapshot`.
    create: &'static str,
    /// `CopyDBSnapshot` / `CopyDBClusterSnapshot`.
    copy: &'static str,
    /// `DescribeDBSnapshots` / `DescribeDBClusterSnapshots`.
    describe: &'static str,
    /// `DeleteDBSnapshot` / `DeleteDBClusterSnapshot`.
    delete: &'static str,
    /// The member a request names a snapshot of this kind by.
    identifier: &'static str,
    /// The copy's source and target members.
    source: &'static str,
    target: &'static str,
    /// The member the snapshot's own ARN is reported in.
    arn: &'static str,
    /// The `resource-type` part of that ARN.
    arn_kind: &'static str,
    /// The member `create` names the resource the snapshot is taken of by, and the engine
    /// that resource runs.
    taken_of: &'static str,
    engine: &'static str,
    /// The identifiers this kind's walk uses.
    resource: &'static str,
    /// The cluster member instance, for the kind whose source is a cluster.
    cluster_member: Option<&'static str>,
    snapshot: &'static str,
    first_copy: &'static str,
    second_copy: &'static str,
}

const SNAPSHOT_KINDS: &[SnapshotKind] = &[
    SnapshotKind {
        case: "a DB snapshot of a MySQL instance",
        create: "CreateDBSnapshot",
        copy: "CopyDBSnapshot",
        describe: "DescribeDBSnapshots",
        delete: "DeleteDBSnapshot",
        identifier: "DBSnapshotIdentifier",
        source: "SourceDBSnapshotIdentifier",
        target: "TargetDBSnapshotIdentifier",
        arn: "DBSnapshotArn",
        arn_kind: "snapshot",
        taken_of: "DBInstanceIdentifier",
        engine: "mysql",
        resource: "emu-plw-copy-inst",
        cluster_member: None,
        snapshot: "emu-plw-copy-inst-snap",
        first_copy: "emu-plw-copy-inst-snap-copy",
        second_copy: "emu-plw-copy-inst-snap-copy2",
    },
    SnapshotKind {
        case: "a DB cluster snapshot of an Aurora MySQL cluster",
        create: "CreateDBClusterSnapshot",
        copy: "CopyDBClusterSnapshot",
        describe: "DescribeDBClusterSnapshots",
        delete: "DeleteDBClusterSnapshot",
        identifier: "DBClusterSnapshotIdentifier",
        source: "SourceDBClusterSnapshotIdentifier",
        target: "TargetDBClusterSnapshotIdentifier",
        arn: "DBClusterSnapshotArn",
        arn_kind: "cluster-snapshot",
        taken_of: "DBClusterIdentifier",
        engine: "aurora-mysql",
        resource: "emu-plw-copy-cluster",
        cluster_member: Some("emu-plw-copy-cluster-writer"),
        snapshot: "emu-plw-copy-cluster-snap",
        first_copy: "emu-plw-copy-cluster-snap-copy",
        second_copy: "emu-plw-copy-cluster-snap-copy2",
    },
];

/// Poll a snapshot report until the snapshot reports `available`, answering the envelope it
/// settled on.
async fn snapshot_available(
    router: &MultiServiceRouter,
    kind: &SnapshotKind,
    named: &str,
) -> String {
    let read = [(kind.identifier, named.to_string())];
    let (body, _) = poll_until(
        kind.case,
        &format!("{named} reaching available"),
        || call(router, kind.describe, &read),
        |status, body| {
            status == 200
                && optional_text(body, "Status").as_deref() == Some(st::SNAPSHOT_STATUS_AVAILABLE)
        },
    )
    .await;
    body
}

/// Copy `source` to `target` and assert the copy is answered in the non-terminal status a
/// copy that is still being made reports, answering with the settled copy.
async fn copy_to_available(
    router: &MultiServiceRouter,
    kind: &SnapshotKind,
    source: &str,
    target: &str,
) -> String {
    let answered = expect_ok(
        kind.case,
        call(
            router,
            kind.copy,
            &[
                (kind.source, source.to_string()),
                (kind.target, target.to_string()),
            ],
        )
        .await,
    );
    assert_eq!(
        text(&answered, "Status"),
        st::SNAPSHOT_STATUS_COPYING,
        "case {:?}: a copy that has just been asked for is still being made, got {answered}",
        kind.case
    );
    assert_eq!(
        optional_text(&answered, kind.identifier).as_deref(),
        Some(target),
        "case {:?}: the copy is answered under the identifier the request named, got {answered}",
        kind.case
    );
    snapshot_available(router, kind, target).await
}

/// Rule: a snapshot copy is answered `copying`, reaches `available` with no further call, and
/// is an INDEPENDENT snapshot — its own identifier and ARN, the source's engine, itself
/// copyable, and still `available` once the snapshot it was made from has been deleted.
#[tokio::test]
async fn the_snapshot_copy_round_trip_converges_by_polling_the_report_alone() {
    for kind in SNAPSHOT_KINDS {
        let router = emulator();
        // The source the snapshot is taken of, polled to the state a snapshot may be taken
        // in.
        if kind.cluster_member.is_some() {
            available_cluster(
                &router,
                kind.case,
                kind.resource,
                kind.engine,
                kind.cluster_member,
            )
            .await;
        } else {
            expect_ok(
                kind.case,
                call(
                    &router,
                    "CreateDBInstance",
                    &params![
                        "DBInstanceIdentifier" => kind.resource,
                        "Engine" => kind.engine,
                        "DBInstanceClass" => "db.t3.micro",
                        "AllocatedStorage" => 20,
                        "BackupRetentionPeriod" => 1,
                        "MasterUsername" => MASTER_USER,
                        "MasterUserPassword" => MASTER_PASSWORD,
                    ],
                )
                .await,
            );
            let read = params!["DBInstanceIdentifier" => kind.resource];
            poll_until(
                kind.case,
                "the instance reaching available",
                || call(&router, "DescribeDBInstances", &read),
                |status, body| {
                    status == 200
                        && optional_text(body, "DBInstanceStatus").as_deref()
                            == Some(st::DB_INSTANCE_STATUS_AVAILABLE)
                },
            )
            .await;
        }

        // The snapshot the copy is made of: answered while it is still being taken, then
        // available — the state the copy's source "must be in".
        let taken = expect_ok(
            kind.case,
            call(
                &router,
                kind.create,
                &[
                    (kind.taken_of, kind.resource.to_string()),
                    (kind.identifier, kind.snapshot.to_string()),
                ],
            )
            .await,
        );
        assert_eq!(
            text(&taken, "Status"),
            st::SNAPSHOT_STATUS_CREATING,
            "case {:?}: a snapshot that has just been asked for is still being taken, got {taken}",
            kind.case
        );
        let source = snapshot_available(&router, kind, kind.snapshot).await;

        // The copy, and the copy OF the copy: a copy is itself a source a client can copy.
        let copy = copy_to_available(&router, kind, kind.snapshot, kind.first_copy).await;
        assert_eq!(
            optional_text(&copy, kind.arn).as_deref(),
            Some(
                format!(
                    "arn:aws:rds:{REGION}:{ACCOUNT}:{}:{}",
                    kind.arn_kind, kind.first_copy
                )
                .as_str()
            ),
            "case {:?}: the copy must carry an ARN of its own, got {copy}",
            kind.case
        );
        assert_ne!(
            optional_text(&copy, kind.arn),
            optional_text(&source, kind.arn),
            "case {:?}: the copy's ARN must differ from the source's",
            kind.case
        );
        assert_ne!(
            optional_text(&copy, kind.identifier),
            optional_text(&source, kind.identifier),
            "case {:?}: the copy's identifier must differ from the source's",
            kind.case
        );
        assert_eq!(
            optional_text(&copy, "Engine"),
            optional_text(&source, "Engine"),
            "case {:?}: the copy must carry the source's engine, got {copy}",
            kind.case
        );
        let second = copy_to_available(&router, kind, kind.first_copy, kind.second_copy).await;
        assert_eq!(
            optional_text(&second, "Engine"),
            optional_text(&source, "Engine"),
            "case {:?}: a copy of a copy carries the same engine, got {second}",
            kind.case
        );

        // Deleting the SOURCE leaves both copies exactly where they were.
        expect_ok(
            kind.case,
            call(
                &router,
                kind.delete,
                &[(kind.identifier, kind.snapshot.to_string())],
            )
            .await,
        );
        let read = [(kind.identifier, kind.snapshot.to_string())];
        poll_until(
            kind.case,
            "the deleted source leaving the report",
            || call(&router, kind.describe, &read),
            |status, body| status == 404 || (status == 200 && subtrees(body, "Status").is_empty()),
        )
        .await;
        for copied in [kind.first_copy, kind.second_copy] {
            let after = expect_ok(
                kind.case,
                call(&router, kind.describe, &[(kind.identifier, copied)]).await,
            );
            assert_eq!(
                text(&after, "Status"),
                st::SNAPSHOT_STATUS_AVAILABLE,
                "case {:?}: {copied} must stay available once its source is gone, got {after}",
                kind.case
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Walk 3: restore a snapshot and read the database back.
// ---------------------------------------------------------------------------

/// One row of the restore walk: the engine, and the wire a client reads the restored
/// database over.
struct RestoreRow {
    case: &'static str,
    engine: &'static str,
    wire: Wire,
    source: &'static str,
    snapshot: &'static str,
    restored: &'static str,
}

const RESTORE_ROWS: &[RestoreRow] = &[
    RestoreRow {
        case: "a PostgreSQL instance read over the PostgreSQL wire",
        engine: "postgres",
        wire: Wire::Postgres,
        source: "emu-plw-restore-pg",
        snapshot: "emu-plw-restore-pg-snap",
        restored: "emu-plw-restore-pg-copy",
    },
    RestoreRow {
        case: "a MySQL instance read over the MySQL wire",
        engine: "mysql",
        wire: Wire::MySql,
        source: "emu-plw-restore-my",
        snapshot: "emu-plw-restore-my-snap",
        restored: "emu-plw-restore-my-copy",
    },
];

/// The rows committed BEFORE the snapshot is taken, which the restore must bring back.
const BEFORE: [(i32, &str); 3] = [
    (1, "the first entry"),
    (2, "the second entry"),
    (3, "the third entry"),
];

/// The row written AFTER it, which the restore must NOT hold.
const AFTER: (i32, &str) = (99, "after the snapshot");

/// The `(id, note)` rows of the ledger table, as a session on either wire reads them.
async fn ledger(session: &mut Session, case: &str) -> Vec<(String, String)> {
    session
        .run(case, "SELECT id, note FROM ledger ORDER BY id")
        .await
        .rows
        .iter()
        .map(|row| {
            let column = |index: usize| {
                row.get(index)
                    .and_then(Option::as_deref)
                    .unwrap_or_default()
                    .to_string()
            };
            (column(0), column(1))
        })
        .collect()
}

/// Rule: an instance restored from a snapshot reaches `available` and publishes an endpoint
/// whose port is in the range a TCP port can be, and a client connecting there with the
/// source's master credentials reads exactly what was committed before the snapshot was
/// taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_instance_is_readable_at_the_endpoint_it_publishes() {
    for row in RESTORE_ROWS {
        let router = emulator();
        let (address, port) = available_instance(&router, row.source, row.engine, &[]).await;
        let mut source = wire_login(row.case, row.wire, &address, port, DATABASE).await;
        source
            .run(
                row.case,
                "CREATE TABLE ledger (id INTEGER PRIMARY KEY, note VARCHAR(40) NOT NULL)",
            )
            .await;
        for (id, note) in BEFORE {
            source
                .run(
                    row.case,
                    &format!("INSERT INTO ledger (id, note) VALUES ({id}, '{note}')"),
                )
                .await;
        }

        expect_ok(
            row.case,
            call(
                &router,
                "CreateDBSnapshot",
                &params![
                    "DBInstanceIdentifier" => row.source,
                    "DBSnapshotIdentifier" => row.snapshot,
                ],
            )
            .await,
        );
        let read = params!["DBSnapshotIdentifier" => row.snapshot];
        poll_until(
            row.case,
            "the snapshot reaching available",
            || call(&router, "DescribeDBSnapshots", &read),
            |status, body| {
                status == 200
                    && optional_text(body, "Status").as_deref()
                        == Some(st::SNAPSHOT_STATUS_AVAILABLE)
            },
        )
        .await;
        // Committed after the snapshot was taken, so it is not part of what the snapshot
        // holds.
        let (id, note) = AFTER;
        source
            .run(
                row.case,
                &format!("INSERT INTO ledger (id, note) VALUES ({id}, '{note}')"),
            )
            .await;

        let restored = expect_ok(
            row.case,
            call(
                &router,
                "RestoreDBInstanceFromDBSnapshot",
                &params![
                    "DBInstanceIdentifier" => row.restored,
                    "DBSnapshotIdentifier" => row.snapshot,
                ],
            )
            .await,
        );
        assert_eq!(
            text(&restored, "DBInstanceStatus"),
            st::DB_INSTANCE_STATUS_CREATING,
            "case {:?}: a restored instance is still being created when the call answers, got \
             {restored}",
            row.case
        );
        let read = params!["DBInstanceIdentifier" => row.restored];
        let (settled, _) = poll_until(
            row.case,
            "the restored instance reaching available",
            || call(&router, "DescribeDBInstances", &read),
            |status, body| {
                status == 200
                    && optional_text(body, "DBInstanceStatus").as_deref()
                        == Some(st::DB_INSTANCE_STATUS_AVAILABLE)
            },
        )
        .await;
        // `Endpoint$Port` is "the port that the database engine is listening on", so it has
        // to be a port a client can dial: inside the range a TCP port number occupies.
        let (restored_address, restored_port) = endpoint_of(&settled);
        assert!(
            !restored_address.is_empty() && (1..=65535).contains(&u32::from(restored_port)),
            "case {:?}: the restored instance must publish a dialable endpoint, got \
             {restored_address}:{restored_port}",
            row.case
        );
        assert_ne!(
            (restored_address.as_str(), restored_port),
            (address.as_str(), port),
            "case {:?}: the restored instance must publish an endpoint of its own",
            row.case
        );

        let mut reader = wire_login(
            row.case,
            row.wire,
            &restored_address,
            restored_port,
            DATABASE,
        )
        .await;
        let expected: Vec<(String, String)> = BEFORE
            .iter()
            .map(|(id, note)| (id.to_string(), (*note).to_string()))
            .collect();
        assert_eq!(
            ledger(&mut reader, row.case).await,
            expected,
            "case {:?}: the restored instance must serve exactly what was committed before \
             the snapshot was taken",
            row.case
        );

        // Its storage is its own: a write here is invisible to the source, whose own later
        // row is still only there.
        reader
            .run(
                row.case,
                "INSERT INTO ledger (id, note) VALUES (7, 'only in the restore')",
            )
            .await;
        let source_ids: Vec<String> = ledger(&mut source, row.case)
            .await
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            source_ids,
            vec!["1", "2", "3", "99"],
            "case {:?}: a write to the restored instance must not reach the source",
            row.case
        );
    }
}
