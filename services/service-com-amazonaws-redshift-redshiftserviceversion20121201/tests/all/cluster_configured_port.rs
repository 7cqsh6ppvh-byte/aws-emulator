// SPDX-License-Identifier: CC0-1.0

//! The PORT a cluster is CONFIGURED to accept connections on, and the pair it
//! PUBLISHES, end to end over the awsQuery wire.
//!
//! Two rules, which are about two different values:
//!
//! 1. **The port a cluster is configured on is the `Port` member of the write
//!    that allocated or last changed it, and the documented default when no
//!    write ever named one — a property of the cluster's own configuration,
//!    refused outside the published range, and reported wherever the service
//!    reports that configuration: the port a snapshot of the cluster records
//!    (`Snapshot$Port`) and the port a managed VPC endpoint of it answers on
//!    (`EndpointAccess$Port`).**
//! 2. **What the cluster publishes in `Cluster$Endpoint` is the pair its
//!    database listener is BOUND on — `Endpoint$Address` is "the DNS address of
//!    the Cluster" and `Endpoint$Port` "the port that the database engine is
//!    listening on", and a client dials exactly the pair it reads, so the pair
//!    published is one this emulator accepts a connection on and never a value
//!    nothing is bound on.** The core owns the interface and the port range its
//!    listeners are bound in and assigns one per cluster, and every cluster of
//!    this emulator is served on one host, so two clusters can never answer on
//!    one configured port.
//!
//! Sources for the values: `smithy_query(query="doc",
//! shape="CreateClusterMessage", member="Port")` — "Default: 5439", "For clusters
//! with RG or RA3 nodes - Select a port within the ranges 5431-5455 or
//! 8191-8215. … For clusters with dc2 nodes - Select a port within the range
//! 1150-65535" — `smithy_query(query="doc", shape="ModifyClusterMessage",
//! member="Port")` ("the option to change the port of an Amazon Redshift
//! cluster"), `smithy_query(query="doc",
//! shape="RestoreFromClusterSnapshotMessage", member="Port")` ("Default: The same
//! port as the original cluster") and `smithy_query(query="doc", shape="Snapshot",
//! member="Port")` ("the port that the cluster is listening on").
//!
//! The rows span what the rules generalise over: a create that names no port, one
//! at each published band's lower and upper bound, one past the widest bound in
//! both directions, a modify that moves the port, a restore that takes the
//! source's port and one that names its own.

use std::sync::atomic::{AtomicUsize, Ordering};

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;
use tokio::net::TcpStream;

use crate::cluster_engine_endpoint::{
    available_cluster, published_plane, served_endpoint, MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::{Answer, Emulator};

/// The address every endpoint of this emulator carries: the loopback interface
/// the core binds its listeners on.
const LOOPBACK: &str = "127.0.0.1";

/// The `Port` one answer reports, as a client reads it.
fn reported_port(case: &str, answer: &Answer) -> u16 {
    answer
        .text("Port")
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected the answer to report a port, got body {}",
                answer.body
            )
        })
}

/// The port the cluster `identifier` is CONFIGURED on, as a client observes it:
/// the port a snapshot of that cluster records.
async fn configured_port(case: &str, emulator: &Emulator, identifier: &str) -> u16 {
    // One snapshot per observation, under an identifier no other observation
    // takes, because a snapshot identifier is unique per account.
    let taken = SNAPSHOTS_TAKEN.fetch_add(1, Ordering::Relaxed);
    let snapshot_identifier = format!("{identifier}-configured-{taken}");
    let snapshot = emulator
        .call(
            "CreateClusterSnapshot",
            &[
                ("SnapshotIdentifier", snapshot_identifier.as_str()),
                ("ClusterIdentifier", identifier),
            ],
        )
        .await;
    assert_eq!(
        snapshot.status, 200,
        "case {case}: expected the snapshot that reads the cluster's configured port to be \
         taken, got {} with body {}",
        snapshot.status, snapshot.body
    );
    reported_port(case, &snapshot)
}

/// How many snapshots the observations above have taken, so each takes one under
/// an identifier of its own.
static SNAPSHOTS_TAKEN: AtomicUsize = AtomicUsize::new(0);

/// Assert that the endpoint `described` publishes is the pair the cluster
/// `identifier`'s listener is bound on, and that a client can open a connection
/// there.
async fn assert_published_pair_is_bound(
    case: &str,
    emulator: &Emulator,
    identifier: &str,
    described: &Answer,
) -> u16 {
    let address = described.text("Address").unwrap_or_else(|| {
        panic!(
            "case {case}: expected a serving cluster to publish an endpoint address, got body {}",
            described.body
        )
    });
    let port = reported_port(case, described);
    let (served_address, served_port) = served_endpoint(emulator, identifier);
    assert_eq!(
        (address.as_str(), port),
        (served_address.as_str(), served_port),
        "case {case}: expected the cluster to publish the pair its database listener is bound on \
         ({served_address}:{served_port}), got {address}:{port}"
    );
    assert_eq!(
        address, LOOPBACK,
        "case {case}: expected the address this emulator serves the cluster on, got {address:?}"
    );
    // The published pair answers both ways a client of this emulator reaches it:
    // the socket a client in another process dials, and the register a client
    // running inside this emulator resolves.
    let connected = TcpStream::connect(("127.0.0.1", port)).await; // this emulator's own loopback
    assert!(
        connected.is_ok(),
        "case {case}: expected the published endpoint {LOOPBACK}:{port} to accept a connection, \
         got {:?}",
        connected.err()
    );
    assert!(
        published_plane(emulator, LOOPBACK, port).is_some(),
        "case {case}: expected {LOOPBACK}:{port} to be an address that answers"
    );
    port
}

