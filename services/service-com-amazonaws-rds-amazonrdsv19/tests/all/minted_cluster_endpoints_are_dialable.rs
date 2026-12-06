// SPDX-License-Identifier: CC0-1.0

//! What a client is handed to DIAL by every operation that brings a DB CLUSTER into being.
//!
//! The rule under test: an endpoint member a client DIALS carries the ADDRESS this emulator
//! answers that cluster's plane at — the address the core reports for the listener it opened for
//! the cluster's engine — beside the one `DBCluster$Port` ("the port that the database engine is
//! listening on"), which is the port the core assigned that listener. Because the client
//! resolves and dials exactly what the control plane published, the published host has to be an
//! address this process is reached at: a name announced beneath it, or one in a zone AWS serves,
//! resolves nowhere near the plane that answers the session.
//!
//! The rows span what the rule generalises over: the OPERATIONS that mint a cluster — the
//! create, the restore of a snapshot, the point-in-time restore of a live cluster, and the
//! clone that restore makes with `RestoreType=copy-on-write` — and both wires this emulator
//! speaks. Each minted cluster's published pair is checked against the listener this service
//! holds for it, resolved, and then DIALLED over a real TCP connection with a row round-tripped
//! through it, so a member naming an address this emulator does not answer on could not pass.
//!
//! The harness (`call`, `emulator_with_engine`, the wire clients and the poll loop) is the one
//! the sibling suites of this target own.

use std::sync::Arc;

use service_com_amazonaws_rds_amazonrdsv19::state as st;

use crate::db_clusters::{assert_served_endpoint_pair, the_cluster};
use crate::db_instance_engine_endpoint::{
    wire_login as login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator_with_engine, expect_ok, text, REGION};
use crate::lifecycle_poll_loops::poll_until;

/// The backup retention every source cluster is created with, which is what gives it a
/// restorable window for the point-in-time rows at all.
const SOURCE_RETENTION: &str = "5";

/// One engine of the table: the wire its clusters speak and the identifier fragment the
/// clusters of that engine are named after.
struct EngineRow {
    case: &'static str,
    engine: &'static str,
    wire: Wire,
    tag: &'static str,
}

const ENGINES: &[EngineRow] = &[
    EngineRow {
        case: "Aurora PostgreSQL",
        engine: "aurora-postgresql",
        wire: Wire::Postgres,
        tag: "pg",
    },
    EngineRow {
        case: "Aurora MySQL, the other wire",
        engine: "aurora-mysql",
        wire: Wire::MySql,
        tag: "my",
    },
];

/// Create `identifier` as a cluster of `engine` with a restorable window, and answer with the
/// envelope the create published.
async fn create_source(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
    engine: &str,
) -> String {
    let request = [
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", engine.to_string()),
        ("DatabaseName", DATABASE.to_string()),
        ("MasterUsername", MASTER_USER.to_string()),
        ("MasterUserPassword", MASTER_PASSWORD.to_string()),
        ("BackupRetentionPeriod", SOURCE_RETENTION.to_string()),
        ("PreferredBackupWindow", "03:00-03:30".to_string()),
    ];
    the_cluster(
        case,
        &expect_ok(case, call(router, "CreateDBCluster", &request).await),
    )
}

/// Poll the cluster until it reports `available`, which is the state a client dials it in, and
/// answer with the envelope the read served.
///
/// The CONDITION is waited for rather than a span: the loop is the one this test target
/// shares, whose deadline is generous beside the span a transition this service owes becomes
/// due after.
async fn available_cluster(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let params = [("DBClusterIdentifier", identifier)];
    let (body, _polls) = poll_until(
        case,
        "the cluster",
        || call(router, "DescribeDBClusters", &params),
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
    the_cluster(case, &body)
}

/// Take a snapshot of `cluster`, poll it to `available`, and answer with its identifier.
async fn available_snapshot(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    cluster: &str,
) -> String {
    let snapshot = format!("{cluster}-snap");
    expect_ok(
        case,
        call(
            router,
            "CreateDBClusterSnapshot",
            &[
                ("DBClusterIdentifier", cluster.to_string()),
                ("DBClusterSnapshotIdentifier", snapshot.clone()),
            ],
        )
        .await,
    );
    let params = [("DBClusterSnapshotIdentifier", snapshot.as_str())];
    poll_until(
        case,
        "the cluster snapshot",
        || call(router, "DescribeDBClusterSnapshots", &params),
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
    snapshot
}

/// The address the listener this emulator opened for the cluster `identifier` answers on, read
/// from this service's own store — the address the published pair has to lead to.
fn listener_address(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    identifier: &str,
) -> (String, String) {
    let state = st::service_state(&**engine).expect("this service's store");
    let store = state.lock();
    let endpoint = store
        .cluster_engine_endpoint(&(REGION.to_string(), identifier.to_string()))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the cluster must have opened an engine endpoint")
        });
    (
        endpoint.endpoint.host.clone(),
        endpoint.endpoint.port.to_string(),
    )
}

