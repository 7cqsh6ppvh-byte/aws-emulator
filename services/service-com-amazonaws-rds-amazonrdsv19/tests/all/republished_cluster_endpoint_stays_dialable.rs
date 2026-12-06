// SPDX-License-Identifier: CC0-1.0

//! Does the connection endpoint a LIVE DB cluster publishes stay an address a client can dial
//! after the cluster has been CHANGED?
//!
//! The rule under test: **every answer that reports a DB cluster whose engine wire this emulator
//! serves publishes, for each endpoint member in front of that plane, the ADDRESS the plane is
//! answered at — the address of the listener the core opened for that cluster — beside the one
//! `DBCluster$Port` ("the port that the database engine is listening on") that listener answers
//! on. `DBCluster$Endpoint` is "the connection endpoint for the primary instance of the DB
//! cluster": a value a client RESOLVES and DIALS, so it has to be an address this process is
//! reached at, whatever has happened to the cluster since it was created. A name announced
//! beneath that address resolves nowhere near the plane that serves the session, however well
//! formed it is.**
//!
//! WHY it matters: a client reads the pair once and keeps dialling it. Every cross-surface flow
//! over a cluster — comparing what the Data API wrote against what a native session reads,
//! holding a row lock across the two, continuing after a writer moved or after the data was
//! rewound — is reached through that one pair, so a cluster whose published host stops naming
//! this emulator is unaddressable from the control plane's own answer.
//!
//! The dimension the rows span is the one the sibling suites do not vary: WHICH operation
//! re-published the envelope of a cluster that is already live. `served_cluster_endpoint_address`
//! and `cluster_endpoint_is_an_own_address` span the engine wire and the cluster type,
//! `minted_cluster_endpoints_are_dialable` the operations that MINT a cluster,
//! `log_exporting_cluster_endpoint_is_dialable` the create-time configuration and an estate that
//! grows, and `control_plane_operations` holds a modification to the endpoint it was published
//! on; what is left is the calls that CHANGE a live cluster, each one followed to a native
//! session on the pair it published: a rename, a modification that turns the Data API HTTP
//! endpoint off, a rewind, and a failover of a cluster with two members — over both wires this
//! emulator speaks.
//!
//! Each step asserts the whole rule again: the pair the step's own answer carries and the pair
//! the following read reports are the address of the listener this service holds for the cluster,
//! the pair resolves to the interface the core binds its listeners on, the register an in-process
//! client dials through finds this service's plane at it, and a native client really opens a
//! session on it and round-trips a row. Nothing waits out a span: every wait is the shared poll
//! loop ([`crate::lifecycle_poll_loops::poll_until`]).

use std::net::SocketAddr;
use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_backtrack_rewind::now_as_iso8601;
use crate::db_clusters::{assert_served_endpoint_pair, cluster_listener_address, the_cluster};
use crate::db_instance_engine_endpoint::{
    wire_login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator_with_engine, expect_ok, subtrees, text};
use crate::lifecycle_poll_loops::poll_until;

/// The status a cluster and a member instance report once the transition this service owes them
/// has come due, which is the state a client dials them in.
const AVAILABLE: &str = "available";

/// The `BacktrackWindow` the Aurora MySQL cluster below is created with, in seconds: a day, so
/// no consistent point this suite records ages out of the window.
const BACKTRACK_WINDOW: &str = "86400";

/// The instance class an Aurora cluster's member is created with here.
const MEMBER_CLASS: &str = "db.serverless";

/// The address one cluster envelope published: the host both endpoint members carry and the one
/// `Port` beside them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pair {
    host: String,
    port: u16,
}

/// Create one Aurora cluster, answering the envelope the create published.
async fn create_cluster(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    engine: &str,
    extra: &[(&str, &str)],
) -> String {
    let mut request: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", engine.to_string()),
        ("DatabaseName", DATABASE.to_string()),
        ("MasterUsername", MASTER_USER.to_string()),
        ("MasterUserPassword", MASTER_PASSWORD.to_string()),
    ];
    request.extend(
        extra
            .iter()
            .map(|(name, value)| (*name, (*value).to_string())),
    );
    the_cluster(
        case,
        &expect_ok(case, call(router, "CreateDBCluster", &request).await),
    )
}

