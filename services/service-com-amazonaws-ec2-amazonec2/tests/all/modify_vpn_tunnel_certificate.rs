// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyVpnTunnelCertificate`, driven over the wire the service actually
//! speaks: `ec2Query`, an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! 1. A TUNNEL ENDPOINT PRESENTS A CERTIFICATE EXACTLY WHEN THE DEVICE AT THE CUSTOMER END OF
//!    ITS CONNECTION CARRIES ONE: a connection to a customer gateway holding
//!    `CustomerGateway$CertificateArn` brings each of its tunnels up with "the Amazon Resource
//!    Name (ARN) of the VPN tunnel endpoint certificate" (`VgwTelemetry$CertificateArn`) of its
//!    own, in the Region the gateway's certificate lives in; a connection to a gateway holding
//!    none authenticates with the pre-shared key its tunnels hold and reports no endpoint
//!    certificate at all.
//! 2. A ROTATION ISSUES THE TUNNEL IT NAMES A FRESH CERTIFICATE AND MOVES NOTHING ELSE: the
//!    named tunnel reports a certificate it has never reported before, every other member of
//!    its telemetry, every option it is running with, the connection's other tunnel and the
//!    configuration document are exactly as they were, and the answer is what
//!    `DescribeVpnConnections` then reports.
//! 3. A CONNECTION WHOSE ENDS AUTHENTICATE WITH A PRE-SHARED KEY HAS NO CERTIFICATE TO MODIFY:
//!    the request is refused as unsupported for that connection rather than answered with one.
//! 4. A REQUEST THAT NAMES NO TUNNEL OF A CONNECTION IS REFUSED, and a refused or dry-run call
//!    writes nothing: the tunnel's telemetry reads back exactly as it did.
//!
//! Each table row is a distinct input along what those rules generalise over: the Region the
//! customer gateway's certificate lives in, which of the connection's two tunnels is named, how
//! many times the same tunnel is rotated, how the connection itself was brought up, and which
//! form the value that names no tunnel takes.

use std::collections::BTreeMap;

use ec2::state::{
    DRY_RUN_OPERATION, INCORRECT_STATE, INVALID_PARAMETER_VALUE,
    INVALID_VPN_CONNECTION_ID_NOT_FOUND, MISSING_PARAMETER, UNSUPPORTED_OPERATION,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message};
use super::wire::{Param, child, child_text, document, param, set_items};

/// The Region every call here is signed for. The Region a tunnel endpoint certificate is
/// addressed in comes from the customer gateway's own certificate, not from this one, which is
/// why the rows below name gateway certificates of other Regions.
const REGION: &str = "us-east-1";

/// The BGP ASN of the customer gateway device every connection here runs to, inside the range
/// `CreateCustomerGatewayRequest$BgpAsn` publishes.
const CUSTOMER_GATEWAY_BGP_ASN: &str = "65001";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The text of the first element named `name` anywhere in `body`.
fn first_text(case: &str, body: &str, name: &str) -> String {
    let parsed = document(case, body);
    parsed
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == name)
        .and_then(|node| node.text().map(str::to_string))
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// One create of another resource this suite needs, requiring success, answering the id it
/// reported under `id_member`.
async fn create_resource(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
    id_member: &str,
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    first_text(case, &body, id_member)
}

/// How many connections this suite has created, so each one runs to a customer gateway device of
/// its own: a create naming a pair of gateways a connection already runs between is answered
/// with THAT connection ("this is an idempotent operation"), which would hand two rows one
/// connection.
static CREATED: ::std::sync::atomic::AtomicUsize = ::std::sync::atomic::AtomicUsize::new(0);

/// The outside address of the next customer gateway device, and an index no other device of this
/// suite carries. The address comes from the documentation range `TEST-NET-3` (RFC 5737), so no
/// row names a routable address.
fn next_customer_gateway_device() -> (String, usize) {
    let index = CREATED.fetch_add(1, ::std::sync::atomic::Ordering::Relaxed);
    (format!("203.0.113.{}", 1 + index % 250), index)
}

