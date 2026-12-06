// SPDX-License-Identifier: CC0-1.0

//! Where does a DB cluster publish its READ path, and what tells it from its WRITE path?
//!
//! The rule under test, one level above the cited case: `DBCluster$ReaderEndpoint` (which
//! "load-balances connections across the Aurora Replicas that are available in a DB cluster")
//! is published for EVERY cluster beside `DBCluster$Endpoint` ("the connection endpoint for the
//! primary instance of the DB cluster"), whatever the cluster's membership is — a cluster with
//! no Aurora Replica, or no member instance at all, has no reader instance a name could be read
//! off — with the port reported only in the integer `DBCluster$Port` ("the port that the
//! database engine is listening on") and the zone only in `DBCluster$HostedZoneId`
//! (`smithy_query(query="shape",shape="DBCluster")`).
//!
//! WHAT each member carries is decided by where the plane it fronts is ANSWERED. A cluster whose
//! plane this emulator serves publishes the ADDRESS that plane is answered at in both members:
//! an endpoint member is a value a client resolves and DIALS, the core gives a resource one
//! address to be reached at and the model gives the pair one `Port`, so there is one address a
//! client can be told to dial — and a second NAME for the read path would be a host this
//! process does not answer on. A cluster this emulator serves NO plane for has no such address,
//! and publishes the two names the CLUSTER mints from its own identifier instead,
//! `<DBClusterIdentifier>.cluster-<label>` and `<DBClusterIdentifier>.cluster-ro-<label>` over
//! one shared suffix: the names AWS publishes for it, where the `cluster-`/`cluster-ro-` label
//! is what tells the two paths apart.
//!
//! The rows span what the rule generalises over: the PLANE this emulator serves for the
//! cluster (an engine wire on a listener of its own, on both wires it speaks; the document
//! wire; and no plane at all, the contrast row), the cluster type (an Aurora cluster, including
//! a Serverless v2 one, and a Multi-AZ DB cluster), and the MEMBERSHIP it has while the pair is
//! read (none at all, a writer, a writer beside a replica). Each row is read through
//! `CreateDBCluster` and `DescribeDBClusters`, before and after its members exist, and every
//! pair in a zone of this emulator's own is RESOLVED — and, where a listener of the cluster's
//! own serves it, CONNECTED to over TCP.
//!
//! A cluster whose data plane this emulator serves as an AWS API at its own FRONT DOOR (an
//! Amazon Neptune graph cluster) publishes that front door's host for both members, which
//! `tests/all/api_plane_cluster_endpoint.rs` pins: the same rule, the address the plane is
//! answered at.

use std::net::SocketAddr;
use std::sync::Arc;

