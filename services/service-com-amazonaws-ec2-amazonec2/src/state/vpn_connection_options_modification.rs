// SPDX-License-Identifier: CC0-1.0

//! What MODIFYING the CONNECTION-LEVEL options of a Site-to-Site VPN connection consists of:
//! the options the request's members leave the connection with, the bytes those network
//! blocks hold, and the one write path that stores them.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there. MAKING a connection lives in `vpn_connection_creation`, whose published
//! defaults, CIDR readers and refusal wordings this module reuses rather than restating;
//! modifying ONE TUNNEL of a connection lives in `vpn_tunnel_modification`; the connection
//! record itself and its states live in `nat_gateways_and_vpn_connections`.
//!
//! A modify is a MERGE, not a create: each member the request names replaces the one the
//! connection is running with and every member it leaves out keeps its value, so a request
//! naming one network block does not reset the three beside it to their published defaults.
//! "The VPN endpoint IP addresses on the Amazon Web Services side do not change, and the
//! tunnel options do not change" (`ModifyVpnConnectionOptions`), which is why the tunnels and
//! every option a create alone settles are carried over untouched.

use super::*;
use crate::ops::types::VpnConnectionOptions;

/// The caller-chosen bytes the four network blocks of one connection's options hold.
///
/// The ONE definition of that charge, read by [`vpn_connection_payload_bytes`] when a create
/// charges for them and on both sides of a modify, so the store's byte budget sees the NET
/// change a modify makes rather than a second full charge.
pub fn vpn_connection_network_cidr_bytes(options: &VpnConnectionOptions) -> usize {
    let text = |value: &Option<String>| value.as_deref().map_or(0, str::len);
    text(&options.local_ipv4_network_cidr)
        .saturating_add(text(&options.remote_ipv4_network_cidr))
        .saturating_add(text(&options.local_ipv6_network_cidr))
        .saturating_add(text(&options.remote_ipv6_network_cidr))
}

/// Refuse a network block of the address family the connection's tunnels do not process:
/// HTTP 400 `InvalidParameterCombination`, naming the member the request sent and the family
/// the connection is running.
///
/// The model gives a connection ONE `TunnelInsideIpVersion` ("Indicates whether the VPN
/// tunnels process IPv4 or IPv6 traffic"), and a create reports only the pair of that family
/// ([`vpn_connection_options`]), so a block of the other family describes nothing about this
/// connection: it is refused rather than stored where no reader of the connection would
/// report it. The message is built from the request — the member it named — and the
/// connection as the store holds it.
pub fn vpn_network_cidr_family_mismatch<E>(
    parameter: &str,
    tunnel_inside_ip_version: &str,
) -> Scaffolded<E> {
    invalid_parameter_combination(format!(
        "The parameter {parameter} cannot be used with a VPN connection whose tunnels process \
         {tunnel_inside_ip_version} traffic"
    ))
}

/// The connection-level options a request names, each member as the request sent it.
///
/// A borrowed view of the five members `ModifyVpnConnectionOptions` can move, so the merge
/// below reads one structure rather than five positional arguments and the handler names each
/// member it passes.
#[derive(Debug, Default, Clone, Copy)]
pub struct VpnConnectionOptionsChange<'a> {
    /// "The IPv4 CIDR on the customer gateway (on-premises) side of the VPN connection."
    pub local_ipv4_network_cidr: Option<&'a str>,
    /// "The IPv4 CIDR on the Amazon Web Services side of the VPN connection."
    pub remote_ipv4_network_cidr: Option<&'a str>,
    /// "The IPv6 CIDR on the customer gateway (on-premises) side of the VPN connection."
    pub local_ipv6_network_cidr: Option<&'a str>,
    /// "The IPv6 CIDR on the Amazon Web Services side of the VPN connection."
    pub remote_ipv6_network_cidr: Option<&'a str>,
    /// "The desired bandwidth specification for the VPN connection."
    pub tunnel_bandwidth: Option<&'a str>,
}

