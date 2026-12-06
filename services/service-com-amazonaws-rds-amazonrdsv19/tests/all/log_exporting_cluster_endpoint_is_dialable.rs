// SPDX-License-Identifier: CC0-1.0

//! Can a client DIAL the connection endpoint a DB cluster that EXPORTS ITS ENGINE LOG
//! publishes?
//!
//! The rule under test: **the connection endpoint a DB cluster whose engine wire this emulator
//! serves publishes is the ADDRESS that engine is answered at — the address of the listener the
//! core opened for the cluster — whatever else the cluster was created with, because
//! `DBCluster$Endpoint` is "the connection endpoint for the primary instance of the DB cluster"
//! and `DBCluster$Port` "the port that the database engine is listening on": a pair a client
//! resolves and DIALS. Nothing else the create carries moves it, and nothing a later call adds
//! to the cluster's estate moves it either.**
//!
//! WHY it matters: everything downstream of a cluster's data plane is reached through that one
//! pair. A cluster created with `EnableCloudwatchLogsExports` is asked for exactly that — the
//! lines its engine writes while a client's session runs statements on it — so an endpoint no
//! client can open a session on leaves the whole export flow unreachable from the control
//! plane's own answer, however well formed the name in it is.
//!
//! The rows differ along what the rule generalises over: the log-export configuration the
//! create carries (none at all, one log type, two log types, and the other engine's own two),
//! the engine wire behind the endpoint (PostgreSQL and MySQL), and whether a writer member
//! instance joins the cluster afterwards — the member row reads the cluster again once the
//! member is available, so an endpoint that drifted when the estate grew could not pass.
//!
//! The sibling suites `served_cluster_endpoint_address` and `cluster_endpoint_is_an_own_address`
//! hold the same rule over the dimensions THEY span — the engine wire and the cluster type — so
//! what is left to this one is the two dimensions neither varies: the export configuration a
//! cluster was created with, and an estate that grows after a client has been handed the pair.
//!
//! Each row's published pair is checked against the register an in-process client of this
//! emulator dials through, resolved, and then DIALLED with a native client that round-trips a
//! row; the member row's own `Endpoint` is held to the same rule. The delivery of those lines
//! into a log group is a CloudWatch Logs concern and is pinned by the cross-service suite
//! `core/router/tests/all/rds_engine_log_export_to_cloudwatch_logs.rs`; what this suite pins is
//! that the address the lines are produced over is one a client can reach.

use std::net::SocketAddr;

use crate::db_clusters::{assert_own_endpoint_host, assert_served_endpoint_pair, the_cluster};
use crate::db_engine_versions::list_members;
use crate::db_instance_engine_endpoint::{
    endpoint_of, wire_login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator_with_engine, expect_ok, subtrees, text};
use crate::lifecycle_poll_loops::poll_until;

/// The status a cluster and a member instance report once the transition this service owes
/// them has come due, which is the state a client dials them in.
const AVAILABLE: &str = "available";

/// The instance class an Aurora cluster's member is created with here.
const MEMBER_CLASS: &str = "db.serverless";

/// One cluster of the table.
struct Row {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// The wire a client opens a session on.
    wire: Wire,
    /// The `EnableCloudwatchLogsExports` entries the create asks for: the log types the
    /// `CreateDBCluster$EnableCloudwatchLogsExports` member documents for that engine (Aurora
    /// PostgreSQL — `instance`, `postgresql`, `iam-db-auth-error`; Aurora MySQL — `audit`,
    /// `error`, `general`, `instance`, `slowquery`, `iam-db-auth-error`).
    exports: &'static [&'static str],
    /// The writer member instance this row adds to the cluster, for the row that adds one.
    member: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        // The shape an observability pipeline over an engine log is built on: the engine's
        // PostgreSQL log exported, and a writer instance in the cluster.
        case: "an Aurora PostgreSQL cluster exporting its postgresql log, with a writer member",
        identifier: "emu-logdial-pg-exporting",
        engine: "aurora-postgresql",
        wire: Wire::Postgres,
        exports: &["postgresql"],
        member: Some("emu-logdial-pg-writer"),
    },
    Row {
        // The contrast on the export dimension: the same engine, exporting nothing.
        case: "an Aurora PostgreSQL cluster exporting nothing at all",
        identifier: "emu-logdial-pg-quiet",
        engine: "aurora-postgresql",
        wire: Wire::Postgres,
        exports: &[],
        member: None,
    },
    Row {
        case: "an Aurora PostgreSQL cluster exporting two log types",
        identifier: "emu-logdial-pg-both",
        engine: "aurora-postgresql",
        wire: Wire::Postgres,
        exports: &["postgresql", "instance"],
        member: None,
    },
    Row {
        case: "an Aurora MySQL cluster exporting its own two log types, the other wire",
        identifier: "emu-logdial-mysql-exporting",
        engine: "aurora-mysql",
        wire: Wire::MySql,
        exports: &["audit", "error"],
        member: None,
    },
];

