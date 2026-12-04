// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS a DB cluster and its instances announce, end to end over the awsQuery wire.
//!
//! The rule under test: `DBCluster$Endpoint` / `Endpoint$Address` is the HOST a client
//! connects to and `DBCluster$Port` / `Endpoint$Port` is "the port that the database engine is
//! listening on", and the host member carries no port of its own — so the two together are
//! the ONE address a client dials, and both halves have to be the address this emulator is
//! actually reached at. A `*.neptune.amazonaws.com` name resolves nowhere here, and a port
//! nothing answers on beside a host that does is no connection endpoint either: the Neptune
//! data plane is addressed at the cluster's own endpoint and nowhere else, so a client that
//! composes `<Endpoint>:<Port>` must land on this process. A member instance announces its
//! CLUSTER's pair, the port "managed by the DB cluster".
//!
//! Only an emulator served on no port at all — an in-process call with no socket behind it —
//! has no address of this process to announce; there the AWS-shaped DNS name is reported
//! beside the port the create CONFIGURED (`CreateDBCluster$Port`, "Default: 8182"), which the
//! record keeps and which is then the only port there is to name. The second test below pins
//! that.
//!
//! Each test states the rule over a TABLE of addresses: the loopback address a replay run
//! publishes is one row. One of them is addressed to an authority that names NO port: an
//! `https` authority without a port is dialled on the port the scheme fixes (RFC 9110
//! § 4.2.2), so that is the address the request reached this process at, and that is what the
//! cluster announces.

use crate::db_cluster_lifecycle::{Neptune, Reply};

/// The region the harness's SigV4 credential scope names; the AWS-shaped host uses it.
const REGION: &str = "us-east-1";

/// One row of the announced-address table.
struct AddressCase {
    name: &'static str,
    /// The `Host` header the request carries — the address the client is talking to — or
    /// `None` for a request that names no host (an in-process call).
    host: Option<&'static str>,
    /// The URL this emulator's data port is published at, or `None` for a router served on
    /// no port.
    served_base: Option<&'static str>,
    /// The `Port` the `CreateDBCluster` request asks for, when it asks for one. On a served
    /// emulator the record keeps it, but it is not what the cluster announces: the announced
    /// pair has to be an address this process answers on.
    requested_port: Option<&'static str>,
    /// The host every endpoint of the cluster and of its instances must report.
    expected_host: &'static str,
    /// The port the cluster and its instances must report: the port of the address this
    /// emulator was reached at.
    expected_port: &'static str,
}

