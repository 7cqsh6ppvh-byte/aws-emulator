// SPDX-License-Identifier: CC0-1.0

//! The WHOLE NAME a DB cluster publishes for each of its endpoints, suffix included.
//!
//! The rule under test: a DB cluster publishes each endpoint in front of its data plane as the
//! DNS host name it MINTS from the cluster's own stored identifier and ONE server-assigned
//! label, under that endpoint's role label — `<identifier>.cluster-<label>` for the write path
//! ("the connection endpoint for the primary instance of the DB cluster") and
//! `<identifier>.cluster-ro-<label>` for the read path (the member that "load-balances
//! connections across the Aurora Replicas that are available in a DB cluster",
//! `smithy_query(query="shape", shape="DBCluster")`) — over ONE suffix the pair SHARES, with the
//! port reported only in `Port`. The identifier-derived prefix and the `cluster-`/`cluster-ro-`
//! label are the only thing in the envelope that tells a read path from a write path, so they
//! are what a DSN builder, a read/write-splitting driver or a reviewer derives and validates.
//!
//! What the shared SUFFIX is follows the plane the pair fronts:
//!
//! * a cluster this emulator serves no data plane for carries the endpoint domain of the
//!   control plane that owns its engine, which is what AWS publishes such a cluster under;
//! * a cluster whose database wire this emulator SERVES carries that domain's own control-plane
//!   label in the zone the interface the plane is answered on is named in — the zone RFC 6761
//!   reserves for the loopback interface the core binds its listeners on — because the name a
//!   client is handed is one it resolves and then dials, so it has to lead back to this process.
//!
//! The rows span what the rule generalises over: the engine and so the control plane that owns
//! it (Amazon RDS's two Aurora engines, a Multi-AZ DB cluster of a community engine, Amazon
//! DocumentDB's document wire, and Amazon Neptune, whose wire this emulator serves nothing for
//! at the host these requests reach it on), both wires this emulator speaks, and the identifier
//! SHAPES a request can name — the shortest `DBClusterIdentifier` admits, one of the published
//! maximum length, and one written in another case, which is "stored as a lowercase string" and
//! so is what the names are minted from.

use crate::db_clusters::the_cluster;
use crate::db_instance_engine_endpoint::{
    wire_login, Wire, DATABASE, MASTER_PASSWORD, MASTER_USER,
};
use crate::db_instances::{call, emulator, expect_ok, subtrees, text, REGION};
use crate::lifecycle_poll_loops::poll_until;

/// The DNS domain the Amazon Neptune control plane publishes its endpoints under — the domain
/// a cluster this emulator serves no plane for keeps (the Amazon Route 53 Developer Guide's
/// hosted-zone table names the same domain for that service's endpoints).
const NEPTUNE_DOMAIN: &str = "neptune.amazonaws.com";

/// The four settings a Multi-AZ DB cluster is required to be created with, with an `Iops`
/// inside the documented ratio of the allocated storage.
const MULTI_AZ_SETTINGS: &[(&str, &str)] = &[
    ("AllocatedStorage", "400"),
    ("DBClusterInstanceClass", "db.m5d.large"),
    ("Iops", "3000"),
    ("StorageType", "gp3"),
];

