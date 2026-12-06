// SPDX-License-Identifier: CC0-1.0

//! WHERE a client reaches an AVAILABLE DB cluster whose master credential the control plane
//! put in Secrets Manager, through every address that cluster publishes.
//!
//! RULE: an endpoint member the control plane publishes for a resource whose data plane this
//! emulator serves is an address a client RESOLVES and then dials, so it leads to a host this
//! emulator answers that plane on, beside the port of the listener that serves it —
//! `DBCluster$Endpoint` ("the connection endpoint for the primary instance of the DB cluster")
//! and `DBCluster$ReaderEndpoint`, the two names the CLUSTER mints from its own identifier in
//! the zone that plane is answered in, with the one `DBCluster$Port` ("the port that the
//! database engine is listening on"), and each MEMBER instance's `Endpoint$Address` with its own
//! `Endpoint$Port`. A client that does the
//! documented thing — read the pair off an available cluster and open a session on it with the
//! credential the control plane published for that cluster — therefore resolves it, dials it
//! and is admitted, and the surfaces of one cluster are doors onto ONE volume rather than
//! stores of their own.
//!
//! The rows span what the rule generalises over: both engine wires this emulator speaks and
//! the two Aurora engines whose clusters an RDS Data API door can be turned on for, and — per
//! row — every address one cluster publishes: its writer endpoint member, its reader endpoint
//! member, the endpoint of the member instance the cluster writes through and the endpoint of
//! a member it does not. The credential is never the request's: the create hands the master
//! password to RDS (`ManageMasterUserPassword`), so the password each session logs in with is
//! the one read back out of the secret the cluster reports, through Secrets Manager's own
//! `GetSecretValue`.
//!
//! Every control-plane call goes over the wire as an awsQuery form POST, every wait is a poll
//! for the CONDITION under the generous deadline this test target shares, and every session is
//! a client speaking the engine's own protocol on the published address over a real TCP
//! connection — so a published authority nothing answers on could not pass.

use std::net::SocketAddr;

use crate::db_clusters::{assert_own_endpoint_host, assert_served_endpoint_pair, the_cluster};
use crate::db_instance_engine_endpoint::{
    endpoint_of, mysql_login, postgres_login, Session, Transport, Wire,
};
use crate::db_instances::{call, expect_ok, subtrees, text};
use crate::lifecycle_poll_loops::poll_until;
use crate::managed_master_user_password::{
    emulator as emulator_with_secrets, held_credentials, master_user_secret, the_resource,
};

/// The status a resource reports once the transition this service owes it has come due.
const AVAILABLE: &str = "available";

/// The status `MasterUserSecret$SecretStatus` reports for a secret that is ready to be used,
/// which is the state a client waits for before it logs in with what the secret holds.
const SECRET_ACTIVE: &str = "active";

/// One cluster this suite provisions and then reaches through every address it publishes.
struct ClusterRow {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// The master user the create names, whose password RDS generates into the secret.
    master_username: &'static str,
    /// The `DatabaseName` the create names, which is the database every session below opens.
    database: &'static str,
    /// The wire the cluster's engine speaks, and so the client each session is opened with.
    wire: Wire,
    /// The member instances the cluster is created with, the first of which is the one the
    /// cluster writes through ("the first instance created in the cluster is its writer").
    members: &'static [&'static str],
}

const ROWS: &[ClusterRow] = &[
    ClusterRow {
        case: "an Aurora PostgreSQL cluster",
        identifier: "emu-cpsa-pg",
        engine: "aurora-postgresql",
        master_username: "pgadmin",
        database: "appdb",
        wire: Wire::Postgres,
        members: &["emu-cpsa-pg-0", "emu-cpsa-pg-1"],
    },
    ClusterRow {
        case: "an Aurora MySQL cluster, the other wire",
        identifier: "emu-cpsa-mysql",
        engine: "aurora-mysql",
        master_username: "myadmin",
        database: "shopdb",
        wire: Wire::MySql,
        members: &["emu-cpsa-mysql-0", "emu-cpsa-mysql-1"],
    },
];

