// SPDX-License-Identifier: CC0-1.0

//! WHICH BROKER each pair of a bootstrap string addresses, driven end to end over the same
//! `MultiServiceRouter` the emulator serves from (the shared harness in
//! `tests/all/kafka_harness.rs`).
//!
//! RULE under test: a bootstrap string is DIALLED, so every pair of it is an address THIS
//! emulator accepts connections at, and each pair addresses ONE broker node of the cluster.
//! Amazon MSK publishes its nodes by NAME — each node's own `b-<index>` label on the one
//! cluster DNS name every node shares, the name `ListNodes` reports — and shares one PORT per
//! access method across them; this emulator is reached at ONE host, the interface the core
//! binds its listeners on, so what tells one node of a method from another in a published pair
//! is its PORT: each node owns a socket of its own, and the broker behind a pair reports itself
//! as that node. A client reads broker identity off the pair it dialled — it reconnects to the
//! address the broker metadata hands back for a node, derives per-broker health checks and
//! partition-leader affinity from it — and the per-node NAME stays what the control plane
//! reports and what the DNS of the cluster's client VPC answers. The boundary is the cluster
//! kind that holds no broker node of its OWN (MSK Serverless provisions them itself): it has
//! one endpoint, so it publishes one pair.
//!
//! What this adds to the suites beside it: `bootstrap_broker_cardinality` counts the pairs,
//! `bootstrap_broker_ports` pins the per-node port, `bootstrap_endpoints_are_served_here` dials
//! them and `broker_endpoint_names` asserts each pair is held in the register of the planes this
//! emulator serves — none of them asks WHICH broker node of the cluster each pair stands for,
//! which is what every client and operator tool reads off a bootstrap string.
//!
//! The rows differ along what the rule generalises over: the number of broker nodes a string
//! carries (one, two, three, and the model's own maximum), the number of client subnets they are
//! spread over, the access methods the cluster publishes (in the clear, over TLS, over each SASL
//! mechanism, and the public, multi-VPC and dual-stack siblings of those), and the cluster NAME
//! the shared suffix of the per-node names is minted from (short, hyphenated, and one written in
//! another case).
//!
//! Each published pair is also ANSWERED: the register of the planes this emulator serves in
//! process holds a record under the pair as published — the vantage point of the client a
//! VPC-only bootstrap address is reachable from — and a Kafka session opened on it reports the
//! same broker set, which is what a client that re-resolves the cluster from its metadata reads.

use std::collections::{BTreeMap, BTreeSet};

use ::kafka_protocol::messages::{ApiKey, MetadataRequest, MetadataResponse};
use ::service_common::dialable_data_planes::DialablePlanes;

use crate::bootstrap_broker_cardinality::{published, split};
use crate::broker_data_plane::Client;
use crate::kafka_harness::{pct, ClusterRequest, Emulator, Reply};

/// One row: the cluster to stand up, how many broker nodes it holds, and one member it is
/// known to publish — which is what the wait below looks for.
struct Row {
    case: &'static str,
    brokers: i32,
    created: ClusterRequest,
    awaited: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // `NumberOfBrokerNodes` is `__integerMin1Max15`, so one node is the published
            // minimum: one name, and no sibling to tell it apart from.
            case: "one broker node in one subnet, in the clear and over TLS",
            brokers: 1,
            created: ClusterRequest {
                client_broker: Some("TLS_PLAINTEXT"),
                unauthenticated: Some(true),
                brokers: 1,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("named-pairs-one")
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
                ..ClusterRequest::named("named-pairs-two")
            },
            awaited: "bootstrapBrokerStringSaslIam",
        },
        Row {
            // Every remaining member family at once: the public and multi-VPC siblings of a
            // scheme are access methods of their own, and a dual-stack cluster offers each
            // method it publishes over both network layers. The name is written in another
            // case, which the shared suffix is folded through.
            case: "three broker nodes published publicly, over multi-VPC and on both layers",
            brokers: 3,
            created: ClusterRequest {
                client_broker: Some("TLS"),
                tls_auth: Some(true),
                sasl_iam: Some(true),
                public_access: Some("SERVICE_PROVIDED_EIPS"),
                vpc_tls: Some(true),
                vpc_iam: Some(true),
                network_type: Some("DUAL"),
                brokers: 3,
                subnets: vec!["subnet-a", "subnet-b", "subnet-c"],
                ..ClusterRequest::named("Named-Pairs-Three")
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
                ..ClusterRequest::named("named-pairs-fifteen-node-cluster")
            },
            awaited: "bootstrapBrokerString",
        },
    ]
}