/// One cluster of the table.
struct Row {
    case: &'static str,
    /// The `DBClusterIdentifier` the create names.
    identifier: &'static str,
    /// What the service stores and reports it as — "this parameter is stored as a lowercase
    /// string" — which is the spelling the names are minted from.
    stored: &'static str,
    engine: &'static str,
    /// The suffix BOTH published names must share, written out here rather than read from the
    /// code under test: for a cluster whose wire this emulator serves, the control-plane label
    /// of the domain that engine's endpoints are published under (`rds.amazonaws.com` ->
    /// `rds`, `docdb.amazonaws.com` -> `docdb`) in `localhost`, the zone RFC 6761 reserves for
    /// the loopback interface the core binds its listeners on; for a cluster with no local
    /// plane, that published domain itself.
    suffix: &'static str,
    /// The wire a client opens a session on, for a row whose engine this emulator serves one
    /// for; `None` for a row it serves none for, which has no plane to dial.
    wire: Option<Wire>,
    /// What the create sends beyond the identity, the engine, the database and the master user.
    extra: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        // The shape the reader name has to exist for: an Aurora Serverless v2 cluster with no
        // DB instance in it at all, so no member could be read for a name.
        case: "an Aurora PostgreSQL Serverless v2 cluster",
        identifier: "emu-cens-aurora-pg",
        stored: "emu-cens-aurora-pg",
        engine: "aurora-postgresql",
        suffix: "rds.localhost",
        wire: Some(Wire::Postgres),
        extra: &[
            ("ServerlessV2ScalingConfiguration.MinCapacity", "0.5"),
            ("ServerlessV2ScalingConfiguration.MaxCapacity", "1.0"),
        ],
    },
    Row {
        case: "an Aurora MySQL cluster, on the other wire",
        identifier: "emu-cens-aurora-mysql",
        stored: "emu-cens-aurora-mysql",
        engine: "aurora-mysql",
        suffix: "rds.localhost",
        wire: Some(Wire::MySql),
        extra: &[],
    },
    Row {
        case: "a Multi-AZ DB cluster, the other cluster type",
        identifier: "emu-cens-multiaz",
        stored: "emu-cens-multiaz",
        engine: "postgres",
        suffix: "rds.localhost",
        wire: Some(Wire::Postgres),
        extra: MULTI_AZ_SETTINGS,
    },
    Row {
        // The shortest identifier a request can name (`DBClusterIdentifier` is 1..63
        // characters), which leaves the labels nothing to lean on.
        case: "the shortest identifier a request can name",
        identifier: "d",
        stored: "d",
        engine: "aurora-postgresql",
        suffix: "rds.localhost",
        wire: Some(Wire::Postgres),
        extra: &[],
    },
    Row {
        // Another control plane's domain, and the cluster whose plane is the DOCUMENT wire.
        case: "an Amazon DocumentDB cluster, whose document wire this emulator serves",
        identifier: "emu-cens-docdb",
        stored: "emu-cens-docdb",
        engine: "docdb",
        suffix: "docdb.localhost",
        wire: None,
        extra: &[],
    },
    Row {
        // The contrast row: an engine this emulator serves no plane for at the host these
        // requests reach it on keeps the domain its own control plane publishes.
        case: "a cluster of an engine this emulator serves no plane for",
        identifier: "emu-cens-neptune",
        stored: "emu-cens-neptune",
        engine: "neptune",
        suffix: NEPTUNE_DOMAIN,
        wire: None,
        extra: &[],
    },
    Row {
        // The other bound of the identifier: 63 characters, hyphenated, and written in another
        // case — so the minted names follow the STORED spelling.
        case: "an identifier of the published maximum length, written in another case",
        identifier: "EMU-CENS-Neptune-Cluster-With-A-Very-Long-Identifier-0000000001",
        stored: "emu-cens-neptune-cluster-with-a-very-long-identifier-0000000001",
        engine: "neptune",
        suffix: NEPTUNE_DOMAIN,
        wire: None,
        extra: &[],
    },
];