/// The options the connection is left with: the ones it is running with, each member
/// `requested` names put in place of the held one.
///
/// Every member the request leaves out is carried over exactly as the connection holds it,
/// including the tunnels and the members only a create settles, so a modify of the network
/// blocks neither changes the tunnels nor re-defaults the options beside them. A named block
/// is stored in canonical form, the way every CIDR member of this service is ("We modify the
/// specified CIDR block to its canonical form", `CreateVpcRequest$CidrBlock`), read by the
/// same two readers the create path reads its blocks with; a value that is no block of that
/// family is refused ([`invalid_vpn_option_value`]), as is a block of the family the
/// connection's tunnels do not process ([`vpn_network_cidr_family_mismatch`]).
///
/// `TunnelBandwidth` is a modelled enum, so a value outside the catalog it publishes is
/// refused at the request boundary before any of this runs and is not re-read here.
pub fn modified_vpn_connection_options<E>(
    held: &VpnConnectionOptions,
    requested: &VpnConnectionOptionsChange<'_>,
) -> Result<VpnConnectionOptions, Scaffolded<E>> {
    let inside_ip_version = held
        .tunnel_inside_ip_version
        .as_deref()
        // "Default: `ipv4`" (`VpnConnectionOptionsSpecification$TunnelInsideIpVersion`), the
        // family a connection stored without one is running.
        .unwrap_or(TUNNEL_INSIDE_IP_VERSION_IPV4);
    let ipv6_tunnels = inside_ip_version == TUNNEL_INSIDE_IP_VERSION_IPV6;

    // Each named block, read as a block of the family the connection's tunnels process.
    let network_cidr = |parameter: &str, value: Option<&str>, ipv6_member: bool| match value {
        None => Ok(None),
        Some(_) if ipv6_member != ipv6_tunnels => Err(vpn_network_cidr_family_mismatch(
            parameter,
            inside_ip_version,
        )),
        Some(value) => {
            let canonical = if ipv6_member {
                canonical_ipv6_cidr(value)
            } else {
                canonical_ipv4_cidr(value)
            };
            canonical.map(Some).map_err(|_| {
                invalid_vpn_option_value(
                    parameter,
                    &value,
                    if ipv6_member {
                        "an IPv6 CIDR block"
                    } else {
                        "an IPv4 CIDR block"
                    },
                )
            })
        }
    };
    let local_ipv4_network_cidr = network_cidr(
        "localIpv4NetworkCidr",
        requested.local_ipv4_network_cidr,
        false,
    )?;
    let remote_ipv4_network_cidr = network_cidr(
        "remoteIpv4NetworkCidr",
        requested.remote_ipv4_network_cidr,
        false,
    )?;
    let local_ipv6_network_cidr = network_cidr(
        "localIpv6NetworkCidr",
        requested.local_ipv6_network_cidr,
        true,
    )?;
    let remote_ipv6_network_cidr = network_cidr(
        "remoteIpv6NetworkCidr",
        requested.remote_ipv6_network_cidr,
        true,
    )?;

    Ok(VpnConnectionOptions {
        local_ipv4_network_cidr: local_ipv4_network_cidr
            .or_else(|| held.local_ipv4_network_cidr.clone()),
        remote_ipv4_network_cidr: remote_ipv4_network_cidr
            .or_else(|| held.remote_ipv4_network_cidr.clone()),
        local_ipv6_network_cidr: local_ipv6_network_cidr
            .or_else(|| held.local_ipv6_network_cidr.clone()),
        remote_ipv6_network_cidr: remote_ipv6_network_cidr
            .or_else(|| held.remote_ipv6_network_cidr.clone()),
        tunnel_bandwidth: requested
            .tunnel_bandwidth
            .map(str::to_string)
            .or_else(|| held.tunnel_bandwidth.clone()),
        // Every other member of the options is the connection's own: a modify of the
        // connection options moves none of them.
        ..held.clone()
    })
}

/// The one write path for the MODIFIED connection-level options of a VPN connection.
impl ComAmazonawsEc2Amazonec2State {
    /// Put `options` in place of the options of the connection `vpn_connection_id` names, and
    /// answer the connection as it now stands — or `None` when this account holds no such
    /// connection, in which case nothing was written.
    ///
    /// The ONE write path for them, so the bytes the store accounts for move by the difference
    /// between the network blocks stored and the ones they replace rather than being charged
    /// twice. The connection's own state is left exactly as it was: `VpnState` has no member
    /// for the brief interruption a modify causes ("Your VPN connection will be temporarily
    /// unavailable for a brief period while the VPN connection is updated"), and the
    /// configuration document the connection hands its network administrator carries none of
    /// these members, so neither is rewritten here.
    pub fn put_modified_vpn_connection_options(
        &mut self,
        vpn_connection_id: &str,
        options: VpnConnectionOptions,
    ) -> Option<&VpnConnectionRecord> {
        let record = self.vpn_connections.get_mut(vpn_connection_id)?;
        let refund = record
            .view
            .options
            .as_ref()
            .map_or(0, vpn_connection_network_cidr_bytes);
        let charge = vpn_connection_network_cidr_bytes(&options);
        record.view.options = Some(options);
        self.release_stored_bytes(refund);
        self.add_stored_bytes(charge);
        self.vpn_connections.get(vpn_connection_id)
    }
}
