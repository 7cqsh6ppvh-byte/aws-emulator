// SPDX-License-Identifier: CC0-1.0

//! The names a replication group's NODES answer at INSIDE the VPC it was placed in, as the
//! components of other crates that carry an in-VPC DNS query reach them.
//!
//! A node of a cache placed in a cache subnet group runs in the account's VPC, where it holds a
//! private address behind an elastic network interface this service created for it
//! ([`super::ec2_cache_node_interfaces`]) — and what the control plane publishes for it is a DNS
//! HOSTNAME (`Endpoint$Address`, "the DNS hostname of the cache node"), not that address. The
//! client the name is published to is inside the VPC, and the DNS of that VPC is what answers it:
//!
//! * a NODE's own name answers exactly the address that node's interface holds, one `A` record,
//!   so the members of one group resolve to as many addresses as the group has nodes and each one
//!   leads to that node alone;
//! * the group's WRITER name ([`WRITER_LABEL`]) answers the address of the member currently
//!   holding the primary role, and its READER name ([`READER_LABEL`]) the addresses of the
//!   members a read is served from — so a client that resolves either is pointed at nodes of the
//!   group and at nothing else, and a failover that moves the primary role moves what the writer
//!   name answers with;
//! * any OTHER name under the zone this service publishes a cache's names in — a cluster or node
//!   index the group does not hold, a group of another VPC, or a group that has been deleted — is
//!   a name that does not exist, which is what this service's own authority over that zone
//!   establishes;
//! * a name under no zone of this service is left to the resolver that asked: this service
//!   decides nothing about it.
//!
//! Which names those are and which addresses they stand for are this service's records and Amazon
//! EC2's, so this module records that reading in the register the carrying components ask
//! ([`::service_common::vpc_resource_names`]) rather than either side holding a copy of the
//! groups, their members or the addresses. The reading is taken PER QUERY, off the very stores
//! those operations write — so a group that has just failed over, grown a replica or been deleted
//! is observed by the next query.
//!
//! A group is answered for only inside the VPC its cache subnet group sits in: the same name
//! asked in another VPC names no node there. A group a delete has begun on names no node either
//! — the teardown gives its nodes' interfaces back ([`super::ec2_cache_node_interfaces`]) — so
//! its names stop standing for an address and are answered as names that do not exist.
//!
//! LOCK ORDER: the register is asked with no guard of the carrying component held; this reading
//! takes THIS service's store, releases it, and only then takes Amazon EC2's — the same contract
//! every other read of that store from this crate has.

use ::std::net::Ipv4Addr;
use ::std::sync::Arc;

use ::service_com_amazonaws_ec2_amazonec2::state as ec2;
use ::service_com_amazonaws_ec2_amazonec2::ComAmazonawsEc2Amazonec2State;
use ::service_common::data_plane_addressing as addressing;
use ::service_common::vpc_resource_names::{
    InVpcNameAnswer, VpcResourceNameRegister, VpcResourceNames,
};

use super::ec2_cache_node_interfaces::{interface_description, CACHE_INTERFACE_REQUESTER};
use super::{ComAmazonawsElasticacheAmazonelasticachev9State, ReplicationGroupRecord};

/// The label every name of an ElastiCache resource carries ahead of the zone this emulator
/// announces its own names in: the service's own label in the hostnames it publishes
/// (`<cache>.<region>.cache.amazonaws.com` on AWS).
const CACHE_LABEL: &str = "cache";

/// The label ElastiCache gives the endpoint a WRITER of a cluster mode disabled group connects
/// to, which is the first label of that endpoint's hostname.
pub const WRITER_LABEL: &str = "master";

/// The label ElastiCache gives the endpoint a READER of a cluster mode disabled group connects
/// to; see [`WRITER_LABEL`].
pub const READER_LABEL: &str = "replica";

/// The DNS zone this emulator may announce a name of its OWN in, for a resource created while it
/// was reached at `announced_base`.
///
/// Read through the tree's one reading of that question
/// ([`addressing::announced_zone_of_authority`]), which answers the loopback zone RFC 6761
/// reserves for the interface the core binds its listeners on where the base names an address
/// literal, no endpoint at all, or a host AWS publishes its own endpoints at.
#[must_use]
pub fn announced_zone_of_base(announced_base: &str) -> String {
    let served = addressing::served_endpoint_authority(announced_base).unwrap_or_default();
    addressing::announced_zone_of_authority(&served)
}

