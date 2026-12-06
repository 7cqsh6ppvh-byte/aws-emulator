// SPDX-License-Identifier: CC0-1.0

//! WHERE a node of a cache sits: the Availability Zone it is placed in, and the zones its
//! placement offers.
//!
//! A cache placed in a cache subnet group runs INSIDE the account's VPC, where each of its nodes
//! sits in one of that group's subnets ([`super::ec2_cache_node_interfaces`]) — so the zone such
//! a node reports is the zone of the subnet it is located in. A cache in no cache subnet group is
//! in no VPC of the account and has no placement to read, so its nodes take the Region's own
//! zones.

use super::*;

/// The Availability Zone the emulator places the `index`-th subnet of a subnet
/// group, or a cluster that named no `PreferredAvailabilityZone`, in
/// ("Default: System chosen Availability Zone").
///
/// The emulator models no EC2 Availability Zones, so it names them the way AWS
/// does — the region followed by a letter — and spreads a subnet group's subnets
/// over the first few. The chosen zone is STORED on the record, so every later
/// read reports the same one.
pub fn availability_zone(region: &str, index: usize) -> String {
    // Six letters is more zones than any emulated workflow needs and keeps the
    // name inside the `<region><letter>` form AWS uses.
    let letter = char::from(b'a' + u8::try_from(index % 6).unwrap_or(0));
    format!("{region}{letter}")
}

/// The Availability Zone the emulator places the `index`-th node of a cache in when the request
/// named none for it: one of the zones its PLACEMENT offers, and a zone of the Region otherwise.
///
/// A cache placed in a cache subnet group runs INSIDE the account's VPC, where each of its nodes
/// sits in one of that group's subnets and holds a private address of it
/// ([`super::ec2_cache_node_interfaces`]). So the zone such a node reports
/// (`CacheNode$CustomerAvailabilityZone`, `NodeGroupMember$PreferredAvailabilityZone`, "the name
/// of the Availability Zone in which the node is located") is the zone of the subnet it is
/// located in — never a zone the placement has no subnet in, which would report a node as
/// located where the cache has nowhere to put one.
///
/// `placement_zones` are the zones that group's subnets sit in, in the order it holds them
/// ([`placement_zones`]); the nodes are spread over them in turn, so a shard's primary and its
/// replicas land in different zones wherever the placement offers more than one. A cache in no
/// cache subnet group is in no VPC of the account and has no placement to read, so it keeps the
/// Region's own zones ([`availability_zone`]).
#[must_use]
pub fn system_chosen_zone(region: &str, placement_zones: &[String], index: usize) -> String {
    match placement_zones.is_empty() {
        true => availability_zone(region, index),
        false => placement_zones[index % placement_zones.len()].clone(),
    }
}

/// The Availability Zones the cache subnet group `cache_subnet_group_name` offers a cache placed
/// in it: the zones its subnets sit in, each once, in the order the group holds them.
///
/// Empty for a cache in no cache subnet group, and for a name this account holds no group under —
/// neither has a placement of the account's network to read a zone from.
#[must_use]
pub fn placement_zones(
    store: &ComAmazonawsElasticacheAmazonelasticachev9State,
    cache_subnet_group_name: Option<&str>,
) -> Vec<String> {
    let Some(group) = cache_subnet_group_name
        .map(stored_subnet_group_name)
        .and_then(|key| store.cache_subnet_groups.get(&key))
    else {
        return Vec::new();
    };
    let mut zones: Vec<String> = Vec::new();
    for subnet in &group.subnets {
        if !subnet.availability_zone.is_empty() && !zones.contains(&subnet.availability_zone) {
            zones.push(subnet.availability_zone.clone());
        }
    }
    zones
}
