// SPDX-License-Identifier: CC0-1.0

//! The elastic network interfaces a VPC-access domain's data nodes are reached at, in the
//! inventory Amazon VPC holds.
//!
//! A domain created with `VPCOptions` runs INSIDE the account's VPC: each of its data nodes
//! sits in one of the subnets the request named, holds a private address of that subnet's
//! own range, and is governed by the domain's VPC security groups. That presence is an
//! elastic network interface — one per data node — which the service creates and MANAGES on
//! the account's behalf ([`DOMAIN_INTERFACE_REQUESTER`], which is what
//! `NetworkInterface$RequesterManaged` reports and what makes the interface one nothing but
//! this service may take down), described by [`interface_description`]. So a client doing an
//! address-level diagnosis of its VPC finds the domain with
//! `ec2:DescribeNetworkInterfaces` — by the description that names the domain, by the subnet
//! it sits in, by the security group that guards it, or by the address it holds — and those
//! addresses are what it registers as load-balancer `ip` targets.
//!
//! Those interfaces are not this service's records: they live in the account's EC2
//! inventory, the one `DescribeNetworkInterfaces` answers from, so they are written there
//! rather than kept in a copy of this store that no reader of that inventory can see.
//!
//! RECONCILIATION, not bookkeeping. One pass makes that inventory agree with the data nodes
//! of the VPC-access domains this store holds right now: a node without its interface gets
//! one, an interface whose node is gone (a deleted domain, a smaller cluster, a domain moved
//! out of its VPC) is given back with the address it held, and an interface whose node has
//! moved subnets is replaced by one in the subnet the node sits in now. So every operation
//! that provisions or takes away a domain's nodes drives the same pass, and none of them has
//! to remember an interface id.
//!
//! A change that RE-PROVISIONS the cluster — the blue/green deployment an update of a
//! cluster-shaping option causes, and the one an engine upgrade causes — replaces the nodes,
//! so it replaces their interfaces ([`replace_domain_node_interfaces`]): the new cluster's
//! addresses are drawn while the old cluster still holds its own, which is what leaves the
//! addresses a client registered before the change STALE rather than handed straight back
//! out to the cluster that replaced it.
//!
//! LOCK ORDER. The pass takes this store's lock, releases it, and only then takes the EC2
//! store's: no two store locks are ever held at once, and EC2 never reaches this service, so
//! no cycle exists.

use ::std::collections::{BTreeMap, BTreeSet};

use ::service_com_amazonaws_ec2_amazonec2::ops::types::{GroupIdentifier, NetworkInterfaceAttachment};
use ::service_com_amazonaws_ec2_amazonec2::state as ec2;
use ::service_com_amazonaws_ec2_amazonec2::ComAmazonawsEc2Amazonec2State;

use super::{data_node_ids, ComAmazonawsOpensearchAmazonopensearchserviceState, Domain};

/// `NetworkInterface$RequesterId` of an interface this service placed for a data node of a
/// VPC-access domain: the alias the service is published under, which is also what makes the
/// interface one "being managed by Amazon Web Services"
/// (`NetworkInterface$RequesterManaged`) rather than one the account created for itself.
///
/// The alias carries the service's original name, as the interface's own description does
/// ([`interface_description`]).
pub const DOMAIN_INTERFACE_REQUESTER: &str = "amazon-elasticsearch";

/// The device index a data node's interface is attached at: the node's ONLY interface, and
/// the account holds no host of its own for it.
const DOMAIN_INTERFACE_DEVICE_INDEX: i32 = 0;

/// How the account's EC2 inventory describes the interfaces of one domain, so a caller
/// reading that inventory can tell which domain an interface belongs to: the fixed text `ES `
/// followed by the domain's own name.
///
/// Also the interfaces' IDENTITY for the pass below — every interface of one domain carries
/// it — so the reconciliation needs no second record of which interface belongs to which
/// domain.
#[must_use]
pub fn interface_description(domain_name: &str) -> String {
    format!("ES {domain_name}")
}