/// The endpoint name `ListNodes` reports for each broker node of `arn`, by broker id — the
/// per-node name the control plane holds for a node, which is the identity the DNS of the
/// cluster's client VPC answers and no published pair carries.
///
/// `pub(crate)` because the suites that read a node's own name share this one reading of it
/// rather than each keeping a copy.
pub(crate) async fn reported_names(
    emulator: &Emulator,
    arn: &str,
    case: &str,
) -> BTreeMap<i32, String> {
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
            let id = node.pointer("/brokerNodeInfo/brokerId")?.as_f64()? as i32;
            let name = node
                .pointer("/brokerNodeInfo/endpoints")?
                .as_array()?
                .first()?
                .as_str()?
                .to_string();
            Some((id, name))
        })
        .collect()
}

/// RULE: every pair of every bootstrap member addresses one broker node of the cluster — at a
/// port of that node's own, on the interface this emulator answers connections at — one pair per
/// node, every pair answered as the node it stands for, and the per-node NAME still what
/// `ListNodes` reports for it.
#[tokio::test]
async fn every_published_pair_addresses_the_broker_node_it_stands_for() {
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
        // The names the control plane holds for the cluster's nodes: each node's own
        // `b-<index>` label on the one cluster DNS name they share, which is what `ListNodes`
        // reports and what this emulator answers the node under where it answers names.
        let held = reported_names(&emulator, cluster, case).await;
        let labels: BTreeSet<String> = (1..=row.brokers)
            .map(|id| {
                let name = held
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| panic!("case {case:?}: ListNodes reported no broker {id}"))
                    .to_ascii_lowercase();
                let (label, suffix) = name.split_once('.').unwrap_or_else(|| {
                    panic!("case {case:?}: expected broker {id}'s own b-<index> name, got {name:?}")
                });
                assert!(
                    ::service_common::data_plane_addressing::names_the_loopback_interface(&name)
                        && !::service_common::data_plane_addressing::addresses_an_aws_endpoint(
                            &name
                        ),
                    "case {case:?}: broker {id}'s name must lead back to this emulator and name \
                     no endpoint of AWS's own, got {name:?}"
                );
                assert!(
                    !suffix.is_empty(),
                    "case {case:?}: broker {id}'s name must sit under the cluster's own DNS \
                     name, got {name:?}"
                );
                label.to_string()
            })
            .collect();
        assert_eq!(
            labels,
            (1..=row.brokers)
                .map(|id| format!("b-{id}"))
                .collect::<BTreeSet<String>>(),
            "case {case:?}: expected the broker index labels of the cluster's nodes, got \
             {held:?}"
        );

        for (member, pairs) in &members {
            let probe = format!("{case} / {member}");
            // One pair per broker node: what a client that splits the string counts is the
            // cluster's nodes.
            assert_eq!(
                pairs.len(),
                usize::try_from(row.brokers).unwrap_or_default(),
                "case {probe:?}: expected one hostname:port pair per broker node, got {pairs:?}"
            );
            let mut ports: BTreeSet<u16> = BTreeSet::new();
            let mut hosts: BTreeSet<String> = BTreeSet::new();
            for pair in pairs {
                let (host, port) = split(pair, &probe);
                // The pair leads back to this emulator, and to no zone of AWS's own.
                assert!(
                    ::service_common::data_plane_addressing::names_the_loopback_interface(&host),
                    "case {probe:?}: expected an address this emulator answers, got {pair:?}"
                );
                assert!(
                    !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&host),
                    "case {probe:?}: a published host must name no endpoint of AWS's own, got \
                     {pair:?}"
                );
                assert!(
                    port > 0,
                    "case {probe:?}: expected the port the broker answers on, got {pair:?}"
                );
                // And it is ANSWERED: the register of the planes this emulator serves holds a
                // record under the pair exactly as published, so the client a VPC-only address
                // is reachable from reaches that node there.
                let dialed = planes.dialable(&host, port).unwrap_or_else(|| {
                    panic!(
                        "case {probe:?}: {pair:?} must resolve to a plane this emulator serves"
                    )
                });
                assert_eq!(
                    dialed.authority.to_ascii_lowercase(),
                    pair.to_ascii_lowercase(),
                    "case {probe:?}: expected {pair:?} to be held under the pair published, got \
                     {:?}",
                    dialed.authority
                );
                ports.insert(port);
                hosts.insert(host.to_ascii_lowercase());
            }
            // A PORT PER NODE, and one host: this emulator is reached at the interface the
            // core binds its listeners on, so the pairs of a string differ in their port and
            // in nothing else — which is what addresses broker N rather than its sibling.
            assert_eq!(
                ports.len(),
                usize::try_from(row.brokers).unwrap_or_default(),
                "case {probe:?}: expected a port of its own for every broker node, got \
                 {ports:?} in {pairs:?}"
            );
            assert_eq!(
                hosts.len(),
                1,
                "case {probe:?}: every pair must name the one interface this emulator answers \
                 on, got {hosts:?} in {pairs:?}"
            );
            // WHICH node each pair stands for: the string lists the nodes in id order, and the
            // port of the pair listed for a node is the port that NODE's own name is answered
            // at in the register of the planes this emulator serves — so the string and the
            // names the control plane reports agree about the broker behind each port.
            for (index, pair) in pairs.iter().enumerate() {
                let id = i32::try_from(index + 1).unwrap_or(1);
                let (_host, port) = split(pair, &probe);
                let name = held
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| panic!("case {probe:?}: ListNodes reported no broker {id}"));
                assert!(
                    planes.dialable(&name, port).is_some(),
                    "case {probe:?}: the pair {pair:?} listed for broker {id} must be answered \
                     as that node, which is the node {name:?} resolves to at that port"
                );
            }
        }

        // And the BROKER agrees: a session opened on a published pair reports the same broker
        // set, which is what a client that re-resolves the cluster from its metadata dials.
        // Asked over the method a client reaches with no credential — a SASL method serves
        // nothing before its exchange, which `broker_data_plane` drives — so a row publishing
        // only authenticated methods is covered by the member assertions above alone.
        let Some((member, pairs)) = members
            .iter()
            .find(|(member, _)| member == "bootstrapBrokerString")
        else {
            continue;
        };
        let bootstrap = pairs
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: {member} carries no pair"));
        let probe = format!("{case} / Metadata / {bootstrap}");
        let mut client = Client::plaintext(&probe, bootstrap).await;
        let metadata: MetadataResponse = client
            .call(
                &probe,
                ApiKey::Metadata,
                9,
                &MetadataRequest::default().with_topics(None),
            )
            .await;
        let reported: BTreeSet<String> = metadata
            .brokers
            .iter()
            .map(|broker| format!("{}:{}", broker.host.as_str(), broker.port).to_ascii_lowercase())
            .collect();
        let advertised: BTreeSet<String> =
            pairs.iter().map(|pair| pair.to_ascii_lowercase()).collect();
        assert_eq!(
            reported, advertised,
            "case {probe:?}: expected the broker to report the pairs {member} publishes, got \
             {reported:?}"
        );
    }
}

