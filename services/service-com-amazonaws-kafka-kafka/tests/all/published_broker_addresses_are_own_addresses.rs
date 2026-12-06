// SPDX-License-Identifier: CC0-1.0

//! Whether a `host:port` a cluster PUBLISHES is one this emulator accepts a connection at,
//! driven end to end over the same `MultiServiceRouter` the emulator serves from (the shared
//! harness in `tests/all/kafka_harness.rs`).
//!
//! RULE under test: every pair of every `bootstrapBrokerString*` member names a host THIS
//! emulator answers that access method's Apache Kafka connections at — the broker node's own
//! `b-<index>` name under the zone this emulator announces its names in, which resolves to the
//! interface the core bound the method's socket on — and never a host of AWS's own naming. A
//! client of this emulator reads a bootstrap string wherever it runs and hands the pair to its
//! resolver and then to its socket, so the host has to lead back to this process: the names are
//! composed under the zone RFC 6761 reserves for the loopback interface, which is the interface
//! the core is accepting on. The port is the access method's one port, carried by every pair of
//! its string, and there is one pair per broker node the cluster holds — so the cluster's nodes
//! are told apart by their hosts, as Amazon MSK tells them apart.
//!
//! What this adds to the suites beside it: `bootstrap_broker_cardinality` counts the pairs,
//! `bootstrap_broker_ports` pins the per-method port, `bootstrap_endpoints_are_served_here` dials
//! them, `bootstrap_host_is_resolved_and_answered` hands each one to the stock resolver and
//! `bootstrap_hosts_name_each_broker` asserts WHICH node each pair names — none of them asks
//! whether the host a pair carries leads back to this emulator at all, which is what a client
//! that may use no resolver but its own depends on.
//!
//! The rows differ along what the rule generalises over: the number of broker nodes behind one
//! address (one, two, three, and the model's own maximum), the number of client subnets they are
//! spread over, and which access-method families the cluster publishes — in the clear, over TLS,
//! over each SASL mechanism, and the public, multi-VPC and dual-stack siblings of those. The
//! boundary is the cluster kind that holds no broker node of its own (MSK Serverless), which
//! publishes the one endpoint it stands behind.
//!
//! The session on each published address is opened with this crate's one shared Kafka client
//! (`tests/all/broker_data_plane.rs`).

use std::collections::BTreeSet;

use crate::bootstrap_broker_cardinality::{published, split};
use crate::bootstrap_endpoints_are_served_here::encrypted;
use crate::broker_data_plane::Client;
use crate::kafka_harness::{ClusterRequest, Emulator};

/// Assert the HOST of a published pair is one this emulator answers at: the interface the core
/// binds its listeners on, named either by its address literal or by a name composed under the
/// zone that resolves to it.
fn assert_the_host_is_an_own_address(host: &str, case: &str) {
    // The workspace's own reading of the question, asked as every other publisher of a data
    // plane asks it: an address literal of that interface, or a name under the zone RFC 6761
    // reserves for it.
    assert!(
        ::service_common::data_plane_addressing::names_the_loopback_interface(host),
        "case {case:?}: expected a host this emulator is reached at, got {host:?}"
    );
    // And a name of AWS's own is never published: such a name resolves nowhere near this
    // process or, worse, to genuine infrastructure.
    assert!(
        !::service_common::data_plane_addressing::addresses_an_aws_endpoint(host),
        "case {case:?}: a published host must name no endpoint of AWS's own, got {host:?}"
    );
    // A host, not an authority: the port is the pair's own, so the host carries no second one
    // and no path for a client to misread.
    assert!(
        ::service_common::data_plane_addressing::is_host_shaped(host),
        "case {case:?}: a published host must be host-shaped, got {host:?}"
    );
}