/// Create the row's cluster with RDS managing its master password and its Data API door on,
/// and answer with the envelope the create published.
async fn create_cluster(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &ClusterRow,
) -> String {
    the_cluster(
        row.case,
        &expect_ok(
            row.case,
            call(
                router,
                "CreateDBCluster",
                &[
                    ("DBClusterIdentifier", row.identifier),
                    ("Engine", row.engine),
                    ("MasterUsername", row.master_username),
                    ("ManageMasterUserPassword", "true"),
                    // "The HTTP endpoint for the Aurora DB cluster", the door the RDS Data
                    // API is served over beside the cluster's own engine endpoints.
                    ("EnableHttpEndpoint", "true"),
                    ("DatabaseName", row.database),
                    ("ServerlessV2ScalingConfiguration.MinCapacity", "0.5"),
                    ("ServerlessV2ScalingConfiguration.MaxCapacity", "1.0"),
                ],
            )
            .await,
        ),
    )
}

/// Create one member instance of the row's cluster, as a Serverless v2 member is created.
async fn create_member(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &ClusterRow,
    identifier: &str,
) {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", identifier),
                ("Engine", row.engine),
                ("DBInstanceClass", "db.serverless"),
                ("DBClusterIdentifier", row.identifier),
            ],
        )
        .await,
    );
}

/// Poll the cluster until it reports `available` AND the secret it published reports `active`
/// — the state the client of this rule reads its connection coordinates and its credential in
/// — and answer with the envelope it settled on.
///
/// The CONDITION is waited for rather than a span of time: the loop is the one this test
/// target shares, whose deadline is generous beside the span a transition this service owes
/// becomes due after.
async fn available_cluster(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &ClusterRow,
) -> String {
    let params = [("DBClusterIdentifier", row.identifier)];
    let (body, _polls) = poll_until(
        row.case,
        "the cluster and its managed secret",
        || call(router, "DescribeDBClusters", &params),
        |status, body| {
            if status != 200 {
                return false;
            }
            let cluster = the_cluster(row.case, body);
            text(&cluster, "Status") == AVAILABLE
                && master_user_secret(row.case, &cluster)
                    .is_some_and(|secret| text(&secret, "SecretStatus") == SECRET_ACTIVE)
        },
    )
    .await;
    the_cluster(row.case, &body)
}

/// The same for one MEMBER instance, which reports its status in a member of its own.
async fn available_member(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &ClusterRow,
    identifier: &str,
) -> String {
    let params = [("DBInstanceIdentifier", identifier)];
    let (body, _polls) = poll_until(
        row.case,
        identifier,
        || call(router, "DescribeDBInstances", &params),
        |status, body| {
            status == 200
                && subtrees(body, "DBInstance")
                    .first()
                    .is_some_and(|instance| text(instance, "DBInstanceStatus") == AVAILABLE)
        },
    )
    .await;
    the_resource(row.case, &body, "DBInstance")
}

/// Assert that the published `host` RESOLVES, and only to the interface this emulator's
/// listeners are bound on: a client resolves exactly what it was handed before it dials it.
async fn assert_resolves_to_this_emulator(case: &str, which: &str, host: &str, port: u16) {
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the {which} address {host:?} must resolve, got {error}")
        })
        .collect();
    assert!(
        !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
        "case {case:?}: expected the {which} address {host}:{port} to resolve to the interface \
         this emulator's listeners are bound on, got {resolved:?}"
    );
}

/// Open a session on `address`:`port` as the cluster's master user, with the `password` the
/// control plane published into the cluster's secret.
async fn admitted(
    row: &ClusterRow,
    which: &str,
    address: &str,
    port: u16,
    password: &str,
) -> Session {
    match row.wire {
        // The in-band TLS upgrade this wire negotiates on the same port: an Aurora PostgreSQL
        // endpoint of a current release refuses a session in the clear (`rds.force_ssl`).
        Wire::Postgres => Session::Postgres(Box::new(
            postgres_login(
                address,
                port,
                Transport::Tls,
                row.master_username,
                password,
                Some(row.database),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the master user must be admitted on the {which} address \
                     {address}:{port}, got {refusal:?}",
                    row.case
                )
            }),
        )),
        Wire::MySql => Session::MySql(Box::new(
            mysql_login(
                address,
                port,
                Transport::Plaintext,
                row.master_username,
                password,
                Some(row.database),
            )
            .await
            .unwrap_or_else(|refusal| {
                panic!(
                    "case {:?}: the master user must be admitted on the {which} address \
                     {address}:{port}, got {refusal:?}",
                    row.case
                )
            }),
        )),
    }
}