/// What ONE data node needs in the account's EC2 inventory: where its interface goes and what
/// governs it.
///
/// Collected under THIS store's lock ([`node_interfaces_wanted`]) and answered against the
/// EC2 store under that store's own, so no two locks are held at once.
#[derive(Debug, Clone)]
struct WantedInterface {
    /// The interface's description, which is its domain's identity; see
    /// [`interface_description`].
    description: String,
    /// The subnet of the domain's `VPCOptions` the node sits in.
    subnet_id: String,
    /// The VPC security groups the domain carries, which govern its interfaces.
    security_groups: Vec<String>,
    /// The Region the domain is in, which the interface's private DNS name is built for.
    region: String,
}

/// Make the account's EC2 inventory agree with the data nodes of the VPC-access domains this
/// store holds.
///
/// Called with NO guard of this service's store held, by every operation that provisions or
/// takes away a domain's nodes. The service places a domain's interfaces while the domain is
/// still being created — its nodes are addressable before the domain is active — so the
/// create drives this pass as soon as the record is stored.
///
/// Nothing is placed for a domain outside a VPC (it has no subnet of the account to sit in),
/// for a subnet Amazon VPC holds no record of, for a subnet with no address left, or on an
/// engine that holds no EC2 inventory at all: an interface is that service's record, and this
/// path never makes a second home for one.
pub fn settle_domain_node_interfaces<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
) {
    reconcile(engine, &BTreeSet::new());
}

/// The same pass, with the interfaces of `domain_name` REPLACED: the cluster it serves has
/// been re-provisioned, so its nodes are new nodes.
///
/// The replacement set is placed BEFORE the old interfaces are given back, so each new
/// address is drawn while the old cluster still holds its own: no address of the cluster a
/// blue/green change replaced is handed to the cluster that replaced it, which is what makes
/// the addresses a client registered beforehand stale.
pub fn replace_domain_node_interfaces<
    Eng: ::std::marker::Send + ::std::marker::Sync + 'static,
>(
    engine: &Eng,
    domain_name: &str,
) {
    reconcile(
        engine,
        &BTreeSet::from([interface_description(domain_name)]),
    );
}

/// The one pass both entry points are: bring the inventory into line with this store, giving
/// back every interface whose description is in `replaced` whatever else it agrees with.
fn reconcile<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    replaced: &BTreeSet<String>,
) {
    let Some(state) = super::service_state(engine) else {
        return;
    };
    let wanted = {
        let store = state.lock();
        node_interfaces_wanted(&store)
    };
    let Some(ec2_state) = ec2::service_state(engine) else {
        return;
    };
    let mut ec2_store = ec2_state.lock();

    // The interfaces this service MANAGES, read off the inventory itself rather than from a
    // record of this store: the inventory is where they live, so what is reconciled is what a
    // reader of it would see.
    let managed: Vec<(String, String, Option<String>)> = ec2_store
        .network_interfaces
        .iter()
        .filter(|(_, interface)| {
            interface.requester_managed == Some(true)
                && interface.requester_id.as_deref() == Some(DOMAIN_INTERFACE_REQUESTER)
        })
        .map(|(network_interface_id, interface)| {
            (
                network_interface_id.clone(),
                interface.description.clone().unwrap_or_default(),
                interface.subnet_id.clone(),
            )
        })
        .collect();

    // How many interfaces each (domain, subnet) is still owed, INDEXED by that pair rather
    // than scanned per interface: the nodes of one domain in one subnet are alike — same
    // description, same groups, same Region — so one entry stands for all of them and the pass
    // costs a lookup per interface however many nodes the account's domains run.
    let mut owed: BTreeMap<(&str, &str), (&WantedInterface, usize)> = BTreeMap::new();
    for node in &wanted {
        let entry = owed
            .entry((node.description.as_str(), node.subnet_id.as_str()))
            .or_insert((node, 0));
        entry.1 += 1;
    }
    // An interface whose node is gone, or whose node now sits in another subnet — an
    // interface cannot move between subnets, so such a node is owed a new one.
    let mut stale: Vec<String> = Vec::new();
    // The interfaces of a cluster that has been re-provisioned, given back LAST.
    let mut released: Vec<String> = Vec::new();
    for (network_interface_id, description, subnet_id) in &managed {
        if replaced.contains(description) {
            released.push(network_interface_id.clone());
            continue;
        }
        let key = (
            description.as_str(),
            subnet_id.as_deref().unwrap_or_default(),
        );
        match owed.get_mut(&key).filter(|(_, owed)| *owed > 0) {
            Some((node, owed)) => {
                *owed -= 1;
                // A node that keeps its interface keeps its address and its id; what a change
                // to the domain's security groups changes about it is which groups govern it.
                let groups = group_identifiers(&ec2_store, node);
                if let Some(stored) = ec2_store.network_interfaces.get_mut(network_interface_id) {
                    stored.groups = Some(groups);
                }
            }
            None => stale.push(network_interface_id.clone()),
        }
    }

    // The interfaces of nodes that have gone go FIRST, so the addresses they held are back in
    // their subnets before this pass takes one for a node that is arriving.
    for network_interface_id in stale {
        ec2_store.remove_network_interface(&network_interface_id);
    }
    for (node, owed) in owed.into_values() {
        for _ in 0..owed {
            place_interface(&mut ec2_store, node);
        }
    }
    for network_interface_id in released {
        ec2_store.remove_network_interface(&network_interface_id);
    }
}

