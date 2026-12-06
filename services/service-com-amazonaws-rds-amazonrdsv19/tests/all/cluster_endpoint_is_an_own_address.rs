// SPDX-License-Identifier: CC0-1.0

//! Is the connection endpoint a DB CLUSTER publishes an address a customer of this emulator can
//! actually reach?
//!
//! The rule under test: **every endpoint member a DB cluster publishes in front of a data plane
//! this emulator SERVES carries the ADDRESS that plane is answered at — the address the core
//! reports for the listener it opened — because such a member is a value a client resolves and
//! DIALS, and the only addresses that reach this process are the ones the core bound its
//! listeners on. A host announced beneath one of those addresses is not an address this emulator
//! is reached at, so no client can be told to connect to it.** A cluster this emulator serves no
//! plane for has no such address and keeps the DNS name AWS publishes for it, there being no
//! local plane to lead a client to.
//!
//! WHY it matters: a client reads `DBCluster$Endpoint` ("the connection endpoint for the primary
//! instance of the DB cluster") with `DBCluster$Port` and opens a database session on the pair,
//! which is what the whole data plane of a cluster is reached through — the Amazon S3 import of
//! either engine included.
//!
//! The rows span what the rule generalises over: the WIRE the cluster's engine speaks (MySQL and
//! PostgreSQL), the cluster TYPE (an Aurora cluster, an Aurora Serverless v2 cluster with no
//! member instance at all, and a Multi-AZ DB cluster of a community engine), and a cluster whose
//! engine wire this emulator serves nothing for, which is the contrast row. Each served row is
//! asserted on every member that publishes the address of that plane — `Endpoint`,
//! `ReaderEndpoint` and the `WRITER` and `READER` entries of `DescribeDBClusterEndpoints` —
//! through the create and the describe alike, and the published pair is then RESOLVED, looked up
//! in the register an in-process client of this emulator dials through, and CONNECTED to with a
//! native client that round-trips a row.

use std::net::SocketAddr;

use crate::db_cluster_engine_endpoint::MULTI_AZ_SETTINGS;
use crate::db_clusters::{assert_own_endpoint_host, the_cluster};
use crate::db_instance_engine_endpoint::{
    wire_login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator_with_engine, expect_ok, subtrees, text, REGION};
use crate::lifecycle_poll_loops::poll_until;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// One cluster of the table.
struct Row {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// The wire a client opens a session on, for a row whose engine this emulator serves a plane
    /// for — `None` for the contrast row, which has no plane of this emulator's to dial.
    wire: Option<Wire>,
    /// Whether `DescribeDBClusterEndpoints`, which "only applies to Aurora DB clusters", and
    /// `CreateDBClusterEndpoint` are read for this row.
    aurora: bool,
    /// What the create sends beyond the identity, the engine, the database and the master user.
    extra: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "an Aurora MySQL cluster",
        identifier: "emu-ownaddr-aurora-mysql",
        engine: "aurora-mysql",
        wire: Some(Wire::MySql),
        aurora: true,
        extra: &[],
    },
    Row {
        // The shape with nothing to read an address off: no DB instance in the cluster at all.
        case: "an Aurora PostgreSQL Serverless v2 cluster with no member instance at all",
        identifier: "emu-ownaddr-aurora-pg",
        engine: "aurora-postgresql",
        wire: Some(Wire::Postgres),
        aurora: true,
        extra: &[
            ("ServerlessV2ScalingConfiguration.MinCapacity", "0.5"),
            ("ServerlessV2ScalingConfiguration.MaxCapacity", "1.0"),
        ],
    },
    Row {
        case: "a Multi-AZ DB cluster of a community engine, the other cluster type",
        identifier: "emu-ownaddr-multiaz",
        engine: "postgres",
        wire: Some(Wire::Postgres),
        aurora: false,
        extra: MULTI_AZ_SETTINGS,
    },
    Row {
        // The contrast row: this emulator serves no data plane for an Amazon Neptune cluster,
        // so there is no address of its own to publish and the AWS name stands.
        case: "a cluster whose engine wire this emulator serves nothing for",
        identifier: "emu-ownaddr-neptune",
        engine: "neptune",
        wire: None,
        aurora: false,
        extra: &[],
    },
];

/// Create the row's cluster, answering the envelope the create published.
async fn create_cluster(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) -> String {
    let mut request: Vec<(&str, String)> = params![
        "DBClusterIdentifier" => row.identifier,
        "Engine" => row.engine,
    ]
    .to_vec();
    // The master user credential, for an engine whose own API takes one: Amazon Neptune
    // documents `MasterUserPassword` as "Not supported by Neptune".
    if row.engine != "neptune" {
        request.extend(params![
            "DatabaseName" => DATABASE,
            "MasterUsername" => MASTER_USER,
            "MasterUserPassword" => MASTER_PASSWORD,
        ]);
    }
    request.extend(
        row.extra
            .iter()
            .map(|(name, value)| (*name, (*value).to_string())),
    );
    the_cluster(
        row.case,
        &expect_ok(row.case, call(router, "CreateDBCluster", &request).await),
    )
}

/// Poll the cluster until it reports `available`, which is the state a client dials it in.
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
        |status, body| status == 200 && text(body, "Status") == "available",
    )
    .await;
    the_cluster(case, &body)
}

