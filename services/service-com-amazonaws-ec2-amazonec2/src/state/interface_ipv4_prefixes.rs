// SPDX-License-Identifier: CC0-1.0

//! The IPv4 PREFIXES one network interface is delegated: which ones a request asks for, and
//! which range of its subnet each one is.
//!
//! The IPv4 counterpart of [`super::interface_ipv6`]'s prefix half, and written for the same
//! reason: the two members that ask for prefix space (`Ipv4Prefixes`, `Ipv4PrefixCount`)
//! carry documented combination rules, and those rules belong in ONE place so no two writers
//! hold one caller's request to different terms.
//!
//! A delegated IPv4 prefix is a RANGE OF THE SUBNET rather than a space of its own: "assign
//! a /28 IPv4 prefix" (Amazon EC2 User Guide, "Assign prefixes to Amazon EC2 network
//! interfaces", which states the one size an IPv4 prefix has), so every address of the
//! prefix is an address of the subnet the interface sits in and leaves that subnet's pool
//! with it. That is what makes the prefix OBSERVABLE: the addresses it covers are held in
//! the one in-use pool every address path of this store draws from
//! ([`ComAmazonawsEc2Amazonec2State::reserve_private_ip`] records them and
//! [`ComAmazonawsEc2Amazonec2State::release_private_ips`] hands them back), so no other
//! resource of the VPC can be given an address inside a prefix an interface holds, and
//! deleting the interface gives the whole prefix back to the subnet.
//!
//! What [`requested_interface_ipv4_prefixes`] answers is only WHICH prefixes were asked for
//! and HOW MANY the interface holds. Choosing them is the store's own
//! ([`ComAmazonawsEc2Amazonec2State::resolve_requested_ipv4_prefixes`]), judged against the
//! same subnet window and the same in-use pool a single private address is judged by, so a
//! prefix and an address of one subnet cannot be handed out twice.

use crate::ops::types::Ipv4PrefixSpecificationRequest;
use crate::scaffolded::Scaffolded;

use super::{
    canonical_ipv4_cidr, echoed_resource_id, efa_only_interface_has_no_ip_addresses,
    invalid_parameter_combination, invalid_parameter_value, is_assignable_subnet_address,
    missing_parameter, CidrProblem, ComAmazonawsEc2Amazonec2State,
    MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE,
};

/// The one prefix length an IPv4 prefix delegated to a network interface has: "assign a /28
/// IPv4 prefix" (Amazon EC2 User Guide, "Assign prefixes to Amazon EC2 network interfaces").
///
/// Unlike a subnet's own block this is a single size rather than a range, so a request that
/// names a prefix of any other size is refused rather than stored: an interface that reported
/// a prefix of another size would report a range AWS never delegates.
pub const INTERFACE_IPV4_PREFIX_LENGTH: u8 = 28;

/// How many addresses one delegated IPv4 prefix covers: every address of a
/// [`INTERFACE_IPV4_PREFIX_LENGTH`] block, which is what leaves the subnet's pool with it.
///
/// Derived from the prefix length rather than written as a number, so the two cannot drift.
pub const ADDRESSES_PER_INTERFACE_IPV4_PREFIX: u32 = 1 << (32 - INTERFACE_IPV4_PREFIX_LENGTH);

/// What one interface's IPv4 prefix members resolved to.
#[derive(Debug, Clone, Default)]
pub struct RequestedInterfaceIpv4Prefixes {
    /// The prefixes the request NAMED, in the order it named them.
    pub named: Vec<String>,
    /// How many prefixes the interface is to be delegated in all — the named ones, or the
    /// count the request asked the service to choose. Zero for an interface that asks for
    /// none.
    pub wanted: usize,
}

impl RequestedInterfaceIpv4Prefixes {
    /// Does the request ask for ANY prefix at all?
    ///
    /// What decides whether the subnet's range has to be scanned for free prefixes: an
    /// interface that asks for none needs none, so a request that asks for nothing is served
    /// exactly as it always was.
    pub fn asks_for_anything(&self) -> bool {
        self.wanted > 0
    }
}

