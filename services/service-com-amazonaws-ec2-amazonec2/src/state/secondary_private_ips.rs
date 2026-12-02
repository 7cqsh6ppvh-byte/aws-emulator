// SPDX-License-Identifier: CC0-1.0

//! The SECONDARY private IPv4 addresses a network interface holds: who holds an address,
//! the one writer that records one on an interface and the one that takes it off again.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every
//! other primitive there.
//!
//! The addresses an interface holds live on the interface record itself
//! (`NetworkInterface$PrivateIpAddresses`), and the pool
//! [`ComAmazonawsEc2Amazonec2State::reserve_private_ip`] takes from is the same one
//! [`ComAmazonawsEc2Amazonec2State::insert_network_interface`] writes into — so the two
//! writers here keep the record, the pool, the store's byte budget and the subnet's
//! `AvailableIpAddressCount` in step with each other, the way a create and a delete of a
//! whole interface already do.

use super::*;

/// EC2's error code for an assignment past the number of private IPv4 addresses an
/// interface may hold: "PrivateIpAddressLimitExceeded: You've reached the limit on the
/// number of private IP addresses that you can assign to the specified network interface
/// for that type of instance" (EC2 API "Error codes").
pub const PRIVATE_IP_ADDRESS_LIMIT_EXCEEDED: &str = "PrivateIpAddressLimitExceeded";

/// Refuse an assignment that would leave a network interface holding more private IPv4
/// addresses than one may hold ([`MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE`]): HTTP 400
/// [`PRIVATE_IP_ADDRESS_LIMIT_EXCEEDED`], carrying the sentence AWS publishes for that code.
///
/// The ONE wording site for that refusal, so every path that assigns private IPv4 addresses
/// to an existing interface answers it the same way.
pub fn private_ip_address_limit_exceeded<E>() -> Scaffolded<E> {
    Scaffolded::service_error(
        PRIVATE_IP_ADDRESS_LIMIT_EXCEEDED,
        400,
        "You've reached the limit on the number of private IP addresses that you can \
         assign to the specified network interface for that type of instance",
    )
}

/// Refuse an ASSIGNMENT of a private IPv4 address that is not one of the subnet's
/// assignable addresses — outside its CIDR block, or one of the five AWS reserves inside
/// it: HTTP 400 `InvalidParameterValue`.
///
/// AWS words this refusal as FIXED TEXT when the address is being assigned to an interface
/// that already exists: the sentence states that the address is not one of the subnet's and
/// names neither the address the request sent nor the block it missed. A CREATE that names
/// an address outside its subnet's range answers the longer sentence that quotes the
/// parameter, the value and the range (`crate::ops::create_network_interface`), so this is a
/// wording of its own rather than a second caller of that one — the two operations are given
/// different sentences by the service, and each site carries the one its own operation
/// answers.
pub fn address_outside_subnet_range<E>() -> Scaffolded<E> {
    invalid_parameter_value("Address does not fall within the subnet's address range")
}

/// Refuse an UNASSIGNMENT naming a private IPv4 address the named interface does not hold at
/// all: HTTP 400 `InvalidParameterValue`.
///
/// "Unassigns the specified secondary private IP addresses … from a network interface"
/// (`UnassignPrivateIpAddresses`), so an address the interface never held, one an earlier
/// call already took off, and one another resource holds are all addresses this call has
/// nothing to take off for. AWS words that refusal for the request as a WHOLE — "some of"
/// the addresses it named — and names the interface it asked about rather than any address,
/// so the interface is the sentence's only variable part. The PRIMARY address of the
/// interface is a refusal of its own ([`primary_private_ip_is_not_unassignable`]) rather than
/// one of these.
///
/// The ONE wording site for that refusal, so every path that takes secondary private IPv4
/// addresses off an interface answers it the same way.
pub fn private_ips_not_assigned_to_interface<E>(network_interface_id: &str) -> Scaffolded<E> {
    invalid_parameter_value(format!(
        "Some of the specified addresses are not assigned to interface {network_interface_id}"
    ))
}

