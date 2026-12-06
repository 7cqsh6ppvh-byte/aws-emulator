// SPDX-License-Identifier: CC0-1.0

//! The names this service's DB INSTANCES answer at inside the VPC they are placed in, as the
//! components of other crates that resolve a query asked inside that VPC reach them.
//!
//! `Endpoint$Address` is "the DNS address of the DB instance" — the name a client is told to
//! connect to — and inside the VPC the instance's DB subnet group sits in that name resolves
//! to the address the instance holds on the interface this service had Amazon EC2 create for
//! it in one of the group's subnets ([`super::instance_interfaces`]). So:
//!
//! * an instance's OWN published endpoint name answers exactly that instance's address;
//! * every OTHER name under the zone those names sit in — the Region's endpoint zone, shared
//!   by every DB instance of the Region — is a name this service publishes nothing at, which
//!   the zone's own authority establishes does not exist;
//! * a name under no such zone is left to the resolver's own reading, since this service
//!   decides nothing about it.
//!
//! An instance whose data plane this emulator SERVES publishes the ADDRESS that plane is
//! answered at rather than a name ([`super::DbInstanceRecord::endpoint_address`]), so it
//! publishes no name in any zone and this register answers for none of its own: an address
//! literal is not a name a resolver is asked about.
//!
//! Which names those are and which address each one stands for are this service's records, so
//! this module records that reading in the register the carrying components ask
//! ([`::service_common::vpc_resource_names`]) instead of either side holding a copy of the
//! instances or the addresses. The reading is taken PER QUERY, off the very store this
//! service's own operations write — so an instance that has just been created, renamed or
//! deleted is observed by the next query.
//!
//! An instance is answered for only inside the VPC Amazon EC2 reported its interface in: the
//! same name asked in another VPC is a name nothing of that VPC holds, which is what the real
//! resolver answers for a database that is not on its network.
//!
//! LOCK ORDER: the register is asked with no guard of the carrying component held, and this
//! reading takes only this service's own store and releases it before answering.

use ::std::net::Ipv4Addr;
use ::std::sync::Arc;

use ::service_common::vpc_resource_names::{
    InVpcNameAnswer, VpcResourceNameRegister, VpcResourceNames,
};

use super::ComAmazonawsRdsAmazonrdsv19State;

/// This service's store, as the register asks it about a name.
#[derive(Clone)]
pub struct InstanceEndpointNames(::engine::ServiceState<ComAmazonawsRdsAmazonrdsv19State>);

/// Written by hand rather than derived: what is diagnosable here is how many instances the
/// store holds names for, which is read off the store itself.
impl ::std::fmt::Debug for InstanceEndpointNames {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("InstanceEndpointNames")
            .field("instances", &self.0.lock().db_instances.len())
            .finish()
    }
}

impl VpcResourceNames for InstanceEndpointNames {
    fn in_vpc_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
        self.0.lock().instance_endpoint_name_answer(vpc_id, name)
    }
}

/// Record this service as what answers its DB instances' endpoint names inside the engine's
/// VPCs, which the service does when it is mounted on one
/// ([`crate::service::EmulatedService::new`]).
///
/// A component of ANOTHER crate that resolves a query asked inside a VPC — the DNS server of
/// the VPC a running function is attached to — then reads the names and the addresses out of
/// that register instead of holding a copy of them.
pub fn register_as_the_vpc_instance_names<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(register), Some(state)) = (
        VpcResourceNameRegister::of(engine),
        super::service_state(engine),
    ) {
        register.registering(
            super::ARN_NAMESPACE,
            Arc::new(InstanceEndpointNames(state)),
        );
    }
}

