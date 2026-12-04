// SPDX-License-Identifier: CC0-1.0

//! THE HOP: placing the elastic network interfaces a cluster's BROKER NODES answer on, in the
//! service that OWNS network interfaces.
//!
//! `BrokerNodeGroupInfo$ClientSubnets` is "the list of subnets to connect to in the client virtual
//! private cloud (VPC). AWS creates elastic network interfaces inside these subnets"
//! (`smithy_query(query="shape",shape="BrokerNodeGroupInfo")`): a broker node is ON the account's
//! network, holding an address of the subnet it was placed in, and that address is what
//! `ListNodes` reports under `BrokerNodeInfo$ClientVpcIpAddress` beside the interface's id in
//! `BrokerNodeInfo$AttachedENIId` — and what the DNS of that VPC answers the node's own name with
//! ([`super::vpc_broker_names`]).
//!
//! A network interface is not a resource of this service: it is Amazon EC2's. So each one is
//! CREATED THERE, over the same in-process callback the subnets of the placement are resolved
//! through ([`super::network`], whose client builder this module shares) — an interface this
//! service only named would hold no address of the account's network, answer no
//! `DescribeNetworkInterfaces`, and give the cluster's names nothing to resolve to.
//!
//! What a create places is ONE interface per broker node, in that node's own client subnet
//! ([`provision_broker_interfaces`]), carrying the security groups the cluster was created with —
//! as many of them as this service lets one placement name
//! ([`super::network::MAX_ATTACHED_SECURITY_GROUPS`]), since the list is the request's and is
//! carried on every one of those per-node requests — and naming the cluster in its description. The ADDRESS each one holds is the OWNER's to assign
//! out of the subnet's range — "if you don't specify an IPv4 address, Amazon EC2 selects one for
//! you from the subnet's IPv4 CIDR range"
//! (`CreateNetworkInterfaceRequest$PrivateIpAddress`) — and the create reads it back off the
//! answer, so the address this service reports is one that subnet really has free and two clusters
//! placed in one subnet are given two different ones.
//!
//! The VPC those subnets sit in is read off the same answer and recorded on the cluster
//! ([`super::Cluster::client_vpc_id`]): it is the VPC the cluster's broker names are answered
//! inside, and a placement EC2 could not resolve leaves the cluster with no VPC recorded rather
//! than with one this service chose.
//!
//! Interfaces placed FOR a cluster's brokers live exactly as long as the cluster does, so the
//! delete that takes the cluster away releases them again ([`release_broker_interfaces`]) — in the
//! same owner, over the same hop — which is what lets the caller take its own subnets and VPC away
//! afterwards.
//!
//! Called with this service's store RELEASED, so no guard is held across the hops. A hop that
//! could not be made is evidence of nothing and gates no create: the cluster keeps the placement
//! the request named and simply holds no interface in that subnet.

use super::network::{callback_client, peer_endpoint};
use super::InterfacePlacement;

/// The description the network interface of a broker node carries: a sentence naming the service
/// that created it and the cluster whose broker answers on it.
///
/// Carries the cluster's own name, which is what a client reconciling a cluster against the owner
/// of network interfaces recognises its interfaces by. The name is CALLER-SUPPLIED and goes into
/// a value another service stores, so it is the stored cluster's name as this service holds it and
/// nothing else.
#[must_use]
pub fn broker_interface_description(cluster_name: &str, broker_id: i32) -> String {
    format!("AWS created network interface for broker {broker_id} of cluster {cluster_name}")
}

/// What Amazon EC2 answered for ONE broker node's placement: the node it was asked about, and
/// the interface it created for it — `None` for a node it answered nothing for, which is a
/// placement that was asked for and is not available.
struct Placed {
    /// The broker node the placement was asked about.
    broker_id: i32,
    /// The interface EC2 minted: its own id, the address it assigned out of the subnet's range
    /// and the VPC it reports the interface in, each as EC2 answered it.
    interface: Option<PlacedInterface>,
}

/// The interface Amazon EC2 created for one broker node, as it reported it.
struct PlacedInterface {
    /// `NetworkInterface$NetworkInterfaceId`, the id the teardown releases.
    interface_id: String,
    /// `NetworkInterface$PrivateIpAddress`, and `None` for an interface EC2 reports none for.
    address: Option<String>,
    /// `NetworkInterface$VpcId`: the VPC the cluster's client subnets are in, which is the VPC
    /// its broker names are answered inside.
    vpc_id: Option<String>,
}