/// Create the row's cluster, answering the envelope the create published.
async fn create_cluster(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) -> String {
    let mut request: Vec<(String, String)> = vec![
        (
            "DBClusterIdentifier".to_string(),
            row.identifier.to_string(),
        ),
        ("Engine".to_string(), row.engine.to_string()),
        ("DatabaseName".to_string(), DATABASE.to_string()),
        ("MasterUsername".to_string(), MASTER_USER.to_string()),
        (
            "MasterUserPassword".to_string(),
            MASTER_PASSWORD.to_string(),
        ),
    ];
    for (index, log_type) in row.exports.iter().enumerate() {
        // One entry of `EnableCloudwatchLogsExports`, which is a list of strings and so is sent
        // as `<member>.<n>`.
        request.push((
            format!("EnableCloudwatchLogsExports.member.{}", index + 1),
            (*log_type).to_string(),
        ));
    }
    the_cluster(
        row.case,
        &expect_ok(row.case, call(router, "CreateDBCluster", &request).await),
    )
}

/// Read the cluster until it reports [`AVAILABLE`], and answer with the envelope it settled on.
///
/// The CONDITION is polled for, never a span: the transition is owed on this service's own
/// clock, and the loop this test target shares has a deadline generous beside it.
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
        |status, body| status == 200 && text(body, "Status") == AVAILABLE,
    )
    .await;
    the_cluster(case, &body)
}

/// Add `identifier` to the row's cluster as a member instance, and answer with its envelope
/// once it reports [`AVAILABLE`].
async fn available_member(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &Row,
    identifier: &str,
) -> String {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", row.engine),
                ("DBInstanceClass", MEMBER_CLASS),
                ("DBClusterIdentifier", row.identifier),
            ],
        )
        .await,
    );
    let params = [("DBInstanceIdentifier", identifier)];
    let (body, _polls) = poll_until(
        row.case,
        "the member instance",
        || call(router, "DescribeDBInstances", &params),
        |status, body| status == 200 && text(body, "DBInstanceStatus") == AVAILABLE,
    )
    .await;
    subtrees(&body, "DBInstance")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {:?}: the member's envelope: {body}", row.case))
}

