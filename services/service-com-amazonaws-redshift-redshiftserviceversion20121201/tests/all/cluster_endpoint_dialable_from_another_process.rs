// SPDX-License-Identifier: CC0-1.0

//! The pair a cluster PUBLISHES, dialled the way a client in another process
//! dials it: a plain TCP connection to exactly the `Endpoint.Address` and
//! `Endpoint.Port` the control plane answered with.
//!
//! The rule under test: **whatever `Cluster$Endpoint.Address` and
//! `Cluster$Endpoint.Port` a cluster publishes is a pair this emulator is BOUND
//! on and serves the PostgreSQL wire at — so a client that reads only the
//! control plane's answer completes a startup there and runs SQL, with the
//! cluster's admin credential and with a `GetClusterCredentials` mint, and a
//! cluster publishes no pair while nothing is bound on it.** `Endpoint$Address`
//! is "The DNS address of the Cluster" and `Endpoint$Port` "The port that the
//! database engine is listening on" (`smithy_query(query="shape",
//! shape="Endpoint")`), and the only thing a client can do with that pair is
//! dial it.
//!
//! Where the sibling suite [`crate::cluster_engine_endpoint`] is about WHAT the
//! session answers, this one is about the pair being REACHABLE at all: every
//! case here takes the address and the port out of the `DescribeClusters` answer
//! and opens a socket to them, with nothing else to go on — which is what every
//! driver (psql, libpq, psycopg, JDBC) has.
//!
//! The rows differ along what the rule generalises over: the cluster's shape
//! (single-node and multi-node), the port its configuration names (none, each
//! published band), the database it was created with, and whether the session is
//! opened in the clear or negotiates TLS in band on the same socket.

use std::time::{Duration, Instant};

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;
use tokio::net::TcpStream;

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, served_endpoint, Transport, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::cluster_lifecycle::{Emulator, POLL_INTERVAL};

/// How long a case waits for a condition it cannot make happen itself — a closed
/// port refusing a connection. Generous next to the spans this service owes, so
/// a loaded runner cannot fail a case, and the wait is on the CONDITION rather
/// than on a clock.
const WAIT_DEADLINE: Duration = Duration::from_secs(120);

/// One row: the cluster the case creates, how its session is opened, and the
/// database that session asks for.
struct Row {
    case: &'static str,
    identifier: &'static str,
    /// The create members beyond the four the harness always sends.
    params: Vec<(&'static str, &'static str)>,
    transport: Transport,
    database: &'static str,
}

/// The rows: a cluster on the documented default port and one on each published
/// band, single-node and multi-node, on the default database and on one the
/// create named, dialled in the clear and with the in-band TLS upgrade.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a single-node cluster on the documented default port, dialled in the clear",
            identifier: "dialable-default",
            params: vec![("ClusterType", "single-node")],
            transport: Transport::Plaintext,
            database: state::DEFAULT_DB_NAME,
        },
        Row {
            case: "a single-node cluster on the first published band, TLS negotiated in band",
            identifier: "dialable-band-one",
            params: vec![("ClusterType", "single-node"), ("Port", "5431")],
            transport: Transport::Tls,
            database: state::DEFAULT_DB_NAME,
        },
        Row {
            case: "a multi-node cluster on the second published band, dialled in the clear",
            identifier: "dialable-band-two",
            params: vec![
                ("ClusterType", "multi-node"),
                ("NumberOfNodes", "2"),
                ("Port", "8215"),
            ],
            transport: Transport::Plaintext,
            database: state::DEFAULT_DB_NAME,
        },
        Row {
            case: "a cluster created with a database of its own, TLS negotiated in band",
            identifier: "dialable-named-db",
            params: vec![("ClusterType", "single-node"), ("DBName", "warehouse")],
            transport: Transport::Tls,
            database: "warehouse",
        },
    ]
}

