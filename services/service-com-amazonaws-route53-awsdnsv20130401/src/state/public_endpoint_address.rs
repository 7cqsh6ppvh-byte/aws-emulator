// SPDX-License-Identifier: CC0-1.0

//! Which IP addresses a PUBLIC health check may be pointed at, and the sentence
//! one that cannot be reached from the internet is refused with.
//!
//! `HealthCheckConfig$IPAddress`: "Constraints: For a public health check
//! (`EndpointType` of `PUBLIC`, the default), Route 53 can't check the health of
//! endpoints for which the IP address is in local, private, non-routable, or
//! multicast ranges", pointing at RFC 5735 (special-use IPv4 addresses), RFC
//! 6598 (the shared address space) and RFC 5156 (special-use IPv6 addresses). A
//! health check reaches a public endpoint from checkers out on the internet, so
//! an address those checkers cannot route to is one no check could ever report a
//! status for — and that is refused at the request rather than accepted into a
//! health check that can only ever be unhealthy.
//!
//! A PRIVATE health check is the other half of the same member's documentation —
//! "if you specify `IPAddress`, it must be a private IPv4 or IPv6 address",
//! reached from the health check source's own network interfaces — so none of
//! this applies to one.
//!
//! The rule is a property of the ADDRESS, so it is stated once here and asked by
//! every operation that persists a health check's configuration: a create cannot
//! accept an address an update would refuse, nor the other way round.

use ::std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::ops::types::HealthCheckConfig;
use crate::state::health_check_member_given;
use crate::state::health_check_source::ENDPOINT_TYPE_PRIVATE;

/// The FIXED text a private (RFC 1918 / RFC 4193) address pointed at by a
/// non-private health check is refused with, before the address itself.
///
/// The one variable part is the address the request sent, appended verbatim: the
/// sentence names the parameter class that was wrong and the value that was
/// wrong, and claims nothing about what the account holds.
const PRIVATE_ADDRESS_FIXED_TEXT: &str =
    "Invalid parameter : PrivateIP supplied for a non private endpoint health check: ";

/// What a health checker out on the internet can do with an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reachability {
    /// An address a checker can route to: a health check may be pointed at it.
    Routable,
    /// An address in one of the ranges reserved for private use — RFC 1918 for
    /// IPv4, the RFC 4193 unique-local prefix for IPv6. Reachable, but only from
    /// inside the network that uses it, which is what a PRIVATE health check is
    /// for.
    Private,
    /// An address reserved for something other than globally routable unicast —
    /// this network, loopback, link-local, the shared address space, multicast,
    /// broadcast or a reserved block. No endpoint a checker could reach carries
    /// one.
    Forbidden,
}

/// Why `config`'s `IPAddress` cannot be health-checked from the internet, worded
/// as the WHOLE `InvalidInput` (HTTP 400) message, or `None` when it can.
///
/// Answers `None` for a configuration that names no address at all (the check
/// then resolves `FullyQualifiedDomainName` instead) and for a PRIVATE health
/// check, whose address is meant to be a private one.
pub fn refusal(config: &HealthCheckConfig) -> Option<String> {
    if config.endpoint_type.as_deref() == Some(ENDPOINT_TYPE_PRIVATE) {
        return None;
    }
    let address = config.ip_address.as_deref().map(str::trim)?;
    if !health_check_member_given(Some(address)) {
        return None;
    }
    // `IPAddress` carries the pattern that spells an IPv4 or an IPv6 address, so
    // the request boundary has already refused anything else with its own 400;
    // a value this cannot read is left to that check rather than reported here.
    let parsed: IpAddr = address.parse().ok()?;
    match reachability(parsed) {
        Reachability::Routable => None,
        Reachability::Private => Some(format!("{PRIVATE_ADDRESS_FIXED_TEXT}{address}")),
        // The address family is named as the API spells it, and the address is
        // the one the request sent.
        Reachability::Forbidden => {
            let family = if parsed.is_ipv4() { "IPv4" } else { "IPv6" };
            Some(format!("{family} address {address} is forbidden"))
        }
    }
}

/// What a health checker can do with `address`.
fn reachability(address: IpAddr) -> Reachability {
    match address {
        IpAddr::V4(address) => ipv4_reachability(address),
        IpAddr::V6(address) => ipv6_reachability(address),
    }
}

/// The IPv4 half: RFC 1918 private use, and the RFC 5735 / RFC 6598 blocks that
/// are not globally routable unicast.
fn ipv4_reachability(address: Ipv4Addr) -> Reachability {
    if address.is_private() {
        return Reachability::Private;
    }
    let octets = address.octets();
    // "This network" (0.0.0.0/8, the unspecified address among it), the shared
    // address space (100.64.0.0/10) and the reserved block (240.0.0.0/4, the
    // broadcast address among it) have no predicate of their own in the standard
    // library yet, so each is read off the leading octets.
    let this_network = octets[0] == 0;
    let shared = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    let reserved = (octets[0] & 0xf0) == 240;
    if address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || this_network
        || shared
        || reserved
    {
        return Reachability::Forbidden;
    }
    Reachability::Routable
}

/// The IPv6 half: the RFC 4193 unique-local prefix, and the RFC 5156 addresses
/// that are not globally routable unicast.
fn ipv6_reachability(address: Ipv6Addr) -> Reachability {
    // An IPv4-mapped address (`::ffff:10.0.0.1`), which the member's pattern
    // spells out, names an IPv4 endpoint: the range it lies in is the IPv4 one.
    if let Some(address) = address.to_ipv4_mapped() {
        return ipv4_reachability(address);
    }
    let segments = address.segments();
    // fc00::/7, "unique local addresses", has no stable predicate yet.
    if (segments[0] & 0xfe00) == 0xfc00 {
        return Reachability::Private;
    }
    // fe80::/10, link-local unicast, likewise.
    let link_local = (segments[0] & 0xffc0) == 0xfe80;
    if address.is_loopback() || address.is_multicast() || address.is_unspecified() || link_local {
        return Reachability::Forbidden;
    }
    Reachability::Routable
}