/// Read the cluster until it reports [`AVAILABLE`], and answer with the envelope it settled on.
///
/// The CONDITION is polled for, never a span: the transition is owed on this service's own
/// clock, and the loop this test target shares has a deadline generous beside it.
async fn available_cluster(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let params = [("DBClusterIdentifier", identifier)];
    let (body, _polls) = poll_until(
        case,
        "the cluster",
        || call(router, "DescribeDBClusters", &params),
        |status, body| status == 200 && text(body, "Status") == AVAILABLE,
    )
    .await;
    the_cluster(case, &body)
}

/// Add `member` to the cluster `cluster` of `engine`, and wait until it reports [`AVAILABLE`].
async fn available_member(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    engine: &str,
    member: &str,
) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", member),
                ("Engine", engine),
                ("DBInstanceClass", MEMBER_CLASS),
                ("DBClusterIdentifier", cluster),
            ],
        )
        .await,
    );
    let params = [("DBInstanceIdentifier", member)];
    poll_until(
        case,
        "the member instance",
        || call(router, "DescribeDBInstances", &params),
        |status, body| status == 200 && text(body, "DBInstanceStatus") == AVAILABLE,
    )
    .await;
}

/// RULE: the pair `cluster` published is the address this emulator answers that cluster's engine
/// wire at — both endpoint members carry the listener's host, the one `Port` carries its port,
/// the pair resolves to the interface the core binds its listeners on, and the register an
/// in-process client of this emulator dials through finds this service's plane at it.
async fn assert_published_pair_is_the_clusters_own_address(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    step: &str,
    identifier: &str,
    cluster: &str,
) -> Pair {
    let writer = text(cluster, "Endpoint");
    let reader = text(cluster, "ReaderEndpoint");
    let published_port = text(cluster, "Port");
    let port: u16 = published_port.parse().unwrap_or_else(|_| {
        panic!(
            "case {case:?} ({step}): expected the port the cluster's engine listens on, got \
             {published_port:?}"
        )
    });
    // The WRITER's socket is the one the cluster's `Port` names, and the READ path is answered
    // on a socket of its own, which that `Port` does not name — so its member carries the
    // authority of that socket, on the same interface. Neither is a name announced beneath it
    // or in a zone AWS itself serves.
    assert_served_endpoint_pair(&format!("{case} ({step})"), &writer, &reader);
    // The address of the listener this emulator opened for the cluster, read through the one
    // lookup this test target shares: the interface every member in front of that plane names.
    let (listener_host, listener_port) =
        cluster_listener_address(engine, &format!("{case} ({step})"), identifier);
    assert_eq!(
        (writer.as_str(), port),
        (listener_host.as_str(), listener_port),
        "case {case:?} ({step}): expected the pair to be the address of the listener this \
         emulator opened for the cluster, got {writer}:{port}"
    );
    let (reader_host, reader_port) = crate::db_clusters::dialable_endpoint(&reader, port);
    assert_eq!(
        reader_host, listener_host,
        "case {case:?} ({step}): expected the reader endpoint to name that same interface, got \
         {reader:?}"
    );
    assert_ne!(
        reader_port, port,
        "case {case:?} ({step}): expected the reader endpoint to name the socket the read path \
         is answered on rather than the writer's, got {reader:?}"
    );

    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((writer.as_str(), port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?} ({step}): the pair {writer}:{port} must resolve, got {error}")
        })
        .collect();
    assert!(
        !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
        "case {case:?} ({step}): the published pair must resolve to the interface this emulator's \
         listeners are bound on, got {resolved:?}"
    );
    let planes = service_common::dialable_data_planes::DialablePlanes::of(&**engine)
        .expect("the engine vends the records of the planes it has opened");
    let dialed = planes.dialable(&writer, port);
    assert_eq!(
        dialed.as_ref().map(|dialed| dialed.served_by.as_str()),
        Some("rds"),
        "case {case:?} ({step}): the published pair {writer}:{port} must resolve to a plane this \
         emulator serves, got {dialed:?}"
    );
    Pair { host: writer, port }
}