/// RULE (the boundary): a cluster that holds no broker node of its OWN — MSK Serverless, which
/// provisions them itself — has no per-node name to publish, so the one endpoint it stands
/// behind is published at the address this emulator answers it at.
#[tokio::test]
async fn a_cluster_holding_no_broker_node_publishes_the_endpoint_it_stands_behind() {
    let case = "an MSK Serverless cluster authenticating with IAM";
    let emulator = Emulator::new();
    let cluster = emulator
        .create_serverless_ok("named-pairs-serverless", &[vec!["subnet-0a1b2c3d"]], Some(true))
        .await;
    emulator
        .published_bootstrap(&cluster, "bootstrapBrokerStringSaslIam", case)
        .await;
    let members = published(&emulator, &cluster, case).await;
    let planes = DialablePlanes::of(&*emulator.engine)
        .expect("the engine vends the register of the planes it serves");
    for (member, pairs) in &members {
        assert_eq!(
            pairs.len(),
            1,
            "case {case:?}: {member} of a cluster holding no broker node carries one pair, got \
             {pairs:?}"
        );
        for pair in pairs {
            let (host, port) = split(pair, case);
            assert!(
                host.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok(),
                "case {case:?}: {member} of a cluster holding no broker node names the address \
                 it is answered at, got {pair:?}"
            );
            assert!(
                ::service_common::data_plane_addressing::names_the_loopback_interface(&host)
                    && port > 0,
                "case {case:?}: {member} must name an address this emulator serves, got {pair:?}"
            );
            assert!(
                planes
                    .dialable(host.trim_matches(['[', ']']), port)
                    .is_some(),
                "case {case:?}: {pair:?} must resolve to a plane this emulator serves"
            );
        }
    }
}