/// The DNS zone this service publishes a cache's names under, for a cache created while this
/// emulator was reached at `announced_base`: `cache.<zone>`, the service's own label on the zone
/// this emulator announces its names in ([`announced_zone_of_base`]).
///
/// The zone this service is AUTHORITATIVE for inside the account's VPCs: a name under it that
/// names a node answers with that node's address, and every other name under it does not exist.
/// A zone is not a resource — it stands for as long as this service publishes names in it — which
/// is why the store remembers it ([`ComAmazonawsElasticacheAmazonelasticachev9State::announced_cache_zones`])
/// rather than reading it off the caches that happen to exist now.
#[must_use]
pub fn cache_zone_of_base(announced_base: &str) -> String {
    format!("{CACHE_LABEL}.{}", announced_zone_of_base(announced_base))
}

/// The ONE zone the names of a group's nodes and of its role endpoints all sit under:
/// `<group>.<region>.cache.<zone>`, for a group named `replication_group_id` in `region` on an
/// emulator reached at `announced_base`.
///
/// The group's own id and Region are folded through the tree's one reading of a value as a DNS
/// label ([`addressing::dns_label`]), because both are caller-supplied and here they become
/// labels of a host this service publishes.
#[must_use]
pub fn group_zone_of(replication_group_id: &str, region: &str, announced_base: &str) -> String {
    format!(
        "{}.{}.{}",
        addressing::dns_label(replication_group_id),
        addressing::dns_label(region),
        cache_zone_of_base(announced_base)
    )
}

/// [`group_zone_of`] for a group this store holds.
#[must_use]
pub fn group_zone(group: &ReplicationGroupRecord) -> String {
    group_zone_of(
        &group.replication_group_id,
        &group.region,
        &group.announced_base,
    )
}

/// The hostname ONE node is published at: that node's own `<cluster>-<node>` label on the `zone`
/// its group's names share ([`group_zone_of`]).
///
/// The one statement of that form, so the name this module COMPOSES and the name the in-VPC
/// answer below reads back are one form — and two nodes of one group differ in that first label
/// and in nothing else, while no two groups of the account share a zone.
#[must_use]
pub fn node_host_in(zone: &str, cache_cluster_id: &str, cache_node_id: &str) -> String {
    format!(
        "{}-{}.{zone}",
        addressing::dns_label(cache_cluster_id),
        addressing::dns_label(cache_node_id)
    )
}

/// [`node_host_in`] for a group this store holds.
#[must_use]
pub fn node_host(
    group: &ReplicationGroupRecord,
    cache_cluster_id: &str,
    cache_node_id: &str,
) -> String {
    node_host_in(&group_zone(group), cache_cluster_id, cache_node_id)
}

/// The hostname one ROLE endpoint is published at: [`WRITER_LABEL`] or [`READER_LABEL`] on the
/// `zone` its group's names share.
#[must_use]
pub fn role_host_in(zone: &str, label: &str) -> String {
    format!("{label}.{zone}")
}

/// [`role_host_in`] for a group this store holds.
#[must_use]
pub fn role_host(group: &ReplicationGroupRecord, label: &str) -> String {
    role_host_in(&group_zone(group), label)
}

/// The addresses a node of a group placed in a VPC of the account ANSWERS at, beside the pair
/// its own socket does: its own published name, and the names of the group's two roles — each at
/// the port of THIS node's socket.
///
/// Every name this module publishes has to be an address a connection to that node is accepted
/// at, which is what this records it as ([`::service_common::dialable_data_planes`], the register
/// a client inside the VPC opens its connection through). The ROLE names are recorded on every
/// member at that member's own port, because the published pair of a role endpoint is the role's
/// name at the port of whichever member holds the role NOW — so a failover moves the pair to the
/// promoted member's own socket without anything being re-recorded.
///
/// Empty for a group in no VPC of the account, for a member no group of this store holds, and
/// for a port no socket could carry.
#[must_use]
pub(super) fn member_authorities(
    store: &ComAmazonawsElasticacheAmazonelasticachev9State,
    replication_group_id: &str,
    cache_cluster_id: &str,
    port: i32,
) -> Vec<String> {
    let Ok(port) = u16::try_from(port) else {
        return Vec::new();
    };
    let Some(group) = store.replication_groups.get(replication_group_id) else {
        return Vec::new();
    };
    if group.cache_subnet_group_name.is_none() {
        return Vec::new();
    }
    let Some(member) = group
        .node_groups
        .iter()
        .flat_map(|shard| shard.members.iter())
        .find(|member| member.cache_cluster_id == cache_cluster_id)
    else {
        return Vec::new();
    };
    let zone = group_zone(group);
    [
        node_host_in(&zone, cache_cluster_id, &member.cache_node_id),
        role_host_in(&zone, WRITER_LABEL),
        role_host_in(&zone, READER_LABEL),
    ]
    .into_iter()
    .map(|host| addressing::host_port_authority(&host, port))
    .collect()
}

