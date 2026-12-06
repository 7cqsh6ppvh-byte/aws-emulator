// SPDX-License-Identifier: CC0-1.0

//! WHICH HOST a cluster's published broker pairs name, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared harness in
//! `tests/all/kafka_harness.rs`).
//!
//! RULE under test: a `host:port` a cluster PUBLISHES leads to the broker node it names over the
//! access method its port names — the node's own `b-<index>` DNS name, its index label on the ONE
//! cluster DNS name every node of the cluster shares, at the port the core bound that method's
//! socket at — so a bootstrap string carries one pair per broker node, every pair on the single
//! port of that method, and the register of the planes this emulator serves in process holds a
//! record under each published pair. That same name is the node's identity everywhere else it is
//! reported: `ListNodes` reports it, the register holds a record of its own under it, and the DNS
//! of the cluster's client VPC answers it with the address of the interface the node holds there.
//!
//! What this adds to the suites beside it: `bootstrap_broker_cardinality` counts the pairs,
//! `bootstrap_broker_ports` pins the per-method port, `bootstrap_host_is_resolved_and_answered`
//! hands each pair to the stock resolver and `bootstrap_addresses_dialled_as_published` dials
//! them — none of them asks whether what `ListNodes` reports for a node is the very host that
//! node's published pair carries, nor whether that name is reachable where this emulator answers
//! names.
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
use service_com_amazonaws_kafka_kafka::state::broker_plane::addressing::broker_id_of_label;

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

/// RULE: every pair of every bootstrap member a cluster publishes names one broker node of the
/// cluster at that method's single port, one pair per node — and each published pair is a
/// dialable record in the register of the planes this emulator serves. The node's own `b-<index>`
/// name under the cluster's one DNS name is what `ListNodes` reports for it, and that name is a
/// record of its own in the same register.
#[tokio::test]
async fn every_published_pair_is_the_address_this_emulator_answers_the_method_at() {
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
        // The hosts every published pair of the cluster carries, across every member of every
        // method: the cluster's nodes are told apart by them.
        let mut published_hosts: BTreeSet<String> = BTreeSet::new();
        // The port each method is published on, by the node ids its pairs cover.
        let mut ports_by_member: BTreeMap<String, u16> = BTreeMap::new();
        for (member, pairs) in &members {
            let probe = format!("{case} / {member}");
            // One pair per broker node the cluster holds, each naming that node at the port
            // the core bound this method's socket at.
            assert_eq!(
                pairs.len(),
                usize::try_from(row.brokers).unwrap_or_default(),
                "case {probe:?}: expected one hostname:port pair per broker node, got {pairs:?}"
            );
            let mut ports: BTreeSet<u16> = BTreeSet::new();
            for pair in pairs {
                let (host, port) = split(pair, &probe);
                // A NAME of a broker node, not an address: what a client reads off a pair is
                // which node it addresses, read back through the service's own reading of an
                // index label.
                assert!(
                    host.split_once('.')
                        .and_then(|(label, _)| broker_id_of_label(label))
                        .is_some(),
                    "case {probe:?}: expected the broker node's own b-<index> name, got {host:?}"
                );
                assert!(
                    ::service_common::data_plane_addressing::names_the_loopback_interface(&host),
                    "case {probe:?}: expected an address of this emulator's own interface, got \
                     {host:?}"
                );
                assert!(
                    !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&host),
                    "case {probe:?}: a published host must name no endpoint of AWS's own, got \
                     {host:?}"
                );
                // The register of the planes this emulator serves holds a record under this
                // very pair, so an in-process client that took it reaches this cluster's broker.
                let dialed = planes.dialable(&host, port).unwrap_or_else(|| {
                    panic!("case {probe:?}: {pair:?} must resolve to a plane this emulator serves")
                });
                assert_eq!(
                    dialed.authority.to_ascii_lowercase(),
                    pair.to_ascii_lowercase(),
                    "case {probe:?}: expected {pair:?} to be held under the address published, \
                     got {:?}",
                    dialed.authority
                );
                ports.insert(port);
                published_hosts.insert(host);
            }
            assert_eq!(
                ports.len(),
                1,
                "case {probe:?}: every pair of one string carries the method's one port, got \
                 {ports:?} in {pairs:?}"
            );
            ports_by_member.insert(member.clone(), ports.into_iter().next().unwrap_or_default());
        }
        assert_eq!(
            published_hosts.len(),
            usize::try_from(row.brokers).unwrap_or_default(),
            "case {case:?}: expected the cluster's broker nodes to be told apart by the hosts \
             their pairs carry, got {published_hosts:?}"
        );

        // And the NAMES: `ListNodes` reports each node's own `b-<index>` name on the cluster's
        // one DNS name, each node once, and the register holds a record under that name too —
        // so a client inside the cluster's network that resolved broker `n` reaches broker `n`.
        let listed = listed_nodes(&emulator, cluster, case).await;
        let method_port = ports_by_member
            .values()
            .copied()
            .next()
            .unwrap_or_default();
        let mut shared: BTreeSet<String> = BTreeSet::new();
        for id in 1..=row.brokers {
            let endpoints = listed
                .get(&id)
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: ListNodes reported no broker {id}"));
            assert_eq!(
                endpoints.len(),
                1,
                "case {case:?}: expected one endpoint name for broker {id}, got {endpoints:?}"
            );
            let name = &endpoints[0];
            let (label, rest) = name.split_once('.').unwrap_or_else(|| {
                panic!("case {case:?}: expected a per-broker DNS name, got {name:?}")
            });
            assert_eq!(
                label,
                format!("b-{id}"),
                "case {case:?}: expected broker {id} to be named by its own index label, got \
                 {name:?}"
            );
            assert!(
                ::service_common::data_plane_addressing::names_the_loopback_interface(name),
                "case {case:?}: expected a name of this emulator's own interface, got {name:?}"
            );
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(name),
                "case {case:?}: a reported name must name no endpoint of AWS's own, got {name:?}"
            );
            let dialed = planes.dialable(name, method_port).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the name {name:?} of broker {id} must resolve to a plane \
                     this emulator serves"
                )
            });
            assert_eq!(
                dialed.authority.to_ascii_lowercase(),
                format!("{name}:{method_port}").to_ascii_lowercase(),
                "case {case:?}: expected broker {id} to be held under its own name, got {:?}",
                dialed.authority
            );
            shared.insert(rest.to_string());
        }
        assert_eq!(
            shared.len(),
            1,
            "case {case:?}: every broker of the cluster must sit under ONE cluster DNS name, \
             got {shared:?}"
        );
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
