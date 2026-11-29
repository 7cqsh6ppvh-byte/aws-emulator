// SPDX-License-Identifier: CC0-1.0

//! Whether the address a cluster ADVERTISES is one the responder that advertised it serves:
//! every published pair is handed to a stock resolver, exactly as written, and must come back
//! as an address this process is accepting on.
//!
//! RULE under test: an address a service returns for a caller to connect to names the
//! `host:port` THIS emulator accepts that protocol on — the interface the core bound the
//! socket on — so the HOST a published pair carries resolves, through the resolver any client
//! uses, to that interface, and the port it names is answered by a broker of this emulator. A
//! name composed under a zone this process does not serve fails that question however closely
//! it is shaped like the service's own naming: a client hands the pair to its resolver and
//! then to its socket, so an address leading anywhere but back here is unusable wherever it is
//! returned.
//!
//! What this adds to the suites beside it: `bootstrap_addresses_dialled_as_published` resolves
//! a published pair through the register of the planes this emulator serves in process, and
//! `bootstrap_endpoints_are_served_here` dials the port of each pair — neither asks the
//! RESOLVER about the host as published, which is the first thing a client does with it.
//!
//! The rows differ along what the rule generalises over: the kind of cluster (MSK Serverless
//! and provisioned), the number of broker nodes behind an address (one, two, three), and which
//! access-method families the cluster publishes — in the clear, over TLS, over each SASL
//! mechanism, and the public, multi-VPC and dual-stack siblings of those.
//!
//! Driven end to end over the same `MultiServiceRouter` the emulator serves from (the shared
//! harness in `tests/all/kafka_harness.rs`), and the session on each published address is
//! opened with this crate's one shared Kafka client (`tests/all/broker_data_plane.rs`).

use std::collections::BTreeSet;

use tokio::net::lookup_host;

use crate::bootstrap_broker_cardinality::{published, split};
use crate::bootstrap_endpoints_are_served_here::encrypted;
use crate::broker_data_plane::Client;
use crate::kafka_harness::{ClusterRequest, Emulator};

/// Assert the pair `address`, taken VERBATIM as the control plane published it, names a host
/// that resolves to an address this process is accepting on, and that a broker of this
/// emulator answers there.
async fn assert_the_published_pair_is_served_here(address: &str, member: &str, case: &str) {
    let (host, port) = split(address, case);
    assert!(
        port > 0,
        "case {case:?}: expected the port the broker answers on, got {address:?}"
    );
    // Asked before anything is resolved, through the workspace's one reading of the question:
    // the host has to be this emulator's own interface, so nothing below leaves this machine
    // however the answer was composed.
    assert!(
        ::service_common::data_plane_addressing::names_the_loopback_interface(&host),
        "case {case:?}: expected a host this emulator is reached at, got {address:?}"
    );
    // The RESOLVER next, on the pair as published: a client resolves the host it was handed
    // before it opens anything, so a host nothing resolves — or one that resolves away from
    // this process — is an address nothing serves.
    let resolved: Vec<std::net::SocketAddr> = lookup_host(address)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the published address {address:?} must resolve the way a client \
                 resolves it, got {error}"
            )
        })
        .collect();
    assert!(
        !resolved.is_empty(),
        "case {case:?}: the published address {address:?} must resolve to an address a client \
         can dial"
    );
    for socket in &resolved {
        assert!(
            socket.ip().is_loopback(),
            "case {case:?}: expected {address:?} to resolve to the interface this emulator is \
             accepting on, got {socket}"
        );
        assert_eq!(
            socket.port(),
            port,
            "case {case:?}: expected {address:?} to resolve to the port it names, got {socket}"
        );
    }
    // And a broker of this emulator answers there: the shared client opens the session on the
    // published pair, over the wire that access method is served on, and completes the first
    // call every Kafka client makes.
    let mut client = match encrypted(member) {
        true => Client::tls(case, address).await,
        false => Client::plaintext(case, address).await,
    };
    let negotiated = client.api_versions(case).await;
    assert_eq!(
        negotiated.error_code, 0,
        "case {case:?}: the broker behind {address:?} must negotiate ApiVersions, got error {}",
        negotiated.error_code
    );
    assert!(
        !negotiated.api_keys.is_empty(),
        "case {case:?}: the broker behind {address:?} must advertise the APIs it serves"
    );
}

/// One row: the cluster to stand up, the name it carries, and whether it is created through
/// the serverless body.
struct Row {
    case: &'static str,
    name: &'static str,
    serverless: bool,
    created: ClusterRequest,
    /// One member the row is known to publish, which is what the wait below looks for.
    awaited: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // MSK Serverless admits its clients through one access path — SASL/IAM over TLS —
            // so it publishes one address.
            case: "an MSK Serverless cluster authenticating with IAM",
            name: "resolved-serverless",
            serverless: true,
            created: ClusterRequest::named("resolved-serverless"),
            awaited: "bootstrapBrokerStringSaslIam",
        },
        Row {
            case: "one broker node reached in the clear and over TLS",
            name: "resolved-one-unauthenticated",
            serverless: false,
            created: ClusterRequest {
                client_broker: Some("TLS_PLAINTEXT"),
                unauthenticated: Some(true),
                brokers: 1,
                subnets: vec!["subnet-a"],
                ..ClusterRequest::named("resolved-one-unauthenticated")
            },
            awaited: "bootstrapBrokerString",
        },
        Row {
            case: "two broker nodes reached over both SASL mechanisms",
            name: "resolved-two-sasl",
            serverless: false,
            created: ClusterRequest {
                client_broker: Some("TLS"),
                sasl_scram: Some(true),
                sasl_iam: Some(true),
                brokers: 2,
                subnets: vec!["subnet-a", "subnet-b"],
                ..ClusterRequest::named("resolved-two-sasl")
            },
            awaited: "bootstrapBrokerStringSaslScram",
        },
        Row {
            // Every remaining member family: the public and multi-VPC siblings of a scheme are
            // access methods of their own, and a dual-stack cluster offers each method it
            // publishes over both network layers.
            case: "three broker nodes published publicly, over multi-VPC and on both layers",
            name: "resolved-three-public-dual",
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
                ..ClusterRequest::named("resolved-three-public-dual")
            },
            awaited: "bootstrapBrokerStringPublicSaslIam",
        },
    ]
}

/// RULE: every pair of every bootstrap member a cluster publishes resolves — as a client
/// resolves it — to the interface this emulator is accepting on, at the port it names, and a
/// broker of this emulator answers there.
#[tokio::test]
async fn every_published_bootstrap_pair_resolves_and_is_answered_here() {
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

    let mut probed = 0usize;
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
        for (member, pairs) in &members {
            assert!(
                !pairs.is_empty(),
                "case {case:?}: the member {member} must carry a hostname:port pair"
            );
            // The pairs of one member coincide where the cluster's nodes share that method's
            // socket, so each DISTINCT pair is asked about once and every one of them is.
            let distinct: BTreeSet<&String> = pairs.iter().collect();
            for address in distinct {
                let probe = format!("{case} / {member} / {address}");
                assert_the_published_pair_is_served_here(address, member, &probe).await;
                probed += 1;
            }
        }
    }
    assert!(
        probed >= rows.len(),
        "every row must have published an address to probe, got {probed} across {} rows",
        rows.len()
    );
}