/// WHICH nodes of this service a name asked inside a VPC stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NamedNodes {
    /// The name is under a group's own zone and names no node of it.
    Nonexistent,
    /// The nodes the name stands for, as `(cache cluster id, cache node id)` pairs in the order
    /// the group reports them.
    Nodes(Vec<(String, String)>),
}

/// This service's stores, as the register asks them about a name.
#[derive(Clone)]
pub struct CacheNodeNames {
    /// This service's own records: which groups there are, where they were placed and which
    /// member holds which role.
    state: ::engine::ServiceState<ComAmazonawsElasticacheAmazonelasticachev9State>,
    /// The account's own network, where the address each node's interface holds is Amazon EC2's
    /// record. `None` on an engine that holds no EC2 inventory, where no address of the
    /// account's network can be read at all.
    network: Option<::engine::ServiceState<ComAmazonawsEc2Amazonec2State>>,
}

/// Written by hand rather than derived: what is diagnosable here is how many groups the store
/// holds names for, which is read off the store itself.
impl ::std::fmt::Debug for CacheNodeNames {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("CacheNodeNames")
            .field("replication_groups", &self.state.lock().replication_groups.len())
            .finish()
    }
}

impl VpcResourceNames for CacheNodeNames {
    fn in_vpc_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
        // This service's own guard is taken and RELEASED before the account's network is asked:
        // no two store guards are ever held at once.
        let named = {
            let store = self.state.lock();
            store.in_vpc_cache_nodes(vpc_id, name)
        }?;
        let nodes = match named {
            NamedNodes::Nonexistent => return Some(InVpcNameAnswer::Nonexistent),
            NamedNodes::Nodes(nodes) => nodes,
        };
        let Some(network) = self.network.as_ref() else {
            // The name is this service's, and no address of the account's network can be read
            // on this engine: a name that EXISTS carrying no address, never an invented one.
            return Some(InVpcNameAnswer::Addresses(Vec::new()));
        };
        let store = network.lock();
        let addresses = nodes
            .iter()
            .filter_map(|(cache_cluster_id, cache_node_id)| {
                node_address(&store, vpc_id, cache_cluster_id, cache_node_id)
            })
            .collect();
        Some(InVpcNameAnswer::Addresses(addresses))
    }
}

/// Record this service as what answers its replication groups' node names inside the engine's
/// VPCs, which it does when it is mounted on one ([`crate::service::EmulatedService::new`]).
///
/// A component of ANOTHER crate that resolves a query asked inside a VPC — the DNS server of the
/// VPC a running function is attached to — then reads the names and the addresses out of that
/// register instead of holding a copy of them.
pub fn register_as_the_vpc_cache_node_names<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(register), Some(state)) = (
        VpcResourceNameRegister::of(engine),
        super::service_state(engine),
    ) {
        register.registering(
            super::cache_data_plane::SIGNING_NAME,
            Arc::new(CacheNodeNames {
                state,
                network: ec2::service_state(engine),
            }),
        );
    }
}

/// The private address the interface this service placed for ONE node holds in `vpc_id`, read off
/// Amazon EC2's own inventory — and `None` for a node holding none there, whose name therefore
/// answers with no record rather than with an address nothing in the VPC has.
fn node_address(
    store: &ComAmazonawsEc2Amazonec2State,
    vpc_id: &str,
    cache_cluster_id: &str,
    cache_node_id: &str,
) -> Option<Ipv4Addr> {
    let wanted = interface_description(cache_cluster_id, cache_node_id);
    store
        .network_interfaces
        .values()
        .find(|interface| {
            interface.requester_id.as_deref() == Some(CACHE_INTERFACE_REQUESTER)
                && interface.description.as_deref() == Some(wanted.as_str())
                && interface.vpc_id.as_deref() == Some(vpc_id)
        })
        .and_then(|interface| interface.private_ip_address.as_deref())
        .and_then(|address| address.parse().ok())
}