/// Refuse an UNASSIGNMENT naming the PRIMARY private IPv4 address of the interface: HTTP 400
/// `InvalidParameterValue`.
///
/// "Unassigns the specified secondary private IP addresses … from a network interface"
/// (`UnassignPrivateIpAddresses`): the primary address is the one an interface is created with
/// and cannot be left without — `AssignPrivateIpAddresses` will not move it off one either
/// (`crate::ops::assign_private_ip_addresses`) — so it is not an address this call can take
/// off, and the service answers that refusal as its own class rather than as an address the
/// interface does not hold ([`private_ips_not_assigned_to_interface`]). The sentence states
/// that rule, with the interface the request named as its only variable part.
///
/// The ONE wording site for that refusal.
pub fn primary_private_ip_is_not_unassignable<E>(network_interface_id: &str) -> Scaffolded<E> {
    invalid_parameter_value(format!(
        "The primary IP address of interface {network_interface_id} cannot be unassigned"
    ))
}

impl ComAmazonawsEc2Amazonec2State {
    /// Which network interface OF THE VPC `vpc_id` names holds `address` as a private IPv4
    /// address, and whether it holds it as its PRIMARY one — `None` when no interface of
    /// that VPC does.
    ///
    /// A READ ONLY. The records are the pool for this question, so "already assigned to
    /// another network interface" (`AssignPrivateIpAddressesRequest$AllowReassignment`) is
    /// answered off the same records a describe reports, and the primary address — the one
    /// an interface cannot be left without — is distinguishable from a secondary one. An
    /// entry that carries no `Primary` is read as primary exactly when it leads the list,
    /// which is where [`Self::insert_network_interface`] records the primary address.
    ///
    /// Scoped to ONE VPC, the scope a private address is unique in: an interface of another
    /// VPC holding the same address holds an address of that VPC's own space, so it is not
    /// the holder of this one.
    pub fn interface_holding_private_ip(
        &self,
        vpc_id: &str,
        address: &str,
    ) -> Option<(String, bool)> {
        self.interfaces_holding_private_ip(address)
            .find(|(_, interface, _)| interface.vpc_id.as_deref() == Some(vpc_id))
            .map(|(network_interface_id, _, primary)| (network_interface_id.clone(), primary))
    }

    /// WHERE an address is held, for a reader that has only the address: the VPC and the
    /// network interface of the first interface of the account holding `address` as a private
    /// IPv4 address — `None` when none does.
    ///
    /// A READ ONLY, and the entry point for a caller that cannot name the VPC itself, such as
    /// a packet between two addresses: the VPC it answers is the one to ask every FURTHER
    /// question of that packet in ([`Self::interface_holding_private_ip`]), because the
    /// addresses of one conversation belong to one VPC — a private address identifies a
    /// resource only within its own.
    pub fn any_interface_holding_private_ip(&self, address: &str) -> Option<(String, String)> {
        self.interfaces_holding_private_ip(address)
            .next()
            .map(|(network_interface_id, interface, _)| {
                (
                    Self::address_scope(interface.vpc_id.as_deref()).to_string(),
                    network_interface_id.clone(),
                )
            })
    }