/// What a client does with the pair: open a native session on it and round-trip a row through
/// `table`, which only an address this emulator answers the engine wire at can serve.
async fn round_trip_through(case: &str, step: &str, wire: Wire, pair: &Pair, table: &str) {
    let case = format!("{case} ({step})");
    let mut session = wire_login(&case, wire, &pair.host, pair.port, DATABASE).await;
    session
        .run(
            &case,
            &format!("CREATE TABLE {table} (id integer PRIMARY KEY, note varchar(64))"),
        )
        .await;
    session
        .run(
            &case,
            &format!("INSERT INTO {table} (id, note) VALUES (1, 'dialled the published pair')"),
        )
        .await;
    let read = session
        .run(&case, &format!("SELECT note FROM {table} WHERE id = 1"))
        .await;
    assert_eq!(
        read.only(),
        Some("dialled the published pair"),
        "case {case:?}: expected the row the session wrote, got {read:?}"
    );
}

/// The row a session wrote through the pair the cluster published before the change, read again
/// through the pair it publishes after it: the pair still reaches the cluster's own volume, so
/// the client that was handed it is where it was.
async fn assert_still_reads(case: &str, step: &str, wire: Wire, pair: &Pair, table: &str) {
    let case = format!("{case} ({step})");
    let mut session = wire_login(&case, wire, &pair.host, pair.port, DATABASE).await;
    let read = session
        .run(&case, &format!("SELECT note FROM {table} WHERE id = 1"))
        .await;
    assert_eq!(
        read.only(),
        Some("dialled the published pair"),
        "case {case:?}: expected the pair to still reach the volume the first session wrote to, \
         got {read:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renamed_cluster_republishes_the_address_its_own_listener_answers_on() {
    let (router, engine) = emulator_with_engine();
    let case = "an Aurora MySQL cluster with the Data API endpoint on and backtracking kept";
    let identifier = "emu-republish-mysql";
    let renamed = "emu-republish-mysql-renamed";
    let wire = Wire::MySql;

    let created = create_cluster(
        &router,
        case,
        identifier,
        "aurora-mysql",
        &[
            ("EnableHttpEndpoint", "true"),
            ("BacktrackWindow", BACKTRACK_WINDOW),
        ],
    )
    .await;
    let settled = available_cluster(&router, case, identifier).await;
    for member in ["Endpoint", "ReaderEndpoint", "Port"] {
        assert_eq!(
            text(&created, member),
            text(&settled, member),
            "case {case:?}: the {member} the create published must be the one the read reports"
        );
    }
    let first = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "the create",
        identifier,
        &settled,
    )
    .await;
    round_trip_through(case, "the create", wire, &first, "kept").await;

    // A RENAME: the cluster is the same cluster under another name, so the listener a client is
    // connected to stays the endpoint it publishes — the pair the rename's own answer carries and
    // the pair the read under the new name reports are both that listener's address, and a
    // session on it still reads the rows written before the rename.
    let answered = the_cluster(
        case,
        &expect_ok(
            case,
            call(
                &router,
                "ModifyDBCluster",
                &[
                    ("DBClusterIdentifier", identifier),
                    ("NewDBClusterIdentifier", renamed),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await,
        ),
    );
    assert_eq!(
        text(&answered, "DBClusterIdentifier"),
        renamed,
        "case {case:?}: the rename must answer with the cluster under its new name, got \
         {answered}"
    );
    let acknowledged = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "the rename's own answer",
        renamed,
        &answered,
    )
    .await;
    let after = available_cluster(&router, case, renamed).await;
    let republished = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "a rename",
        renamed,
        &after,
    )
    .await;
    assert_eq!(
        (&acknowledged, &republished),
        (&first, &first),
        "case {case:?}: a rename moves the cluster's name and not the address it is reached at"
    );
    assert_still_reads(case, "a rename", wire, &republished, "kept").await;

    // The Data API HTTP endpoint turned OFF: the cluster's native wire is a different surface, so
    // the pair it publishes is unchanged and a session on it is served exactly as before.
    expect_ok(
        case,
        call(
            &router,
            "ModifyDBCluster",
            &[
                ("DBClusterIdentifier", renamed),
                ("EnableHttpEndpoint", "false"),
                ("ApplyImmediately", "true"),
            ],
        )
        .await,
    );
    let without_data_api = available_cluster(&router, case, renamed).await;
    assert_eq!(
        text(&without_data_api, "HttpEndpointEnabled"),
        "false",
        "case {case:?}: the modification must have turned the Data API endpoint off, got \
         {without_data_api}"
    );
    let still = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "the Data API endpoint turned off",
        renamed,
        &without_data_api,
    )
    .await;
    assert_eq!(
        &still, &first,
        "case {case:?}: turning the Data API endpoint off moves no address of the cluster's \
         native wire"
    );
    assert_still_reads(
        case,
        "the Data API endpoint turned off",
        wire,
        &still,
        "kept",
    )
    .await;

    // A REWIND: `BacktrackDBCluster` puts the cluster's data back to the time asked for and
    // leaves it reachable at the same address. WHAT the rewind put back is the subject of
    // `cluster_backtrack_rewind`; what is asserted here is the address, so the session after it
    // round-trips a table of its own rather than reading one the rewind may have taken away.
    let target = now_as_iso8601();
    let backtracked = expect_ok(
        case,
        call(
            &router,
            "BacktrackDBCluster",
            &[
                ("DBClusterIdentifier", renamed.to_string()),
                ("BacktrackTo", target),
                ("Force", "true".to_string()),
            ],
        )
        .await,
    );
    assert_eq!(
        text(&backtracked, "Status"),
        "COMPLETED",
        "case {case:?}: the backtrack must report what it applied, got {backtracked}"
    );
    let rewound = available_cluster(&router, case, renamed).await;
    let after_rewind = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "a rewind",
        renamed,
        &rewound,
    )
    .await;
    assert_eq!(
        &after_rewind, &first,
        "case {case:?}: a rewind of the cluster's data moves no address it is reached at"
    );
    round_trip_through(case, "a rewind", wire, &after_rewind, "after_rewind").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cluster_whose_writer_moved_republishes_the_address_its_own_listener_answers_on() {
    let (router, engine) = emulator_with_engine();
    let case = "an Aurora PostgreSQL cluster with two members, the other wire";
    let identifier = "emu-republish-pg";
    let wire = Wire::Postgres;

    create_cluster(&router, case, identifier, "aurora-postgresql", &[]).await;
    let settled = available_cluster(&router, case, identifier).await;
    let before = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "the create",
        identifier,
        &settled,
    )
    .await;
    round_trip_through(case, "the create", wire, &before, "kept").await;

    // A failover "promotes a replica to be the primary DB instance (the cluster writer)", so the
    // cluster needs a member to promote and a member to promote FROM.
    for member in ["emu-republish-pg-a", "emu-republish-pg-b"] {
        available_member(&router, case, identifier, "aurora-postgresql", member).await;
    }
    let answered = the_cluster(
        case,
        &expect_ok(
            case,
            call(
                &router,
                "FailoverDBCluster",
                &[("DBClusterIdentifier", identifier)],
            )
            .await,
        ),
    );
    // The writer moved inside the cluster; the cluster's own endpoints did not move, because the
    // plane they front is the one the core opened for the cluster itself.
    let acknowledged = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "the failover's own answer",
        identifier,
        &answered,
    )
    .await;
    let after = available_cluster(&router, case, identifier).await;
    let republished = assert_published_pair_is_the_clusters_own_address(
        &engine,
        case,
        "a failover",
        identifier,
        &after,
    )
    .await;
    assert_eq!(
        (&acknowledged, &republished),
        (&before, &before),
        "case {case:?}: a failover moves the cluster's writer and not the address it is reached at"
    );
    assert_still_reads(case, "a failover", wire, &republished, "kept").await;

    // And the members the failover moved the writer role between publish addresses of their own
    // that a client can dial as well: each is an address this emulator answers on.
    let members = expect_ok(
        case,
        call(
            &router,
            "DescribeDBInstances",
            &[
                ("Filters.Filter.1.Name", "db-cluster-id"),
                ("Filters.Filter.1.Values.Value.1", identifier),
            ],
        )
        .await,
    );
    let reported = subtrees(&members, "DBInstance");
    assert_eq!(
        reported.len(),
        2,
        "case {case:?}: expected the cluster's two members, got {members}"
    );
    for instance in &reported {
        let which = text(instance, "DBInstanceIdentifier");
        let host = text(instance, "Address");
        crate::db_clusters::assert_own_endpoint_host(case, &format!("{which}'s endpoint"), &host);
    }
}