/// The interface every data node of a VPC-access domain this store holds is owed, one per
/// node.
///
/// A domain's nodes are spread over the subnets its `VPCOptions` names — "one subnet per
/// Availability Zone" is the placement the service provisions — so the nodes are handed those
/// subnets in turn, each node one of them.
///
/// A pass over the domains this store holds, each contributing at most the node census bound
/// ([`super::NODE_CENSUS_LIMIT`]), so what one call costs follows what the store HOLDS rather
/// than anything in a request.
fn node_interfaces_wanted(
    store: &ComAmazonawsOpensearchAmazonopensearchserviceState,
) -> Vec<WantedInterface> {
    let mut wanted: Vec<WantedInterface> = Vec::new();
    for domain in store.domains.values() {
        // A domain whose teardown has begun holds no place in the account's VPC any longer:
        // its interfaces are torn down WITH its nodes, so the addresses go back to their
        // subnets as soon as the delete begins.
        if domain.deleted {
            continue;
        }
        // No `VPCOptions` means no VPC placement: such a domain is reached on a public
        // endpoint and has no subnet of the account to sit in, so nothing is placed for it.
        let Some(options) = domain.vpc_options.as_ref() else {
            continue;
        };
        let mut subnets: Vec<&str> = Vec::new();
        for subnet_id in options.subnet_ids.iter().flatten() {
            // A request may name one subnet twice; it is one subnet of the account either way.
            if !subnets.contains(&subnet_id.as_str()) {
                subnets.push(subnet_id.as_str());
            }
        }
        if subnets.is_empty() {
            continue;
        }
        let security_groups = options.security_group_ids.clone().unwrap_or_default();
        let description = interface_description(&domain.domain_name);
        for node in 0..node_count(domain) {
            wanted.push(WantedInterface {
                description: description.clone(),
                subnet_id: subnets[node % subnets.len()].to_string(),
                security_groups: security_groups.clone(),
                region: domain.region.clone(),
            });
        }
    }
    wanted
}

/// How many data nodes a domain is reached on: the census its `ClusterConfig` publishes
/// ([`data_node_ids`]), and at least one.
///
/// A domain serves its indexes from at least one data node whatever its configuration STATES
/// — the data plane already reads an unstated `ClusterConfig$InstanceCount` as one node when
/// it allocates an index's shards ([`super::logging_node_id`]) — so a VPC-access domain
/// created without an explicit count is reached on one node, and holds one interface.
fn node_count(domain: &Domain) -> usize {
    data_node_ids(domain).len().max(1)
}

/// The security groups of one wanted interface, as the EC2 inventory identifies them.
///
/// The groups the DOMAIN carries govern network access to its nodes
/// (`VPCOptions$SecurityGroupIds`: "the list of security group IDs associated with the VPC
/// endpoints for the domain"), so they are the groups of its interfaces. A domain that names
/// none runs under the VPC's own default group, which is the group such a placement gets.
fn group_identifiers(
    ec2_store: &ComAmazonawsEc2Amazonec2State,
    wanted: &WantedInterface,
) -> Vec<GroupIdentifier> {
    let vpc_id = ec2_store
        .subnets
        .get(&wanted.subnet_id)
        .and_then(|subnet| subnet.vpc_id.clone())
        .unwrap_or_default();
    if wanted.security_groups.is_empty() {
        return ec2_store
            .default_security_group_of_vpc(&vpc_id)
            .into_iter()
            .collect();
    }
    wanted
        .security_groups
        .iter()
        .map(|group_id| {
            ec2_store.group_identifier_of(Some(vpc_id.as_str()), Some(group_id.as_str()), None)
        })
        .collect()
}

