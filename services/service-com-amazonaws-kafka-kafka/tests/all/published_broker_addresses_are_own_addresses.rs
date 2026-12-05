// SPDX-License-Identifier: CC0-1.0

//! Whether a `host:port` a cluster PUBLISHES is one this emulator accepts a connection at,
//! driven end to end over the same `MultiServiceRouter` the emulator serves from (the shared
//! harness in `tests/all/kafka_harness.rs`).
//!
//! RULE under test: every pair of every `bootstrapBrokerString*` member names an address THIS
//! emulator accepts that access method's Apache Kafka connections at — the address the core
//! bound the method's socket at, which is this emulator's own interface — so the host of a pair
//! is that ADDRESS and never a name resolved only inside the emulated network the cluster sits
//! in. A client of this emulator reads a bootstrap string wherever it runs, and the only resolver
//! it has is its own: a per-broker DNS name composed under the zone this service answers its
//! names in is the node's identity (`ListNodes` reports it, and the DNS of the cluster's client
//! VPC answers it), not an address to hand a client. The port is the access method's one port,
//! carried by every pair of its string, and there is one pair per broker node the cluster holds.
//!
//! What this adds to the suites beside it: `bootstrap_broker_cardinality` counts the pairs,
//! `bootstrap_broker_ports` pins the per-method port, `bootstrap_endpoints_are_served_here` dials
//! them and `bootstrap_host_is_resolved_and_answered` hands each one to the stock resolver — none
//! of them asks whether the host a pair carries is an address of this emulator's OWN rather than
//! a name that merely resolves to it, which is what a client that may use no resolver but its own
//! depends on.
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
use std::net::IpAddr;

use crate::bootstrap_broker_cardinality::{published, split};
use crate::bootstrap_endpoints_are_served_here::encrypted;
use crate::broker_data_plane::Client;
use crate::kafka_harness::{ClusterRequest, Emulator};

/// Assert the HOST of a published pair is an address this emulator is reached at: an address
/// LITERAL of the interface the core binds its listeners on, carrying no name for a client to
/// resolve.
fn assert_the_host_is_an_own_address(host: &str, case: &str) {
    // An IPv6 literal keeps the brackets its own colons live in, which are no part of the
    // address itself.
    let parsed = host
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .unwrap_or_else(|_| {
            panic!(
                "case {case:?}: expected the address the core bound the method's socket at, got \
                 the host {host:?}"
            )
        });
    assert!(
        parsed.is_loopback(),
        "case {case:?}: expected an address of the interface this emulator answers on, got \
         {host:?}"
    );
    // And no name at all: a name under the zone this service composes its own names in is
    // answered by the DNS of the cluster's VPC and by nothing a client outside it holds.
    assert!(
        !host.to_ascii_lowercase().ends_with(&format!(
            ".{}",
            ::service_common::data_plane_addressing::LOOPBACK_ZONE
        )),
        "case {case:?}: expected an address rather than a name to resolve, got {host:?}"
    );
    // The workspace's own reading of the question, asked as every other publisher of a data
    // plane asks it.
    assert!(
        ::service_common::data_plane_addressing::names_the_loopback_interface(host),
        "case {case:?}: expected a host this emulator is reached at, got {host:?}"
    );
    assert!(
        !::service_common::data_plane_addressing::addresses_an_aws_endpoint(host),
        "case {case:?}: a published host must name no endpoint of AWS's own, got {host:?}"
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
            // the pairs of one method coincide at its one address, so each distinct one is
            // dialled once and every one of them is.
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
            1,
            "case {case:?}: every published pair names the one address this emulator answers \
             at, got {hosts:?}"
        );
    }
    assert!(
        dialled >= rows.len(),
        "every row must have published an address to dial, got {dialled} across {} rows",
        rows.len()
    );
}
