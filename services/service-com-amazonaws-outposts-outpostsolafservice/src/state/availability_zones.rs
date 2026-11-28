// SPDX-License-Identifier: CC0-1.0

//! Which Availability Zone a zone NAME and a zone ID are the two identities OF: the
//! pairing this service resolves one identity from the other with, and judges a
//! request that names both by.
//!
//! The two identifiers are not two spellings of one string. A zone NAME
//! (`us-west-2a`) is mapped onto a zone PER ACCOUNT — "to ensure that resources are
//! distributed across the Availability Zones for a Region, we independently map
//! Availability Zones to names for each Amazon Web Services account" (the Amazon EC2
//! User Guide's "Regions and Zones") — while a zone ID (`usw2-az2`) names the one
//! physical zone for every account alike. So which name goes with which id is a FACT
//! of the account's zone inventory rather than a function of the letter's position in
//! the alphabet, and Amazon EC2 is the service that owns that inventory: its
//! `DescribeAvailabilityZones` reports both identifiers of every zone the account
//! has.
//!
//! This service therefore READS the pairing off that inventory, exactly as it reads
//! what runs on an Outpost off EC2's own store ([`super::ec2_instances`]), so the
//! zone an Outpost reports by id is the zone it reports by name, and no two services
//! of one emulator place one zone name in two physical zones.
//!
//! A zone the inventory publishes no entry for carries no pairing to read, so the
//! identity the request did NOT name is left absent rather than filled from a
//! formula AWS publishes none of — the same answer this service already gives for a
//! zone of a region whose code carries no zone-ID abbreviation
//! ([`super::availability_zone_refusal`] takes such a pair on trust).
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like
//! every other primitive there.

use super::*;

/// The service that owns the account's Availability Zone inventory: it reports both
/// identifiers of each zone, so it holds the pairing between them.
use ::service_com_amazonaws_ec2_amazonec2 as ec2;

/// The `AvailabilityZoneId` of the zone an `AvailabilityZone` name names
/// (`us-west-2a` -> `usw2-az2` for this account), or `None` when no zone of that name
/// is published for the region the name belongs to — or when that region's code
/// carries no zone-ID abbreviation to write the id with.
///
/// The az NUMBER comes from the account's inventory (see this module's docs); the
/// abbreviation it is written against is the published `<area><word initials><number>`
/// form of the region code ([`region_abbreviation`]), which is the form the modelled
/// `AvailabilityZoneId` pattern wants.
pub fn availability_zone_id(zone: &str) -> Option<String> {
    let region = zone_name_region(zone)?;
    let abbreviation = region_abbreviation(&region)?;
    let index = account_zone_index(&region, zone)?;
    Some(format!("{abbreviation}-az{index}"))
}

/// The `AvailabilityZone` name of the zone an `AvailabilityZoneId` names
/// (`usw2-az2` -> `us-west-2a` for this account): the inverse of
/// [`availability_zone_id`], read off the same inventory, so the two agree on every
/// zone the account has.
pub fn availability_zone(zone_id: &str) -> Option<String> {
    let (abbreviation, index) = zone_id_parts(zone_id)?;
    let region = region_from_abbreviation(&abbreviation)?;
    account_zone_name(&region, index)
}

/// The zones the account has in `region`, each as its NAME and the `az<n>` number its
/// id carries.
///
/// One read of EC2's inventory, which is a derivation of the Region rather than
/// anything a caller created, so asking it changes nothing and two reads answer the
/// same zones. An inventory entry whose id is not the `<abbreviation>-az<n>` form this
/// API can name a zone by contributes nothing: there is no number to pair with.
fn account_zones(region: &str) -> Vec<(String, u32)> {
    ec2::state::availability_zones_in_region(region)
        .into_iter()
        .filter_map(|zone| {
            let (_, index) = zone_id_parts(&zone.zone_id)?;
            Some((zone.zone_name, index))
        })
        .collect()
}

/// The `az<n>` number the account's inventory maps the zone NAME `zone` of `region`
/// onto, or `None` when it publishes no zone of that name.
fn account_zone_index(region: &str, zone: &str) -> Option<u32> {
    account_zones(region)
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(zone))
        .map(|(_, index)| index)
}

/// The zone NAME the account's inventory maps `az<index>` of `region` onto, or `None`
/// when it publishes no zone with that number.
fn account_zone_name(region: &str, index: u32) -> Option<String> {
    account_zones(region)
        .into_iter()
        .find(|(_, published)| *published == index)
        .map(|(name, _)| name)
}