use crate::db_cluster_engine_endpoint::MULTI_AZ_SETTINGS;
use crate::db_clusters::{assert_endpoint_name_pair, assert_served_endpoint_pair, the_cluster};
use crate::db_instance_engine_endpoint::{DATABASE, MASTER_PASSWORD, MASTER_USER};
use crate::db_instances::{
    call, call_addressed_to, emulator_with_engine, expect_ok, subtrees, text, AWS_ENDPOINT, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The instance class the orderable-options report offers for a member of such a cluster.
const MEMBER_CLASS: &str = "db.r5.large";

/// The endpoint a client of this emulator's own data port is configured with, which is what
/// makes this emulator serve the cluster's plane at an address of its own.
const OWN_ENDPOINT: &str = "https://127.0.0.1:9297/";

/// How this emulator's own plane answers a client, for a row's cluster.
#[derive(Debug, PartialEq, Eq)]
enum Plane {
    /// A listener of the cluster's OWN, speaking the engine's native wire: the published pair
    /// resolves to it and a connection is accepted there.
    OwnListener,
    /// A plane this emulator answers at an address of its own WITHOUT a listener for this
    /// cluster's engine: the document wire, which the suite of its own dials
    /// (`tests/all/docdb_document_plane.rs`). The published pair still resolves to this
    /// machine.
    ServedHere,
    /// No plane of this emulator's at all: the pair keeps the published AWS form, which names
    /// no host of this process's.
    None,
}

/// One cluster of the table.
struct Row {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    /// The endpoint the client that creates the cluster is talking to.
    addressed_to: &'static str,
    /// The DNS suffix both of the cluster's endpoint names must share, for a row this emulator
    /// serves no plane for; `None` for a row it serves one for, which publishes that plane's
    /// own address and mints no name.
    minted_suffix: Option<&'static str>,
    /// The endpoint domain of the control plane that OWNS the row's engine, which the Route 53
    /// hosted zone the cluster reports is keyed by beside the Region
    /// (`service_common::rds_family_hosted_zones`).
    engine_domain: &'static str,
    /// How this emulator answers that cluster's data plane.
    plane: Plane,
    /// How many member instances the row creates in the cluster, AFTER reading the pair.
    members: usize,
    /// What the create sends beyond the identity, the engine and the master user.
    extra: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        // The shape the reader endpoint has to exist for: no DB instance in the cluster at all,
        // so `DBClusterMembers` is empty and no member could be read for a name.
        case: "an Aurora PostgreSQL Serverless v2 cluster with no member instance at all",
        identifier: "emu-crp-zero-members",
        engine: "aurora-postgresql",
        addressed_to: OWN_ENDPOINT,
        minted_suffix: None,
        engine_domain: "rds.amazonaws.com",
        plane: Plane::OwnListener,
        members: 0,
        extra: &[
            ("ServerlessV2ScalingConfiguration.MinCapacity", "0.5"),
            ("ServerlessV2ScalingConfiguration.MaxCapacity", "1.0"),
        ],
    },
    Row {
        case: "an Aurora MySQL cluster with a writer member, on the other wire",
        identifier: "emu-crp-one-member",
        engine: "aurora-mysql",
        addressed_to: OWN_ENDPOINT,
        minted_suffix: None,
        engine_domain: "rds.amazonaws.com",
        plane: Plane::OwnListener,
        members: 1,
        extra: &[],
    },
    Row {
        case: "an Aurora PostgreSQL cluster with a writer beside a replica",
        identifier: "emu-crp-two-members",
        engine: "aurora-postgresql",
        addressed_to: OWN_ENDPOINT,
        minted_suffix: None,
        engine_domain: "rds.amazonaws.com",
        plane: Plane::OwnListener,
        members: 2,
        extra: &[],
    },
    Row {
        case: "a Multi-AZ DB cluster of a community engine, the other cluster type",
        identifier: "emu-crp-multiaz",
        engine: "postgres",
        addressed_to: OWN_ENDPOINT,
        minted_suffix: None,
        engine_domain: "rds.amazonaws.com",
        plane: Plane::OwnListener,
        members: 0,
        extra: MULTI_AZ_SETTINGS,
    },
    Row {
        case: "a cluster whose data plane is the document wire",
        identifier: "emu-crp-docdb",
        engine: "docdb",
        addressed_to: OWN_ENDPOINT,
        minted_suffix: None,
        engine_domain: "docdb.amazonaws.com",
        plane: Plane::ServedHere,
        members: 0,
        extra: &[],
    },
    Row {
        // The contrast row: this request is addressed to the service's own AWS host, which is
        // no address of this process's, so the cluster has no local plane to lead a client to
        // and keeps the form the control plane that owns its engine publishes.
        case: "a cluster this emulator serves no data plane for",
        identifier: "emu-crp-unserved",
        engine: "neptune",
        addressed_to: AWS_ENDPOINT,
        minted_suffix: Some("neptune.amazonaws.com"),
        engine_domain: "neptune.amazonaws.com",
        plane: Plane::None,
        members: 0,
        extra: &[],
    },
];

/// Create the row's cluster, answering the envelope the create published.
async fn create_cluster(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) -> String {
    let mut request: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", row.identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    // The master user credential, for an engine whose own API takes one: Amazon Neptune
    // documents `MasterUserPassword` as "Not supported by Neptune", so the rows of that engine
    // name none.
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
        &expect_ok(
            row.case,
            call_addressed_to(router, row.addressed_to, REGION, "CreateDBCluster", &request).await,
        ),
    )
}

