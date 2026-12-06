// SPDX-License-Identifier: CC0-1.0

//! The multicast GROUPS a transit gateway multicast domain carries: which network interface
//! is registered with which group, and whether it is registered as a member, as a source, or
//! as both.
//!
//! A group has no id of its own — it is named by the IP address assigned to it
//! (`TransitGatewayMulticastGroup$GroupIpAddress`) inside one domain — and an entry of it is
//! named by the network interface registered with it, so the registrations of one domain are
//! keyed by that pair ([`MulticastGroupRegistrations`]). Everything an entry reports BESIDE
//! those two values (the subnet, the attachment the subnet is reached through, the resource
//! that attachment attaches and the account owning it) is a fact of the domain's subnet
//! association rather than of the request, so it is read off the stored association when the
//! registration is made.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every
//! other primitive there.

use super::*;
// The modelled shape a stored registration reports one group entry as. Named here because
// this module reaches the service's shapes through `super::*`, which re-exports only the
// ones the store's other records are built from.
use crate::ops::types::TransitGatewayMulticastGroup;

/// A registration a caller MADE, as the `MembershipType` enum spells it
/// (`smithy_query(query="shape",shape="MembershipType")`, whose values are `static | igmp`):
/// the type reported for a member or a source a register call put in the group, as against
/// the `igmp` entries a multicast-enabled host joins a group with itself.
pub const MULTICAST_MEMBERSHIP_TYPE_STATIC: &str = "static";

/// Which side of a multicast group a registration puts the interface on: the ONE difference
/// between `RegisterTransitGatewayMulticastGroupSources` ("A multicast source is a network
/// interface attached to a supported instance that SENDS multicast traffic") and
/// `RegisterTransitGatewayMulticastGroupMembers` ("A member is a network interface associated
/// with a supported EC2 instance that RECEIVES multicast traffic").
///
/// Both roles live in one record because the model reports them as two flags of one group
/// entry (`TransitGatewayMulticastGroup$GroupMember` and `$GroupSource`), so an interface
/// registered on both sides of a group is one entry carrying both rather than two entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MulticastGroupRole {
    /// A receiver of the group's traffic.
    Member,
    /// A sender of the group's traffic.
    Source,
}

/// One network interface's registration with one transit gateway multicast group.
///
/// Flattened rather than holding the modelled [`TransitGatewayMulticastGroup`], whose every
/// member is optional: a registration always knows the group, the interface and the
/// association it was made through, and [`Self::view`] builds the modelled shape when one is
/// reported — the arrangement [`MulticastDomainAssociationRecord`] has for an association.
#[derive(Debug, Clone)]
pub struct TransitGatewayMulticastGroupRecord {
    /// "The IP address assigned to the transit gateway multicast group"
    /// (`TransitGatewayMulticastGroup$GroupIpAddress`), as the register call named it.
    pub group_ip_address: String,
    /// The network interface registered with the group.
    pub network_interface_id: String,
    /// The subnet that interface is in, which the domain reaches it through.
    pub subnet_id: String,
    /// The attachment the subnet is associated with the domain through.
    pub transit_gateway_attachment_id: String,
    /// The resource that attachment attaches.
    pub resource_id: String,
    /// That resource's `TransitGatewayAttachmentResourceType`.
    pub resource_type: String,
    /// The account that owns the resource.
    pub resource_owner_id: String,
    /// Whether the interface receives the group's traffic
    /// (`TransitGatewayMulticastGroup$GroupMember`).
    pub group_member: bool,
    /// Whether the interface sends the group's traffic
    /// (`TransitGatewayMulticastGroup$GroupSource`).
    pub group_source: bool,
}