/// A private certificate of `region` as `CustomerGateway$CertificateArn` carries one: the form
/// every `CertificateArn` member of the ACM model documents
/// (`arn:aws:acm:region:123456789012:certificate/<id>`), with `index` making each device's
/// certificate its own.
fn customer_gateway_certificate(region: &str, index: usize) -> String {
    format!("arn:aws:acm:{region}:123456789012:certificate/{index:08x}-1111-2222-3333-444455556666")
}

/// A Site-to-Site VPN connection of this account, carrying the extra `CreateVpnConnection` fields
/// `extra`. `certificate_region` is the Region the customer gateway's own certificate lives in —
/// `None` for a device that carries no certificate, whose connection authenticates with the
/// pre-shared key its tunnels hold.
///
/// Answers the connection's id and the outside addresses of its two tunnels, in the order the
/// create reported them.
async fn create_connection(
    case: &str,
    router: &MultiServiceRouter,
    certificate_region: Option<&str>,
    extra: &[Param],
) -> (String, Vec<String>) {
    let (address, index) = next_customer_gateway_device();
    let mut gateway_params = vec![
        param("Type", ec2::state::GATEWAY_TYPE_IPSEC_1),
        param("IpAddress", &address),
        param("BgpAsn", CUSTOMER_GATEWAY_BGP_ASN),
    ];
    if let Some(region) = certificate_region {
        gateway_params.push(param(
            "CertificateArn",
            &customer_gateway_certificate(region, index),
        ));
    }
    let customer_gateway_id = create_resource(
        case,
        router,
        "CreateCustomerGateway",
        &gateway_params,
        "customerGatewayId",
    )
    .await;
    let vpn_gateway_id = create_resource(
        case,
        router,
        "CreateVpnGateway",
        &[param("Type", ec2::state::GATEWAY_TYPE_IPSEC_1)],
        "vpnGatewayId",
    )
    .await;
    let mut params = vec![
        param("CustomerGatewayId", &customer_gateway_id),
        param("Type", ec2::state::GATEWAY_TYPE_IPSEC_1),
        param("VpnGatewayId", &vpn_gateway_id),
    ];
    params.extend(extra.iter().cloned());
    let (status, body) = invoke(router, "CreateVpnConnection", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateVpnConnection, got {status} with body {body}"
    );
    let vpn_connection_id = first_text(case, &body, "vpnConnectionId");
    let addresses = telemetry_addresses(case, &body);
    assert_eq!(
        addresses.len(),
        2,
        "case {case:?}: a Site-to-Site VPN connection is brought up with two tunnels, got \
         {addresses:?} from {body}"
    );
    (vpn_connection_id, addresses)
}

/// The connection element of a body that carries one.
fn connection<'a, 'i>(case: &str, parsed: &'a roxmltree::Document<'i>) -> roxmltree::Node<'a, 'i> {
    parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpnConnectionId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no VPN connection in the body"))
}

/// The `<item>`s of the `vgwTelemetry` of the connection a body carries — "information about the
/// VPN tunnel" (`VpnConnection$VgwTelemetry`), one entry per tunnel.
fn telemetry_items<'a, 'i>(
    case: &str,
    parsed: &'a roxmltree::Document<'i>,
) -> Vec<roxmltree::Node<'a, 'i>> {
    set_items(connection(case, parsed), "vgwTelemetry")
}

/// The outside addresses the telemetry of a body reports, in document order.
fn telemetry_addresses(case: &str, body: &str) -> Vec<String> {
    let parsed = document(case, body);
    telemetry_items(case, &parsed)
        .into_iter()
        .map(|item| child_text(item, "outsideIpAddress").unwrap_or_default())
        .collect()
}