/// One row: the cluster to stand up, how many broker nodes it holds, whether it is created
/// through the serverless body, and one member it is known to publish — which is what the wait
/// below looks for.
struct Row {
    case: &'static str,
    name: &'static str,
    brokers: usize,
    serverless: bool,
    created: ClusterRequest,
    awaited: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // `NumberOfBrokerNodes` is `__integerMin1Max15`, so one node is the published
            // minimum: one pair, in the clear and over TLS.
            case: "one broker node reached in the clear and over TLS",
            name: "own-address-one",
            brokers: 1,
            serverless: false,
            created: ClusterRequest {
                client_broker: Some("TLS_PLAINTEXT"),
                unauthenticated: Some(true),
                brokers: 1,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("own-address-one")
            },
            awaited: "bootstrapBrokerString",
        },
        Row {
            case: "two broker nodes reached over both SASL mechanisms",
            name: "own-address-two",
            brokers: 2,
            serverless: false,
            created: ClusterRequest {
                client_broker: Some("TLS"),
                sasl_scram: Some(true),
                sasl_iam: Some(true),
                brokers: 2,
                subnets: vec!["subnet-a", "subnet-b"],
                ..ClusterRequest::named("own-address-two")
            },
            awaited: "bootstrapBrokerStringSaslScram",
        },
        Row {
            // Every remaining member family: the public and multi-VPC siblings of a scheme are
            // access methods of their own, and a dual-stack cluster offers each method it
            // publishes over both network layers.
            case: "three broker nodes published publicly, over multi-VPC and on both layers",
            name: "own-address-three",
            brokers: 3,
            serverless: false,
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
                ..ClusterRequest::named("own-address-three")
            },
            awaited: "bootstrapBrokerStringPublicSaslIam",
        },
        Row {
            // The model's own maximum: the most nodes one address stands for.
            case: "the largest cluster the model admits, in one subnet",
            name: "own-address-fifteen",
            brokers: 15,
            serverless: false,
            created: ClusterRequest {
                client_broker: Some("TLS_PLAINTEXT"),
                unauthenticated: Some(true),
                brokers: 15,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("own-address-fifteen")
            },
            awaited: "bootstrapBrokerString",
        },
        Row {
            // The boundary: MSK Serverless provisions its brokers itself, so it holds no node
            // of its own and publishes the one endpoint it stands behind, on its one method.
            case: "an MSK Serverless cluster authenticating with IAM",
            name: "own-address-serverless",
            brokers: 1,
            serverless: true,
            created: ClusterRequest::named("own-address-serverless"),
            awaited: "bootstrapBrokerStringSaslIam",
        },
    ]
}

/// RULE: see the module docs.
#[tokio::test]
async fn every_published_pair_is_an_address_this_emulator_accepts_connections_at() {
    let emulator = Emulator::new();
    let rows = rows();
    let mut clusters = Vec::new();
    // Created first, together: the move out of `CREATING` is one the CLOCK owes each cluster,
    // so the rows serve their spans alongside each other rather than one after another.
    for row in &rows {
        clusters.push(match row.serverless {
            true => {
                emulator
                    .create_serverless_ok(
                        row.name,
                        &[vec!["subnet-0a1b2c3d", "subnet-1b2c3d4e"]],
                        Some(true),
                    )
                    .await
            }
            false => emulator.create_ok(&row.created).await,
        });
    }

    let mut dialled = 0_usize;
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
        // The hosts of every member of the cluster, so what is asserted is that the whole
        // answer names this emulator's one interface rather than one member happening to.
        let mut hosts: BTreeSet<String> = BTreeSet::new();
        for (member, pairs) in &members {
            let probe = format!("{case} / {member}");
            // One pair per broker node the cluster holds: what a client that splits the string
            // counts is the cluster's nodes.
            assert_eq!(
                pairs.len(),
                row.brokers,
                "case {probe:?}: expected one hostname:port pair per broker node, got {pairs:?}"
            );
            let mut ports: BTreeSet<u16> = BTreeSet::new();
            for pair in pairs {
                let (host, port) = split(pair, &probe);
                assert_the_host_is_an_own_address(&host, &probe);
                assert!(
                    port > 0,
                    "case {probe:?}: expected the port the broker answers on, got {pair:?}"
                );
                ports.insert(port);
                hosts.insert(host);
            }
            // The METHOD's one port, in every pair of its string: Amazon MSK shares one port
            // per access method across the cluster's broker nodes.
            assert_eq!(
                ports.len(),
                1,
                "case {probe:?}: every pair of one string carries the method's one port, got \
                 {ports:?} in {pairs:?}"
            );
            // And a client that takes a pair VERBATIM reaches a broker of this cluster there:
            // every distinct pair of the method is dialled, which is one per broker node.
            for address in pairs.iter().collect::<BTreeSet<&String>>() {
                let session = format!("{probe} / {address}");
                let mut client = match encrypted(member) {
                    true => Client::tls(&session, address).await,
                    false => Client::plaintext(&session, address).await,
                };
                let negotiated = client.api_versions(&session).await;
                assert_eq!(
                    negotiated.error_code, 0,
                    "case {session:?}: the broker behind {address:?} must negotiate \
                     ApiVersions, got error {}",
                    negotiated.error_code
                );
                assert!(
                    !negotiated.api_keys.is_empty(),
                    "case {session:?}: the broker behind {address:?} must advertise the APIs it \
                     serves"
                );
                dialled += 1;
            }
        }
        assert_eq!(
            hosts.len(),
            row.brokers,
            "case {case:?}: expected the cluster's broker nodes to be told apart by their \
             hosts, got {hosts:?}"
        );
    }
    assert!(
        dialled >= rows.len(),
        "every row must have published an address to dial, got {dialled} across {} rows",
        rows.len()
    );
}
