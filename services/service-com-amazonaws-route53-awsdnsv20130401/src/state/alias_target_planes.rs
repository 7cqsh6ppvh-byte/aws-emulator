// SPDX-License-Identifier: CC0-1.0

//! WHICH service's resource answers at the ADDRESS an `AliasTarget` names.
//!
//! An alias target names the resource it routes to by the hosted zone that
//! resource lives in and its own name inside that zone, and a resource of THIS
//! emulator is published as the address a client dials: the `host:port` the
//! service that opened the listener reported, or a NAME that service announces
//! that address under, which is what a record set aliasing it carries. Nobody can
//! read a service off either of them, so the service that OPENED the listener is
//! read back from the engine-wide registers it recorded itself in — the register
//! a service that serves its own plane in process writes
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
//! The same answer says WHICH ADDRESSES the resource an alias target names is
//! reached at, which is what a query for the alias is answered with
//! ([`crate::ops::test_dns_answer`]): a target this emulator serves a plane at
//! is an endpoint whose address is known here, and one it serves nothing at
//! carries no more than the address the caller wrote.
//!
//! Both registers are taken LAST by their own lock order and take no lock of
//! their own, so a reading here is safe with this service's store held — which
//! is where the answer path reads it — as well as with no store locked at all,
//! which is how the write path reads it.

/// The two registers, as a handle something that is NOT generic over the engine
/// holds: the answer path reads them for every alias it resolves
/// ([`crate::ops::test_dns_answer`]), and it is handed a handle rather than the
/// engine because the reading is the same for a query the checking tool
/// simulates and one a resolver asks over the wire.
///
/// Clone-cheap (each register is an `Arc` inside) and `'static`, so a component
/// that outlives the request that built it — the name servers of this service —
/// keeps one beside the store it answers out of. An engine that vends neither
/// register holds nothing, and then no address is one this emulator serves, which
/// is the position every address was in before a service published one.
#[derive(Debug, Clone, Default)]
pub struct ServedPlanes {
    /// The planes an in-process client may open a connection to.
    dialable: Option<::service_common::dialable_data_planes::DialablePlanes>,
    /// The addresses a service announced that it answers HTTP at.
    published: Option<::service_common::published_data_planes::PublishedPlanes>,
}

impl ServedPlanes {
    /// The registers of the SAME shared engine this service's own store lives
    /// in, so an address a create published is the address an alias is resolved
    /// against.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        Self {
            dialable: ::service_common::dialable_data_planes::DialablePlanes::of(engine),
            published: ::service_common::published_data_planes::PublishedPlanes::of(engine),
        }
    }

    /// The signing name of the service answering at the address `target` names,
    /// or `None` when `target` names no address at all or names one this
    /// emulator has published nothing at.
    ///
    /// `target` is an `AliasTarget$DNSName` in presentation form, so it is read
    /// through the same reading of an address every other alias target is
    /// ([`super::dns_name_address`]), and the authority is split into host and
    /// port by the one shared reading of how a client addresses a data plane
    /// (`::service_common::data_plane_addressing`) — the port being part of what
    /// picks one listener out of the addresses this machine serves.
    #[must_use]
    pub fn served_by(&self, target: &str) -> Option<String> {
        let authority = target_authority(target)?;
        let host = ::service_common::data_plane_addressing::host_only(&authority).to_string();
        let port = ::service_common::data_plane_addressing::addressed_port(Some(&authority))
            .and_then(|port| u16::try_from(port).ok());
        if let Some(planes) = self.dialable.as_ref() {
            // A client that dialled one spelling of this machine's loopback
            // interface reaches a listener opened on another, which is the
            // register's own reading of an address: the alias is judged by the
            // same one.
            let served = match port {
                Some(port) => planes.dialable(&host, port).map(|dialed| dialed.served_by),
                None => planes.served_by(&authority),
            };
            if served.is_some() {
                return served;
            }
        }
        self.published
            .as_ref()
            .and_then(|planes| planes.answering_service(&authority))
    }

    /// Whether a data plane of THIS emulator answers at the address `target`
    /// names — which is what makes the target an endpoint whose addresses are
    /// known here, rather than an address the caller merely carried.
    #[must_use]
    pub fn serves(&self, target: &str) -> bool {
        self.served_by(target).is_some()
    }

    /// The ADDRESS the endpoint `target` names is reached at, for a target this emulator
    /// serves a plane at — and `None` for every other target, whose addresses nothing here
    /// knows.
    ///
    /// A service of this emulator publishes a resource's endpoint EITHER as the `host:port`
    /// a client dials or as a NAME it announces that address under, and such a name sits in
    /// the zone RFC 6761 reserves for the loopback interface the core binds its listeners on
    /// (`service_common::data_plane_addressing::names_the_loopback_interface`) — so the
    /// address behind the name is that interface. Read only where a plane really answers
    /// there, so a name nothing of this emulator stands behind resolves to no address at all.
    #[must_use]
    pub fn served_address(&self, target: &str) -> Option<::std::net::IpAddr> {
        if !self.serves(target) {
            return None;
        }
        if let Some(address) = super::dns_name_address(target) {
            return Some(address);
        }
        let authority = super::dns_name_text(target);
        let host = ::service_common::data_plane_addressing::host_only(&authority);
        ::service_common::data_plane_addressing::names_the_loopback_interface(host)
            .then_some(::std::net::IpAddr::V4(::std::net::Ipv4Addr::LOCALHOST))
    }
}

/// The signing name of the service answering at the address `target` names, for
/// a caller that holds the engine itself — the write path, which resolves one
/// target per change ([`ServedPlanes::served_by`] is the reading).
#[must_use]
pub fn alias_target_served_by<Eng: Send + Sync + 'static>(
    engine: &Eng,
    target: &str,
) -> Option<String> {
    ServedPlanes::of(engine).served_by(target)
}

/// The AUTHORITY an alias target spells: the `host[:port]` its labels join to, which is what
/// the registers hold a published endpoint under.
///
/// A resource of this emulator is published either as the address a client dials or as a name
/// it announces that address under, so BOTH are looked up here — the registers decide which
/// authorities anything answers at, and a target naming a host no listener was opened for
/// simply resolves to nothing, exactly as an address none was.
///
/// The name is read in presentation form through the same label parse every
/// other name in this store is identified by, so an address written literally
/// and one written with the `:` of its port as an escape code name the same
/// address the caller submitted.
fn target_authority(target: &str) -> Option<String> {
    let authority = super::dns_name_text(target);
    (!authority.is_empty()).then_some(authority)
}