/// Poll the cluster until it reports `available`, which is the state a client reads its
/// connection coordinates in, and answer with the envelope the read served.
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

/// Create `members` DB instances in the row's cluster, which is what a cluster gets its Aurora
/// Replicas from — the records a name read off a member rather than minted by the cluster would
/// follow.
async fn create_members(router: &smithy_server_runtime::MultiServiceRouter, row: &Row) {
    for member in 0..row.members {
        expect_ok(
            row.case,
            call_addressed_to(
                router,
                row.addressed_to,
                REGION,
                "CreateDBInstance",
                &[
                    ("DBInstanceIdentifier", format!("{}-m{member}", row.identifier)),
                    ("DBClusterIdentifier", row.identifier.to_string()),
                    ("Engine", row.engine.to_string()),
                    ("DBInstanceClass", MEMBER_CLASS.to_string()),
                ],
            )
            .await,
        );
    }
}

/// The pair, the port and the hosted zone one cluster envelope publishes, asserted against the
/// whole rule: the two names the cluster minted, the port reported only in `Port`, and the zone
/// only in `HostedZoneId`.
fn published(row: &Row, which: &str, cluster: &str) -> (String, String, u16) {
    let case = format!("{} ({which})", row.case);
    let writer = text(cluster, "Endpoint");
    let reader = text(cluster, "ReaderEndpoint");
    let reported_port = text(cluster, "Port");
    let port: u16 = reported_port.parse().unwrap_or_else(|_| {
        panic!("case {case:?}: expected the port the engine listens on, got {reported_port:?}")
    });
    assert!(
        port != 0,
        "case {case:?}: expected a port a client can dial, got {port}"
    );

    // What each member carries: the ADDRESS the plane is answered at for a cluster this
    // emulator serves one for, and otherwise the two names the CLUSTER mints — its identifier,
    // the discriminating role label, and one shared label and suffix behind it, so that pair is
    // distinct and nothing but the label differs.
    match row.minted_suffix {
        None => assert_served_endpoint_pair(&case, &writer, &reader),
        Some(suffix) => {
            assert_endpoint_name_pair(&case, row.identifier, REGION, suffix, &writer, &reader);
        }
    }
    // The WRITER's socket is the one the cluster's `Port` names, so its member leaves the port
    // to `Port`; the read path's own socket is not, so its member carries that port itself
    // ([`assert_served_endpoint_pair`]) — and neither glues the writer's port on.
    assert!(
        !writer.contains(&reported_port) && !writer.contains(':'),
        "case {case:?}: <Endpoint> leaves the port to <Port>, got {writer:?}"
    );
    assert!(
        !reader.ends_with(&format!(":{reported_port}")),
        "case {case:?}: <ReaderEndpoint> names the socket the read path is answered on rather \
         than the writer's port, got {reader:?}"
    );
    // The zone is reported beside the names rather than glued onto either, and it is the one
    // Amazon Route 53 publishes for this Region and the control plane that owns the cluster's
    // engine — the table both front doors read it out of
    // (`service_common::rds_family_hosted_zones`).
    let zone = text(cluster, "HostedZoneId");
    let published_zone =
        service_common::rds_family_hosted_zones::hosted_zone_id(REGION, row.engine_domain);
    assert!(
        !published_zone.is_empty(),
        "case {case:?}: the published table must name a zone for {REGION} under {:?}",
        row.engine_domain
    );
    assert_eq!(
        zone, published_zone,
        "case {case:?}: expected the Route 53 hosted zone {published_zone:?} the endpoints of a \
         {:?} cluster in {REGION} live in, got {zone:?}",
        row.engine_domain
    );
    (writer, reader, port)
}