/// RULE: the pair a serving cluster publishes is the pair its database listener
/// is bound on, a plain TCP connection to it is accepted, and a session opened
/// there with the cluster's admin credential round-trips SQL.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_published_pair_accepts_a_tcp_session_from_a_client_that_only_read_the_control_plane() {
    let emulator = Emulator::new();
    for row in rows() {
        let case = row.case;
        let described = available_cluster(&emulator, row.identifier, &row.params).await;
        // Everything this case has to go on: the two values the control plane
        // answered with.
        let (address, port) = endpoint_of(case, &described);

        // They are the pair the core bound this cluster's listener on, so the
        // cluster announces no address nothing answers at.
        let (served_address, served_port) = served_endpoint(&emulator, row.identifier);
        assert_eq!(
            (address.as_str(), port),
            (served_address.as_str(), served_port),
            "case {case}: expected the published pair to be the one the cluster's listener is \
             bound on ({served_address}:{served_port}), got {address}:{port}"
        );

        // A bare TCP connect completes — the step every one of these clients
        // takes first, and the one that was refused. The pair dialled is the
        // published one: the port is the published port and the address is
        // written as the loopback literal the assertion above pinned it to.
        let probe = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(
            probe.is_ok(),
            "case {case}: expected a TCP connection to the published {address}:{port} to be \
             accepted, got {:?}",
            probe.err()
        );
        drop(probe);

        // And the wire behind it is the cluster's own database.
        let mut session = postgres_login(
            case,
            &emulator,
            &address,
            port,
            row.transport,
            MASTER_USER,
            MASTER_PASSWORD,
            Some(row.database),
        )
        .await
        .unwrap_or_else(|refusal| {
            panic!(
                "case {case}: the admin credential must be admitted at the published \
                 {address}:{port}, got {refusal:?}"
            )
        });
        for statement in [
            "CREATE TABLE dialled_here (id INT PRIMARY KEY, val VARCHAR(32))",
            "INSERT INTO dialled_here VALUES (1, 'over-the-socket')",
        ] {
            session.query(statement).await.unwrap_or_else(|refusal| {
                panic!("case {case}: {statement} must run, got {refusal:?}")
            });
        }
        let read = session
            .query("SELECT val FROM dialled_here WHERE id = 1")
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: the SELECT must run, got {refusal:?}"));
        assert_eq!(
            read.only(),
            Some("over-the-socket"),
            "case {case}: expected the row the session wrote, got {read:?}"
        );
        let named = session
            .query("SELECT current_database()")
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: current_database() must run, got {refusal:?}")
            });
        assert_eq!(
            named.only(),
            Some(row.database),
            "case {case}: expected the database the create named, got {named:?}"
        );
    }
}

/// RULE: a credential `GetClusterCredentials` minted for the cluster logs on at
/// the pair the cluster published, while the same credential's password
/// presented for ANOTHER minted user is refused as an IAM authentication —
/// `invalid_authorization_specification` (28000), naming the user that was
/// presented.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_minted_credential_logs_on_at_the_published_pair_and_a_cross_wired_one_does_not() {
    let emulator = Emulator::new();
    let described = available_cluster(
        &emulator,
        "dialable-credentials",
        &[("ClusterType", "single-node")],
    )
    .await;
    let (address, port) = endpoint_of("credentials", &described);

    // Two mints of the same cluster's database, for two different database
    // users, so each is a credential the cluster itself issued and neither is
    // the other's.
    let mut minted: Vec<(&str, String, String)> = Vec::new();
    for (case, db_user) in [
        ("the first minted user", "scopeduser"),
        ("the second minted user", "otheruser"),
    ] {
        let answer = emulator
            .call(
                "GetClusterCredentials",
                &[
                    ("ClusterIdentifier", "dialable-credentials"),
                    ("DbUser", db_user),
                    ("DbName", state::DEFAULT_DB_NAME),
                    ("AutoCreate", "true"),
                    ("DurationSeconds", "900"),
                ],
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected the mint to be served, got {} with body {}",
            answer.status, answer.body
        );
        let user = answer
            .text("DbUser")
            .unwrap_or_else(|| panic!("case {case}: expected a DbUser, got body {}", answer.body));
        let password = answer.text("DbPassword").unwrap_or_else(|| {
            panic!("case {case}: expected a DbPassword, got body {}", answer.body)
        });
        minted.push((case, user, password));
    }

    // Each mint logs on at the published pair and is the database user it stands
    // for.
    for (case, user, password) in &minted {
        let mut session = postgres_login(
            case,
            &emulator,
            &address,
            port,
            Transport::Tls,
            user,
            password,
            Some(state::DEFAULT_DB_NAME),
        )
        .await
        .unwrap_or_else(|refusal| {
            panic!("case {case}: the minted credential must be admitted, got {refusal:?}")
        });
        let whoami = session
            .query("SELECT current_user")
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: current_user must run, got {refusal:?}")
            });
        // The credential is reported under the `IAMA:` prefix because the user
        // is created on the way in; the database user it stands for is that
        // identity's own, under the plain `IAM:` prefix.
        let runs_as = user.replace(
            state::AUTO_CREATED_DB_USER_PREFIX,
            ::service_common::redshift_database_users::IAM_IDENTITY_DB_USER_PREFIX,
        );
        assert_eq!(
            whoami.only(),
            Some(runs_as.as_str()),
            "case {case}: expected the session to run as {runs_as}, got {whoami:?}"
        );
    }

    // CROSS-WIRED: one mint's user with the other mint's password. Both halves
    // are credentials this cluster issued, and the pair is still not one of
    // them.
    let (_, first_user, first_password) = &minted[0];
    let (_, second_user, second_password) = &minted[1];
    for (case, user, password) in [
        ("the first user with the second's password", first_user, second_password),
        ("the second user with the first's password", second_user, first_password),
    ] {
        let refusal = postgres_login(
            case,
            &emulator,
            &address,
            port,
            Transport::Tls,
            user,
            password,
            Some(state::DEFAULT_DB_NAME),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("case {case}: expected the login to be refused"));
        assert_eq!(
            refusal.code, "28000",
            "case {case}: expected the IAM authentication refusal, got {refusal:?}"
        );
        assert_eq!(
            refusal.message,
            format!("IAM authentication failed for user \"{user}\""),
            "case {case}: expected the refusal to name the user it was presented for, got \
             {refusal:?}"
        );
    }
}