    /// Every interface of the account holding `address` as a private IPv4 address, as
    /// `(its id, the record, whether it holds the address as its PRIMARY one)`.
    ///
    /// The ONE scan behind both readers of "who holds this address"
    /// ([`Self::interface_holding_private_ip`] and
    /// [`Self::any_interface_holding_private_ip`]), so the two cannot drift apart over which
    /// entry of an interface answers for an address or which of them is the primary one. An
    /// entry that carries no `Primary` is read as primary exactly when it leads the list,
    /// which is where [`Self::insert_network_interface`] records the primary address.
    fn interfaces_holding_private_ip<'a>(
        &'a self,
        address: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a NetworkInterface, bool)> {
        self.network_interfaces
            .iter()
            .filter_map(move |(network_interface_id, interface)| {
                interface
                    .private_ip_addresses
                    .iter()
                    .flatten()
                    .enumerate()
                    .find(|(_, entry)| entry.private_ip_address.as_deref() == Some(address))
                    .map(|(index, entry)| {
                        (
                            network_interface_id,
                            interface,
                            entry.primary.unwrap_or(index == 0),
                        )
                    })
            })
    }

    /// The SECONDARY private IPv4 addresses the interface `network_interface_id` holds —
    /// every address on it but the primary one it was created with — in the order the record
    /// carries them.
    ///
    /// A READ ONLY, and the ONE definition of "an address an assignment added to this
    /// interface": the set an unassignment may take from, read with the same primary-vs-
    /// secondary question [`Self::interface_holding_private_ip`] answers (an entry that
    /// carries no `Primary` is primary exactly when it leads the list), so the two cannot
    /// disagree about which addresses those are. Empty for an interface this store does not
    /// hold, and for one that holds only its primary address.
    pub fn secondary_private_ips_of_interface(&self, network_interface_id: &str) -> Vec<String> {
        self.network_interfaces
            .get(network_interface_id)
            .into_iter()
            .flat_map(|interface| interface.private_ip_addresses.iter().flatten().enumerate())
            .filter(|(index, entry)| !entry.primary.unwrap_or(*index == 0))
            .filter_map(|(_, entry)| entry.private_ip_address.clone())
            .collect()
    }

    /// Take the SECONDARY private IPv4 address `address` off the interface
    /// `network_interface_id` as an UNASSIGNMENT does, and answer whether it held it as one.
    ///
    /// [`Self::release_secondary_private_ip`] plus the one thing an unassignment owes the
    /// rest of the account: an Elastic IP address bound to the address goes back to being
    /// merely allocated ([`Self::detach_elastic_ip`], which ends both halves of one
    /// association). An address record naming a private address the interface no longer holds
    /// would be an association one of its two readers could still see, so the two move
    /// together here — the same rule the one association writer keeps.
    ///
    /// `false` — and NOTHING changed — exactly when the release answers `false`: the store
    /// holds no such interface, the interface does not hold the address, or it holds it as
    /// its primary one.
    pub fn unassign_secondary_private_ip(
        &mut self,
        network_interface_id: &str,
        address: &str,
    ) -> bool {
        let bound_elastic_ip = self
            .network_interfaces
            .get(network_interface_id)
            .and_then(|interface| interface.private_ip_addresses.as_ref())
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.private_ip_address.as_deref() == Some(address))
            })
            .and_then(|entry| entry.association.as_ref())
            .and_then(|association| association.allocation_id.clone());
        if !self.release_secondary_private_ip(network_interface_id, address) {
            return false;
        }
        if let Some(allocation_id) = bound_elastic_ip {
            self.detach_elastic_ip(&allocation_id);
        }
        true
    }

    /// Record `addresses` on the interface `network_interface_id` as SECONDARY private IPv4
    /// addresses, and answer whether the interface was there to record them on.
    ///
    /// The same bookkeeping [`Self::insert_network_interface`] does for the addresses an
    /// interface is created with, for addresses added to one that already exists: each
    /// address leaves the one in-use pool
    /// ([`Self::private_ip_in_use`] reads it), is charged against the store's byte budget
    /// the way [`network_interface_payload_bytes`] counts it, and comes off the subnet's
    /// `AvailableIpAddressCount`. [`Self::release_secondary_private_ip`] is the exact
    /// reverse.
    ///
    /// A private DNS name is the PRIMARY address's ([`private_dns_name`]), so an address
    /// recorded here — a secondary one by definition — carries the member EMPTY, exactly as
    /// [`Self::insert_network_interface`] records the secondary addresses an interface is
    /// created with.
    pub fn assign_secondary_private_ips(
        &mut self,
        network_interface_id: &str,
        addresses: &[String],
    ) -> bool {
        let Some(interface) = self.network_interfaces.get_mut(network_interface_id) else {
            return false;
        };
        let subnet_id = interface.subnet_id.clone();
        // The VPC the interface belongs to: a private address is taken inside ITS VPC, and
        // the same address in another VPC is another address. An interface this store holds
        // no VPC for takes it in the pool for a resource outside any VPC.
        let vpc_id = Self::address_scope(interface.vpc_id.as_deref()).to_string();
        let entries = interface.private_ip_addresses.get_or_insert_with(Vec::new);
        for address in addresses {
            entries.push(NetworkInterfacePrivateIpAddress {
                // No Elastic IP address is associated with an address until something
                // associates one.
                association: None,
                // An address an assignment adds is a SECONDARY address: the interface keeps
                // the primary one it already had.
                primary: Some(false),
                // The interface's resolved private DNS name names its primary address; a
                // secondary address reports the member with no name in it.
                private_dns_name: Some(String::new()),
                private_ip_address: Some(address.clone()),
            });
        }
        let charged: usize = addresses.iter().map(String::len).sum();
        self.add_stored_bytes(charged);
        for address in addresses {
            self.take_private_ip(&vpc_id, address);
        }
        if let Some(subnet) = subnet_id.and_then(|subnet_id| self.subnets.get_mut(&subnet_id)) {
            let taken = i32::try_from(addresses.len()).unwrap_or(i32::MAX);
            subnet.available_ip_address_count = Some(
                subnet
                    .available_ip_address_count
                    .unwrap_or_default()
                    .saturating_sub(taken)
                    .max(0),
            );
        }
        true
    }

    /// Take the SECONDARY private IPv4 address `address` off the interface
    /// `network_interface_id`, and answer whether it held it as one.
    ///
    /// The exact reverse of [`Self::assign_secondary_private_ips`]: the entry goes, its
    /// bytes go back to the store's budget, the address goes back to the one in-use pool so
    /// something else can be given it, and the subnet gets its
    /// `AvailableIpAddressCount` back.
    ///
    /// `false` — and NOTHING changed — when this store holds no such interface, when the
    /// interface does not hold the address, or when it holds it as its PRIMARY address: an
    /// interface cannot be left without the primary address it was created with, so that
    /// one is not a secondary address to take off.
    pub fn release_secondary_private_ip(
        &mut self,
        network_interface_id: &str,
        address: &str,
    ) -> bool {
        let Some(interface) = self.network_interfaces.get_mut(network_interface_id) else {
            return false;
        };
        let subnet_id = interface.subnet_id.clone();
        let vpc_id = Self::address_scope(interface.vpc_id.as_deref()).to_string();
        let Some(entries) = interface.private_ip_addresses.as_mut() else {
            return false;
        };
        let Some(position) = entries
            .iter()
            .position(|entry| entry.private_ip_address.as_deref() == Some(address))
        else {
            return false;
        };
        if entries[position].primary.unwrap_or(position == 0) {
            return false;
        }
        entries.remove(position);
        self.release_stored_bytes(address.len());
        self.release_private_ip(&vpc_id, address);
        if let Some(subnet) = subnet_id.and_then(|subnet_id| self.subnets.get_mut(&subnet_id)) {
            subnet.available_ip_address_count = Some(
                subnet
                    .available_ip_address_count
                    .unwrap_or_default()
                    .saturating_add(1),
            );
        }
        true
    }

    /// Put back every secondary private IPv4 address a half-finished REASSIGNMENT had
    /// already taken off the interface that held it, as `moved` recorded them
    /// (`(network_interface_id, address)`, as [`Self::release_secondary_private_ip`] was
    /// asked for each).
    ///
    /// The counterpart of [`Self::release_private_ips`] for the addresses a move takes from
    /// ANOTHER interface: a reassignment that is abandoned part way has to leave every donor
    /// holding what it held, or an address is held by nothing for the lifetime of the store.
    /// An address only ever moves off an interface that held it as a SECONDARY address, so
    /// putting it back as one restores exactly what was taken.
    pub fn restore_secondary_private_ips(&mut self, moved: &[(String, String)]) {
        for (network_interface_id, address) in moved {
            let _ = self
                .assign_secondary_private_ips(network_interface_id, ::std::slice::from_ref(address));
        }
    }
}