impl TransitGatewayMulticastGroupRecord {
    /// The modelled `TransitGatewayMulticastGroup` a report of this record answers with.
    ///
    /// The ONE projection of a stored registration, on the contract of
    /// [`MulticastDomainAssociationRecord::view`]: the register call that made the
    /// registration and every later reader of it answer with this, so they cannot report one
    /// group entry differently.
    ///
    /// "The member type (for example, `static`)" (`$MemberType`) and "The source type"
    /// (`$SourceType`) are the type of the registration each flag stands for, so each is
    /// reported for the side the interface is actually registered on and left absent for the
    /// side it is not — a registration a caller made is
    /// [`MULTICAST_MEMBERSHIP_TYPE_STATIC`].
    pub fn view(&self) -> TransitGatewayMulticastGroup {
        TransitGatewayMulticastGroup {
            group_ip_address: Some(self.group_ip_address.clone()),
            transit_gateway_attachment_id: Some(self.transit_gateway_attachment_id.clone()),
            subnet_id: Some(self.subnet_id.clone()),
            resource_id: Some(self.resource_id.clone()),
            resource_type: Some(self.resource_type.clone()),
            resource_owner_id: Some(self.resource_owner_id.clone()),
            network_interface_id: Some(self.network_interface_id.clone()),
            group_member: Some(self.group_member),
            group_source: Some(self.group_source),
            member_type: self
                .group_member
                .then(|| MULTICAST_MEMBERSHIP_TYPE_STATIC.to_string()),
            source_type: self
                .group_source
                .then(|| MULTICAST_MEMBERSHIP_TYPE_STATIC.to_string()),
        }
    }

    /// The pair this registration is keyed by inside its domain: the group it is in, then the
    /// interface registered with it.
    pub fn key(&self) -> MulticastGroupKey {
        (
            self.group_ip_address.clone(),
            self.network_interface_id.clone(),
        )
    }

    /// What storing this registration costs against the store's one byte budget: the fixed
    /// per-record overhead every stored record costs plus the caller-supplied bytes it keeps,
    /// charged the way this crate's writer of a multicast domain association charges one.
    pub fn stored_bytes(&self) -> usize {
        STORED_RECORD_OVERHEAD_BYTES
            + self.group_ip_address.len()
            + self.network_interface_id.len()
            + self.subnet_id.len()
            + self.transit_gateway_attachment_id.len()
            + self.resource_id.len()
    }
}

/// What names one registration inside a domain: the group's IP address, then the network
/// interface registered with it.
pub type MulticastGroupKey = (String, String);

/// Every group registration of ONE multicast domain, by the pair that names one.
///
/// Ordered by that pair, so a report of a domain's groups walks the registrations of one
/// group together and a walk of them is stable across calls.
pub type MulticastGroupRegistrations =
    BTreeMap<MulticastGroupKey, TransitGatewayMulticastGroupRecord>;

/// Refuse a request whose `GroupIpAddress` is no multicast address: HTTP 400
/// [`INVALID_PARAMETER_VALUE`], in the template this service refuses a member's VALUE with.
///
/// A transit gateway multicast group is named by a multicast address — IPv4 `224.0.0.0/4` or
/// IPv6 `ff00::/8`, the ranges IANA reserves for multicast and the standard library's own
/// `is_multicast` answers for — so a unicast address, or a value that is no IP address at
/// all, names no group this operation could register anything with.
pub fn invalid_multicast_group_ip_address<E>(group_ip_address: &str) -> Scaffolded<E> {
    invalid_parameter_value(format!(
        "Invalid value '{echoed}' for groupIpAddress. It must be a multicast address",
        echoed = echoed_resource_id(group_ip_address),
    ))
}

/// The group IP address a register or deregister call names, or the refusal EC2 answers for a
/// request that names none or names one that is no multicast address.
///
/// The ONE reading of that member, so every operation naming a group by its address refuses
/// the same value the same way: a group is identified by its address and nothing else, so a
/// request that leaves it out asks for work on no group at all — EC2's `MissingParameter`,
/// not an empty success.
pub fn require_multicast_group_ip_address<E>(
    group_ip_address: Option<&str>,
) -> Result<String, Scaffolded<E>> {
    let Some(group_ip_address) = group_ip_address else {
        return Err(missing_parameter(
            "The request must contain the parameter GroupIpAddress",
        ));
    };
    let is_multicast = match group_ip_address.parse::<::std::net::IpAddr>() {
        Ok(address) => address.is_multicast(),
        Err(_) => false,
    };
    if !is_multicast {
        return Err(invalid_multicast_group_ip_address(group_ip_address));
    }
    Ok(group_ip_address.to_string())
}