/// Place the network interfaces the brokers of the cluster `cluster_arn` answer on, and record
/// what Amazon EC2 answered: the interface id and the address it assigned each one, and the VPC it
/// reported the cluster's client subnets in.
///
/// ONE interface per broker node the cluster holds that has none yet, in the subnet that node was
/// placed in — the rotation through `ClientSubnets` the record already carries — so a cluster's
/// nodes sit across the subnets its create named. The cluster's own `SecurityGroups` are attached
/// to each of them, so the groups the caller named really govern the cluster's traffic; an
/// interface created without one gets the VPC's default group, as EC2 does for any interface whose
/// create names none.
///
/// IDEMPOTENT, and cheap for a cluster whose nodes are all placed: a node this service has already
/// placed an interface for is left alone and nothing is asked of EC2 at all when none is left to
/// place. So the create's own call places the cluster's whole broker set, and a node the cluster
/// GREW into later ([`super::Cluster::apply_broker_count_change`], applied when the clock owes the
/// broker-count change) is placed by the next call that materialises that change.
///
/// Nothing is refused here and nothing is invented: a cluster this registry no longer holds, an
/// emulator with no EC2 to ask and a read EC2 could not answer all leave the record exactly as the
/// create laid it out.
pub async fn provision_broker_interfaces<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    cluster_arn: &str,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    // Everything the hops below need is read under ONE guard, taken and dropped before the first
    // of them: a lock held across an await would make this future non-`Send`.
    let (name, groups, placements) = {
        let store = state.lock();
        let Some(cluster) = store.clusters.get(cluster_arn) else {
            return;
        };
        // Only for a cluster whose brokers are IN SERVICE: the nodes come up when the clock
        // owes the cluster its move out of `CREATING`, and their interfaces are part of that
        // bring-up — so a cluster the service is still provisioning is left exactly as the
        // create laid it out ([`super::cluster_has_broker_nodes`]).
        if !super::cluster_has_broker_nodes(&cluster.state) {
            return;
        }
        let placements: Vec<(i32, String)> = cluster
            .brokers
            .iter()
            .filter(|broker| broker.interface_placement == InterfacePlacement::Unplaced)
            .map(|broker| (broker.id, broker.client_subnet.clone()))
            .collect();
        (
            cluster.name.clone(),
            // The groups the create stored, CLAMPED to the ceiling this service already puts on
            // how many EC2 ids one placement may name
            // ([`super::network::MAX_ATTACHED_SECURITY_GROUPS`]): the list came from the
            // request, and each entry is carried on every one of the per-node requests below,
            // so the work those hops cost is bounded on both factors rather than on the node
            // count alone.
            cluster
                .broker_node_group_info
                .security_groups
                .iter()
                .flatten()
                .take(super::network::MAX_ATTACHED_SECURITY_GROUPS)
                .cloned()
                .collect::<Vec<String>>(),
            placements,
        )
    };
    if placements.is_empty() {
        return;
    }
    let Some(endpoint) = peer_endpoint("ec2", region) else {
        return;
    };
    let client = callback_client!(aws_sdk_ec2, ctx, endpoint, region);
    // What EC2 answered for each node, in node order.
    let mut placed: Vec<Placed> = Vec::new();
    for (broker_id, subnet_id) in &placements {
        if subnet_id.is_empty() {
            placed.push(Placed {
                broker_id: *broker_id,
                interface: None,
            });
            continue;
        }
        let mut request = client
            .create_network_interface()
            .subnet_id(subnet_id)
            .description(broker_interface_description(&name, *broker_id));
        for group_id in &groups {
            request = request.groups(group_id);
        }
        match request.send().await {
            // The identifier EC2 minted, the address it assigned and the VPC it reports the
            // interface in, read off its own answer: this service records the interface the owner
            // of network interfaces holds and never a value of its own.
            Ok(output) => {
                let interface = output.network_interface.and_then(|interface| {
                    Some(PlacedInterface {
                        interface_id: interface.network_interface_id?,
                        address: interface.private_ip_address,
                        vpc_id: interface.vpc_id,
                    })
                });
                placed.push(Placed {
                    broker_id: *broker_id,
                    interface,
                });
            }
            Err(error) => {
                // At `warn`: a cluster whose brokers hold no interface on the caller's network is
                // worth seeing, and this IS why — its broker names then resolve nowhere in the
                // VPC.
                ::tracing::warn!(
                    %region,
                    %cluster_arn,
                    %subnet_id,
                    broker_id,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "the network interface for a cluster's broker could not be created in EC2"
                );
                placed.push(Placed {
                    broker_id: *broker_id,
                    interface: None,
                });
            }
        }
    }
    if placed.is_empty() {
        return;
    }
    let mut store = state.lock();
    let Some(cluster) = store.clusters.get_mut(cluster_arn) else {
        return;
    };
    for answered in placed {
        let Some(broker) = cluster
            .brokers
            .iter_mut()
            .find(|broker| broker.id == answered.broker_id)
        else {
            continue;
        };
        let Some(interface) = answered.interface else {
            // Asked for and not available: recorded as such, so no later read asks the owner
            // about this node again.
            broker.interface_placement = InterfacePlacement::Unavailable;
            continue;
        };
        broker.attached_eni_id = interface.interface_id;
        if let Some(address) = interface.address {
            broker.client_vpc_ip_address = address;
        }
        // What EC2 answered is now what the record holds, so this node really is on the
        // account's network.
        broker.interface_placement = InterfacePlacement::InClientVpc;
        // The VPC is the one EC2 reports the interfaces in, which is the VPC the cluster's own
        // names are answered inside. Every interface of one cluster is in one VPC, because a
        // subnet belongs to exactly one.
        if cluster.client_vpc_id.is_none() {
            cluster.client_vpc_id = interface.vpc_id;
        }
    }
}