impl ComAmazonawsElasticacheAmazonelasticachev9State {
    /// The VPC the group `group` was placed in, read off the cache subnet group it sits in —
    /// and `None` for a group in no VPC of the account, whose nodes hold no address there and
    /// are named in no VPC.
    ///
    /// The ONE reading of that, so the VPC a group's names are answered in is the VPC its nodes'
    /// interfaces were placed in.
    fn replication_group_vpc(&self, group: &ReplicationGroupRecord) -> Option<String> {
        let placement = group
            .cache_subnet_group_name
            .as_deref()
            .map(super::stored_subnet_group_name)
            .and_then(|name| self.cache_subnet_groups.get(&name))?;
        (!placement.vpc_id.is_empty()).then(|| placement.vpc_id.clone())
    }

    /// WHICH nodes the name `name` asked inside the VPC `vpc_id` stands for, and `None` for a
    /// name under no group's own zone — a name nothing of this service is known by.
    ///
    /// `name` may be spelled with the trailing dot of a fully qualified name and in any case.
    fn in_vpc_cache_nodes(&self, vpc_id: &str, name: &str) -> Option<NamedNodes> {
        let asked = name.trim().trim_end_matches('.').to_ascii_lowercase();
        if asked.is_empty() || vpc_id.is_empty() {
            return None;
        }
        for group in self.replication_groups.values() {
            // A group a delete has begun on names no node any longer: the teardown gives its
            // nodes' interfaces back, so its names stop standing for an address — but they stay
            // under this service's own zone, which is what answers them below as names that do
            // not exist.
            if group.status == super::STATUS_DELETING {
                continue;
            }
            if self.replication_group_vpc(group).as_deref() != Some(vpc_id) {
                continue;
            }
            let zone = group_zone(group);
            if asked != zone && !asked.ends_with(&format!(".{zone}")) {
                continue;
            }
            return Some(named_nodes_of(group, &asked));
        }
        // A name under a zone THIS SERVICE publishes its caches' names in that names no node of
        // this VPC — a group that has been deleted, a group of another VPC, a cluster or node
        // index no group has — is a name this service's own authority establishes does not
        // exist, which is what a client reads once the resource it named is gone. A name under
        // no zone of this service is not this service's to answer at all.
        self.announced_cache_zones
            .iter()
            .any(|zone| asked == *zone || asked.ends_with(&format!(".{zone}")))
            .then_some(NamedNodes::Nonexistent)
    }
}

/// What ONE group answers for a name under its OWN zone: the node the name names, the members a
/// role endpoint's name stands for, or a name the zone establishes does not exist.
fn named_nodes_of(group: &ReplicationGroupRecord, asked: &str) -> NamedNodes {
    let members = || {
        group
            .node_groups
            .iter()
            .flat_map(|shard| shard.members.iter())
    };
    if let Some(member) = members().find(|member| {
        asked == node_host(group, &member.cache_cluster_id, &member.cache_node_id)
    }) {
        return NamedNodes::Nodes(vec![(
            member.cache_cluster_id.clone(),
            member.cache_node_id.clone(),
        )]);
    }
    // The role endpoints: the member currently holding the primary role answers the writer
    // name, and the members a read is served from answer the reader name — a shard with no
    // replica serves its reads from the primary, exactly as its reader endpoint reports.
    let named = |role_is_primary: bool| -> Vec<(String, String)> {
        let chosen: Vec<(String, String)> = members()
            .filter(|member| (member.current_role == super::ROLE_PRIMARY) == role_is_primary)
            .map(|member| (member.cache_cluster_id.clone(), member.cache_node_id.clone()))
            .collect();
        match chosen.is_empty() && !role_is_primary {
            true => named_primaries(group),
            false => chosen,
        }
    };
    if asked == role_host(group, WRITER_LABEL) {
        return NamedNodes::Nodes(named(true));
    }
    if asked == role_host(group, READER_LABEL) {
        return NamedNodes::Nodes(named(false));
    }
    // A name under the group's own zone that names no node it holds — a cluster or node index
    // the group does not have — is a name established NOT to exist.
    NamedNodes::Nonexistent
}

