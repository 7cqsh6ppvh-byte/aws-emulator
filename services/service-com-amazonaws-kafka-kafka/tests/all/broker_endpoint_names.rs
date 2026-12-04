// SPDX-License-Identifier: CC0-1.0

//! WHICH HOST a cluster's published broker pairs name, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared harness in
//! `tests/all/kafka_harness.rs`).
//!
//! RULE under test: an advertised broker endpoint of a cluster is a per-node DNS NAME — the
//! node's own `b-<index>` label on the ONE cluster DNS name every node of that cluster shares —
//! so a bootstrap string carries one such name per broker node, no index twice, every entry on
//! the single port of that access method. The name is the one `ListNodes` reports for the node,
//! and it is one THIS emulator answers on: it resolves to the interface the core bound the
//! method's socket on, and the register of the planes this emulator serves in process holds a
//! record of its OWN under that exact name — so a client that took broker `n`'s pair opens its
//! connection to broker `n` rather than to whichever node a shared address happens to answer as.
//!
//! What this adds to the suites beside it: `bootstrap_broker_cardinality` counts the pairs,
//! `bootstrap_broker_ports` pins the per-method port, `bootstrap_host_is_resolved_and_answered`
//! hands each pair to the stock resolver and `bootstrap_addresses_dialled_as_published` dials
//! them — none of them asks what the HOST of a pair names, which is what a client that addresses
//! broker `n`, verifies a broker's name in its TLS peer check or scrapes one broker's metrics
//! reads.
//!
//! The rows differ along what the rule generalises over: the number of broker nodes (one, two,
//! three, and the model's own maximum, which carries two-digit index labels), the number of
//! client subnets they are spread over, the access methods the cluster publishes (in the clear,
//! over TLS and over each SASL mechanism, plus the public and multi-VPC siblings), and the
//! cluster NAME the shared part of the names is minted from (short, hyphenated, and one written
//! in another case). The boundary is the cluster kind that holds no broker node of its own — MSK
//! Serverless, which provisions them itself — and publishes the one endpoint it stands behind.

use std::collections::{BTreeMap, BTreeSet};

use ::service_common::dialable_data_planes::DialablePlanes;

use crate::bootstrap_broker_cardinality::{published, split};
use crate::kafka_harness::{pct, ClusterRequest, Emulator, Reply};

/// One row: the cluster to stand up, how many broker nodes it holds, and one member it is
/// known to publish, which is what the wait below looks for.
struct Row {
    case: &'static str,
    brokers: i64,
    created: ClusterRequest,
    awaited: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // `NumberOfBrokerNodes` is `__integerMin1Max15`, so one node is the published
            // minimum: one name, and nothing to tell apart.
            case: "one broker node in one subnet",
            brokers: 1,
            created: ClusterRequest {
                brokers: 1,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("named-brokers-one")
            },
            awaited: "bootstrapBrokerString",
        },
        Row {
            case: "two broker nodes over two subnets, on both SASL mechanisms",
            brokers: 2,
            created: ClusterRequest {
                client_broker: Some("TLS"),
                sasl_scram: Some(true),
                sasl_iam: Some(true),
                brokers: 2,
                subnets: vec!["subnet-a", "subnet-b"],
                ..ClusterRequest::named("named-brokers-two")
            },
            awaited: "bootstrapBrokerStringSaslIam",
        },
        Row {
            case: "three broker nodes published publicly and over multi-VPC",
            brokers: 3,
            created: ClusterRequest {
                client_broker: Some("TLS"),
                tls_auth: Some(true),
                sasl_iam: Some(true),
                public_access: Some("SERVICE_PROVIDED_EIPS"),
                vpc_tls: Some(true),
                vpc_iam: Some(true),
                brokers: 3,
                subnets: vec!["subnet-a", "subnet-b", "subnet-c"],
                ..ClusterRequest::named("Named-Brokers-Three")
            },
            awaited: "bootstrapBrokerStringPublicSaslIam",
        },
        Row {
            // The model's own maximum, which is where an index label carries two digits.
            case: "the largest cluster the model admits, in one subnet",
            brokers: 15,
            created: ClusterRequest {
                client_broker: Some("TLS_PLAINTEXT"),
                unauthenticated: Some(true),
                brokers: 15,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("named-brokers-fifteen-node-cluster")
            },
            awaited: "bootstrapBrokerString",
        },
    ]
}

/// The `brokerNodeInfo` entries `ListNodes` reports for `arn`, by broker id.
async fn listed_nodes(emulator: &Emulator, arn: &str, case: &str) -> BTreeMap<i64, Vec<String>> {
    let reply: Reply = emulator
        .call("GET", &format!("/v1/clusters/{}/nodes", pct(arn)), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected ListNodes to return 200, got {} {}",
        reply.status, reply.body
    );
    reply
        .at("/nodeInfoList")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|node| {
            let id = node.pointer("/brokerNodeInfo/brokerId")?.as_f64()? as i64;
            let endpoints = node
                .pointer("/brokerNodeInfo/endpoints")?
                .as_array()?
                .iter()
                .filter_map(|endpoint| endpoint.as_str().map(str::to_string))
                .collect();
            Some((id, endpoints))
        })
        .collect()
}