#[tokio::test]
async fn a_cluster_announces_the_address_this_emulator_is_reached_at() {
    let cases = [
        AddressCase {
            name: "the front door on the emulator's default data port",
            host: Some("127.0.0.1:9297"),
            served_base: None,
            requested_port: None,
            expected_host: "127.0.0.1",
            expected_port: "9297",
        },
        AddressCase {
            name: "an ephemeral data port, with the request asking for the engine port",
            host: Some("127.0.0.1:44903"),
            served_base: None,
            requested_port: Some("8182"),
            expected_host: "127.0.0.1",
            expected_port: "44903",
        },
        AddressCase {
            name: "loopback by name, with the request asking for another port",
            host: Some("localhost:41509"),
            served_base: None,
            requested_port: Some("9999"),
            expected_host: "localhost",
            expected_port: "41509",
        },
        AddressCase {
            name: "an IPv6 loopback literal, whose own colons live inside its brackets",
            host: Some("[::1]:38001"),
            served_base: None,
            requested_port: None,
            expected_host: "[::1]",
            expected_port: "38001",
        },
        AddressCase {
            // An `https` authority that names no port is dialled on 443, so that is the port
            // of the address this request reached the emulator at.
            name: "an authority that names no port, asking for the published floor",
            host: Some("127.0.0.1"),
            served_base: None,
            requested_port: Some("1150"),
            expected_host: "127.0.0.1",
            expected_port: "443",
        },
        AddressCase {
            name: "an in-process call on an emulator that IS served on a port",
            host: None,
            served_base: Some("https://127.0.0.1:9297"),
            requested_port: Some("8182"),
            expected_host: "127.0.0.1",
            expected_port: "9297",
        },
        AddressCase {
            name: "a request that addressed an AWS host on an emulator served on a port",
            host: Some("rds.us-east-1.amazonaws.com"),
            served_base: Some("https://127.0.0.1:35117"),
            requested_port: Some("65535"),
            expected_host: "127.0.0.1",
            expected_port: "35117",
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let neptune = match case.served_base {
            Some(base) => Neptune::served_at(base),
            None => Neptune::new(),
        };
        let identifier = format!("announced-graph-{index}");
        let mut params: Vec<(&str, &str)> = vec![
            ("DBClusterIdentifier", identifier.as_str()),
            ("Engine", "neptune"),
        ];
        if let Some(port) = case.requested_port {
            params.push(("Port", port));
        }
        let created = call(&neptune, case.host, "CreateDBCluster", &params).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateDBCluster must succeed, got {} with body {}",
            case.name, created.status, created.body
        );

        for member in ["Endpoint", "ReaderEndpoint"] {
            let announced = created.field(&["CreateDBClusterResult", "DBCluster", member]);
            assert_eq!(
                announced, case.expected_host,
                "case {:?}: expected {member} {:?}, got {announced:?}",
                case.name, case.expected_host
            );
            assert!(
                !announced.contains("://"),
                "case {:?}: {member} is a host, not a URL, got {announced:?}",
                case.name
            );
        }
        let endpoint = created.field(&["CreateDBClusterResult", "DBCluster", "Endpoint"]);
        let port = created.field(&["CreateDBClusterResult", "DBCluster", "Port"]);
        assert_eq!(
            port, case.expected_port,
            "case {:?}: expected Port {:?}, got {port:?}",
            case.name, case.expected_port
        );
        // `<Endpoint>` carries no port of its own, so `<Endpoint>:<Port>` — the pair a client
        // composes — parses as a URL naming exactly one port: the announced one.
        let dialled = format!("https://{endpoint}:{port}/")
            .parse::<http::Uri>()
            .unwrap_or_else(|error| {
                panic!(
                    "case {:?}: https://{endpoint}:{port}/ must be a dialable URL: {error}",
                    case.name
                )
            });
        assert_eq!(
            dialled.port_u16().map(|found| found.to_string()),
            Some(case.expected_port.to_string()),
            "case {:?}: expected the dialed URL to name port {:?}, got {:?}",
            case.name,
            case.expected_port,
            dialled.port_u16()
        );

        // An instance of the cluster is reached at the same host, and at its CLUSTER's port
        // whatever port its own create asks for: `CreateDBInstance$Port` is "Not applicable.
        // The port is managed by the DB cluster".
        let instance = format!("{identifier}-1");
        let created_instance = call(
            &neptune,
            case.host,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", instance.as_str()),
                ("DBInstanceClass", "db.t4g.medium"),
                ("Engine", "neptune"),
                ("DBClusterIdentifier", identifier.as_str()),
                ("Port", "7777"),
            ],
        )
        .await;
        assert_eq!(
            created_instance.status, 200,
            "case {:?}: CreateDBInstance must succeed, got {} with body {}",
            case.name, created_instance.status, created_instance.body
        );
        for (member, expected) in [
            ("Address", case.expected_host),
            ("Port", case.expected_port),
        ] {
            let read = created_instance.field(&[
                "CreateDBInstanceResult",
                "DBInstance",
                "Endpoint",
                member,
            ]);
            assert_eq!(
                read, expected,
                "case {:?}: expected the instance Endpoint.{member} {expected:?}, got \
                 {read:?}",
                case.name
            );
        }

        // ROUND TRIP: the describes report the same address the creates announced.
        let described = call(
            &neptune,
            case.host,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", identifier.as_str())],
        )
        .await;
        for (member, expected) in [
            ("Endpoint", case.expected_host),
            ("ReaderEndpoint", case.expected_host),
            ("Port", case.expected_port),
        ] {
            let read = described.field(&[
                "DescribeDBClustersResult",
                "DBClusters",
                "DBCluster",
                member,
            ]);
            assert_eq!(
                read, expected,
                "case {:?}: DescribeDBClusters must report {member} {expected:?}, got \
                 {read:?}",
                case.name
            );
        }
        let described_instance = call(
            &neptune,
            case.host,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", instance.as_str())],
        )
        .await;
        for (member, expected) in [
            ("Address", case.expected_host),
            ("Port", case.expected_port),
        ] {
            let read = described_instance.field(&[
                "DescribeDBInstancesResult",
                "DBInstances",
                "DBInstance",
                "Endpoint",
                member,
            ]);
            assert_eq!(
                read, expected,
                "case {:?}: DescribeDBInstances must report Endpoint.{member} {expected:?}, \
                 got {read:?}",
                case.name
            );
        }
    }
}

