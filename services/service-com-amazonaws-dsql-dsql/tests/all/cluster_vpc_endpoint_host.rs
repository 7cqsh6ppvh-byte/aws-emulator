// SPDX-License-Identifier: CC0-1.0

//! The `clusterVpcEndpoint` of `GetVpcEndpointServiceName`, end to end over the wire.
//!
//! The RULE under test: the VPC connection endpoint a read reports is a per-cluster DNS
//! HOST, composed from the cluster the request's `@httpLabel` `identifier` names and that
//! cluster's stored endpoint-service suffix — the cluster's identifier as the leading
//! label, a `dsql-` label carrying the same suffix the SAME reply names the endpoint
//! service by, the cluster's Region, and the zone this emulator announces its own names in
//! — and never the address this process happens to be reached at.
//!
//! The sibling suite `tests/all/vpc_endpoint_service_name.rs` asserts the operation's whole
//! contract at the one base the harness serves by default. What these cases add is the
//! independence of the reported host from WHERE this emulator answers: the rows span the
//! bases it can be served at, including the bare loopback literal a bind address is written
//! in, so a host read off the server's own address instead of off the addressed cluster
//! fails here rather than only when the emulator is served somewhere unusual. The crate's
//! own unit table in `src/state/cluster_addressing.rs` asserts the composition of that host
//! directly; what these rows add is the same set of bases driven THROUGH the operation —
//! route, label binding, handler and serializer — so the two cannot drift apart unnoticed.
//!
//! Every call goes the whole way round — `MultiServiceRouter::dispatch` with a
//! signed-looking restJson1 request — through the `Dsql` harness in `tests/all/harness.rs`,
//! so the route, the `@httpLabel` binding, the boundary constraint check and the handler all
//! run the way a client runs them.

use std::net::IpAddr;

use serde_json::json;

use crate::harness::{
    is_cluster_id, is_cluster_vpc_endpoint, reported_endpoint_service_suffix, Dsql,
};

/// How this emulator's own address decides the zone it may announce a name of its own in.
/// Hand-written from `service_common::data_plane_addressing::announced_zone_of_authority`'s
/// published rule: the served host's own name, or the zone RFC 6761 reserves for the
/// loopback interface (`service_common::data_plane_addressing::LOOPBACK_ZONE`) when that
/// host is an IP ADDRESS (which names no zone), names no host at all, or is one Amazon Web
/// Services publishes its own endpoints at.
///
/// The columns are the case, the base this emulator is served at, the host it therefore
/// announces its own data plane at, and the zone it announces a name of its own under. The
/// rows span the
/// forms that base takes: a loopback literal with a port (the form a bind address is
/// written in, and the value this member was once reported as), the loopback NAME with
/// another port, a dotted name with a port, a single-label name with no port, a routable
/// address, a bracketed IPv6 literal (a host no `^[a-zA-Z0-9.-]+$` member can carry), the
/// base of an emulator served on no port at all, and a base in a zone Amazon Web Services
/// serves.
const SERVED_BASES: &[(&str, &str, &str, &str)] = &[
    ("a loopback literal", "https://127.0.0.1:9297", "127.0.0.1", "localhost"),
    ("the loopback name", "https://localhost:39355", "localhost", "localhost"),
    ("a dotted name", "https://emulator.test:39355", "emulator.test", "emulator.test"),
    ("a single-label name", "https://emulator-host", "emulator-host", "emulator-host"),
    ("a routable address", "https://198.51.100.7:8443", "198.51.100.7", "localhost"),
    ("a bracketed IPv6 literal", "https://[::1]:8443", "localhost", "localhost"),
    (
        "an emulator served on no port",
        ::smithy_server_runtime::UNSERVED_URL_BASE,
        "localhost",
        "localhost",
    ),
    (
        "a base in a zone Amazon Web Services serves",
        "https://dsql.us-west-2.on.aws",
        "localhost",
        "localhost",
    ),
];

/// The Regions the rule is exercised in: the ids differ in length, in their number of
/// hyphens and in their prefix, so the Region label is read from the cluster rather than
/// assumed.
const REGIONS: &[&str] = &["us-east-1", "eu-west-1", "ap-southeast-2", "us-gov-west-1"];