impl ComAmazonawsEc2Amazonec2State {
    /// Every group registration the multicast domain `domain_id` holds, in the pair order
    /// [`MulticastGroupRegistrations`] keeps them in; nothing at all for a domain no
    /// registration was ever made in.
    ///
    /// The ONE reader of that store, so a search of a domain's groups and a register that
    /// resolves one cannot disagree about what is registered.
    pub fn multicast_group_registrations_of(
        &self,
        domain_id: &str,
    ) -> impl Iterator<Item = &TransitGatewayMulticastGroupRecord> {
        self.transit_gateway_multicast_group_registrations
            .get(domain_id)
            .into_iter()
            .flat_map(MulticastGroupRegistrations::values)
    }

    /// The registrations `network_interface_ids` ask for in the group `group_ip_address` of
    /// the multicast domain `domain_id`, or the refusal EC2 answers for the first id that
    /// cannot be registered.
    ///
    /// The ONE resolution a register of group members or group sources makes, so the two
    /// cannot differ on which request is admissible or on what a stored entry carries:
    ///
    /// * the domain is resolved through the crate's one reader of a
    ///   `TransitGatewayMulticastDomainId` ([`Self::require_transit_gateway_multicast_domain`]),
    ///   so an unknown or malformed id is refused here exactly as every other operation
    ///   refuses it;
    /// * an id naming no interface of the account is that interface's own `NotFound`, rather
    ///   than a registration of nothing;
    /// * "the transit gateway multicast domain" reaches an interface only through a SUBNET
    ///   associated with it, so an interface in a subnet the domain holds no association for
    ///   is refused on the value the request named it with, and one whose association has not
    ///   settled yet is refused for the state that association is in;
    /// * an interface named twice asks for ONE registration, so the answer carries the
    ///   interfaces the request named, once each, in the order it named them.
    ///
    /// Nothing is written: the records come back for the caller to charge and store
    /// ([`Self::register_multicast_group_registrations`]), so a request the byte budget has no
    /// room for stores none of what it asked for.
    pub fn resolve_multicast_group_registrations<E>(
        &self,
        domain_id: &str,
        group_ip_address: &str,
        network_interface_ids: &[String],
        role: MulticastGroupRole,
    ) -> Result<Vec<TransitGatewayMulticastGroupRecord>, Scaffolded<E>> {
        let domain = self.require_transit_gateway_multicast_domain(domain_id)?;
        let mut resolved: Vec<TransitGatewayMulticastGroupRecord> =
            Vec::with_capacity(network_interface_ids.len());
        let mut named: BTreeSet<&str> = BTreeSet::new();
        for network_interface_id in network_interface_ids {
            // An id named twice asks for the ONE registration its first occurrence already
            // resolved, so the repeat is dropped before any lookup it would only repeat. The
            // refusal order is the request's own either way: an id that cannot be registered
            // has already been refused at its first occurrence.
            if !named.insert(network_interface_id.as_str()) {
                continue;
            }
            let interface = self
                .network_interfaces
                .get(network_interface_id)
                .ok_or_else(|| invalid_network_interface_id_not_found(network_interface_id))?;
            let subnet_id = interface.subnet_id.clone().unwrap_or_default();
            let association = domain
                .associations
                .iter()
                .find(|association| association.subnet_id == subnet_id)
                .ok_or_else(|| {
                    invalid_parameter_value(format!(
                        "Invalid value '{network_interface_id}' for networkInterfaceId. The \
                         interface is not in a subnet associated with the transit gateway \
                         multicast domain '{domain_id}'"
                    ))
                })?;
            // An association still being carried out does not reach the interface yet, so a
            // registration through it is refused for the state the association is in and
            // NOTHING is written — which is also what makes the move the clock owes that
            // association a precondition of this call.
            if association.state != MULTICAST_ASSOCIATION_STATE_ASSOCIATED {
                return Err(incorrect_state_of(
                    RESOURCE_TYPE_SUBNET,
                    &subnet_id,
                    &association.state,
                ));
            }
            resolved.push(TransitGatewayMulticastGroupRecord {
                group_ip_address: group_ip_address.to_string(),
                network_interface_id: network_interface_id.clone(),
                subnet_id,
                transit_gateway_attachment_id: association.transit_gateway_attachment_id.clone(),
                resource_id: association.resource_id.clone(),
                resource_type: association.resource_type.clone(),
                resource_owner_id: association.resource_owner_id.clone(),
                group_member: role == MulticastGroupRole::Member,
                group_source: role == MulticastGroupRole::Source,
            });
        }
        Ok(resolved)
    }