/// Create the row's cluster, answering the envelope the create published.
async fn create_cluster(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &Row,
) -> String {
    let mut request: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", row.identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    // Amazon Neptune documents `MasterUserPassword` as "Not supported by Neptune", so the rows
    // of that engine name no master user.
    if row.engine != "neptune" {
        request.extend([
            ("DatabaseName", DATABASE.to_string()),
            ("MasterUsername", MASTER_USER.to_string()),
            ("MasterUserPassword", MASTER_PASSWORD.to_string()),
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
/// The CONDITION is waited for rather than a span: the loop is the one this test target shares,
/// whose deadline is generous beside the span a transition this service owes becomes due after.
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

/// The server-assigned LABEL the name `published` carries between the role `label` and the
/// row's suffix, asserting the whole form on the way: the stored identifier, the role label, one
/// label of the cluster's own, the region, and the suffix the pair shares.
fn minted_label(case: &str, member: &str, row: &Row, label: &str, published: &str) -> String {
    let head = format!("{}.{label}", row.stored);
    let tail = format!(".{}.{}", REGION, row.suffix);
    let middle = published
        .strip_prefix(head.as_str())
        .and_then(|rest| rest.strip_suffix(tail.as_str()))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a <{member}> of the form {head}<label>{tail}, got \
                 {published:?}"
            )
        });
    assert!(
        !middle.is_empty() && !middle.contains('.'),
        "case {case:?}: expected ONE server-assigned label in <{member}>, got {middle:?} in \
         {published:?}"
    );
    assert!(
        !published.contains(':'),
        "case {case:?}: <{member}> carries no port of its own, got {published:?}"
    );
    middle.to_string()
}

/// Assert the whole rule on one cluster envelope and answer with the pair it published.
fn assert_name_pair(case: &str, row: &Row, cluster: &str) -> (String, String) {
    let writer = text(cluster, "Endpoint");
    let reader = text(cluster, "ReaderEndpoint");
    let writer_label = minted_label(case, "Endpoint", row, "cluster-", &writer);
    let reader_label = minted_label(case, "ReaderEndpoint", row, "cluster-ro-", &reader);
    // ONE server-assigned label and ONE suffix for the pair, so the role label is the only
    // thing that differs between the read path and the write path.
    assert_eq!(
        writer_label, reader_label,
        "case {case:?}: both names carry the cluster's own label, got {writer:?} and {reader:?}"
    );
    assert_ne!(
        writer, reader,
        "case {case:?}: the read path and the write path are distinct names, got {writer:?} for \
         both"
    );
    (writer, reader)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_cluster_publishes_its_endpoints_under_one_identifier_derived_suffix() {
    let router = emulator();
    for row in ROWS {
        let created = create_cluster(&router, row).await;
        let from_create = assert_name_pair(row.case, row, &created);

        let settled = available_cluster(&router, row.case, row.identifier).await;
        let from_describe = assert_name_pair(row.case, row, &settled);
        assert_eq!(
            from_create, from_describe,
            "case {:?}: the pair the create published must be the one the describe reports",
            row.case
        );

        // The endpoint REPORT publishes the same two names under their own entries, for the
        // cluster class it "only applies to", so a client reading it is told the same pair.
        if row.engine.starts_with("aurora") {
            let reported = expect_ok(
                row.case,
                call(
                    &router,
                    "DescribeDBClusterEndpoints",
                    &[("DBClusterIdentifier", row.identifier)],
                )
                .await,
            );
            for (endpoint_type, expected) in
                [("WRITER", &from_describe.0), ("READER", &from_describe.1)]
            {
                let found: Vec<String> = subtrees(&reported, "DBClusterEndpointList")
                    .into_iter()
                    .filter(|entry| text(entry, "EndpointType") == endpoint_type)
                    .map(|entry| text(&entry, "Endpoint"))
                    .collect();
                assert_eq!(
                    found,
                    vec![expected.clone()],
                    "case {:?}: expected the {endpoint_type} entry to publish {expected:?} in \
                     {reported}",
                    row.case
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_minted_in_this_emulators_zone_leads_to_the_plane_it_fronts() {
    let router = emulator();
    // Only the rows this emulator serves a dialable wire for: what a name minted in its own
    // zone has to do beyond carrying the right form is lead a client to the plane that answers
    // the session, on the one `Port` published beside it.
    for row in ROWS.iter().filter(|row| row.wire.is_some()) {
        let wire = row.wire.expect("the row names a wire");
        create_cluster(&router, row).await;
        let settled = available_cluster(&router, row.case, row.identifier).await;
        let (writer, reader) = assert_name_pair(row.case, row, &settled);
        let published_port = text(&settled, "Port");
        let port: u16 = published_port.parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the port the engine listens on, got {published_port:?}",
                row.case
            )
        });

        // Both names resolve, and to the interface this emulator's listeners are bound on.
        for (member, name) in [("Endpoint", &writer), ("ReaderEndpoint", &reader)] {
            let resolved: Vec<std::net::SocketAddr> =
                tokio::net::lookup_host((name.as_str(), port))
                    .await
                    .unwrap_or_else(|error| {
                        panic!(
                            "case {:?}: the <{member}> {name:?} must resolve, got {error}",
                            row.case
                        )
                    })
                    .collect();
            assert!(
                !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
                "case {:?}: the <{member}> {name:?} must resolve to the interface this \
                 emulator's listeners are bound on, got {resolved:?}",
                row.case
            );
        }

        // And the pair a client composes from the WRITER name and that `Port` is an address a
        // session really opens on: the row the session writes is the row it reads back.
        let mut session = wire_login(row.case, wire, &writer, port, DATABASE).await;
        let table = format!("minted_{}", row.stored.replace('-', "_"));
        session
            .run(
                row.case,
                &format!("CREATE TABLE {table} (id integer PRIMARY KEY, note varchar(64))"),
            )
            .await;
        session
            .run(
                row.case,
                &format!("INSERT INTO {table} (id, note) VALUES (1, 'dialled the minted name')"),
            )
            .await;
        let read = session
            .run(row.case, &format!("SELECT note FROM {table} WHERE id = 1"))
            .await;
        assert_eq!(
            read.only(),
            Some("dialled the minted name"),
            "case {:?}: expected the row the session wrote, got {read:?}",
            row.case
        );
    }
}