#[tokio::test]
async fn an_emulator_served_on_no_port_announces_the_aws_shaped_host_and_the_engine_port() {
    // Port — "Default: 8182"; a request that names one gets the one it named.
    let cases = [
        ("no Port member, so the engine default", None, "8182"),
        ("a Port member the request chose", Some("9999"), "9999"),
    ];

    for (name, requested_port, expected_port) in cases {
        let neptune = Neptune::new();
        let identifier = format!("unserved-graph-{expected_port}");
        let mut params: Vec<(&str, &str)> = vec![
            ("DBClusterIdentifier", identifier.as_str()),
            ("Engine", "neptune"),
        ];
        if let Some(port) = requested_port {
            params.push(("Port", port));
        }
        // Addressed at one of AWS's own hosts, on a router served on no port: there is no
        // address of this process to announce.
        let created = call(
            &neptune,
            Some("rds.us-east-1.amazonaws.com"),
            "CreateDBCluster",
            &params,
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {name:?}: CreateDBCluster must succeed, got {} with body {}",
            created.status, created.body
        );
        let endpoint = created.field(&["CreateDBClusterResult", "DBCluster", "Endpoint"]);
        let reader = created.field(&["CreateDBClusterResult", "DBCluster", "ReaderEndpoint"]);
        let port = created.field(&["CreateDBClusterResult", "DBCluster", "Port"]);
        assert!(
            endpoint.starts_with(&format!("{identifier}.cluster-"))
                && endpoint.ends_with(&format!(".{REGION}.neptune.amazonaws.com")),
            "case {name:?}: unexpected Endpoint {endpoint:?}"
        );
        assert!(
            reader.starts_with(&format!("{identifier}.cluster-ro-"))
                && reader.ends_with(&format!(".{REGION}.neptune.amazonaws.com")),
            "case {name:?}: unexpected ReaderEndpoint {reader:?}"
        );
        assert_eq!(
            port, expected_port,
            "case {name:?}: expected Port {expected_port:?}, got {port:?}"
        );
    }
}

