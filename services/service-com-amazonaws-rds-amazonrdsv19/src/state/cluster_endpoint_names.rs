// SPDX-License-Identifier: CC0-1.0

//! The DNS HOST NAMES a DB cluster MINTS for its endpoints, which is every cluster.
//!
//! `DBCluster$Endpoint` is "the connection endpoint for the primary instance of the DB
//! cluster" and `DBCluster$ReaderEndpoint` "the reader endpoint for the DB cluster … [which]
//! load-balances connections across the Aurora Replicas that are available in a DB cluster"
//! (`smithy_query(query="shape",shape="DBCluster")`). Both are HOSTS and neither carries a
//! port: the cluster has ONE `Port` member, "the port that the database engine is listening
//! on", so `Endpoint` + `Port` and `ReaderEndpoint` + `Port` are the two pairs a client dials.
//!
//! A name composed here is minted by the CLUSTER, from its own identifier and the one
//! server-assigned label it was created with:
//!
//! * `<identifier>.cluster-<label>.<region>.<suffix>` for the writer, and
//! * `<identifier>.cluster-ro-<label>.<region>.<suffix>` for the reader,
//!
//! over ONE suffix both of them share ([`cluster_endpoint_suffix`]). Neither is read off a
//! member instance, so a cluster with no members at all publishes its own pair, and the
//! discriminating `cluster-`/`cluster-ro-` label is the only thing in the response that tells a
//! read path from a write path — what a connection-pool configuration, a DSN builder or a Route
//! 53 record keyed on the cluster's endpoints reads.
//!
//! WHICH clusters publish a name composed here: every cluster whose endpoints front a database
//! plane, because the identifier-derived prefix and the role label are the ONLY thing in the
//! envelope that tells a write path from a read path, and a client, DSN builder or reviewer
//! derives and validates the pair from the cluster's own identifier. What differs between two
//! clusters is the SUFFIX the pair shares ([`cluster_endpoint_suffix`]), never the form of the
//! names: an endpoint member a client DIALS also has to lead back to the plane answering the
//! session, and the only interface that reaches this process is the one the core bound its
//! listeners on — so a cluster whose engine wire this emulator serves on a listener of its own
//! ([`super::data_plane::cluster_endpoint`]), and one whose DOCUMENT wire it serves
//! ([`super::document_plane`]), mint their names in the zone that interface is named in, and a
//! cluster with no local plane at all keeps the endpoint domain of the control plane that owns
//! its engine.
//!
//! The one endpoint composed NOWHERE here is that of a cluster whose data plane this emulator
//! serves as an AWS API at its own front door ([`super::engine_data_plane_is_an_api`] — an
//! Amazon Neptune graph cluster): that plane is an HTTP API claimed by the host a request
//! carries, so the published value is the authority this process answers it at and a name
//! announced beneath it would reach no handler at all
//! ([`super::DbClusterRecord::endpoint`]).

/// The label a cluster's WRITER endpoint carries in front of its server-assigned one:
/// `<identifier>.cluster-<label>.…`, the published form of "the connection endpoint for the
/// primary instance of the DB cluster".
pub const CLUSTER_WRITER_LABEL: &str = "cluster-";

/// The label a cluster's READER endpoint carries in the same position:
/// `<identifier>.cluster-ro-<label>.…`, the one discriminator between the two names a
/// read/write-splitting client reads.
pub const CLUSTER_READER_LABEL: &str = "cluster-ro-";

/// The label a CUSTOM endpoint of a cluster carries in the same position:
/// `<endpoint identifier>.cluster-custom-<label>.…`, the published form of a name a caller
/// created in front of the cluster's data plane.
pub const CLUSTER_CUSTOM_LABEL: &str = "cluster-custom-";

/// One cluster endpoint host name: the cluster's `identifier`, the endpoint's `role` label
/// ([`CLUSTER_WRITER_LABEL`] or [`CLUSTER_READER_LABEL`]) with the cluster's own
/// server-assigned `label` behind it, the `region` the cluster was created in, and the DNS
/// `suffix` both of its endpoints share.
///
/// A HOST and nothing else: no port, no scheme.
#[must_use]
pub fn cluster_endpoint_host(
    identifier: &str,
    role: &str,
    label: &str,
    region: &str,
    suffix: &str,
) -> String {
    format!("{identifier}.{role}{label}.{region}.{suffix}")
}

/// The DNS SUFFIX every endpoint name of ONE cluster shares — what follows
/// `<identifier>.<role><label>.<region>.` in each name [`cluster_endpoint_host`] composes, so
/// the writer, the reader and every custom endpoint of a cluster differ in their role label and
/// in nothing else.
///
/// `engine_domain` is the endpoint domain of the control plane that owns the cluster's engine
/// ([`super::endpoint_domain`]), which is the domain AWS publishes that cluster's endpoints
/// under and what a cluster with no plane of this emulator's keeps: there is no local plane for
/// such a cluster to lead a client to.
///
/// `served_wire_host` is the host this emulator answers the cluster's own database wire on, for
/// a cluster it serves one for. A name handed to a client is one the client RESOLVES and then
/// dials, and the only interface that reaches this process is the one the core bound that
/// listener on, so the domain's own control-plane label is kept and re-anchored in the DNS zone
/// that interface is named in (`service_common::data_plane_addressing`'s one reading of which
/// zone this emulator may announce in, which answers the zone RFC 6761 reserves for the
/// loopback interface whenever the address names no zone of its own). The published name
/// therefore keeps every part a client parses — the identifier, the role label, the
/// server-assigned label, the region and one shared suffix — while resolving to the interface
/// the plane is answered on.
#[must_use]
pub fn cluster_endpoint_suffix(engine_domain: &str, served_wire_host: Option<&str>) -> String {
    let Some(host) = served_wire_host else {
        return engine_domain.to_string();
    };
    format!(
        "{}.{}",
        control_plane_label(engine_domain),
        ::service_common::data_plane_addressing::announced_zone_of_authority(host)
    )
}