/// RULE: the reported VPC connection endpoint is the addressed CLUSTER's own host —
/// `{identifier}.dsql-{that cluster's endpoint-service suffix}.{the cluster's
/// Region}.{this emulator's zone}` — whatever address this emulator is served at, so it is
/// never the host this process answers on and never the bare address a bind host is written
/// in.
#[tokio::test]
async fn the_vpc_host_is_the_clusters_own_name_at_every_base_this_emulator_is_served_at() {
    for &(base_case, base, announced, zone) in SERVED_BASES {
        // Two Regions per base: the host's Region label follows the CLUSTER, while the zone
        // behind it follows where this process answers.
        for region in ["us-east-1", "eu-west-1"] {
            let case = format!("{base_case} ({base}) in {region}");
            let dsql = Dsql::served_at(region, base);

            // Two clusters per case: a host built from the server's address would be the
            // same value for both, while a host built from the addressed cluster is not.
            let mut hosts: Vec<(String, String)> = Vec::new();
            for which in ["the first cluster", "the second cluster"] {
                let created = dsql.create(json!({"deletionProtectionEnabled": false})).await;
                assert_eq!(
                    created.status, 200,
                    "case {case:?} / {which}: CreateCluster must answer 200, got {} {:?}",
                    created.status, created.body
                );
                let identifier = created.str("identifier");
                assert!(
                    is_cluster_id(&identifier),
                    "case {case:?} / {which}: CreateCluster must mint a ClusterId, got \
                     {identifier:?}"
                );

                let answered = dsql
                    .call(
                        "GET",
                        &format!("/clusters/{identifier}/vpc-endpoint-service-name"),
                        None,
                    )
                    .await;
                assert_eq!(
                    answered.status, 200,
                    "case {case:?} / {which}: GetVpcEndpointServiceName must answer 200, got \
                     {} {:?}",
                    answered.status, answered.body
                );

                let service_name = answered.str("serviceName");
                let suffix = reported_endpoint_service_suffix(&service_name);
                let host = answered.str("clusterVpcEndpoint");
                let want = format!("{identifier}.dsql-{suffix}.{region}.{zone}");
                assert_eq!(
                    host, want,
                    "case {case:?} / {which}: clusterVpcEndpoint must be {want:?}, got \
                     {host:?}"
                );
                assert!(
                    is_cluster_vpc_endpoint(&host),
                    "case {case:?} / {which}: clusterVpcEndpoint must satisfy \
                     ^[a-zA-Z0-9.-]+$, got {host:?}"
                );
                assert!(
                    host.parse::<IpAddr>().is_err(),
                    "case {case:?} / {which}: clusterVpcEndpoint must be a DNS host and not \
                     an address literal, got {host:?}"
                );
                assert_ne!(
                    host, announced,
                    "case {case:?} / {which}: clusterVpcEndpoint must not be the host this \
                     emulator answers on, got {host:?}"
                );
                // The round trip: the cluster's own data-plane endpoint is where this
                // process answers, and the VPC access path is a name of the cluster's.
                let read_back = dsql.get(&identifier).await;
                assert_eq!(
                    read_back.str("identifier"),
                    identifier,
                    "case {case:?} / {which}: GetCluster must report the cluster the reply is \
                     about, got {:?}",
                    read_back.str("identifier")
                );
                assert_eq!(
                    read_back.str("endpoint"),
                    announced,
                    "case {case:?} / {which}: the cluster's data-plane endpoint must be the \
                     host this emulator answers on, got {:?}",
                    read_back.str("endpoint")
                );
                assert_ne!(
                    host,
                    read_back.str("endpoint"),
                    "case {case:?} / {which}: the VPC access path has a host of its own, not \
                     the cluster's data-plane endpoint {:?}",
                    read_back.str("endpoint")
                );
                hosts.push((identifier, host));
            }

            let [(first_id, first_host), (second_id, second_host)] = &hosts[..] else {
                unreachable!("case {case:?}: two clusters were read")
            };
            assert_ne!(
                first_host, second_host,
                "case {case:?}: two clusters ({first_id:?}, {second_id:?}) must be fronted at \
                 distinct VPC hosts, both got {first_host:?}"
            );
        }
    }
}

/// RULE: the two members of ONE reply name ONE endpoint service — the `dsql-` label of the
/// host carries the same suffix the `serviceName` beside it is qualified by — and the host's
/// leading label is the identifier the request addressed, verbatim.
#[tokio::test]
async fn the_vpc_hosts_dsql_label_is_the_suffix_the_same_reply_names_the_service_by() {
    for region in REGIONS {
        let dsql = Dsql::in_region(region);
        for which in ["the first cluster", "the second cluster", "the third cluster"] {
            let case = format!("{which} in {region}");
            let created = dsql.create(json!({"deletionProtectionEnabled": false})).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: CreateCluster must answer 200, got {} {:?}",
                created.status, created.body
            );
            let identifier = created.str("identifier");

            let answered = dsql
                .call(
                    "GET",
                    &format!("/clusters/{identifier}/vpc-endpoint-service-name"),
                    None,
                )
                .await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: GetVpcEndpointServiceName must answer 200, got {} {:?}",
                answered.status, answered.body
            );

            let service_name = answered.str("serviceName");
            let suffix = reported_endpoint_service_suffix(&service_name);
            assert!(
                !suffix.is_empty(),
                "case {case:?}: serviceName must name the endpoint service by a suffix, got \
                 {service_name:?}"
            );
            assert_eq!(
                service_name,
                format!("com.amazonaws.{region}.dsql-{suffix}"),
                "case {case:?}: serviceName must be this cluster's endpoint service in its \
                 own Region, got {service_name:?}"
            );

            let host = answered.str("clusterVpcEndpoint");
            let mut labels = host.split('.');
            let cluster_label = labels.next().unwrap_or_default();
            let service_label = labels.next().unwrap_or_default();
            let tail = labels.collect::<Vec<_>>().join(".");
            assert_eq!(
                cluster_label, identifier,
                "case {case:?}: the host's leading label must be the addressed identifier \
                 {identifier:?}, got {cluster_label:?} in {host:?}"
            );
            assert_eq!(
                service_label,
                format!("dsql-{suffix}"),
                "case {case:?}: the host's service label must carry the suffix the reply's \
                 serviceName names the endpoint service by (dsql-{suffix}), got \
                 {service_label:?} in {host:?}"
            );
            assert!(
                tail.starts_with(&format!("{region}.")),
                "case {case:?}: the labels behind the endpoint service must begin with the \
                 cluster's Region {region:?}, got {tail:?} in {host:?}"
            );

            // An invariant of a name rather than of a call: a second read of one cluster
            // reports the same host and the same service.
            let again = dsql
                .call(
                    "GET",
                    &format!("/clusters/{identifier}/vpc-endpoint-service-name"),
                    None,
                )
                .await;
            for member in ["serviceName", "clusterVpcEndpoint"] {
                assert_eq!(
                    answered.str(member),
                    again.str(member),
                    "case {case:?}: two reads of one cluster must report one {member}, got \
                     {:?} then {:?}",
                    answered.str(member),
                    again.str(member)
                );
            }
        }
    }
}
