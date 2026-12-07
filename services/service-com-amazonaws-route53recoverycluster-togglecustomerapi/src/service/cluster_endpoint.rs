// SPDX-License-Identifier: CC0-1.0

//! WHICH cluster's endpoint a request reached this API at, read from the request's own
//! address before any store is consulted.
//!
//! This is the CLUSTER (data) plane of Route 53 ARC, and a client reaches it at an endpoint
//! of ONE cluster: "You access one of the endpoints for the cluster to get or update the
//! routing control state", and "you must specify Regional endpoints when you work with API
//! cluster operations" — there is no endpoint of this API that stands for the account
//! (`smithy_query(query="doc",shape="ListRoutingControls",model_path="services/service-com-amazonaws-route53recoverycluster-togglecustomerapi/smithy-model/com-amazonaws-route53recoverycluster-togglecustomerapi.json")`).
//! So which cluster a request is ABOUT is a property of where it was sent, which is why an
//! unfiltered listing "lists all the routing controls in the cluster" rather than the
//! account's.
//!
//! The address a cluster publishes for this plane is the control plane's to mint
//! (`Cluster$ClusterEndpoints`), and it names the cluster in its PATH, because every
//! address this emulator can be dialled at is the one host it answers on. So the FORM is
//! read back through the publisher's own reading
//! (`recovery_control_config::state::cluster_addressed_by_path`) rather than restated here:
//! an address this emulator did not publish for a cluster names none, and the two halves
//! cannot drift apart.
//!
//! A request that names no cluster was addressed to this emulator's own endpoint rather
//! than to a cluster's, so there is no cluster to hold it to: it is served the whole
//! account, which is the only answer an address that identifies no cluster can have.

/// The control plane that publishes every cluster endpoint this API answers at.
use service_com_amazonaws_route53recoverycontrolconfig_route53recoverycontrolconfig as recovery_control_config;

/// The cluster whose endpoint a request was addressed to: the cluster's own id, as the
/// published address carries it.
///
/// Held as the ID rather than as an ARN because that is what the address states, and
/// because it answers the question every caller of it has — whether a resource is hosted
/// on the cluster this request reached ([`AddressedCluster::hosts`]) — for a cluster the
/// control plane has since deleted as well as for one it still holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressedCluster<'a> {
    /// The cluster id the dialled address names.
    id: &'a str,
}

impl<'a> AddressedCluster<'a> {
    /// The cluster the request's own address names, or `None` for a request that reached
    /// this emulator's endpoint without naming one.
    #[must_use]
    pub fn of(parts: &'a ::http::request::Parts) -> Option<Self> {
        recovery_control_config::state::cluster_addressed_by_path(parts.uri.path())
            .map(|id| Self { id })
    }

    /// Whether `cluster_arn` names the cluster this request was addressed to — the test a
    /// resource of the control plane's registry is held to before this endpoint reports it.
    #[must_use]
    pub fn hosts(self, cluster_arn: &str) -> bool {
        recovery_control_config::state::resource_id(cluster_arn) == self.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request `Parts` addressed at `uri`, which is all this reading looks at.
    fn addressed(uri: &str) -> ::http::request::Parts {
        ::http::Request::builder()
            .method("POST")
            .uri(uri)
            .body(())
            .expect("a valid request")
            .into_parts()
            .0
    }

    /// RULE: a request addressed at the address a cluster publishes names that cluster, and
    /// one addressed anywhere else names none.
    ///
    /// The rows span what the reading generalises over: the published address itself, that
    /// address with the trailing slash an SDK sends and with a path appended under it, the
    /// emulator's own endpoint, another plane under the same reserved namespace, and a
    /// truncated address that names no cluster at all.
    #[test]
    fn only_a_clusters_own_published_address_names_it() {
        let cluster = "arn:aws:route53-recovery-control::000000000000:cluster/abcd-1234";
        let published = recovery_control_config::state::cluster_endpoint_path(cluster);
        let other = recovery_control_config::state::cluster_endpoint_path(
            "arn:aws:route53-recovery-control::000000000000:cluster/efgh-5678",
        );
        let rows: &[(&str, String, Option<&str>)] = &[
            ("the published address", published.clone(), Some("abcd-1234")),
            (
                "the published address with the trailing slash an SDK sends",
                format!("{published}/"),
                Some("abcd-1234"),
            ),
            (
                "a path under the published address",
                format!("{published}/anything"),
                Some("abcd-1234"),
            ),
            ("another cluster's address", other, Some("efgh-5678")),
            ("this emulator's own endpoint", "/".to_string(), None),
            (
                "another plane under the same namespace",
                "/_aws/elsewhere/abcd-1234".to_string(),
                None,
            ),
            (
                "an address naming no cluster",
                "/_aws/route53-recovery-cluster".to_string(),
                None,
            ),
            ("a modelled control-plane route", "/cluster".to_string(), None),
        ];

        for (case, uri, expected) in rows {
            let parts = addressed(uri);
            let read = AddressedCluster::of(&parts);
            assert_eq!(
                read.map(|addressed| addressed.id),
                *expected,
                "case {case:?}: {uri:?} must name {expected:?}, got {read:?}"
            );
            // What the reading is FOR: whether a resource of that cluster is served here.
            if read.is_some() {
                assert!(
                    read.is_some_and(|addressed| addressed.hosts(cluster)) == (*expected == Some("abcd-1234")),
                    "case {case:?}: the addressed cluster must host exactly the resources \
                     of the cluster its address names, got {read:?}"
                );
            }
        }
    }
}