/// Every member of one element, by member name — the one way this suite compares a tunnel's
/// telemetry and its options before and after a call.
fn members(node: roxmltree::Node<'_, '_>) -> BTreeMap<String, String> {
    node.children()
        .filter(roxmltree::Node::is_element)
        .map(|member| {
            (
                member.tag_name().name().to_string(),
                member.text().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The telemetry of the tunnel of `body`'s connection addressed `address`.
fn telemetry_view(case: &str, body: &str, address: &str) -> BTreeMap<String, String> {
    let parsed = document(case, body);
    let item = telemetry_items(case, &parsed)
        .into_iter()
        .find(|item| child_text(*item, "outsideIpAddress").as_deref() == Some(address))
        .unwrap_or_else(|| panic!("case {case:?}: no telemetry for {address} in {body}"));
    members(item)
}

/// The options the tunnel of `body`'s connection addressed `address` is running with.
fn tunnel_view(case: &str, body: &str, address: &str) -> BTreeMap<String, String> {
    let parsed = document(case, body);
    let node = connection(case, &parsed);
    let item = child(node, "options")
        .map(|options| set_items(options, "tunnelOptionSet"))
        .unwrap_or_default()
        .into_iter()
        .find(|item| child_text(*item, "outsideIpAddress").as_deref() == Some(address))
        .unwrap_or_else(|| panic!("case {case:?}: no tunnel at {address} in {body}"));
    members(item)
}

/// The connection as `DescribeVpnConnections` reports it, requiring success.
async fn described(case: &str, router: &MultiServiceRouter, vpn_connection_id: &str) -> String {
    let (status, body) = invoke(
        router,
        "DescribeVpnConnections",
        &[param("VpnConnectionId.1", vpn_connection_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeVpnConnections, got {status} with body \
         {body}"
    );
    body
}

/// The telemetry of the tunnel at `address` as the account's own record of it reports it.
async fn held_telemetry(
    case: &str,
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
    address: &str,
) -> BTreeMap<String, String> {
    let body = described(case, router, vpn_connection_id).await;
    telemetry_view(case, &body, address)
}

/// "The configuration information for the VPN connection's customer gateway (in the native XML
/// format)" (`VpnConnection$CustomerGatewayConfiguration`), as the connection reports it now.
async fn held_configuration(case: &str, router: &MultiServiceRouter, vpn_connection_id: &str) -> String {
    let body = described(case, router, vpn_connection_id).await;
    let parsed = document(case, &body);
    child_text(connection(case, &parsed), "customerGatewayConfiguration")
        .unwrap_or_else(|| panic!("case {case:?}: the connection reports no configuration document"))
}

/// One `ModifyVpnTunnelCertificate` call, as its HTTP status and XML body.
async fn rotate(
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
    address: &str,
    params: &[Param],
) -> (u16, String) {
    let mut fields = vec![
        param("VpnConnectionId", vpn_connection_id),
        param("VpnTunnelOutsideIpAddress", address),
    ];
    fields.extend(params.iter().cloned());
    invoke(router, "ModifyVpnTunnelCertificate", &fields).await
}

/// The certificate the telemetry of a tunnel reports, if it reports one.
fn certificate_of(telemetry: &BTreeMap<String, String>) -> Option<&str> {
    telemetry.get("certificateArn").map(String::as_str)
}

/// Every member of a telemetry entry BESIDE the certificate — what a rotation may not move.
fn telemetry_beside_certificate(telemetry: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    telemetry
        .iter()
        .filter(|(member, _)| member.as_str() != "certificateArn")
        .map(|(member, value)| (member.clone(), value.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// RULE 1: a tunnel endpoint presents a certificate exactly when its customer
// gateway carries one
// ---------------------------------------------------------------------------

#[tokio::test]
async fn each_tunnel_of_a_certificate_authenticated_connection_presents_a_certificate_of_its_own() {
    let (router, _engine) = super::ec2_query::emulator();
    // The Regions a customer gateway's certificate may live in: the Region the request is signed
    // for, and two it is not, so the endpoint certificate is addressed where the gateway's own
    // certificate is rather than where the call was made.
    for region in ["us-east-1", "eu-west-1", "ap-southeast-2"] {
        let case = region;
        let (vpn_connection_id, addresses) =
            create_connection(case, &router, Some(region), &[]).await;
        let mut certificates: Vec<String> = Vec::new();
        for address in &addresses {
            let telemetry = held_telemetry(case, &router, &vpn_connection_id, address).await;
            let certificate = certificate_of(&telemetry)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the tunnel at {address} of a certificate-authenticated \
                         connection reports no endpoint certificate, got {telemetry:?}"
                    )
                })
                .to_string();
            assert!(
                ec2::state::acm_certificate_arn_is_well_formed(&certificate),
                "case {case:?}: expected an ACM certificate ARN for the tunnel at {address}, got \
                 {certificate:?}"
            );
            assert_eq!(
                ec2::state::arn_region(&certificate),
                Some(region),
                "case {case:?}: expected the endpoint certificate of {address} in {region}, got \
                 {certificate:?}"
            );
            assert!(
                certificate.contains(::engine::emulator_account_id()),
                "case {case:?}: the endpoint certificate is this account's, got {certificate:?}"
            );
            certificates.push(certificate);
        }
        assert_ne!(
            certificates[0], certificates[1],
            "case {case:?}: each tunnel endpoint presents a certificate of its own, got \
             {certificates:?}"
        );
    }

    // A device that carries no certificate: its connection authenticates with the pre-shared key
    // its tunnels hold, so neither tunnel reports an endpoint certificate.
    let case = "a customer gateway that carries no certificate";
    let (vpn_connection_id, addresses) = create_connection(case, &router, None, &[]).await;
    for address in &addresses {
        let telemetry = held_telemetry(case, &router, &vpn_connection_id, address).await;
        assert_eq!(
            certificate_of(&telemetry),
            None,
            "case {case:?}: the tunnel at {address} reports an endpoint certificate it has none \
             of, got {telemetry:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2: a rotation issues a fresh certificate and moves nothing else
// ---------------------------------------------------------------------------

/// One row of the rotation table.
struct RotationCase {
    /// What makes this row a different input.
    case: &'static str,
    /// The Region the customer gateway's own certificate lives in.
    certificate_region: &'static str,
    /// The extra `CreateVpnConnection` fields, for a row about a connection brought up
    /// differently.
    created_with: Vec<Param>,
    /// Which of the connection's two tunnels the request names.
    tunnel: usize,
    /// How many times that tunnel is rotated in a row.
    rotations: usize,
}

/// The rows: each of the two tunnels as the one named, the same tunnel rotated more than once,
/// gateway certificates of three Regions, and a connection brought up with options of its own.
fn rotation_cases() -> Vec<RotationCase> {
    vec![
        RotationCase {
            case: "the first tunnel of a connection whose gateway certificate is local",
            certificate_region: "us-east-1",
            created_with: Vec::new(),
            tunnel: 0,
            rotations: 1,
        },
        RotationCase {
            case: "the second tunnel of a connection whose gateway certificate is elsewhere",
            certificate_region: "eu-west-1",
            created_with: Vec::new(),
            tunnel: 1,
            rotations: 1,
        },
        RotationCase {
            case: "the same tunnel rotated three times in a row",
            certificate_region: "ap-southeast-2",
            created_with: Vec::new(),
            tunnel: 0,
            rotations: 3,
        },
        RotationCase {
            case: "a tunnel of a connection brought up with static routes only",
            certificate_region: "us-west-2",
            created_with: vec![param("Options.StaticRoutesOnly", "true")],
            tunnel: 1,
            rotations: 2,
        },
    ]
}

#[tokio::test]
async fn a_rotation_issues_the_named_tunnel_a_certificate_it_has_never_presented() {
    let (router, _engine) = super::ec2_query::emulator();
    for RotationCase {
        case,
        certificate_region,
        created_with,
        tunnel,
        rotations,
    } in rotation_cases()
    {
        let (vpn_connection_id, addresses) =
            create_connection(case, &router, Some(certificate_region), &created_with).await;
        let address = addresses[tunnel].clone();
        let other = addresses[1 - tunnel].clone();
        // Every certificate this connection's named tunnel has ever presented, so a rotation
        // answering one of them again is caught rather than read as a fresh one.
        let mut seen: Vec<String> = Vec::new();

        for round in 1..=rotations {
            let before = held_telemetry(case, &router, &vpn_connection_id, &address).await;
            let before_other = held_telemetry(case, &router, &vpn_connection_id, &other).await;
            let before_options = {
                let body = described(case, &router, &vpn_connection_id).await;
                tunnel_view(case, &body, &address)
            };
            let before_configuration =
                held_configuration(case, &router, &vpn_connection_id).await;
            if let Some(certificate) = certificate_of(&before) {
                seen.push(certificate.to_string());
            }

            let (status, body) = rotate(&router, &vpn_connection_id, &address, &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?} round {round}: expected HTTP 200, got {status} with body {body}"
            );
            let answered = telemetry_view(case, &body, &address);
            let certificate = certificate_of(&answered)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?} round {round}: the rotated tunnel reports no endpoint \
                         certificate, got {answered:?}"
                    )
                })
                .to_string();
            assert!(
                ec2::state::acm_certificate_arn_is_well_formed(&certificate),
                "case {case:?} round {round}: expected an ACM certificate ARN, got {certificate:?}"
            );
            assert_eq!(
                ec2::state::arn_region(&certificate),
                Some(certificate_region),
                "case {case:?} round {round}: expected the certificate in {certificate_region}, \
                 got {certificate:?}"
            );
            assert!(
                !seen.contains(&certificate),
                "case {case:?} round {round}: a rotation issues a certificate the tunnel has \
                 never presented, got {certificate:?} after {seen:?}"
            );

            // Nothing else about the tunnel moved: its telemetry beside the certificate, the
            // options it is running with, the connection's other tunnel and the configuration
            // document the connection hands its network administrator.
            assert_eq!(
                telemetry_beside_certificate(&answered),
                telemetry_beside_certificate(&before),
                "case {case:?} round {round}: a rotation moves only the certificate"
            );
            let after_other = held_telemetry(case, &router, &vpn_connection_id, &other).await;
            assert_eq!(
                after_other, before_other,
                "case {case:?} round {round}: the connection's other tunnel is left as it was"
            );
            let described_body = described(case, &router, &vpn_connection_id).await;
            assert_eq!(
                tunnel_view(case, &described_body, &address),
                before_options,
                "case {case:?} round {round}: a rotation changes no option the tunnel runs with"
            );
            assert_eq!(
                held_configuration(case, &router, &vpn_connection_id).await,
                before_configuration,
                "case {case:?} round {round}: a rotation rewrites no configuration document"
            );
            // The answer is what a later read reports: one record, two readers.
            assert_eq!(
                certificate_of(&telemetry_view(case, &described_body, &address)),
                Some(certificate.as_str()),
                "case {case:?} round {round}: expected DescribeVpnConnections to report \
                 {certificate:?}, got {described_body}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE 3: a pre-shared key connection has no certificate to modify
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_connection_that_authenticates_with_a_pre_shared_key_has_no_certificate_to_modify() {
    let case = "a connection to a customer gateway that carries no certificate";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, None, &[]).await;

    // Either tunnel of it: what the request got wrong is the connection, so both are refused the
    // same way.
    for address in &addresses {
        let before = held_telemetry(case, &router, &vpn_connection_id, address).await;
        let (status, body) = rotate(&router, &vpn_connection_id, address, &[]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for the tunnel at {address}, got {status} with body \
             {body}"
        );
        let actual = error_code(&body);
        assert_eq!(
            actual, UNSUPPORTED_OPERATION,
            "case {case:?}: expected the code {UNSUPPORTED_OPERATION}, got {actual} in {body}"
        );
        let expected = format!(
            "The VPN connection {vpn_connection_id} is not a Certificate Based VPN connection"
        );
        let actual = error_message(&body);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?} in {body}"
        );
        let after = held_telemetry(case, &router, &vpn_connection_id, address).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused rotation writes nothing, got {after:?} after {before:?}"
        );
        assert_eq!(
            certificate_of(&after),
            None,
            "case {case:?}: the refused tunnel still presents no certificate, got {after:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 4: what the operation refuses to apply to any tunnel
// ---------------------------------------------------------------------------

/// One row of the refusal table: the two members that name the tunnel, as the request sends them,
/// and the EC2 code it must be refused with.
struct RefusalCase {
    /// What makes this row a different input.
    case: &'static str,
    /// `VpnConnectionId` as sent — the held connection's id when `None`.
    vpn_connection_id: Option<&'static str>,
    /// `VpnTunnelOutsideIpAddress` as sent — the held tunnel's address when `None`.
    outside_ip_address: Option<&'static str>,
    /// The `<Code>` EC2 answers.
    code: &'static str,
}

/// The rows: every form a value that names no tunnel of a connection of the account can take, in
/// either member, plus the empty field in each, which names nothing at all.
fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            case: "a long-form connection id nothing holds",
            vpn_connection_id: Some("vpn-0ffffffffffffffff"),
            outside_ip_address: None,
            code: INVALID_VPN_CONNECTION_ID_NOT_FOUND,
        },
        RefusalCase {
            case: "a short-form connection id nothing holds",
            vpn_connection_id: Some("vpn-0abcd123"),
            outside_ip_address: None,
            code: INVALID_VPN_CONNECTION_ID_NOT_FOUND,
        },
        RefusalCase {
            case: "a connection id of another resource kind",
            vpn_connection_id: Some("cgw-0123456789abcdef0"),
            outside_ip_address: None,
            code: INVALID_VPN_CONNECTION_ID_NOT_FOUND,
        },
        RefusalCase {
            case: "an empty connection id",
            vpn_connection_id: Some(""),
            outside_ip_address: None,
            code: MISSING_PARAMETER,
        },
        RefusalCase {
            case: "an outside address no tunnel of the account has",
            vpn_connection_id: None,
            outside_ip_address: Some("198.51.100.77"),
            code: INVALID_PARAMETER_VALUE,
        },
        RefusalCase {
            case: "an IPv6 outside address on a connection whose tunnels are addressed IPv4",
            vpn_connection_id: None,
            outside_ip_address: Some("2001:db8::1"),
            code: INVALID_PARAMETER_VALUE,
        },
        RefusalCase {
            case: "an outside address that is no address at all",
            vpn_connection_id: None,
            outside_ip_address: Some("the first tunnel"),
            code: INVALID_PARAMETER_VALUE,
        },
        RefusalCase {
            case: "an empty outside address",
            vpn_connection_id: None,
            outside_ip_address: Some(""),
            code: MISSING_PARAMETER,
        },
    ]
}

#[tokio::test]
async fn a_request_that_names_no_tunnel_of_a_connection_is_refused() {
    let case = "the connection the refusals are asked against";
    let (router, _engine) = super::ec2_query::emulator();
    let (held_id, addresses) = create_connection(case, &router, Some(REGION), &[]).await;
    let held_address = addresses[0].clone();
    let before = held_telemetry(case, &router, &held_id, &held_address).await;
    // A second connection of the same account, so "an address of another connection's tunnel" is
    // a row about resolution rather than about an address nothing has.
    let (_other_id, other_addresses) =
        create_connection("another connection", &router, Some(REGION), &[]).await;
    let other_address = other_addresses[0].clone();

    for RefusalCase {
        case,
        vpn_connection_id,
        outside_ip_address,
        code,
    } in refusal_cases()
    {
        let requested_id = vpn_connection_id.unwrap_or(&held_id);
        let requested_address = outside_ip_address.unwrap_or(&held_address);
        let (status, body) = rotate(&router, requested_id, requested_address, &[]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let actual = error_code(&body);
        assert_eq!(
            actual, code,
            "case {case:?}: expected the code {code}, got {actual} in {body}"
        );
        let expected = if requested_id.is_empty() {
            "The request must contain the parameter vpnConnectionId".to_string()
        } else if requested_address.is_empty() {
            "The request must contain the parameter vpnTunnelOutsideIpAddress".to_string()
        } else if code == INVALID_VPN_CONNECTION_ID_NOT_FOUND {
            format!("The vpn-connection ID '{requested_id}' does not exist")
        } else {
            format!(
                "Value ({requested_address}) for parameter vpnTunnelOutsideIpAddress is invalid. \
                 Expected: the outside IP address of a tunnel of the VPN connection \
                 {requested_id}."
            )
        };
        let actual = error_message(&body);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?} in {body}"
        );
    }

    // The tunnel of ANOTHER connection of the account: the address exists, but not on the
    // connection the request named, so it names no tunnel of it either.
    let case = "the outside address of another connection's tunnel";
    let (status, body) = rotate(&router, &held_id, &other_address, &[]).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INVALID_PARAMETER_VALUE,
        "case {case:?}: expected the code {INVALID_PARAMETER_VALUE}, got {actual} in {body}"
    );

    // None of those refusals wrote anything, and the pair that does resolve is still served after
    // all of them.
    let after = held_telemetry(case, &router, &held_id, &held_address).await;
    assert_eq!(
        after, before,
        "case {case:?}: a refused rotation must leave the tunnel exactly as it was, got {after:?} \
         after {before:?}"
    );
    let (status, body) = rotate(&router, &held_id, &held_address, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the resolvable pair to still be served, got {status} with body \
         {body}"
    );
    assert_ne!(
        certificate_of(&telemetry_view(case, &body, &held_address)).map(str::to_string),
        certificate_of(&before).map(str::to_string),
        "case {case:?}: expected a fresh certificate once the pair resolves, got {body}"
    );
}

#[tokio::test]
async fn a_connection_whose_tunnels_are_going_away_has_no_certificate_to_modify() {
    let case = "a tunnel of a connection a delete is taking away";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, Some(REGION), &[]).await;
    let address = addresses[0].clone();

    // Served while the connection is there.
    let (status, body) = rotate(&router, &vpn_connection_id, &address, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 while the connection is there, got {status} with body \
         {body}"
    );
    let served = certificate_of(&telemetry_view(case, &body, &address))
        .unwrap_or_else(|| panic!("case {case:?}: the rotated tunnel reports no certificate"))
        .to_string();

    let (status, body) = invoke(
        &router,
        "DeleteVpnConnection",
        &[param("VpnConnectionId", &vpn_connection_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteVpnConnection, got {status} with body {body}"
    );

    let (status, body) = rotate(&router, &vpn_connection_id, &address, &[]).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 once the tunnels are being torn down, got {status} with \
         body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INCORRECT_STATE,
        "case {case:?}: expected the code {INCORRECT_STATE}, got {actual} in {body}"
    );
    let held = held_telemetry(case, &router, &vpn_connection_id, &address).await;
    assert_eq!(
        certificate_of(&held),
        Some(served.as_str()),
        "case {case:?}: the refused rotation must leave the tunnel as it was, got {held:?}"
    );
}

#[tokio::test]
async fn a_dry_run_reports_the_outcome_without_issuing_a_certificate() {
    let case = "a dry run of a rotation that would have succeeded";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, Some(REGION), &[]).await;
    let address = addresses[0].clone();
    let before = held_telemetry(case, &router, &vpn_connection_id, &address).await;

    let (status, body) = rotate(
        &router,
        &vpn_connection_id,
        &address,
        &[param("DryRun", "true")],
    )
    .await;
    assert_eq!(
        status, 412,
        "case {case:?}: expected HTTP 412, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, DRY_RUN_OPERATION,
        "case {case:?}: expected the code {DRY_RUN_OPERATION}, got {actual} in {body}"
    );
    assert!(
        !body.contains("vpnConnectionId"),
        "case {case:?}: a dry run answers no connection, got {body}"
    );
    let after = held_telemetry(case, &router, &vpn_connection_id, &address).await;
    assert_eq!(
        after, before,
        "case {case:?}: a dry run writes nothing, got {after:?} after {before:?}"
    );

    // A dry run against a connection that has no certificate at all is still answered for the
    // permission question: the flag asks whether the caller is permitted, not whether the request
    // would have been served.
    let case = "a dry run against a connection that authenticates with a pre-shared key";
    let (psk_id, psk_addresses) = create_connection(case, &router, None, &[]).await;
    let psk_address = psk_addresses[0].clone();
    let (status, body) = rotate(&router, &psk_id, &psk_address, &[param("DryRun", "true")]).await;
    assert_eq!(
        status, 412,
        "case {case:?}: the permission question is answered first, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, DRY_RUN_OPERATION,
        "case {case:?}: expected the code {DRY_RUN_OPERATION}, got {actual} in {body}"
    );
    let held = held_telemetry(case, &router, &psk_id, &psk_address).await;
    assert_eq!(
        certificate_of(&held),
        None,
        "case {case:?}: a dry run issues no certificate, got {held:?}"
    );
}
