// SPDX-License-Identifier: CC0-1.0

//! The names this service's BROKER NODES answer at inside the client VPC, as the components of
//! other crates that resolve a query asked inside that VPC reach them.
//!
//! Amazon MSK publishes a cluster's brokers by NAME — each node's own `b-<id>` label on the one
//! cluster DNS name every node of the cluster shares ([`super::broker_plane::addressing`]) — and
//! inside the VPC the cluster's client subnets sit in those names resolve:
//!
//! * the CLUSTER DNS name answers every broker node of the cluster, one `A` record per node, so a
//!   client that resolves the cluster by name discovers the whole broker set;
//! * a node's OWN name answers exactly that node's address, which is the address Amazon EC2
//!   assigned the interface this service created for it in a client subnet
//!   ([`super::broker_interfaces`]);
//! * a `b-<index>` the cluster does NOT have is a name that does not exist — the zone is the
//!   cluster's own, so every other name under it does not exist either, and there is nothing to
//!   recurse for.
//!
//! Which names those are and which addresses they stand for are this service's records, so this
//! module records that reading in the register the carrying components ask
//! ([`::service_common::vpc_resource_names`]) instead of either side holding a copy of the
//! clusters, the nodes or the addresses. The reading is taken PER QUERY, off the very store this
//! service's own operations write — so a cluster that has just grown a node, or been deleted, is
//! observed by the next query.
//!
//! A cluster is answered for only inside the VPC Amazon EC2 reported its client subnets in
//! ([`super::Cluster::client_vpc_id`]): the same name asked in another VPC is a name nothing of
//! that VPC holds, which is what the real resolver answers for a cluster that is not on its
//! network.
//!
//! LOCK ORDER: the register is asked with no guard of the carrying component held, and this
//! reading takes only this service's own store and releases it before answering.

use ::std::net::Ipv4Addr;
use ::std::sync::Arc;

use ::service_common::vpc_resource_names::{
    InVpcNameAnswer, VpcResourceNameRegister, VpcResourceNames,
};

use super::broker_plane::addressing;
use super::ComAmazonawsKafkaKafkaState;

/// This service's store, as the register asks it about a name.
#[derive(Clone)]
pub struct BrokerNames(::engine::ServiceState<ComAmazonawsKafkaKafkaState>);

/// Written by hand rather than derived: what is diagnosable here is how many clusters the store
/// holds names for, which is read off the store itself.
impl ::std::fmt::Debug for BrokerNames {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("BrokerNames")
            .field("clusters", &self.0.lock().clusters.len())
            .finish()
    }
}

impl VpcResourceNames for BrokerNames {
    fn in_vpc_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
        self.0.lock().broker_name_answer(vpc_id, name)
    }
}

/// Record this service as what answers its clusters' broker names inside the engine's VPCs, which
/// the service does when it is mounted on one ([`crate::service::EmulatedService::new`]).
///
/// A component of ANOTHER crate that resolves a query asked inside a VPC — the DNS server of the
/// VPC a running function is attached to — then reads the names and the addresses out of that
/// register instead of holding a copy of them.
pub fn register_as_the_vpc_broker_names<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(register), Some(state)) = (
        VpcResourceNameRegister::of(engine),
        super::service_state(engine),
    ) {
        register.registering(super::broker_plane::SIGNING_NAME, Arc::new(BrokerNames(state)));
    }
}

impl ComAmazonawsKafkaKafkaState {
    /// What this service answers for `name` asked inside the VPC `vpc_id`, and `None` for a name
    /// under no cluster's own DNS name — a name nothing of this service's is known by.
    ///
    /// The cluster is the one whose DNS name the asked name sits under, and it answers only
    /// inside the VPC its client subnets were resolved in; a cluster holding no broker node of
    /// its own (MSK Serverless provisions them itself) names nothing in any VPC.
    #[must_use]
    pub fn broker_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
        let asked = name.trim().trim_end_matches('.').to_ascii_lowercase();
        if asked.is_empty() || vpc_id.is_empty() {
            return None;
        }
        for cluster in self.clusters.values() {
            if cluster.client_vpc_id.as_deref() != Some(vpc_id)
                || cluster.cluster_dns_name.is_empty()
                || cluster.brokers.is_empty()
            {
                continue;
            }
            // The name the whole set shares answers every node of it, in node-id order.
            if asked == cluster.cluster_dns_name {
                return Some(InVpcNameAnswer::Addresses(broker_addresses(
                    cluster.brokers.iter(),
                )));
            }
            let Some(label) = asked
                .strip_suffix(&cluster.cluster_dns_name)
                .and_then(|label| label.strip_suffix('.'))
            else {
                continue;
            };
            // The cluster's own name is the ZONE, so this service answers for every name under
            // it: a node's `b-<id>` label is the one label it holds anything at, and every other
            // name under the zone — another naming, or a name deeper than one label — is one the
            // zone establishes does not exist rather than one to recurse for.
            let node = (!label.contains('.'))
                .then(|| addressing::broker_id_of_label(label))
                .flatten()
                .and_then(|id| cluster.brokers.iter().find(|broker| broker.id == id));
            return Some(match node {
                Some(broker) => {
                    InVpcNameAnswer::Addresses(broker_addresses(::std::iter::once(broker)))
                }
                // A name under the cluster's own zone that names no node it holds — a broker
                // index the cluster does not have — is a name that does not exist.
                None => InVpcNameAnswer::Nonexistent,
            });
        }
        None
    }
}

/// The addresses `brokers` hold inside the client VPC, in node-id order: the address Amazon EC2
/// assigned each node's interface, as this service recorded it off EC2's own answer.
///
/// Only a node whose interface EC2 really created contributes one
/// ([`super::BrokerNode::interface_in_client_vpc`]): a node this service could not place holds no
/// address of the account's network, so its name answers with no record rather than with an
/// address nothing in the VPC has.
fn broker_addresses<'a>(
    brokers: impl Iterator<Item = &'a super::BrokerNode>,
) -> Vec<Ipv4Addr> {
    let mut held: Vec<(i32, Ipv4Addr)> = brokers
        .filter(|broker| broker.interface_in_client_vpc())
        .filter_map(|broker| {
            broker
                .client_vpc_ip_address
                .parse::<Ipv4Addr>()
                .ok()
                .map(|address| (broker.id, address))
        })
        .collect();
    held.sort_by_key(|(id, _)| *id);
    held.into_iter().map(|(_, address)| address).collect()
}