impl ComAmazonawsRdsAmazonrdsv19State {
    /// What this service answers for `name` asked inside the VPC `vpc_id`, and `None` for a
    /// name under no endpoint zone of its own — a name nothing of this service's is known by.
    ///
    /// The instance is the one whose published endpoint name the asked name IS, and it answers
    /// only inside the VPC its own interface was reported in; every other name under the zone
    /// that instance's name sits in is a name the zone establishes does not exist.
    #[must_use]
    pub fn instance_endpoint_name_answer(
        &self,
        vpc_id: &str,
        name: &str,
    ) -> Option<InVpcNameAnswer> {
        let asked = name.trim().trim_end_matches('.').to_ascii_lowercase();
        if asked.is_empty() || vpc_id.is_empty() {
            return None;
        }
        // Whether any instance of this VPC publishes its endpoint name under the zone the
        // asked name sits in, which is what makes the name one this service answers for at
        // all.
        let mut under_an_endpoint_zone = false;
        for instance in self.db_instances.values() {
            let Some(placed) = &instance.vpc_interface else {
                continue;
            };
            if placed.vpc_id != vpc_id {
                continue;
            }
            // The value the instance PUBLISHES, read through the one projection the control
            // plane publishes it by. A resource whose plane this emulator serves publishes the
            // ADDRESS that plane answers at, which names no zone at all
            // ([`endpoint_zone_of`]), so such an instance is answered for by nothing here.
            let published = instance.endpoint_address().to_ascii_lowercase();
            let Some(zone) = endpoint_zone_of(&published) else {
                continue;
            };
            if published == asked {
                // The address EC2 assigned the interface it created for this instance, which
                // is the address inside the VPC the instance answers at. One it reported in no
                // form this resolver can answer with leaves the name EXISTING and carrying no
                // address, rather than absent.
                return Some(match placed.private_address.parse::<Ipv4Addr>() {
                    Ok(address) => InVpcNameAnswer::Addresses(vec![address]),
                    Err(_) => InVpcNameAnswer::Addresses(Vec::new()),
                });
            }
            if asked.ends_with(&format!(".{zone}")) {
                under_an_endpoint_zone = true;
            }
        }
        under_an_endpoint_zone.then_some(InVpcNameAnswer::Nonexistent)
    }
}

/// The ZONE a published DB instance endpoint name sits in: everything behind its first two
/// labels — the instance's own identifier and the server-assigned label behind it
/// ([`super::mint_endpoint_host`]) — which is the zone every endpoint name of that Region
/// shares and therefore the zone this service answers out of.
///
/// `None` for a published value that is no such name: an address literal, and anything with
/// fewer labels than the form carries, neither of which names a zone at all.
fn endpoint_zone_of(published: &str) -> Option<&str> {
    if published.parse::<::std::net::IpAddr>().is_ok() {
        return None;
    }
    let (_identifier, behind) = published.split_once('.')?;
    let (_minted, zone) = behind.split_once('.')?;
    // The zone itself is a name of more than one label; a two-label remainder is no endpoint
    // zone of this service.
    zone.contains('.').then_some(zone)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the zone a published endpoint name sits in is everything behind its first two
    /// labels, and a published value that is no such name names no zone.
    #[test]
    fn the_endpoint_zone_is_the_name_behind_the_instance_and_minted_labels() {
        // The rows span what the reading generalises over: the published forms an endpoint
        // member carries — a name in the control plane's own domain, one in the zone this
        // process announces in — and the values that are no such name at all.
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "a name in the control plane's endpoint domain",
                "db1.abcdefghijkl.us-west-2.rds.amazonaws.com",
                Some("us-west-2.rds.amazonaws.com"),
            ),
            (
                "another control plane's domain",
                "db1.abcdefghijkl.eu-central-1.docdb.amazonaws.com",
                Some("eu-central-1.docdb.amazonaws.com"),
            ),
            ("an IPv4 address literal", "127.0.0.1", None),
            ("an IPv6 address literal", "::1", None),
            ("a bare host name", "localhost", None),
            ("a two-label remainder", "db1.abcdefghijkl.local", None),
        ];
        for (case, published, expected) in rows {
            let zone = endpoint_zone_of(published);
            assert_eq!(
                zone, *expected,
                "case {case:?}: expected the zone {expected:?}, got {zone:?}"
            );
        }
    }
}