/// RULE: the port is a CLUSTER-level property every member of the cluster takes on.
///
/// `CreateDBInstanceMessage$Port` is "Not applicable. The port is managed by the DB cluster"
/// and `CreateDBClusterMessage$Port` is "the port number on which the instances in the DB
/// cluster accept connections", so an instance's `Endpoint$Port` is the port its cluster is
/// on whatever its own create asked for — on an emulator served on no port, where that is
/// the port the create configured rather than the one this process answers on.
///
/// The rows span the cluster's port (the engine default the create names none for, a port the
/// create chose, and each bound of the range the model publishes for an endpoint port) and
/// the member's own `Port` member (absent, a different port, the cluster's own).
#[tokio::test]
async fn a_cluster_member_announces_the_port_of_the_cluster_that_manages_it() {
    // The bounds are the ones `ModifyDBClusterMessage$Port` publishes for a port at all:
    // "Constraints: Value must be 1150-65535".
    let cases: [(&str, Option<&str>, Option<&str>, &str); 6] = [
        ("neither create names a port, so the engine default", None, None, "8182"),
        ("a port the cluster's create chose", Some("8183"), None, "8183"),
        (
            "the member names a port of its own, which does not apply",
            Some("8191"),
            Some("7777"),
            "8191",
        ),
        (
            "the member names the same port its cluster is on",
            Some("9999"),
            Some("9999"),
            "9999",
        ),
        ("the lowest port the published range admits", Some("1150"), None, "1150"),
        ("the highest port the published range admits", Some("65535"), None, "65535"),
    ];

    for (index, (name, cluster_port, member_port, expected)) in cases.into_iter().enumerate() {
        let neptune = Neptune::new();
        // Addressed at one of AWS's own hosts, on a router served on no port: the cluster
        // announces the port its create configured, and its member must announce that one.
        let host = Some("rds.us-east-1.amazonaws.com");
        let identifier = format!("member-port-graph-{index}");
        let mut params: Vec<(&str, &str)> = vec![
            ("DBClusterIdentifier", identifier.as_str()),
            ("Engine", "neptune"),
        ];
        if let Some(port) = cluster_port {
            params.push(("Port", port));
        }
        let created = call(&neptune, host, "CreateDBCluster", &params).await;
        assert_eq!(
            created.status, 200,
            "case {name:?}: CreateDBCluster must succeed, got {} with body {}",
            created.status, created.body
        );
        let announced = created.field(&["CreateDBClusterResult", "DBCluster", "Port"]);
        assert_eq!(
            announced, expected,
            "case {name:?}: expected the cluster's Port {expected:?}, got {announced:?}"
        );

        let instance = format!("{identifier}-1");
        let mut params: Vec<(&str, &str)> = vec![
            ("DBInstanceIdentifier", instance.as_str()),
            ("DBInstanceClass", "db.t4g.medium"),
            ("Engine", "neptune"),
            ("DBClusterIdentifier", identifier.as_str()),
        ];
        if let Some(port) = member_port {
            params.push(("Port", port));
        }
        let created_instance = call(&neptune, host, "CreateDBInstance", &params).await;
        assert_eq!(
            created_instance.status, 200,
            "case {name:?}: CreateDBInstance must succeed, got {} with body {}",
            created_instance.status, created_instance.body
        );
        let read = created_instance.field(&[
            "CreateDBInstanceResult",
            "DBInstance",
            "Endpoint",
            "Port",
        ]);
        assert_eq!(
            read, expected,
            "case {name:?}: expected the member's Endpoint.Port {expected:?} — the port its \
             cluster accepts connections on — got {read:?}"
        );

        // ROUND TRIP: the port is resolved from the stored cluster, so a later describe
        // reports the same value for the member and for the cluster alike.
        let described_instance = call(
            &neptune,
            host,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", instance.as_str())],
        )
        .await;
        let read = described_instance.field(&[
            "DescribeDBInstancesResult",
            "DBInstances",
            "DBInstance",
            "Endpoint",
            "Port",
        ]);
        assert_eq!(
            read, expected,
            "case {name:?}: DescribeDBInstances must report Endpoint.Port {expected:?}, got \
             {read:?}"
        );
        let described = call(
            &neptune,
            host,
            "DescribeDBClusters",
            &[("DBClusterIdentifier", identifier.as_str())],
        )
        .await;
        let read = described.field(&[
            "DescribeDBClustersResult",
            "DBClusters",
            "DBCluster",
            "Port",
        ]);
        assert_eq!(
            read, expected,
            "case {name:?}: DescribeDBClusters must report Port {expected:?}, got {read:?}"
        );
    }
}

/// Drive one awsQuery call, with or without a `Host` header.
async fn call(
    neptune: &Neptune,
    host: Option<&str>,
    action: &str,
    params: &[(&str, &str)],
) -> Reply {
    match host {
        Some(host) => neptune.call_addressed_to(host, action, params).await,
        None => neptune.call(action, params).await,
    }
}
