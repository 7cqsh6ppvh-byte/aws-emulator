// SPDX-License-Identifier: CC0-1.0

//! The PORT a cluster's connection endpoint reports, end to end over the awsQuery
//! wire.
//!
//! The rule under test: **`Cluster$Endpoint.Port` is the port the cluster was
//! CONFIGURED to accept connections on — the `Port` member of the write that
//! allocated or last changed it, and the documented default when no write ever
//! named one — so it is a property of the cluster's own configuration, stable
//! across every read of the same cluster, and never a port the emulator happened
//! to allocate for itself.** A client builds its JDBC/ODBC connection string from
//! `Endpoint.Address` plus `Endpoint.Port`, so the pair it reads has to be the
//! pair it asked for — and one this emulator answers at, which is checked here
//! through the register a client of this emulator resolves a published address
//! against ([`::service_common::dialable_data_planes`]).
//!
//! Sources for the values: `smithy_query(query="doc",
//! shape="CreateClusterMessage", member="Port")` — "Default: 5439", "For clusters
//! with RG or RA3 nodes - Select a port within the ranges 5431-5455 or
//! 8191-8215. … For clusters with dc2 nodes - Select a port within the range
//! 1150-65535" — `smithy_query(query="doc", shape="ModifyClusterMessage",
//! member="Port")` ("the option to change the port of an Amazon Redshift
//! cluster") and `smithy_query(query="doc",
//! shape="RestoreFromClusterSnapshotMessage", member="Port")` ("Default: The same
//! port as the original cluster").
//!
//! The rows span what the rule generalises over: a create that names no port, one
//! at each published band's lower and upper bound, one past the widest bound in
//! both directions, a modify that moves the port, a restore that takes the
//! source's port and one that names its own, and the port a snapshot records.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_engine_endpoint::{
    available_cluster, published_plane, MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::{all_text, Answer, Emulator};

/// The address every endpoint of this emulator carries: the loopback interface
/// the core binds its listeners on.
const LOOPBACK: &str = "127.0.0.1";

/// The `Port` of the endpoint one answer reports, as a client reads it.
fn reported_port(case: &str, answer: &Answer) -> u16 {
    answer
        .text("Port")
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected the endpoint to report a port, got body {}",
                answer.body
            )
        })
}

/// One create case: the port the request names, and the port the cluster must
/// report from then on.
struct Row {
    case: &'static str,
    identifier: &'static str,
    /// The `Port` member the create carries, or `None` for a create that names
    /// none.
    port: Option<&'static str>,
    /// The port the endpoint must report: the request's own value, or the
    /// documented default.
    expected: u16,
}

/// The create cases: no port at all, and each published band read off the
/// `CreateClusterMessage$Port` documentation — the RG/RA3 bands 5431-5455 and
/// 8191-8215 at both bounds, and the dc2 range 1150-65535 at both bounds, plus a
/// value inside it that is in no narrower band.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create naming no port, which takes the documented default",
            identifier: "port-default",
            port: None,
            expected: 5439,
        },
        Row {
            case: "the lower bound of the first RG/RA3 band",
            identifier: "port-band-one-low",
            port: Some("5431"),
            expected: 5431,
        },
        Row {
            case: "the upper bound of the first RG/RA3 band",
            identifier: "port-band-one-high",
            port: Some("5455"),
            expected: 5455,
        },
        Row {
            case: "the lower bound of the second RG/RA3 band",
            identifier: "port-band-two-low",
            port: Some("8191"),
            expected: 8191,
        },
        Row {
            case: "the upper bound of the second RG/RA3 band",
            identifier: "port-band-two-high",
            port: Some("8215"),
            expected: 8215,
        },
        Row {
            case: "the lower bound of the dc2 range",
            identifier: "port-dc2-low",
            port: Some("1150"),
            expected: 1150,
        },
        Row {
            case: "the upper bound of the dc2 range",
            identifier: "port-dc2-high",
            port: Some("65535"),
            expected: 65535,
        },
        Row {
            case: "a port inside the dc2 range and outside every narrower band",
            identifier: "port-dc2-middle",
            port: Some("7777"),
            expected: 7777,
        },
    ]
}

/// RULE: the endpoint a cluster publishes carries the port its configuration
/// names — the request's own `Port`, or the documented default — every read
/// reports that same port, and a client of this emulator reaches the cluster at
/// the pair it published.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cluster_publishes_the_port_its_configuration_names() {
    let emulator = Emulator::new();
    for row in rows() {
        let case = row.case;
        let mut params: Vec<(&str, &str)> = vec![("ClusterType", "single-node")];
        if let Some(port) = row.port {
            params.push(("Port", port));
        }
        let described = available_cluster(&emulator, row.identifier, &params).await;
        let port = reported_port(case, &described);
        assert_eq!(
            port, row.expected,
            "case {case}: expected the endpoint to report the configured port {}, got {port}",
            row.expected
        );
        assert_eq!(
            described.text("Address").as_deref(),
            Some(LOOPBACK),
            "case {case}: expected the address this emulator serves the cluster on, got {:?}",
            described.text("Address")
        );

        // STABLE: a second read of the same cluster reports the same port, and so
        // does every other answer that carries the cluster.
        let again = emulator
            .call(
                "DescribeClusters",
                &[("ClusterIdentifier", row.identifier)],
            )
            .await;
        assert_eq!(
            reported_port(case, &again),
            row.expected,
            "case {case}: expected two reads to report one port, got {:?}",
            again.text("Port")
        );

        // The published pair is one a client of this emulator reaches: the
        // cluster's own wire answers there, whatever port the core bound its
        // listener on.
        assert!(
            published_plane(&emulator, LOOPBACK, port).is_some(),
            "case {case}: expected {LOOPBACK}:{port} to be an address that answers"
        );
    }
}