    /// Store `registrations` as group registrations of the multicast domain `domain_id`, and
    /// charge what they add to the store's byte budget.
    ///
    /// The ONE place a group registration is written, the way
    /// [`Self::insert_created_transit_gateway_multicast_domain`] is the one place a domain is
    /// created: a registration of an interface the group already carries on the OTHER side
    /// adds that side to the entry it already has rather than a second entry — the model
    /// reports both sides as flags of one entry — and a registration the group already carries
    /// is left exactly as it stands, so registering twice stores one entry and charges for
    /// one.
    pub fn register_multicast_group_registrations(
        &mut self,
        domain_id: &str,
        registrations: Vec<TransitGatewayMulticastGroupRecord>,
    ) {
        let mut charged = 0;
        let held = self
            .transit_gateway_multicast_group_registrations
            .entry(domain_id.to_string())
            .or_default();
        for registration in registrations {
            match held.get_mut(&registration.key()) {
                // Already registered on one side of the group: the side this call registers
                // is added to the entry the store holds, and nothing else about it changes.
                Some(stored) => {
                    stored.group_member |= registration.group_member;
                    stored.group_source |= registration.group_source;
                }
                None => {
                    charged += registration.stored_bytes();
                    held.insert(registration.key(), registration);
                }
            }
        }
        // Charged once the records are in the store, so the budget counts what is actually
        // held.
        self.add_stored_bytes(charged);
    }

    /// Take each interface of `network_interface_ids` off the side `role` names of the group
    /// `group_ip_address` of the multicast domain `domain_id`, and answer the interfaces that
    /// WERE on that side and now are not.
    ///
    /// The ONE place a group registration is removed, as
    /// [`Self::register_multicast_group_registrations`] is the one place one is written, so the
    /// deregister of a group's members and the deregister of its sources cannot take one off
    /// differently. The two sides are independent registrations of one interface — the model
    /// reports them as two flags of one entry — so an interface left on the OTHER side keeps
    /// its entry, and one left on neither side is no longer part of the group at all: its
    /// entry goes and the bytes it was charged are given back.
    ///
    /// An interface the group does not carry on that side is not an error here: it is simply
    /// not among the interfaces answered, the caller having already resolved every id the
    /// request named.
    pub fn deregister_multicast_group_registrations(
        &mut self,
        domain_id: &str,
        group_ip_address: &str,
        network_interface_ids: &[String],
        role: MulticastGroupRole,
    ) -> Vec<String> {
        let Some(held) = self
            .transit_gateway_multicast_group_registrations
            .get_mut(domain_id)
        else {
            return Vec::new();
        };
        let mut taken: Vec<String> = Vec::new();
        let mut given_back = 0;
        let mut emptied: Vec<MulticastGroupKey> = Vec::new();
        for network_interface_id in network_interface_ids {
            let key = (
                group_ip_address.to_string(),
                network_interface_id.to_string(),
            );
            let Some(stored) = held.get_mut(&key) else {
                continue;
            };
            let was_on = match role {
                MulticastGroupRole::Member => stored.group_member,
                MulticastGroupRole::Source => stored.group_source,
            };
            if !was_on {
                continue;
            }
            match role {
                MulticastGroupRole::Member => stored.group_member = false,
                MulticastGroupRole::Source => stored.group_source = false,
            }
            taken.push(network_interface_id.clone());
            if !stored.group_member && !stored.group_source {
                given_back += stored.stored_bytes();
                emptied.push(key);
            }
        }
        for key in emptied {
            held.remove(&key);
        }
        self.release_stored_bytes(given_back);
        taken
    }
}