/// Place ONE data node's interface in the account's EC2 inventory, inside a guard the caller
/// already holds.
///
/// Everything the interface carries comes off the subnet it goes in and the domain it serves:
/// the subnet's VPC, zone and CIDR block, and the domain's security groups. The id, the MAC
/// address, the private DNS name and the status are Amazon EC2's own to derive, which is why
/// the record is written through that store's one writer seam
/// ([`ComAmazonawsEc2Amazonec2State::insert_network_interface`]) rather than assembled here.
///
/// Nothing is placed for a subnet that store holds no record of or no CIDR block for, when
/// the subnet's range has no free address left, or when the inventory is full — a data node
/// without an interface is reported exactly as it was before, rather than through an
/// interface carrying an invented address.
fn place_interface(ec2_store: &mut ComAmazonawsEc2Amazonec2State, wanted: &WantedInterface) {
    let Some(subnet) = ec2_store.subnets.get(&wanted.subnet_id) else {
        return;
    };
    let vpc_id = subnet.vpc_id.clone().unwrap_or_default();
    let availability_zone = subnet.availability_zone.clone().unwrap_or_default();
    let availability_zone_id = subnet
        .availability_zone_id
        .clone()
        .or_else(|| ec2::zone_id_for_zone_name(&availability_zone))
        .unwrap_or_default();
    let Some(cidr_block) = subnet.cidr_block.clone() else {
        return;
    };
    if !ec2_store.has_network_interface_capacity() {
        return;
    }
    // The address the interface holds comes out of its SUBNET, taken from the one pool every
    // address of that store is drawn from, so no other resource of the account can be handed
    // the address this data node is reached at.
    let Some(address) = ec2_store.mint_private_ip_in_cidr(&vpc_id, &cidr_block) else {
        return;
    };
    let groups = group_identifiers(ec2_store, wanted);
    let attachment = NetworkInterfaceAttachment {
        attach_time: Some(ec2::system_time_to_date_time(::std::time::SystemTime::now())),
        // The attachment id is of the SERVICE-MANAGED kind: no instance of the account holds
        // this interface, the domain's data node does, so the id's own form tells a caller
        // reading the inventory that the attachment is not one it may take down.
        attachment_id: Some(ec2_store.next_id(ec2::SERVICE_NETWORK_INTERFACE_ATTACHMENT_ID_PREFIX)),
        // The interface the service creates for a node is torn down with that node.
        delete_on_termination: Some(true),
        device_index: Some(DOMAIN_INTERFACE_DEVICE_INDEX),
        network_card_index: Some(0),
        // No instance of the account holds it: the domain's data node does, and this service
        // is the owner of that attachment.
        instance_id: None,
        instance_owner_id: Some(DOMAIN_INTERFACE_REQUESTER.to_string()),
        status: Some(ec2::ATTACHMENT_STATUS_ATTACHED.to_string()),
        // ENA Express is a setting of an attachment something asked for; this asks for none.
        ena_srd_specification: None,
        ena_queue_count: None,
    };
    let spec = ec2::NetworkInterfaceSpec {
        subnet_id: wanted.subnet_id.clone(),
        vpc_id: vpc_id.clone(),
        availability_zone,
        availability_zone_id,
        region: wanted.region.clone(),
        description: wanted.description.clone(),
        interface_type: ec2::NETWORK_INTERFACE_TYPE_INTERFACE.to_string(),
        private_ip_addresses: vec![address.clone()],
        groups,
        attachment: Some(attachment),
        // The service created it to carry the traffic of a domain of the account, so the
        // service manages it.
        requester: Some(DOMAIN_INTERFACE_REQUESTER.to_string()),
        // The domain carries the create's tags; its interfaces are not the resource the
        // request tagged, and nothing here asks for IPv6 space.
        ..Default::default()
    };
    if ec2_store.insert_network_interface(spec).is_none() {
        // The inventory holds no more interfaces, so the address this one would have held
        // goes back to the subnet it came out of.
        ec2_store.release_private_ip(&vpc_id, &address);
    }
}