/// Assert the whole rule on one minted cluster: the pair it published is the address of the
/// listener this emulator opened for it, and a session really opens on that pair.
async fn assert_dialable(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    identifier: &str,
    wire: Wire,
    minted: &str,
) {
    let settled = available_cluster(router, case, identifier).await;
    // The create's own answer and the read agree on the pair: one address per cluster,
    // whichever call a client read it from.
    for member in ["Endpoint", "ReaderEndpoint", "Port"] {
        assert_eq!(
            text(minted, member),
            text(&settled, member),
            "case {case:?}: the {member} the minting call published must be the one the \
             describe reports"
        );
    }
    let writer = text(&settled, "Endpoint");
    let reader = text(&settled, "ReaderEndpoint");
    let port = text(&settled, "Port");
    // The pair the cluster published: the ADDRESS this emulator answers its plane at, which is
    // the listener's own — never a name announced beneath it, and never one in a zone AWS
    // serves.
    assert_served_endpoint_pair(case, &writer, &reader);
    for (which, name) in [("writer", &writer), ("reader", &reader)] {
        let (host, _) = crate::db_clusters::split_authority(name);
        assert_eq!(
            host,
            listener_address(engine, case, identifier).0,
            "case {case:?}: expected the {which} endpoint to name the address of the listeners \
             this emulator opened for the cluster, got {name:?}"
        );
    }
    // And the pair LEADS to THIS cluster's own listener, read where that listener lives: the
    // published port is its port, and both names resolve to the address it is answered at.
    let listener = listener_address(engine, case, identifier);
    assert_eq!(
        port, listener.1,
        "case {case:?}: expected the port the cluster's own listener answers on ({}), got \
         {port:?}",
        listener.1
    );
    let dialed_port: u16 = port
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a port a client can dial, got {port:?}"));
    let bound: std::net::IpAddr = listener
        .0
        .trim_matches(['[', ']'])
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: the listener is bound on an address"));
    for (which, name) in [("writer", &writer), ("reader", &reader)] {
        // The pair a client DIALS for this member: its own authority where it carries one — the
        // read path's socket is not the one the cluster's `Port` names.
        let (host, member_port) = crate::db_clusters::dialable_endpoint(name, dialed_port);
        let resolved: Vec<std::net::SocketAddr> =
            tokio::net::lookup_host((host.as_str(), member_port))
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: the {which} endpoint {name:?} must resolve, got {error}")
                })
                .collect();
        assert!(
            resolved.contains(&std::net::SocketAddr::new(bound, member_port)),
            "case {case:?}: expected the {which} endpoint {name:?} to resolve to the cluster's \
             own interface {bound}, got {resolved:?}"
        );
    }

    // The pair is an address a session really opens on: a client dials it over TCP, is
    // admitted, and reads back the row it wrote.
    let mut session = login(case, wire, &writer, dialed_port, DATABASE).await;
    // A table of this cluster's own: a cluster restored from another carries the tables that
    // other one held, and what is under test here is the ADDRESS rather than the data.
    let table = format!("dialled_{}", identifier.replace('-', "_"));
    session
        .run(
            case,
            &format!("CREATE TABLE {table} (id integer PRIMARY KEY, note varchar(64))"),
        )
        .await;
    session
        .run(
            case,
            &format!("INSERT INTO {table} (id, note) VALUES (1, 'dialled the published pair')"),
        )
        .await;
    let read = session
        .run(case, &format!("SELECT note FROM {table} WHERE id = 1"))
        .await;
    assert_eq!(
        read.only(),
        Some("dialled the published pair"),
        "case {case:?}: expected the row the session wrote, got {read:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_operation_that_mints_a_cluster_publishes_a_pair_a_client_can_dial() {
    let (router, engine) = emulator_with_engine();
    for row in ENGINES {
        let source = format!("emu-mced-src-{}", row.tag);
        let case = format!("{}: the create", row.case);
        let created = create_source(&router, &case, &source, row.engine).await;
        assert_dialable(&router, &engine, &case, &source, row.wire, &created).await;

        // A cluster restored FROM A SNAPSHOT of that one: a cluster of its own, so it is
        // reached on a listener of its own.
        let snapshot = available_snapshot(&router, &case, &source).await;
        let restored = format!("emu-mced-snap-{}", row.tag);
        let case = format!("{}: the restore of a snapshot", row.case);
        let answered = the_cluster(
            &case,
            &expect_ok(
                &case,
                call(
                    &router,
                    "RestoreDBClusterFromSnapshot",
                    &[
                        ("DBClusterIdentifier", restored.clone()),
                        ("SnapshotIdentifier", snapshot.clone()),
                        ("Engine", row.engine.to_string()),
                    ],
                )
                .await,
            ),
        );
        assert_dialable(&router, &engine, &case, &restored, row.wire, &answered).await;

        // And the two point-in-time restores of the LIVE source: the full copy, and the CLONE
        // `RestoreType=copy-on-write` makes.
        for (label, target, restore_type) in [
            (
                "the point-in-time restore",
                format!("emu-mced-pitr-{}", row.tag),
                "full-copy",
            ),
            (
                "the copy-on-write clone",
                format!("emu-mced-clone-{}", row.tag),
                "copy-on-write",
            ),
        ] {
            let case = format!("{}: {label}", row.case);
            let answered = the_cluster(
                &case,
                &expect_ok(
                    &case,
                    call(
                        &router,
                        "RestoreDBClusterToPointInTime",
                        &[
                            ("DBClusterIdentifier", target.clone()),
                            ("SourceDBClusterIdentifier", source.clone()),
                            ("UseLatestRestorableTime", "true".to_string()),
                            ("RestoreType", restore_type.to_string()),
                        ],
                    )
                    .await,
                ),
            );
            assert_dialable(&router, &engine, &case, &target, row.wire, &answered).await;
        }
    }
}
