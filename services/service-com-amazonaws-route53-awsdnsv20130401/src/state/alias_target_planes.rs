// SPDX-License-Identifier: CC0-1.0

//! WHICH service's resource answers at the ADDRESS an `AliasTarget` names.
//!
//! An alias target names the resource it routes to by the hosted zone that
//! resource lives in and its own name inside that zone, and a resource of THIS
//! emulator publishes no name: its data plane is reached at the `host:port` the
//! service that opened the listener reported, so that `host:port` is what a
//! record set aliasing it carries. Nobody can read a service off an address, so
//! the service that OPENED the listener is read back from the engine-wide
//! registers it recorded itself in — the register a service that serves its own
//! plane in process writes
//! ([`::service_common::dialable_data_planes`]) and the one a service that only
//! announces which service answers there writes
//! ([`::service_common::published_data_planes`]). Both are held in the SAME
//! shared engine this service's own store lives in, so an address a create
//! published is the address an alias is judged against, and an address whose
//! listener has closed resolves to nothing again.
//!
//! That answer is what [`super::alias_target_zones`] holds the target against:
//! the published target zones are one id per service, so an address lies within
//! the zone it was declared under exactly when the service answering there is
//! that zone's own.
//!
//! Read with NO store of this service locked, like every other cross-service
//! read a handler makes, and it takes no lock of its own beyond the register's.

/// The signing name of the service answering at the address `target` names, or
/// `None` when `target` names no address at all or names one this emulator has
/// published nothing at.
///
/// `target` is an `AliasTarget$DNSName` in presentation form, so it is read
/// through the same reading of an address every other alias target is
/// ([`super::dns_name_address`]), and the authority is split into host and port
/// by the one shared reading of how a client addresses a data plane
/// (`::service_common::data_plane_addressing`) — the port being part of what
/// picks one listener out of the addresses this machine serves.
#[must_use]
pub fn alias_target_served_by<Eng: Send + Sync + 'static>(
    engine: &Eng,
    target: &str,
) -> Option<String> {
    let authority = target_authority(target)?;
    let host = ::service_common::data_plane_addressing::host_only(&authority).to_string();
    let port = ::service_common::data_plane_addressing::addressed_port(Some(&authority))
        .and_then(|port| u16::try_from(port).ok());
    if let Some(planes) = ::service_common::dialable_data_planes::DialablePlanes::of(engine) {
        // A client that dialled one spelling of this machine's loopback interface
        // reaches a listener opened on another, which is the register's own
        // reading of an address: the alias is judged by the same one.
        let served = match port {
            Some(port) => planes.dialable(&host, port).map(|dialed| dialed.served_by),
            None => planes.served_by(&authority),
        };
        if served.is_some() {
            return served;
        }
    }
    ::service_common::published_data_planes::PublishedPlanes::of(engine)
        .and_then(|planes| planes.answering_service(&authority))
}

/// The `host:port` an alias target spells, for a target that names an ADDRESS,
/// and `None` for one that names a host.
///
/// The name is read in presentation form through the same label parse every
/// other name in this store is identified by, so an address written literally
/// and one written with the `:` of its port as an escape code name the same
/// address the caller submitted.
fn target_authority(target: &str) -> Option<String> {
    super::dns_name_address(target)?;
    Some(super::dns_name_text(target))
}
