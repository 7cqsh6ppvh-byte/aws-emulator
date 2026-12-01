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
//! WHICH clusters publish a name composed here: the clusters this emulator serves NO data
//! plane for. An endpoint member a client DIALS also has to lead back to the plane answering
//! the session, and the only addresses that reach this process are the ones the core bound its
//! listeners on — so a cluster whose engine wire this emulator serves on a listener of its own
//! ([`super::data_plane::cluster_endpoint`]), one whose DOCUMENT wire it serves
//! ([`super::document_plane`]) and one whose plane it serves as an AWS API at its own front
//! door ([`super::engine_data_plane_is_an_api`]) publish the address that plane is ANSWERED at
//! ([`super::DbClusterRecord::endpoint`]), never a name announced beneath it. A cluster with no
//! local plane has no such address, and keeps the endpoint domain of the control plane that owns
//! its engine ([`cluster_endpoint_suffix`]): the name AWS publishes for it.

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
/// under. A name is composed only for a cluster this emulator serves no plane for, so this
/// domain is the whole suffix: there is no local plane for such a cluster to lead a client to,
/// and a cluster that HAS one publishes the address that plane is answered at rather than a name
/// ([`super::DbClusterRecord::endpoint`]).
#[must_use]
pub fn cluster_endpoint_suffix(engine_domain: &str) -> String {
    engine_domain.to_string()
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

    /// RULE: the suffix a cluster's endpoint names share is the endpoint domain of the control
    /// plane that owns its engine — the domain AWS publishes that cluster's endpoints under —
    /// because a name is composed only for a cluster this emulator serves no data plane for; a
    /// cluster it serves one for publishes the address that plane is answered at instead
    /// ([`super::DbClusterRecord::endpoint`], asserted end to end in
    /// `tests/all/cluster_endpoint_is_an_own_address.rs`).
    #[test]
    fn an_unserved_clusters_suffix_is_its_control_planes_endpoint_domain() {
        // The rows span what the composition generalises over: the endpoint domain of each
        // control plane an engine `CreateDBCluster` accepts belongs to.
        let rows: &[(&str, &str)] = &[
            ("the relational control plane", "rds.amazonaws.com"),
            ("another control plane's domain", "docdb.amazonaws.com"),
            ("the graph control plane's domain", "neptune.amazonaws.com"),
        ];
        for (case, domain) in rows {
            let suffix = cluster_endpoint_suffix(domain);
            assert_eq!(
                &suffix, domain,
                "case {case:?}: expected the suffix {domain:?}, got {suffix:?}"
            );
            // And such a name is one AWS itself publishes, which is the point of keeping it:
            // this emulator answers no plane for the cluster that carries it.
            let name = cluster_endpoint_host(
                "emu-suffix",
                CLUSTER_READER_LABEL,
                "abcdefghijkl",
                "us-west-2",
                &suffix,
            );
            assert!(
                ::service_common::data_plane_addressing::addresses_an_aws_endpoint(&name),
                "case {case:?}: expected a name in the zone AWS publishes the endpoint in, got \
                 {name:?}"
            );
        }
    }
}