/// Read the IPv4 prefix members of ONE interface specification.
///
/// `prefixes` is the specification's `Ipv4Prefixes`, `prefix_count` its `Ipv4PrefixCount`,
/// `asks_for_private_addresses` whether the same specification NAMED private IPv4 addresses
/// or asked for a count of them, and `efa_only` whether its interface type is the one that
/// carries no IP addresses at all.
///
/// Every refusal here is one of the members' own documented rules, asked BEFORE any prefix is
/// resolved so the answer never depends on which member was looked at first:
///
/// * "You can't specify IPv4 prefixes if you've specified one of the following: a count of
///   IPv4 prefixes, specific private IPv4 addresses, or a count of private IPv4 addresses"
///   (`Ipv4Prefixes`), which `Ipv4PrefixCount` states from its own side — so at most ONE of
///   the two prefix members may ask, and neither may ask beside the private-address members;
/// * "If you specify efa-only, do not assign any IP addresses to the network interface"
///   (`InterfaceType`), through the one wording site that rule has;
/// * each entry has to carry the prefix it specifies;
/// * the per-interface ceiling [`MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE`], asked both of the
///   list a caller sent, before any work proportional to its size is done, and of the total
///   the interface would then hold.
pub fn requested_interface_ipv4_prefixes<E>(
    prefixes: &[Ipv4PrefixSpecificationRequest],
    prefix_count: i32,
    asks_for_private_addresses: bool,
    efa_only: bool,
) -> Result<RequestedInterfaceIpv4Prefixes, Scaffolded<E>> {
    // The list carries no `@length`, so the list a caller may send is unbounded; the
    // per-interface ceiling is enforced HERE, before any work proportional to its size —
    // parsing a prefix, probing what the account holds — is done.
    if prefixes.len() > MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE {
        return Err(invalid_parameter_value(format!(
            "The request names {} IPv4 prefixes, above the maximum of {max} per network \
             interface",
            prefixes.len(),
            max = MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE,
        )));
    }
    // The model declares no `@range` on the count, so a negative one reaches here; a number
    // of prefixes to assign cannot be below zero.
    if prefix_count < 0 {
        return Err(invalid_parameter_value(format!(
            "Invalid value '{prefix_count}' for ipv4PrefixCount. It cannot be negative"
        )));
    }
    let asking = !prefixes.is_empty() || prefix_count > 0;
    if !prefixes.is_empty() && prefix_count > 0 {
        return Err(invalid_parameter_combination(
            "You may specify only one of ipv4Prefixes and ipv4PrefixCount",
        ));
    }
    if asking && asks_for_private_addresses {
        return Err(invalid_parameter_combination(
            "You cannot specify ipv4Prefixes or ipv4PrefixCount together with \
             privateIpAddresses or secondaryPrivateIpAddressCount",
        ));
    }
    if asking && efa_only {
        return Err(efa_only_interface_has_no_ip_addresses());
    }
    let mut named: Vec<String> = Vec::with_capacity(prefixes.len());
    for prefix in prefixes {
        let Some(prefix) = prefix
            .ipv4_prefix
            .as_deref()
            .filter(|prefix| !prefix.is_empty())
        else {
            return Err(missing_parameter(
                "Each entry of Ipv4Prefixes must carry an ipv4Prefix",
            ));
        };
        named.push(prefix.to_string());
    }
    // One of the two is zero by the rule above, so the larger IS what was asked for.
    let wanted = named
        .len()
        .max(usize::try_from(prefix_count).unwrap_or_default());
    if wanted > MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE {
        return Err(invalid_parameter_value(format!(
            "The request asks for {wanted} IPv4 prefixes, above the maximum of {max} per \
             network interface",
            max = MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE,
        )));
    }
    Ok(RequestedInterfaceIpv4Prefixes { named, wanted })
}

/// Every address the delegated IPv4 prefix `prefix` covers, lowest first — empty for anything
/// this emulator cannot read as an IPv4 block.
///
/// The ONE expansion of a prefix into the addresses that leave the subnet's pool with it, so
/// the take and the give-back of one prefix can never cover different addresses. Bounded by
/// [`ADDRESSES_PER_INTERFACE_IPV4_PREFIX`], which the prefix length fixes, so one prefix is
/// always one bounded piece of work.
pub fn interface_ipv4_prefix_addresses(prefix: &str) -> Vec<String> {
    let Some((base, prefix_length)) = split_prefix(prefix) else {
        return Vec::new();
    };
    if prefix_length != INTERFACE_IPV4_PREFIX_LENGTH {
        return Vec::new();
    }
    (0..ADDRESSES_PER_INTERFACE_IPV4_PREFIX)
        .filter_map(|offset| base.checked_add(offset))
        .map(|address| ::std::net::Ipv4Addr::from(address).to_string())
        .collect()
}

/// `prefix` as its base address and prefix length, for a prefix already in canonical form.
fn split_prefix(prefix: &str) -> Option<(u32, u8)> {
    let (address, prefix_length) = prefix.split_once('/')?;
    let base = u32::from(address.parse::<::std::net::Ipv4Addr>().ok()?);
    let prefix_length: u8 = prefix_length.parse().ok()?;
    (prefix_length <= 32).then_some((base, prefix_length))
}