/// The host of the listener this emulator opened for the cluster's engine, read out of this
/// service's own store — the address every member in front of that plane has to publish.
fn listener_host(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    identifier: &str,
) -> String {
    let state = service_com_amazonaws_rds_amazonrdsv19::state::service_state(&**engine)
        .expect("this service's store");
    let store = state.lock();
    let endpoint = store
        .cluster_engine_endpoint(&(REGION.to_string(), identifier.to_string()))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the cluster must have opened an engine endpoint")
        });
    endpoint.endpoint.host.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_published_cluster_endpoint_is_an_address_this_emulator_answers_on() {
    let (router, engine) = emulator_with_engine();
    for row in ROWS {
        let created = create_cluster(&router, row).await;
        let settled = available_cluster(&router, row.case, row.identifier).await;
        let writer = text(&settled, "Endpoint");
        let reader = text(&settled, "ReaderEndpoint");
        let port: u16 = text(&settled, "Port").parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the port the engine listens on, got {:?}",
                row.case,
                text(&settled, "Port")
            )
        });

        // The create and the describe publish one pair, so a client that read either dials the
        // same address.
        for member in ["Endpoint", "ReaderEndpoint", "Port"] {
            assert_eq!(
                text(&created, member),
                text(&settled, member),
                "case {:?}: the {member} the create published must be the one the describe \
                 reports",
                row.case
            );
        }

        let Some(wire) = row.wire else {
            // The contrast row: no plane of this emulator's, so the name AWS publishes stands —
            // and it is NOT an address this process answers on, which is why it is the only
            // thing such a cluster can publish.
            for (which, name) in [("writer", &writer), ("reader", &reader)] {
                assert!(
                    name.ends_with(&format!(".{REGION}.neptune.amazonaws.com")),
                    "case {:?}: expected the {which} endpoint AWS publishes for a cluster with \
                     no plane of this emulator's, got {name:?}",
                    row.case
                );
            }
            continue;
        };

        // Every member in front of the served plane: the address that plane is answered at.
        let bound = listener_host(&engine, row.case, row.identifier);
        let mut published: Vec<(String, String)> = vec![
            ("Endpoint".to_string(), writer.clone()),
            ("ReaderEndpoint".to_string(), reader.clone()),
        ];
        if row.aurora {
            // `DescribeDBClusterEndpoints` publishes the cluster's own two endpoints under their
            // own entries, so a client that reads the endpoint report rather than the cluster
            // envelope is told the same addresses. A CUSTOM endpoint a caller creates has a
            // listener of its OWN and publishes that listener's authority, which
            // `tests/all/cluster_endpoint_report_records.rs` pins.
            let reported = expect_ok(
                row.case,
                call(
                    &router,
                    "DescribeDBClusterEndpoints",
                    &params!["DBClusterIdentifier" => row.identifier],
                )
                .await,
            );
            for entry in subtrees(&reported, "DBClusterEndpointList") {
                let kind = text(&entry, "EndpointType");
                if kind != "WRITER" && kind != "READER" {
                    continue;
                }
                published.push((format!("the {kind} entry"), text(&entry, "Endpoint")));
            }
            assert_eq!(
                published.len(),
                4,
                "case {:?}: expected the WRITER and READER entries beside the envelope's two \
                 members, got {published:?}",
                row.case
            );
        }
        for (which, member) in &published {
            // Each member names the one interface the cluster's listeners are bound on; the
            // read path's own socket is not the one `Port` names, so its members carry that
            // socket's port with the host.
            let (host, _) = crate::db_clusters::split_authority(member);
            assert_own_endpoint_host(row.case, which, &host);
            assert_eq!(
                host, bound,
                "case {:?}: expected {which} to publish the address the cluster's plane is \
                 answered at ({bound}), got {member:?}",
                row.case
            );
        }

        // What a client does with the pair: resolve it, find the plane this emulator serves at
        // it, and open a session that round-trips a row.
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host((writer.as_str(), port))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {:?}: the published endpoint {writer:?} must resolve, got {error}",
                    row.case
                )
            })
            .collect();
        assert!(
            !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
            "case {:?}: the published endpoint {writer:?} must resolve to the interface this \
             emulator's listeners are bound on, got {resolved:?}",
            row.case
        );
        let planes = service_common::dialable_data_planes::DialablePlanes::of(&*engine)
            .expect("the engine vends the records of the planes it has opened");
        let dialed = planes.dialable(&writer, port);
        assert_eq!(
            dialed.as_ref().map(|dialed| dialed.served_by.as_str()),
            Some("rds"),
            "case {:?}: the published pair {writer}:{port} must resolve to a plane this emulator \
             serves, got {dialed:?}",
            row.case
        );
        let mut session = wire_login(row.case, wire, &writer, port, DATABASE).await;
        session
            .run(
                row.case,
                "CREATE TABLE reachable (id integer PRIMARY KEY, note varchar(64))",
            )
            .await;
        session
            .run(
                row.case,
                "INSERT INTO reachable (id, note) VALUES (1, 'dialled the published endpoint')",
            )
            .await;
        let read = session
            .run(row.case, "SELECT note FROM reachable WHERE id = 1")
            .await;
        assert_eq!(
            read.only(),
            Some("dialled the published endpoint"),
            "case {:?}: expected the row the session wrote, got {read:?}",
            row.case
        );
    }
}