/// The statement every session below reads the seeded row back with.
const SELECT_ROW: &str = "SELECT note FROM published_surface WHERE id = 1";

/// What the session on the cluster's writer endpoint writes, and what every other surface of
/// the cluster must then read.
const WRITTEN: &str = "dialled a published surface";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_published_surface_of_an_available_cluster_admits_its_published_credential() {
    let router = emulator_with_secrets();
    for row in ROWS {
        let created = create_cluster(&router, row).await;
        for member in row.members {
            create_member(&router, row, member).await;
        }
        let settled = available_cluster(&router, row).await;

        // The pair a client composes from the cluster's answer: one host for each endpoint
        // member, and the one port beside them. The create and the read publish one address.
        let writer = text(&settled, "Endpoint");
        let reader = text(&settled, "ReaderEndpoint");
        let port = text(&settled, "Port");
        let port: u16 = port.parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the port the cluster's engine is reached on, got {port:?}",
                row.case
            )
        });
        for member in ["Endpoint", "ReaderEndpoint", "Port"] {
            assert_eq!(
                text(&created, member),
                text(&settled, member),
                "case {:?}: the create and the read must publish one {member}",
                row.case
            );
        }
        // Both members name a host this emulator answers the cluster's data plane on, and
        // neither is a name in a zone AWS serves or carries a port of its own.
        assert_served_endpoint_pair(row.case, &writer, &reader);
        assert_resolves_to_this_emulator(row.case, "writer endpoint", &writer, port).await;
        // The read path is answered on a socket of its own, so its member carries that
        // socket's port rather than the writer's.
        let (reader_host, reader_port) = crate::db_clusters::dialable_endpoint(&reader, port);
        assert_resolves_to_this_emulator(row.case, "reader endpoint", &reader_host, reader_port)
            .await;

        // The credential a session on any of those addresses logs in with is the one RDS
        // generated into the secret the cluster published — read back through Secrets
        // Manager's own `GetSecretValue`, as a client reads it.
        let secret = master_user_secret(row.case, &settled)
            .unwrap_or_else(|| panic!("case {:?}: the cluster must publish its secret", row.case));
        let credentials = held_credentials(row.case, &router, &text(&secret, "SecretArn")).await;
        assert_eq!(
            credentials.username.as_deref(),
            Some(row.master_username),
            "case {:?}: the published secret must hold the cluster's master user",
            row.case
        );

        // The writer pair is dialled for real: the session is admitted and seeds a row.
        let mut on_the_cluster = admitted(
            row,
            "writer endpoint",
            &writer,
            port,
            &credentials.password,
        )
        .await;
        on_the_cluster
            .run(
                row.case,
                "CREATE TABLE published_surface (id integer PRIMARY KEY, note varchar(64))",
            )
            .await;
        on_the_cluster
            .run(
                row.case,
                &format!("INSERT INTO published_surface (id, note) VALUES (1, '{WRITTEN}')"),
            )
            .await;
        let read_back = on_the_cluster.run(row.case, SELECT_ROW).await;
        assert_eq!(
            read_back.only(),
            Some(WRITTEN),
            "case {:?}: expected the row the writer endpoint's session wrote, got {read_back:?}",
            row.case
        );

        // And so is EVERY member's own published pair — the member the cluster writes through
        // and the one it does not — each of which is an address onto the same volume, so the
        // row the cluster endpoint committed is the row a session there reads.
        for (position, member) in row.members.iter().enumerate() {
            let instance = available_member(&router, row, member).await;
            let (address, member_port) = endpoint_of(&instance);
            let which = match position {
                0 => format!("writer member {member}'s endpoint"),
                _ => format!("member {member}'s endpoint"),
            };
            assert_own_endpoint_host(row.case, &which, &address);
            assert!(
                member_port != 0,
                "case {:?}: expected the port the {which} is reached on, got {member_port}",
                row.case
            );
            assert_resolves_to_this_emulator(row.case, &which, &address, member_port).await;

            let mut on_the_member =
                admitted(row, &which, &address, member_port, &credentials.password).await;
            let seen = on_the_member.run(row.case, SELECT_ROW).await;
            assert_eq!(
                seen.only(),
                Some(WRITTEN),
                "case {:?}: expected the {which} to read the row the cluster endpoint \
                 committed, got {seen:?}",
                row.case
            );
        }
    }
}