/// The members of `group` holding the primary role, which is what a shard with no replica serves
/// its reads from.
fn named_primaries(group: &ReplicationGroupRecord) -> Vec<(String, String)> {
    group
        .node_groups
        .iter()
        .flat_map(|shard| shard.members.iter())
        .filter(|member| member.current_role == super::ROLE_PRIMARY)
        .map(|member| (member.cache_cluster_id.clone(), member.cache_node_id.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the names a group's nodes and role endpoints are published at sit under ONE zone of
    /// the group's own, under the zone this emulator announces its names in — so two nodes of a
    /// group differ in their first label alone, no two groups share a name, and no published name
    /// sits in a zone AWS serves its own endpoints at.
    #[test]
    fn a_nodes_name_is_its_own_label_on_the_groups_shared_zone() {
        // The rows span what the composition generalises over: the base this emulator was
        // reached at (a loopback literal, a name of its own, a base in a zone AWS serves), the
        // group and Region a node belongs to, and an id carrying characters no DNS label holds.
        let rows: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
            (
                "the first node of a group",
                "https://127.0.0.1:9297",
                "group-1",
                "us-west-2",
                "group-1-001",
                "0001",
                "group-1-001-0001.group-1.us-west-2.cache.localhost",
            ),
            (
                "its second member",
                "https://127.0.0.1:9297",
                "group-1",
                "us-west-2",
                "group-1-002",
                "0001",
                "group-1-002-0001.group-1.us-west-2.cache.localhost",
            ),
            (
                "another group, in another Region",
                "https://127.0.0.1:9297",
                "orders",
                "eu-west-1",
                "orders-001",
                "0001",
                "orders-001-0001.orders.eu-west-1.cache.localhost",
            ),
            (
                "a name an operator serves this emulator under",
                "https://emulator.test:39355",
                "group-1",
                "us-west-2",
                "group-1-001",
                "0001",
                "group-1-001-0001.group-1.us-west-2.cache.emulator.test",
            ),
            (
                "a base in a zone AWS serves",
                "https://elasticache.us-west-2.amazonaws.com",
                "group-1",
                "us-west-2",
                "group-1-001",
                "0001",
                "group-1-001-0001.group-1.us-west-2.cache.localhost",
            ),
            (
                "an id carrying a host delimiter",
                "https://127.0.0.1:9297",
                "a:b/c",
                "us-west-2",
                "a:b/c-001",
                "0001",
                "a-b-c-001-0001.a-b-c.us-west-2.cache.localhost",
            ),
        ];
        let mut seen: Vec<(String, String)> = Vec::new();
        for (case, base, group_id, region, cluster_id, node_id, expected) in rows {
            let zone = group_zone_of(group_id, region, base);
            let host = node_host_in(&zone, cluster_id, node_id);
            assert_eq!(
                &host, expected,
                "case {case:?}: expected {expected:?}, got {host:?}"
            );
            assert!(
                host.ends_with(&format!(".{zone}")),
                "case {case:?}: a node's name sits under its group's own zone, got {host:?}"
            );
            assert!(
                !addressing::addresses_an_aws_endpoint(&host),
                "case {case:?}: a published name must name no endpoint of AWS's own, got {host:?}"
            );
            assert!(
                addressing::is_host_shaped(&host),
                "case {case:?}: a published name must be host-shaped, got {host:?}"
            );
            // Two DIFFERENT nodes never share a name; the same node read through another base
            // this emulator answers at is the same name, which is what makes it stable.
            let named = format!("{group_id}|{region}|{cluster_id}|{node_id}");
            if let Some((held, _)) = seen.iter().find(|(_, taken)| taken == &host) {
                assert_eq!(
                    held, &named,
                    "case {case:?}: {host} is already the name of another node ({held})"
                );
            }
            for label in [WRITER_LABEL, READER_LABEL] {
                let role = role_host_in(&zone, label);
                assert_ne!(
                    role, host,
                    "case {case:?}: a role endpoint's name is not a node's own, got {role:?}"
                );
            }
            seen.push((named, host));
        }
    }
}