impl ComAmazonawsEc2Amazonec2State {
    /// The IPv4 prefixes `requested` asks for, chosen out of the subnet range `cidr_block` of
    /// the VPC `vpc_id` — or the refusal the request earns.
    ///
    /// The ONE resolution of those members in this crate: a prefix the request NAMED is
    /// judged by the same window a service-chosen one is drawn from
    /// ([`is_assignable_subnet_address`], asked of every address the prefix covers, so a
    /// prefix can never swallow one of the addresses AWS reserves in a subnet) and against
    /// the same reading of what the VPC already holds
    /// ([`ComAmazonawsEc2Amazonec2State::subnet_address_in_use`], which sees every private
    /// address this emulator has handed out in that VPC), so the two cannot disagree; a
    /// prefix named twice in one request is in use the second time, exactly like one another
    /// interface holds.
    ///
    /// Nothing is written: taking the prefixes is
    /// [`ComAmazonawsEc2Amazonec2State::take_interface_ipv4_prefixes`]'s, so a refusal here
    /// leaves the store exactly as it found it.
    pub fn resolve_requested_ipv4_prefixes<E>(
        &self,
        vpc_id: &str,
        subnet_id: &str,
        cidr_block: &str,
        requested: &RequestedInterfaceIpv4Prefixes,
    ) -> Result<Vec<String>, Scaffolded<E>> {
        if !requested.asks_for_anything() {
            return Ok(Vec::new());
        }
        let mut chosen: Vec<String> = Vec::new();
        for prefix in &requested.named {
            let canonical = match canonical_ipv4_cidr(prefix) {
                Ok(canonical) => canonical,
                Err(CidrProblem::Malformed) => {
                    // The value is the caller's and the model puts no `@length` on the
                    // member, so the echo is held to the crate's one bound on repeating a
                    // caller-chosen value back ([`echoed_resource_id`]).
                    return Err(invalid_parameter_value(format!(
                        "Value ({value}) for parameter ipv4Prefixes is invalid. \
                         This is not a valid IPv4 CIDR block.",
                        value = echoed_resource_id(prefix),
                    )))
                }
                Err(CidrProblem::PrefixLength) => {
                    return Err(interface_ipv4_prefix_size_refusal(prefix))
                }
            };
            if split_prefix(&canonical).is_none_or(|(_, prefix_length)| {
                prefix_length != INTERFACE_IPV4_PREFIX_LENGTH
            }) {
                return Err(interface_ipv4_prefix_size_refusal(prefix));
            }
            let addresses = interface_ipv4_prefix_addresses(&canonical);
            // A prefix is a range OF the subnet, so every address it covers has to be one
            // the subnet can assign: a prefix overlapping the addresses AWS reserves, or
            // reaching outside the subnet's block, is not the subnet's to delegate.
            if addresses.is_empty()
                || !addresses
                    .iter()
                    .all(|address| is_assignable_subnet_address(cidr_block, address))
            {
                return Err(invalid_parameter_value(format!(
                    "Value ({value}) for parameter ipv4Prefixes is invalid. \
                     Prefix does not fall within the subnet's assignable address range \
                     {cidr_block}",
                    value = echoed_resource_id(prefix),
                )));
            }
            if addresses
                .iter()
                .any(|address| self.subnet_address_in_use(vpc_id, address))
                // A prefix this same request already asked for covers these addresses too,
                // so the second ask overlaps the first.
                || chosen.iter().any(|already| already == &canonical)
            {
                return Err(interface_ipv4_prefix_overlaps(prefix, subnet_id));
            }
            chosen.push(canonical);
        }
        // "The number of IPv4 prefixes that Amazon Web Services automatically assigns to the
        // network interface" (`Ipv4PrefixCount`): the prefixes the request did not name, the
        // service picks out of the same subnet range, at the one size it delegates and
        // aligned inside the block — the lowest free one first, so two calls against the same
        // subnet never hand out the same range.
        while chosen.len() < requested.wanted {
            let Some(free) = self.free_subnet_ipv4_prefix(vpc_id, cidr_block, &chosen) else {
                // "The specified subnet does not have enough free addresses to satisfy the
                // request." — EC2's `InsufficientFreeAddressesInSubnet`, which a prefix the
                // subnet has no room for is as much as a single address it has none for.
                return Err(Scaffolded::insufficient_free_addresses());
            };
            chosen.push(free);
        }
        Ok(chosen)
    }