/// Assert WHERE the row's pair leads: a name in a zone of this emulator's own resolves to the
/// interface its listeners are bound on, and the register an in-process client dials through
/// answers at it for a cluster served on a listener of its own; a name in the control plane's
/// own domain names no host of this process's.
async fn assert_the_pair_leads_where_the_plane_is(
    engine: &Arc<engine::InMemoryEngine>,
    row: &Row,
    pair: &(String, String, u16),
) {
    let (writer, reader, port) = pair;
    let announced_here = row.plane != Plane::None;
    for (which, member) in [("writer", writer), ("reader", reader)] {
        // The address a client DIALS this member at: its own authority where it carries one,
        // which the read path's member does for a plane answered on a socket of its own.
        let (name, port) = crate::db_clusters::dialable_endpoint(member, *port);
        let name = &name;
        assert_eq!(
            service_common::data_plane_addressing::names_the_loopback_interface(name),
            announced_here,
            "case {:?}: the {which} endpoint {member:?} must name the interface this emulator \
             answers the cluster's plane on exactly when it serves one",
            row.case
        );
        if !announced_here {
            continue;
        }
        // A client RESOLVES what the control plane published before it dials it.
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), port))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {:?}: the {which} endpoint {name:?} must resolve, got {error}",
                    row.case
                )
            })
            .collect();
        assert!(
            !resolved.is_empty() && resolved.iter().all(|address| address.ip().is_loopback()),
            "case {:?}: the {which} endpoint {name:?} must resolve to the interface this \
             emulator's listeners are bound on, got {resolved:?}",
            row.case
        );
        if row.plane != Plane::OwnListener {
            continue;
        }
        // And the plane really answers there: the register an in-process client of this
        // emulator dials through resolves the published pair to a plane this service serves,
        // and a client of the machine opens a TCP connection to it.
        let planes = service_common::dialable_data_planes::DialablePlanes::of(&**engine)
            .expect("the engine vends the records of the planes it has opened");
        let dialed = planes.dialable(name, port);
        assert_eq!(
            dialed.as_ref().map(|dialed| dialed.served_by.as_str()),
            Some("rds"),
            "case {:?}: the {which} pair {name}:{port} must resolve to a plane this emulator \
             serves, got {dialed:?}",
            row.case
        );
        // The address the published name resolved to above is this machine's loopback
        // interface, so the dial goes there with the published port — exactly where a client
        // that resolved the name would send it.
        let connected = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
        assert!(
            connected.is_ok(),
            "case {:?}: the {which} pair {name}:{port} must accept a connection on the \
             interface it resolves to, got {:?}",
            row.case,
            connected.err()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_cluster_publishes_a_read_path_told_apart_from_its_write_path() {
    let (router, engine) = emulator_with_engine();
    for row in ROWS {
        let created = create_cluster(&router, row).await;
        let from_create = published(row, "CreateDBCluster", &created);

        let settled = available_cluster(&router, row.case, row.identifier).await;
        let from_describe = published(row, "DescribeDBClusters", &settled);
        assert_eq!(
            from_create, from_describe,
            "case {:?}: the pair the create published must be the one the describe reports",
            row.case
        );
        // The pair is the cluster's own while it holds NO member at all, which is the state the
        // reader endpoint has to exist in.
        let before = subtrees(&settled, "DBClusterMember").len();
        assert_eq!(
            before, 0,
            "case {:?}: the pair above was read on a cluster holding no member, got {before}",
            row.case
        );
        assert_the_pair_leads_where_the_plane_is(&engine, row, &from_describe).await;

        // And it does not move when the cluster's membership does: the names are minted by the
        // CLUSTER, so neither follows a member instance into or out of the cluster.
        create_members(&router, row).await;
        let with_members = available_cluster(&router, row.case, row.identifier).await;
        let members = subtrees(&with_members, "DBClusterMember").len();
        assert_eq!(
            members, row.members,
            "case {:?}: expected the cluster to hold the {} members the row created, got \
             {members}",
            row.case, row.members
        );
        let after = published(row, "DescribeDBClusters with members", &with_members);
        assert_eq!(
            after, from_describe,
            "case {:?}: the pair must not move when the cluster's membership does",
            row.case
        );
    }
}