/// Release the network interfaces this service placed for a cluster's brokers: delete them in the
/// service that OWNS network interfaces.
///
/// Each interface exists FOR one broker node — nothing else of the account was ever given it — so
/// the delete that takes those nodes away takes their interfaces with them: an interface left
/// behind would go on occupying an address of the caller's subnet and go on blocking the caller's
/// own `DeleteSubnet` with `DependencyViolation`. The identifiers are the ones the create recorded
/// off EC2's own answers, so this deletes the interfaces EC2 minted and never an identifier of
/// this service's own.
///
/// An interface the owner still holds — it could not be asked, or it refused the delete — is
/// logged rather than reported back: the cluster those brokers belonged to is gone by now, so
/// there is no record left to name it and nothing for a caller to reconcile against.
pub async fn release_broker_interfaces(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    interface_ids: &[String],
) {
    if interface_ids.is_empty() {
        return;
    }
    let Some(endpoint) = peer_endpoint("ec2", region) else {
        return;
    };
    let client = callback_client!(aws_sdk_ec2, ctx, endpoint, region);
    for interface_id in interface_ids {
        if let Err(error) = client
            .delete_network_interface()
            .network_interface_id(interface_id)
            .send()
            .await
        {
            // At `warn` for the reason the create's own failure is logged: a cluster torn down
            // with an interface left behind in the caller's subnet is worth seeing.
            ::tracing::warn!(
                %region,
                %interface_id,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "a network interface of a cluster's broker could not be deleted in EC2"
            );
        }
    }
}

impl super::Cluster {
    /// The network interfaces this service placed for this cluster's brokers, as the create
    /// recorded them off Amazon EC2's own answers: what the delete releases again, in node order.
    ///
    /// A node EC2 never answered for keeps the identifier the record was laid out with, which
    /// names no interface anywhere — so only the identifiers EC2 could have minted are released.
    #[must_use]
    pub fn provisioned_broker_interface_ids(&self) -> Vec<String> {
        self.brokers
            .iter()
            .filter(|broker| broker.interface_in_client_vpc())
            .map(|broker| broker.attached_eni_id.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the description a broker's interface carries names this service, the broker node and
    /// the cluster it belongs to, so the owner of network interfaces can be asked which of them
    /// belong to a cluster.
    #[test]
    fn a_broker_interface_names_its_cluster_and_node() {
        // The rows span what the description generalises over: the node ids a cluster lays out
        // and the names a cluster carries.
        let rows: &[(&str, &str, i32)] = &[
            ("the first node", "demo", 1),
            ("the fifteenth node", "demo", 15),
            ("another cluster's node", "orders-prod", 2),
        ];
        for (case, cluster, broker_id) in rows {
            let described = broker_interface_description(cluster, *broker_id);
            assert!(
                described.contains(cluster)
                    && described.contains(&broker_id.to_string())
                    && described.starts_with("AWS created network interface"),
                "case {case:?}: expected a description naming cluster {cluster:?} and broker \
                 {broker_id}, got {described:?}"
            );
        }
    }
}