/// RULE: every pair of every bootstrap member a cluster publishes names ONE broker node of that
/// cluster — its own `b-<index>` label on the one cluster DNS name every node shares — on the
/// single port of that access method; the names cover every node exactly once, the shared part
/// is one value across the whole cluster and across its methods, and each name is a dialable
/// record of its own in the register of the planes this emulator serves.
#[tokio::test]
async fn every_published_pair_names_its_own_broker_node_under_the_clusters_one_dns_name() {
    let emulator = Emulator::new();
    let rows = rows();
    let mut clusters = Vec::new();
    // Created first, together: the move out of `CREATING` is one the CLOCK owes each cluster,
    // so the rows serve their spans alongside each other rather than one after another.
    for row in &rows {
        clusters.push(emulator.create_ok(&row.created).await);
    }
    let planes = DialablePlanes::of(&*emulator.engine)
        .expect("the engine vends the register of the planes it serves");

    for (row, cluster) in rows.iter().zip(&clusters) {
        let case = row.case;
        // A cluster still provisioning publishes no endpoints, and that move is one the clock
        // owes it, so this LOOKS AGAIN until it publishes rather than waiting out a span.
        emulator
            .published_bootstrap(cluster, row.awaited, case)
            .await;
        let members = published(&emulator, cluster, case).await;
        assert!(
            members.iter().any(|(member, _)| member == row.awaited),
            "case {case:?}: expected {} to be published, got {members:?}",
            row.awaited
        );
        // The ONE shared part of the names, across every member of every method.
        let mut shared: BTreeSet<String> = BTreeSet::new();
        for (member, pairs) in &members {
            let probe = format!("{case} / {member}");
            // One pair per broker node, and the index labels are exactly the cluster's own
            // broker ids — each once, so no two pairs name one node.
            let mut labels: Vec<String> = Vec::new();
            let mut ports: BTreeSet<u16> = BTreeSet::new();
            for pair in pairs {
                let (host, port) = split(pair, &probe);
                let (label, rest) = host.split_once('.').unwrap_or_else(|| {
                    panic!(
                        "case {probe:?}: expected a per-broker DNS name with an index label, \
                         got {host:?}"
                    )
                });
                // A host a client is handed is a host it resolves and dials, so it names the
                // interface the core bound this method's socket on.
                assert!(
                    ::service_common::data_plane_addressing::names_the_loopback_interface(&host),
                    "case {probe:?}: expected a name of this emulator's own interface, got \
                     {host:?}"
                );
                assert!(
                    !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&host),
                    "case {probe:?}: a published host must name no endpoint of AWS's own, got \
                     {host:?}"
                );
                // The register of the planes this emulator serves holds a record under this
                // very name, so a client that took THIS node's pair reaches a plane recorded
                // for it rather than one some other address answers.
                let dialed = planes.dialable(&host, port).unwrap_or_else(|| {
                    panic!("case {probe:?}: {pair:?} must resolve to a plane this emulator serves")
                });
                assert_eq!(
                    dialed.authority.to_ascii_lowercase(),
                    pair.to_ascii_lowercase(),
                    "case {probe:?}: expected {pair:?} to be held under its own name, got {:?}",
                    dialed.authority
                );
                labels.push(label.to_string());
                ports.insert(port);
                shared.insert(rest.to_string());
            }
            assert_eq!(
                labels,
                (1..=row.brokers)
                    .map(|id| format!("b-{id}"))
                    .collect::<Vec<String>>(),
                "case {probe:?}: expected one pair per broker node, each named by its own \
                 index label, got {pairs:?}"
            );
            assert_eq!(
                ports.len(),
                1,
                "case {probe:?}: every pair of one string carries the method's one port, got \
                 {ports:?} in {pairs:?}"
            );
        }
        assert_eq!(
            shared.len(),
            1,
            "case {case:?}: every broker of the cluster must sit under ONE cluster DNS name, \
             got {shared:?}"
        );

        // And the name a pair carries is the name the cluster reports for that node, so the
        // two readers of a broker's identity cannot drift.
        let listed = listed_nodes(&emulator, cluster, case).await;
        let published_hosts: BTreeMap<i64, String> = members
            .iter()
            .flat_map(|(_, pairs)| pairs)
            .map(|pair| {
                let (host, _port) = split(pair, case);
                let label = host.split('.').next().unwrap_or_default().to_string();
                let id = label
                    .strip_prefix("b-")
                    .and_then(|id| id.parse::<i64>().ok())
                    .unwrap_or_default();
                (id, host)
            })
            .collect();
        for (id, host) in &published_hosts {
            assert_eq!(
                listed.get(id).map(Vec::as_slice),
                Some([host.clone()].as_slice()),
                "case {case:?}: expected ListNodes to report broker {id} at {host:?}, got {:?}",
                listed.get(id)
            );
        }
    }
}

/// RULE (the boundary): a cluster that holds no broker node of its OWN — MSK Serverless, which
/// provisions them itself — has no per-node name to publish, so the one endpoint it stands
/// behind is published as the address this emulator answers it at.
#[tokio::test]
async fn a_cluster_with_no_broker_nodes_publishes_the_address_it_is_answered_at() {
    let case = "an MSK Serverless cluster";
    let emulator = Emulator::new();
    let cluster = emulator
        .create_serverless_ok("named-brokers-serverless", &[vec!["subnet-0a1b2c3d"]], Some(true))
        .await;
    emulator
        .published_bootstrap(&cluster, "bootstrapBrokerStringSaslIam", case)
        .await;
    let members = published(&emulator, &cluster, case).await;
    for (member, pairs) in &members {
        for pair in pairs {
            let (host, port) = split(pair, case);
            assert!(
                host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.'),
                "case {case:?}: {member} of a cluster that holds no broker node names the \
                 address it is answered at, got {pair:?}"
            );
            assert!(
                ::service_common::data_plane_addressing::names_the_loopback_interface(&host)
                    && port > 0,
                "case {case:?}: {member} must name an address this emulator serves, got {pair:?}"
            );
        }
    }
}