/// RULE: a pair is published only while it is bound — a cluster that is still
/// being provisioned publishes none, and the pair a deleted cluster published
/// stops accepting connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_pair_is_published_that_is_not_bound() {
    let emulator = Emulator::new();
    let created = emulator
        .call(
            "CreateCluster",
            &[
                ("ClusterIdentifier", "dialable-lifecycle"),
                ("NodeType", "ra3.xlplus"),
                ("MasterUsername", MASTER_USER),
                ("MasterUserPassword", MASTER_PASSWORD),
                ("ClusterType", "single-node"),
            ],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case creating: expected the create to be served, got {} with body {}",
        created.status, created.body
    );
    assert_eq!(
        (created.text("Address"), created.text("Port")),
        (None, None),
        "case creating: a cluster that is not serving publishes no pair to dial, got {:?}:{:?}",
        created.text("Address"),
        created.text("Port")
    );

    emulator
        .poll_until(
            "dialable-lifecycle",
            "DescribeClusters",
            &[("ClusterIdentifier", "dialable-lifecycle")],
            |answer| answer.text("ClusterStatus").as_deref() == Some(state::STATUS_AVAILABLE),
        )
        .await;
    let described = emulator
        .call(
            "DescribeClusters",
            &[("ClusterIdentifier", "dialable-lifecycle")],
        )
        .await;
    let (address, port) = endpoint_of("available", &described);
    let probe = TcpStream::connect(("127.0.0.1", port)).await;
    assert!(
        probe.is_ok(),
        "case available: expected the published {address}:{port} to be accepted, got {:?}",
        probe.err()
    );
    drop(probe);

    let deleted = emulator
        .call(
            "DeleteCluster",
            &[
                ("ClusterIdentifier", "dialable-lifecycle"),
                ("SkipFinalClusterSnapshot", "true"),
            ],
        )
        .await;
    assert_eq!(
        deleted.status, 200,
        "case delete: expected the delete to be served, got {} with body {}",
        deleted.status, deleted.body
    );
    // The port closes with the cluster. Waited for as a CONDITION — the socket
    // refusing a connection — rather than for a fixed time.
    let deadline = Instant::now() + WAIT_DEADLINE;
    loop {
        // The published pair, which the delete closes.
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case delete: expected the pair {address}:{port} the deleted cluster published to \
             stop accepting connections"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