/// RULE: the published pair is an address this emulator answers the cluster's engine wire at —
/// it resolves to the interface the core binds its listeners on, and the register an in-process
/// client dials through finds this service's plane at it.
async fn assert_reaches_this_emulator(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    which: &str,
    host: &str,
    port: u16,
) {
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the {which} {host:?} must resolve, got {error}")
        })
        .collect();
    assert!(
        !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
        "case {case:?}: the {which} {host:?} must resolve to the interface this emulator's \
         listeners are bound on, got {resolved:?}"
    );
    let planes = service_common::dialable_data_planes::DialablePlanes::of(&**engine)
        .expect("the engine vends the records of the planes it has opened");
    let dialed = planes.dialable(host, port);
    assert_eq!(
        dialed.as_ref().map(|dialed| dialed.served_by.as_str()),
        Some("rds"),
        "case {case:?}: the {which} {host}:{port} must resolve to a plane this emulator serves, \
         got {dialed:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_exporting_clusters_published_endpoint_is_one_a_client_can_dial() {
    let (router, engine) = emulator_with_engine();
    for row in ROWS {
        let created = create_cluster(&router, row).await;
        let settled = available_cluster(&router, row.case, row.identifier).await;

        // The export configuration the create was given is the one the cluster reports, which is
        // what a client reads before it opens the session whose statements make the engine write.
        let reported = list_members(&settled, "EnabledCloudwatchLogsExports");
        for log_type in row.exports {
            assert!(
                reported.iter().any(|held| held == log_type),
                "case {:?}: expected the cluster to export {log_type:?}, got {reported:?}",
                row.case
            );
        }
        assert_eq!(
            reported.len(),
            row.exports.len(),
            "case {:?}: expected the log types the create asked for ({:?}), got {reported:?}",
            row.case,
            row.exports
        );

        // The create and the read publish ONE pair, so a client that read either dials the same
        // address.
        for member in ["Endpoint", "ReaderEndpoint", "Port"] {
            assert_eq!(
                text(&created, member),
                text(&settled, member),
                "case {:?}: the {member} the create published must be the one the read reports",
                row.case
            );
        }

        let writer = text(&settled, "Endpoint");
        let reader = text(&settled, "ReaderEndpoint");
        let published_port = text(&settled, "Port");
        let port: u16 = published_port.parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the port the cluster's engine listens on, got \
                 {published_port:?}",
                row.case
            )
        });
        // Both endpoint members are the one address the cluster's plane is answered at, and
        // neither is a name beneath it or in a zone AWS itself serves.
        assert_served_endpoint_pair(row.case, &writer, &reader);
        assert_reaches_this_emulator(&engine, row.case, "writer endpoint", &writer, port).await;
        // The read path's own socket is not the one the cluster's `Port` names, so the member
        // carries that port itself.
        let (reader_host, reader_port) = crate::db_clusters::dialable_endpoint(&reader, port);
        assert_reaches_this_emulator(
            &engine,
            row.case,
            "reader endpoint",
            &reader_host,
            reader_port,
        )
        .await;

        // What a client does with the pair: open a session on it and run statements, which is
        // what makes the engine behind the endpoint write anything at all.
        let mut session = wire_login(row.case, row.wire, &writer, port, DATABASE).await;
        session
            .run(
                row.case,
                "CREATE TABLE exporting (id integer PRIMARY KEY, note varchar(64))",
            )
            .await;
        session
            .run(
                row.case,
                "INSERT INTO exporting (id, note) VALUES (1, 'dialled the published endpoint')",
            )
            .await;
        let read = session
            .run(row.case, "SELECT note FROM exporting WHERE id = 1")
            .await;
        assert_eq!(
            read.only(),
            Some("dialled the published endpoint"),
            "case {:?}: expected the row the session wrote, got {read:?}",
            row.case
        );

        let Some(identifier) = row.member else {
            continue;
        };
        // A writer member joining the cluster adds an address of its own and moves neither of
        // the cluster's: the pair a client was handed before the member existed still reaches
        // the same plane.
        let instance = available_member(&router, row, identifier).await;
        let (member_host, member_port) = endpoint_of(&instance);
        assert_own_endpoint_host(row.case, "member endpoint", &member_host);
        assert_reaches_this_emulator(
            &engine,
            row.case,
            "member endpoint",
            &member_host,
            member_port,
        )
        .await;

        let grown = available_cluster(&router, row.case, row.identifier).await;
        assert_eq!(
            (
                text(&grown, "Endpoint"),
                text(&grown, "ReaderEndpoint"),
                text(&grown, "Port")
            ),
            (writer.clone(), reader.clone(), published_port.clone()),
            "case {:?}: a member joining the cluster must not move the pair the cluster \
             publishes",
            row.case
        );
        let mut again = wire_login(row.case, row.wire, &writer, port, DATABASE).await;
        let seen = again
            .run(row.case, "SELECT note FROM exporting WHERE id = 1")
            .await;
        assert_eq!(
            seen.only(),
            Some("dialled the published endpoint"),
            "case {:?}: expected the cluster's endpoint to still reach the volume the first \
             session wrote to, got {seen:?}",
            row.case
        );
    }
}