/// The label that names the CONTROL PLANE in an endpoint domain — `rds` of
/// `rds.amazonaws.com` — which is the part of the domain that says whose endpoint a name is,
/// as opposed to the zone it is served in.
fn control_plane_label(engine_domain: &str) -> &str {
    ::service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES
        .iter()
        .find_map(|zone| engine_domain.strip_suffix(zone))
        .unwrap_or(engine_domain)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the two names composed here for one cluster differ only in the
    /// `cluster-`/`cluster-ro-` label, are derived from the cluster's own identifier, and
    /// share one suffix.
    #[test]
    fn the_two_endpoint_names_share_a_suffix_and_differ_in_their_role_label() {
        // The rows span what the composition generalises over: the identifier (short, long,
        // hyphenated), the region, and the endpoint domain of each control plane that owns an
        // engine `CreateDBCluster` accepts.
        let rows: &[(&str, &str, &str, &str, &str)] = &[
            ("an Aurora cluster", "sim2real-aur-1757", "abcdefghijkl", "us-west-2", "rds.amazonaws.com"),
            ("a one-label identifier", "db", "mnopqrstuvwx", "us-east-1", "rds.amazonaws.com"),
            ("another control plane's domain", "emu-docdb", "yz0123456789", "eu-central-1", "docdb.amazonaws.com"),
            ("the graph control plane's domain", "emu-neptune", "0123456789ab", "ap-south-1", "neptune.amazonaws.com"),
        ];
        for (case, identifier, label, region, suffix) in rows {
            let writer =
                cluster_endpoint_host(identifier, CLUSTER_WRITER_LABEL, label, region, suffix);
            let reader =
                cluster_endpoint_host(identifier, CLUSTER_READER_LABEL, label, region, suffix);
            assert_ne!(
                writer, reader,
                "case {case:?}: the two endpoints must be distinct, got {writer:?} for both"
            );
            for (which, name, role) in [
                ("writer", &writer, CLUSTER_WRITER_LABEL),
                ("reader", &reader, CLUSTER_READER_LABEL),
            ] {
                let expected_prefix = format!("{identifier}.{role}");
                assert!(
                    name.starts_with(&expected_prefix),
                    "case {case:?}: the {which} endpoint must begin {expected_prefix:?}, got \
                     {name:?}"
                );
                let expected_suffix = format!(".{region}.{suffix}");
                assert!(
                    name.ends_with(&expected_suffix),
                    "case {case:?}: the {which} endpoint must end {expected_suffix:?}, got \
                     {name:?}"
                );
                assert!(
                    !name.contains(':'),
                    "case {case:?}: an endpoint member carries no port, got {name:?}"
                );
            }
        }
    }

    /// RULE: the suffix a cluster's endpoint names share keeps the control plane's own label,
    /// and sits in the zone the interface the emulator answers that cluster's wire on is named
    /// in — never a zone AWS serves — for a cluster this emulator serves a plane for; a cluster
    /// it serves none for keeps the endpoint domain of the control plane that owns its engine.
    #[test]
    fn a_served_clusters_suffix_sits_in_the_zone_its_own_plane_is_reached_in() {
        let loopback = ::service_common::data_plane_addressing::LOOPBACK_ZONE;
        // The rows span what the composition generalises over: the endpoint domain of each
        // control plane an engine of this front door belongs to, and the forms the core reports
        // a listener's host in — the loopback address it binds by default, the IPv6 loopback, a
        // routable address an operator exposed the port on, and the reserved loopback name.
        let rows: &[(&str, &str, Option<&str>, String)] = &[
            (
                "a cluster with no plane of this emulator's",
                "rds.amazonaws.com",
                None,
                "rds.amazonaws.com".to_string(),
            ),
            (
                "a listener on the loopback address",
                "rds.amazonaws.com",
                Some("127.0.0.1"),
                format!("rds.{loopback}"),
            ),
            (
                "a listener on the IPv6 loopback",
                "rds.amazonaws.com",
                Some("[::1]"),
                format!("rds.{loopback}"),
            ),
            (
                "a listener on an address the operator exposed",
                "rds.amazonaws.com",
                Some("198.51.100.7"),
                format!("rds.{loopback}"),
            ),
            (
                "a listener reported by the reserved loopback name",
                "rds.amazonaws.com",
                Some("localhost"),
                format!("rds.{loopback}"),
            ),
            (
                "another control plane's domain",
                "docdb.amazonaws.com",
                Some("127.0.0.1"),
                format!("docdb.{loopback}"),
            ),
            (
                "the graph control plane's domain",
                "neptune.amazonaws.com",
                Some("127.0.0.1"),
                format!("neptune.{loopback}"),
            ),
        ];
        for (case, domain, served, expected) in rows {
            let suffix = cluster_endpoint_suffix(domain, *served);
            assert_eq!(
                &suffix, expected,
                "case {case:?}: expected the suffix {expected:?}, got {suffix:?}"
            );
            // And a served cluster's names lead back HERE rather than into a zone AWS serves.
            if served.is_some() {
                assert!(
                    ::service_common::data_plane_addressing::names_the_loopback_interface(
                        &cluster_endpoint_host(
                            "emu-suffix",
                            CLUSTER_READER_LABEL,
                            "abcdefghijkl",
                            "us-west-2",
                            &suffix,
                        )
                    ),
                    "case {case:?}: a served cluster's name must name the interface its plane \
                     is answered on, got the suffix {suffix:?}"
                );
            }
        }
    }
}
