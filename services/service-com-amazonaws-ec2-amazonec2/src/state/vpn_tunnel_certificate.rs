// SPDX-License-Identifier: CC0-1.0

//! The CERTIFICATE the Amazon side of a Site-to-Site VPN tunnel presents: which connections
//! authenticate with one at all, the ARN one tunnel endpoint certificate carries, and the one
//! write path that rotates one.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there. MAKING a connection and its tunnels lives in `vpn_connection_creation`,
//! which brings each tunnel up with the certificate issued here; modifying a tunnel's OPTIONS
//! lives in `vpn_tunnel_modification`, and the connection record itself and its states live in
//! `nat_gateways_and_vpn_connections`.
//!
//! Which authentication the two ends of a connection use is a property of the device at the
//! CUSTOMER end: a customer gateway carries "the Amazon Resource Name (ARN) for the customer
//! gateway certificate" (`CustomerGateway$CertificateArn`) exactly when the two ends
//! authenticate each other with certificates, and a gateway that carries none authenticates
//! with the pre-shared key each tunnel holds (`TunnelOption$PreSharedKey`). So a tunnel of a
//! connection to a certificate-carrying gateway is the one with "the Amazon Resource Name (ARN)
//! of the VPN tunnel endpoint certificate" (`VgwTelemetry$CertificateArn`) to report and to
//! rotate, and a tunnel of any other connection has none.

use super::*;

/// Refuse a tunnel certificate request for a connection whose two ends authenticate with a
/// pre-shared key: HTTP 400 [`UNSUPPORTED_OPERATION`], EC2's code for a request that does not
/// apply to the resource it named.
///
/// What is wrong with such a request is not a parameter's value — the connection and the tunnel
/// it names are both this account's — but that the connection is not one whose ends present
/// certificates to each other, so its tunnel endpoints have no certificate to modify. The
/// sentence names the connection the request asked about.
pub fn unsupported_vpn_tunnel_certificate<E>(vpn_connection_id: &str) -> Scaffolded<E> {
    unsupported_operation(format!(
        "The VPN connection {vpn_connection_id} is not a Certificate Based VPN connection"
    ))
}

impl ComAmazonawsEc2Amazonec2State {
    /// "The Amazon Resource Name (ARN) for the customer gateway certificate"
    /// (`CustomerGateway$CertificateArn`) of the device at the customer end of `view` — `None`
    /// for a connection whose two ends authenticate with a pre-shared key.
    ///
    /// The ONE place this crate decides whether a connection is certificate-authenticated, read
    /// off the gateway record itself rather than copied onto the connection, so a gateway and
    /// the connections that run to it cannot disagree about how their ends authenticate.
    pub fn vpn_connection_customer_gateway_certificate(
        &self,
        view: &VpnConnection,
    ) -> Option<&str> {
        self.customer_gateways
            .get(view.customer_gateway_id.as_deref()?)?
            .view
            .certificate_arn
            .as_deref()
    }

    /// The tunnel endpoint certificate a tunnel of a connection to `customer_gateway_id` is
    /// brought up with, and rotated to — `None` for a gateway that carries no certificate of
    /// its own, whose tunnels present none either.
    ///
    /// A tunnel endpoint certificate is the SERVICE's: no request names one, so its ARN is
    /// minted here rather than taken from a caller, in the form every `CertificateArn` member
    /// of the ACM model documents ([`acm_certificate_arn_is_well_formed`] reads exactly this
    /// form) and in the Region the customer gateway's own certificate lives in, which is the
    /// Region whose private certificate authority issues the pair. Each call mints a fresh id
    /// off the store's own counter, so the two tunnels of one connection present two
    /// certificates and a rotation never answers the certificate it replaced.
    pub(super) fn mint_vpn_tunnel_endpoint_certificate(
        &mut self,
        customer_gateway_id: &str,
    ) -> Option<String> {
        let gateway_certificate = self
            .customer_gateways
            .get(customer_gateway_id)?
            .view
            .certificate_arn
            .clone()?;
        let region = arn_region(&gateway_certificate)
            .unwrap_or(DEFAULT_REGION)
            .to_string();
        let certificate_id = self.mint_uuid_suffixed_id("");
        Some(::engine::emulator_arn(
            super::enclave_certificate_iam_roles::ACM_SERVICE,
            &region,
            &format!(
                "{resource_type}/{certificate_id}",
                resource_type = super::enclave_certificate_iam_roles::CERTIFICATE_RESOURCE_TYPE,
            ),
        ))
    }

    /// Issue a fresh tunnel endpoint certificate to the tunnel of `vpn_connection_id` addressed
    /// `outside_ip_address`, and answer the connection as it now stands — or `None` when this
    /// account holds no such connection, it has no tunnel reporting at that address, or its
    /// customer gateway carries no certificate, in which case nothing was written.
    ///
    /// The ONE write path for a rotated certificate. What a rotation moves is the certificate
    /// the Amazon-side tunnel endpoint presents and nothing else: the tunnel keeps the outside
    /// address it is named by and every option it is running with, so the connection's
    /// configuration document describes it unchanged, and the tunnel's telemetry keeps the
    /// status and the instant it last changed — that instant is "updated when changes in IKE
    /// (Phase 1), IPSec (Phase 2), or BGP status are detected"
    /// (`VgwTelemetry$LastStatusChange`), and a tunnel that was already reporting a status
    /// reports the same one after its certificate is replaced.
    pub fn rotate_vpn_tunnel_certificate(
        &mut self,
        vpn_connection_id: &str,
        outside_ip_address: &str,
    ) -> Option<&VpnConnectionRecord> {
        let customer_gateway_id = self
            .vpn_connections
            .get(vpn_connection_id)?
            .view
            .customer_gateway_id
            .clone()?;
        let certificate_arn = self.mint_vpn_tunnel_endpoint_certificate(&customer_gateway_id)?;
        let telemetry = self
            .vpn_connections
            .get_mut(vpn_connection_id)?
            .view
            .vgw_telemetry
            .as_mut()?
            .iter_mut()
            .find(|telemetry| {
                telemetry.outside_ip_address.as_deref() == Some(outside_ip_address)
            })?;
        telemetry.certificate_arn = Some(certificate_arn);
        self.vpn_connections.get(vpn_connection_id)
    }
}