    /// The lowest aligned [`INTERFACE_IPV4_PREFIX_LENGTH`] block of `cidr_block` every
    /// address of which the subnet can assign and nothing in the VPC `vpc_id` holds, skipping
    /// the blocks `taken` already names — or `None` when the subnet has none.
    ///
    /// The prefix counterpart of
    /// [`ComAmazonawsEc2Amazonec2State::free_subnet_address`]: the candidates are the aligned
    /// sub-blocks of the subnet's own block, and each is judged by the same two questions a
    /// single address is. The walk is bounded by the number of such sub-blocks a subnet-sized
    /// block has, so neither the account's records nor the width of the block turns one call
    /// into unbounded work.
    fn free_subnet_ipv4_prefix(
        &self,
        vpc_id: &str,
        cidr_block: &str,
        taken: &[String],
    ) -> Option<String> {
        let (base, prefix_length) = split_prefix(cidr_block)?;
        if prefix_length >= INTERFACE_IPV4_PREFIX_LENGTH {
            // A subnet no larger than one prefix has no aligned sub-block to delegate above
            // the addresses it reserves.
            return None;
        }
        let size = 1u64 << (32 - u64::from(prefix_length));
        let base = u64::from(base) & !(size - 1);
        let step = u64::from(ADDRESSES_PER_INTERFACE_IPV4_PREFIX);
        let mut start = base;
        while start < base + size {
            let candidate = format!(
                "{}/{INTERFACE_IPV4_PREFIX_LENGTH}",
                ::std::net::Ipv4Addr::from(u32::try_from(start).ok()?)
            );
            let addresses = interface_ipv4_prefix_addresses(&candidate);
            let free = !addresses.is_empty()
                && !taken.iter().any(|already| already == &candidate)
                && addresses
                    .iter()
                    .all(|address| is_assignable_subnet_address(cidr_block, address))
                && !addresses
                    .iter()
                    .any(|address| self.subnet_address_in_use(vpc_id, address));
            if free {
                return Some(candidate);
            }
            start += step;
        }
        None
    }

    /// Take every address the prefixes `prefixes` cover for the VPC `vpc_id`, and answer the
    /// addresses taken.
    ///
    /// What makes a delegated prefix real: its addresses leave the one in-use pool every
    /// address path of this store draws from, so nothing else in the VPC can be given one of
    /// them while the interface holds the prefix. The answer is the list a refusal path hands
    /// back ([`ComAmazonawsEc2Amazonec2State::release_private_ips`]), so a create that is
    /// refused after taking them leaves the subnet exactly as it found it.
    pub fn take_interface_ipv4_prefixes(
        &mut self,
        vpc_id: &str,
        prefixes: &[String],
    ) -> Vec<String> {
        let addresses: Vec<String> = prefixes
            .iter()
            .flat_map(|prefix| interface_ipv4_prefix_addresses(prefix))
            .collect();
        for address in &addresses {
            self.reserve_private_ip(vpc_id, address);
        }
        addresses
    }
}

/// Refuse a prefix of a size AWS does not delegate: HTTP 400 `InvalidParameterValue`, naming
/// the value the request sent and the one size an IPv4 prefix has
/// ([`INTERFACE_IPV4_PREFIX_LENGTH`]).
fn interface_ipv4_prefix_size_refusal<E>(prefix: &str) -> Scaffolded<E> {
    invalid_parameter_value(format!(
        "Value ({value}) for parameter ipv4Prefixes is invalid. An IPv4 prefix must be a \
         /{INTERFACE_IPV4_PREFIX_LENGTH} block.",
        value = echoed_resource_id(prefix),
    ))
}

/// Refuse a prefix the subnet cannot delegate because something already holds part of its
/// range: HTTP 400 `InvalidParameterValue`, the code EC2 answers for a prefix whose range is
/// not free — a refusal about the parameter's VALUE, not about one address of the range, which
/// is why it is not the in-use code a single named address earns.
///
/// EC2's sentence for it names the prefix the REQUEST asked for and the SUBNET whose assigned
/// prefixes it overlaps — `The prefix <prefix> in subnet <subnet> overlaps with assigned
/// prefixes.`, the trailing full stop included — and says nothing about which address is
/// held: what the caller has to change is the prefix.
fn interface_ipv4_prefix_overlaps<E>(prefix: &str, subnet_id: &str) -> Scaffolded<E> {
    invalid_parameter_value(format!(
        "The prefix {prefix} in subnet {subnet_id} overlaps with assigned prefixes.",
        prefix = echoed_resource_id(prefix),
    ))
}