/// RULE: a port outside the widest published range is refused with
/// `InvalidParameterValue` naming the value and the range, and no cluster is
/// created — on the create, on the modify and on the restore alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_outside_the_published_range_is_refused() {
    let emulator = Emulator::new();
    // The bounds come from `CreateClusterMessage$Port`'s widest documented range
    // (1150-65535): one past each end, and the two values no port number is.
    for (case, port) in [
        ("one below the lowest port a cluster may take", "1149"),
        ("one above the highest port a cluster may take", "65536"),
        ("no port at all", "0"),
        ("a negative port", "-1"),
    ] {
        let refused = emulator
            .call(
                "CreateCluster",
                &[
                    ("ClusterIdentifier", "port-refused"),
                    ("NodeType", "ra3.xlplus"),
                    ("MasterUsername", MASTER_USER),
                    ("MasterUserPassword", MASTER_PASSWORD),
                    ("Port", port),
                ],
            )
            .await;
        assert_eq!(
            (refused.status, refused.error_code().as_deref()),
            (400, Some("InvalidParameterValue")),
            "case {case}: expected 400 InvalidParameterValue, got {} / {:?} with body {}",
            refused.status,
            refused.error_code(),
            refused.body
        );
        let message = refused.text("Message").unwrap_or_default();
        assert_eq!(
            message,
            format!(
                "Invalid endpoint port: {port}. Valid range is {}-{}",
                state::CLUSTER_PORT_RANGE.0,
                state::CLUSTER_PORT_RANGE.1
            ),
            "case {case}: expected the refusal to name the port and the range, got {message:?}"
        );
        // Nothing was created under that identifier.
        let read = emulator
            .call("DescribeClusters", &[("ClusterIdentifier", "port-refused")])
            .await;
        assert_eq!(
            read.status, 404,
            "case {case}: expected the refused create to leave no cluster, got {} with body {}",
            read.status, read.body
        );
    }

    // The same range on the two other writes that take a port, against a cluster
    // that does exist.
    available_cluster(&emulator, "port-range-cluster", &[("ClusterType", "single-node")]).await;
    let modified = emulator
        .call(
            "ModifyCluster",
            &[
                ("ClusterIdentifier", "port-range-cluster"),
                ("Port", "65536"),
            ],
        )
        .await;
    assert_eq!(
        (modified.status, modified.error_code().as_deref()),
        (400, Some("InvalidParameterValue")),
        "case a modify past the range: expected 400 InvalidParameterValue, got {} / {:?} with \
         body {}",
        modified.status,
        modified.error_code(),
        modified.body
    );
    let snapshot = emulator
        .call(
            "CreateClusterSnapshot",
            &[
                ("SnapshotIdentifier", "port-range-snapshot"),
                ("ClusterIdentifier", "port-range-cluster"),
            ],
        )
        .await;
    assert_eq!(
        snapshot.status, 200,
        "case a restore past the range: the snapshot must be taken, got {} with body {}",
        snapshot.status, snapshot.body
    );
    let restored = emulator
        .call(
            "RestoreFromClusterSnapshot",
            &[
                ("ClusterIdentifier", "port-range-restored"),
                ("SnapshotIdentifier", "port-range-snapshot"),
                ("Port", "1149"),
            ],
        )
        .await;
    assert_eq!(
        (restored.status, restored.error_code().as_deref()),
        (400, Some("InvalidParameterValue")),
        "case a restore past the range: expected 400 InvalidParameterValue, got {} / {:?} with \
         body {}",
        restored.status,
        restored.error_code(),
        restored.body
    );

    // The cluster that was there is untouched by either refusal: it still reports
    // the port it was configured with.
    let read = emulator
        .call(
            "DescribeClusters",
            &[("ClusterIdentifier", "port-range-cluster")],
        )
        .await;
    assert_eq!(
        reported_port("the cluster the refusals left alone", &read),
        u16::try_from(state::DEFAULT_PORT).expect("the documented default fits"),
        "case the cluster the refusals left alone: expected the default port, got {:?}",
        read.text("Port")
    );
}