/// One create case: the port the request names, and the port the cluster must be
/// configured on from then on.
struct Row {
    case: &'static str,
    identifier: &'static str,
    /// The `Port` member the create carries, or `None` for a create that names
    /// none.
    port: Option<&'static str>,
    /// The port the cluster must be configured on: the request's own value, or
    /// the documented default.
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

/// RULE: a cluster is configured on the port its request names — or the
/// documented default — and carries that configuration from then on, while the
/// endpoint it publishes is the pair its database listener is bound on, which a
/// client can dial.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cluster_records_its_configured_port_and_publishes_the_pair_it_is_served_on() {
    let emulator = Emulator::new();
    for row in rows() {
        let case = row.case;
        let mut params: Vec<(&str, &str)> = vec![("ClusterType", "single-node")];
        if let Some(port) = row.port {
            params.push(("Port", port));
        }
        let described = available_cluster(&emulator, row.identifier, &params).await;
        let configured = configured_port(case, &emulator, row.identifier).await;
        assert_eq!(
            configured, row.expected,
            "case {case}: expected the cluster to be configured on port {}, got {configured}",
            row.expected
        );

        let port = assert_published_pair_is_bound(case, &emulator, row.identifier, &described)
            .await;

        // STABLE: a second read of the same cluster publishes the same pair, and
        // so does every other answer that carries the cluster.
        let again = emulator
            .call(
                "DescribeClusters",
                &[("ClusterIdentifier", row.identifier)],
            )
            .await;
        assert_eq!(
            reported_port(case, &again),
            port,
            "case {case}: expected two reads to publish one port, got {:?}",
            again.text("Port")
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

    // The cluster that was there is untouched by either refusal: it is still
    // configured on the port it was created with.
    let configured =
        configured_port("the cluster the refusals left alone", &emulator, "port-range-cluster")
            .await;
    assert_eq!(
        configured,
        u16::try_from(state::DEFAULT_PORT).expect("the documented default fits"),
        "case the cluster the refusals left alone: expected the default port, got {configured}"
    );
}

/// RULE: a `ModifyCluster` that names a `Port` moves the port the cluster is
/// CONFIGURED on, while the socket its engine is served on does not move — so
/// the pair the cluster publishes stays exactly where it is and keeps answering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_modify_moves_the_configured_port_and_leaves_the_served_socket_alone() {
    let emulator = Emulator::new();
    let described =
        available_cluster(&emulator, "port-modified", &[("ClusterType", "single-node")]).await;
    let before = configured_port("before the modify", &emulator, "port-modified").await;
    assert_eq!(
        before,
        u16::try_from(state::DEFAULT_PORT).expect("the documented default fits"),
        "case before the modify: expected the documented default, got {before}"
    );
    let published =
        assert_published_pair_is_bound("before the modify", &emulator, "port-modified", &described)
            .await;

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
        let configured = configured_port(case, &emulator, "port-modified").await;
        assert_eq!(
            configured, port,
            "case {case}: expected the cluster to be configured on the port it moved to, got \
             {configured}"
        );
        let read = emulator
            .call(
                "DescribeClusters",
                &[("ClusterIdentifier", "port-modified")],
            )
            .await;
        let after =
            assert_published_pair_is_bound(case, &emulator, "port-modified", &read).await;
        assert_eq!(
            after, published,
            "case {case}: expected the cluster to stay served on the socket its listener is bound \
             on ({published}), got {after}"
        );
    }
}

/// RULE: a restore takes the port the request names, and the SOURCE's port when
/// it names none — "Default: The same port as the original cluster" — and
/// whatever it was configured with, the restored cluster publishes the pair its
/// own listener is bound on.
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
        "case the snapshot: expected it to record the port its cluster is configured on, got {:?}",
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

    // (case, the Port the restore names, the port the restored cluster is
    // configured on)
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
        let configured = configured_port(case, &emulator, identifier).await;
        assert_eq!(
            configured, expected,
            "case {case}: expected the restored cluster to be configured on port {expected}, got \
             {configured}"
        );
        assert_published_pair_is_bound(case, &emulator, identifier, &read).await;
    }

    // The source is untouched: a restore creates a cluster of its own, and each
    // of them is served on a socket of its own.
    let all = emulator.call("DescribeClusters", &[]).await;
    let mut published = crate::cluster_lifecycle::all_text(&all.body, "Port");
    published.sort();
    published.dedup();
    assert_eq!(
        published.len(),
        3,
        "case every cluster: expected the three clusters to publish three distinct ports, got \
         {published:?}"
    );
    let source_port =
        configured_port("the source after the restores", &emulator, "port-source").await;
    assert_eq!(
        source_port, 8192,
        "case the source after the restores: expected its own configured port, got {source_port}"
    );
}