/// RULE: a `ModifyCluster` that names a `Port` moves the port the cluster
/// publishes — every later read reports it, the address stays where it is, and
/// the cluster's own wire answers at the new pair.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_modify_moves_the_port_the_cluster_publishes() {
    let emulator = Emulator::new();
    let described =
        available_cluster(&emulator, "port-modified", &[("ClusterType", "single-node")]).await;
    let before = reported_port("before the modify", &described);
    assert_eq!(
        before,
        u16::try_from(state::DEFAULT_PORT).expect("the documented default fits"),
        "case before the modify: expected the documented default, got {before}"
    );

    // Each row moves the port again, so the rule holds of a cluster that has
    // already been moved once, and across both published bands.
    for (case, port) in [
        ("a move inside the first band", 5445u16),
        ("a move into the second band", 8215u16),
        ("a move back onto the default", 5439u16),
    ] {
        let value = port.to_string();
        let modified = emulator
            .call(
                "ModifyCluster",
                &[
                    ("ClusterIdentifier", "port-modified"),
                    ("Port", value.as_str()),
                ],
            )
            .await;
        assert_eq!(
            modified.status, 200,
            "case {case}: expected the modify to be served, got {} with body {}",
            modified.status, modified.body
        );
        assert_eq!(
            reported_port(case, &modified),
            port,
            "case {case}: expected the answer to report the port it moved to, got {:?}",
            modified.text("Port")
        );
        let read = emulator
            .call(
                "DescribeClusters",
                &[("ClusterIdentifier", "port-modified")],
            )
            .await;
        assert_eq!(
            reported_port(case, &read),
            port,
            "case {case}: expected a later read to report the moved port, got {:?}",
            read.text("Port")
        );
        assert_eq!(
            read.text("Address").as_deref(),
            Some(LOOPBACK),
            "case {case}: expected the cluster to stay served at the same address, got {:?}",
            read.text("Address")
        );
        assert!(
            published_plane(&emulator, LOOPBACK, port).is_some(),
            "case {case}: expected {LOOPBACK}:{port} to be an address that answers"
        );
    }
}

/// RULE: a restore takes the port the request names, and the SOURCE's port when
/// it names none — "Default: The same port as the original cluster" — and the
/// snapshot a cluster is restored from records the port that cluster was serving
/// on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_takes_the_requests_port_or_the_sources() {
    let emulator = Emulator::new();
    available_cluster(
        &emulator,
        "port-source",
        &[("ClusterType", "single-node"), ("Port", "8192")],
    )
    .await;
    let snapshot = emulator
        .call(
            "CreateClusterSnapshot",
            &[
                ("SnapshotIdentifier", "port-source-snapshot"),
                ("ClusterIdentifier", "port-source"),
            ],
        )
        .await;
    assert_eq!(
        snapshot.status, 200,
        "case the snapshot: expected 200, got {} with body {}",
        snapshot.status, snapshot.body
    );
    assert_eq!(
        snapshot.text("Port").as_deref(),
        Some("8192"),
        "case the snapshot: expected it to record the port its cluster serves on, got {:?}",
        snapshot.text("Port")
    );
    // A restore reads a snapshot that has finished being taken, so the case waits
    // for the snapshot's own clock-owed transition before restoring from it.
    emulator
        .poll_until(
            "the snapshot",
            "DescribeClusterSnapshots",
            &[("SnapshotIdentifier", "port-source-snapshot")],
            |answer| answer.text("Status").as_deref() == Some(state::STATUS_AVAILABLE),
        )
        .await;

    // (case, the Port the restore names, the port the restored cluster reports)
    for (case, named, expected) in [
        (
            "a restore naming no port, which takes the source's",
            None,
            8192u16,
        ),
        ("a restore naming a port of its own", Some("5433"), 5433u16),
    ] {
        let identifier = match named {
            None => "port-restored-default",
            Some(_) => "port-restored-named",
        };
        let mut params: Vec<(&str, &str)> = vec![
            ("ClusterIdentifier", identifier),
            ("SnapshotIdentifier", "port-source-snapshot"),
        ];
        if let Some(port) = named {
            params.push(("Port", port));
        }
        let restored = emulator.call("RestoreFromClusterSnapshot", &params).await;
        assert_eq!(
            restored.status, 200,
            "case {case}: expected the restore to be served, got {} with body {}",
            restored.status, restored.body
        );
        let (read, _polls) = emulator
            .poll_until(
                case,
                "DescribeClusters",
                &[("ClusterIdentifier", identifier)],
                |answer| {
                    answer.text("ClusterStatus").as_deref() == Some(state::STATUS_AVAILABLE)
                },
            )
            .await;
        assert_eq!(
            reported_port(case, &read),
            expected,
            "case {case}: expected the restored cluster on port {expected}, got {:?}",
            read.text("Port")
        );
        assert!(
            published_plane(&emulator, LOOPBACK, expected).is_some(),
            "case {case}: expected {LOOPBACK}:{expected} to be an address that answers"
        );
    }

    // The source is untouched: a restore creates a cluster of its own, and the
    // account holds both on their own ports.
    let all = emulator.call("DescribeClusters", &[]).await;
    let mut ports = all_text(&all.body, "Port");
    ports.sort();
    assert_eq!(
        ports,
        vec![
            "5433".to_string(),
            "8192".to_string(),
            "8192".to_string(),
        ],
        "case every cluster: expected the source's port and the two restores', got {ports:?}"
    );
}
