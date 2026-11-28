// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyVpnTunnelOptions`, driven over the wire the service actually
//! speaks: `ec2Query`, an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! 1. A MODIFY IS A MERGE OF THE MEMBERS THE REQUEST NAMES: each member of `TunnelOptions`
//!    the request carries replaces the value the named tunnel is running with, every member
//!    it leaves out keeps that value, and the nested logging members merge the same way. The
//!    answer is the connection as it was stored, so `DescribeVpnConnections` reports it
//!    identically, the customer gateway configuration document is rebuilt out of it, and the
//!    connection's OTHER tunnel is left exactly as it was — "you can only modify one tunnel
//!    at a time".
//! 2. THE TUNNEL THE MODIFY LEAVES BEHIND SATISFIES EVERY BOUND ITS MEMBERS PUBLISH: a value
//!    at a published bound is stored, one past it is refused, and a bound that relates two
//!    members holds of the values the tunnel ENDS UP with however the request reached them —
//!    so naming one member can be refused for the member it would move out from under.
//! 3. A REQUEST THAT NAMES NO TUNNEL OF A CONNECTION IS REFUSED, not applied to one: an id
//!    the account holds no connection for, an outside address that is another connection's,
//!    nothing's, or no address at all, an empty field in either member, and a connection
//!    whose tunnels are being torn down.
//! 4. A REFUSED OR DRY-RUN MODIFY WRITES NOTHING: the tunnel reads back exactly as it did.
//!
//! Each table row is a distinct input along what those rules generalise over: which KIND of
//! member the request names (integer, enum text, permission list, CIDR block, secret,
//! boolean, nested structure), how many of them at once, which of the two tunnels is named,
//! which bound is tested and from which side, and which form the refused value takes.

use std::collections::BTreeMap;

use ec2::state::{
    DRY_RUN_OPERATION, INCORRECT_STATE, INVALID_PARAMETER_COMBINATION, INVALID_PARAMETER_VALUE,
    INVALID_VPN_CONNECTION_ID_NOT_FOUND, MISSING_PARAMETER,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for.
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

/// How many connections this suite has created, so each one runs to a customer gateway device
/// of its own: a create naming a pair of gateways a connection already runs between is
/// answered with THAT connection ("this is an idempotent operation"), which would hand two
/// rows one connection.
static CREATED: ::std::sync::atomic::AtomicUsize = ::std::sync::atomic::AtomicUsize::new(0);

/// The outside address of the next customer gateway device, from the documentation range
/// `TEST-NET-3` (RFC 5737), so no row names a routable address.
fn next_customer_gateway_address() -> String {
    let index = CREATED.fetch_add(1, ::std::sync::atomic::Ordering::Relaxed);
    format!("203.0.113.{}", 1 + index % 250)
}

/// A Site-to-Site VPN connection of this account, carrying the extra `CreateVpnConnection`
/// fields `extra`: its id and the outside addresses of the two tunnels it was brought up with,
/// in the order the create reported them.
async fn create_connection(
    case: &str,
    router: &MultiServiceRouter,
    extra: &[Param],
) -> (String, Vec<String>) {
    let address = next_customer_gateway_address();
    let customer_gateway_id = create_resource(
        case,
        router,
        "CreateCustomerGateway",
        &[
            param("Type", ec2::state::GATEWAY_TYPE_IPSEC_1),
            param("IpAddress", &address),
            param("BgpAsn", CUSTOMER_GATEWAY_BGP_ASN),
        ],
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
        "case {case:?}: expected HTTP 200 from CreateVpnConnection, got {status} with body \
         {body}"
    );
    let vpn_connection_id = first_text(case, &body, "vpnConnectionId");
    let addresses = tunnel_addresses(case, &body);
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

/// The `<item>`s of the `tunnelOptionSet` of the connection a body carries.
fn tunnel_items<'a, 'i>(
    case: &str,
    parsed: &'a roxmltree::Document<'i>,
) -> Vec<roxmltree::Node<'a, 'i>> {
    let node = connection(case, parsed);
    child(node, "options")
        .and_then(|options| child(options, "tunnelOptionSet"))
        .map(|set| set.children().filter(roxmltree::Node::is_element).collect())
        .unwrap_or_default()
}

/// The outside addresses of the tunnels a body reports, in document order.
fn tunnel_addresses(case: &str, body: &str) -> Vec<String> {
    let parsed = document(case, body);
    tunnel_items(case, &parsed)
        .into_iter()
        .map(|item| child_text(item, "outsideIpAddress").unwrap_or_default())
        .collect()
}

/// One element as comparable text: its own character data, or its children rendered
/// `name=value`, so a set and a nested structure compare as a whole.
fn rendered(node: roxmltree::Node<'_, '_>) -> String {
    let children: Vec<roxmltree::Node<'_, '_>> =
        node.children().filter(roxmltree::Node::is_element).collect();
    if children.is_empty() {
        return node.text().unwrap_or_default().to_string();
    }
    children
        .iter()
        .map(|child| format!("{}={}", child.tag_name().name(), rendered(*child)))
        .collect::<Vec<String>>()
        .join(";")
}

/// Every member of the tunnel of `body`'s connection addressed `address`, by member name.
fn tunnel_view(case: &str, body: &str, address: &str) -> BTreeMap<String, String> {
    let parsed = document(case, body);
    let item = tunnel_items(case, &parsed)
        .into_iter()
        .find(|item| child_text(*item, "outsideIpAddress").as_deref() == Some(address))
        .unwrap_or_else(|| panic!("case {case:?}: no tunnel at {address} in {body}"));
    item.children()
        .filter(roxmltree::Node::is_element)
        .map(|member| (member.tag_name().name().to_string(), rendered(member)))
        .collect()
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

/// The tunnel at `address` as the account's own record of it reports it.
async fn held_tunnel(
    case: &str,
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
    address: &str,
) -> BTreeMap<String, String> {
    let body = described(case, router, vpn_connection_id).await;
    tunnel_view(case, &body, address)
}

/// "The configuration information for the VPN connection's customer gateway (in the native XML
/// format)" (`VpnConnection$CustomerGatewayConfiguration`), as the connection reports it now.
async fn held_configuration(
    case: &str,
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
) -> String {
    let body = described(case, router, vpn_connection_id).await;
    let parsed = document(case, &body);
    child_text(connection(case, &parsed), "customerGatewayConfiguration")
        .unwrap_or_else(|| panic!("case {case:?}: the connection reports no configuration document"))
}

/// One `ModifyVpnTunnelOptions` call, as its HTTP status and XML body.
async fn modify(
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
    invoke(router, "ModifyVpnTunnelOptions", &fields).await
}

/// One `ModifyVpnTunnelOptions` call that must succeed, as the tunnel it reports.
async fn modified_tunnel(
    case: &str,
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
    address: &str,
    params: &[Param],
) -> BTreeMap<String, String> {
    let (status, body) = modify(router, vpn_connection_id, address, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ModifyVpnTunnelOptions, got {status} with body \
         {body}"
    );
    tunnel_view(case, &body, address)
}

// ---------------------------------------------------------------------------
// RULE 1: a modify is a merge of the members the request names
// ---------------------------------------------------------------------------

/// One row of the merge table: the `TunnelOptions` fields the request names, and the members
/// the tunnel must then report differently.
struct MergeCase {
    /// What makes this row a different input.
    case: &'static str,
    /// The extra `CreateVpnConnection` fields, for a row about a connection brought up
    /// differently.
    created_with: Vec<Param>,
    /// Which of the connection's two tunnels the request names.
    tunnel: usize,
    /// The `ModifyVpnTunnelOptions` fields beside the two that name the tunnel.
    fields: Vec<Param>,
    /// The members that must change, by the name the wire reports them under, and the text
    /// they must now carry. Every member NOT named here must be exactly as it was.
    expected: Vec<(&'static str, &'static str)>,
    /// A fragment the rebuilt customer gateway configuration document must carry.
    expected_in_configuration: Option<&'static str>,
}

/// The rows: one member of each KIND the specification carries (an integer, an enum text, a
/// permission list, the inside CIDR block, the pre-shared key secret, a boolean and the nested
/// logging structure), several members at once, both tunnels of the connection as the one
/// named, a list narrowed to several values, and a connection whose tunnels process IPv6.
/// Every value a row names is one its own member publishes, including entries no recorded
/// request named.
fn merge_cases() -> Vec<MergeCase> {
    vec![
        MergeCase {
            case: "one integer member: the phase 1 lifetime",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![param("TunnelOptions.Phase1LifetimeSeconds", "14400")],
            expected: vec![("phase1LifetimeSeconds", "14400")],
            expected_in_configuration: Some("<lifetime>14400</lifetime>"),
        },
        MergeCase {
            case: "several members of different kinds in one request, on the second tunnel",
            created_with: Vec::new(),
            tunnel: 1,
            fields: vec![
                param("TunnelOptions.Phase2LifetimeSeconds", "1800"),
                param("TunnelOptions.RekeyMarginTimeSeconds", "600"),
                param("TunnelOptions.RekeyFuzzPercentage", "25"),
                param("TunnelOptions.ReplayWindowSize", "512"),
                param("TunnelOptions.DPDTimeoutSeconds", "45"),
                param("TunnelOptions.DPDTimeoutAction", "restart"),
                param("TunnelOptions.StartupAction", "start"),
            ],
            expected: vec![
                ("phase2LifetimeSeconds", "1800"),
                ("rekeyMarginTimeSeconds", "600"),
                ("rekeyFuzzPercentage", "25"),
                ("replayWindowSize", "512"),
                ("dpdTimeoutSeconds", "45"),
                ("dpdTimeoutAction", "restart"),
                ("startupAction", "start"),
            ],
            expected_in_configuration: Some("<action>restart</action>"),
        },
        MergeCase {
            case: "one permission list narrowed to a single value",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![param(
                "TunnelOptions.Phase1EncryptionAlgorithm.1.Value",
                "AES256",
            )],
            expected: vec![("phase1EncryptionAlgorithmSet", "item=value=AES256")],
            expected_in_configuration: Some("<encryption_protocol>AES256</encryption_protocol>"),
        },
        MergeCase {
            case: "two permission lists narrowed to several values each",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![
                param("TunnelOptions.IKEVersion.1.Value", "ikev2"),
                param("TunnelOptions.IKEVersion.2.Value", "ikev1"),
                param("TunnelOptions.Phase2DHGroupNumber.1.Value", "5"),
                param("TunnelOptions.Phase2DHGroupNumber.2.Value", "14"),
            ],
            expected: vec![
                ("ikeVersionSet", "item=value=ikev2;item=value=ikev1"),
                ("phase2DHGroupNumberSet", "item=value=5;item=value=14"),
            ],
            expected_in_configuration: Some("<ike_version>ikev2</ike_version>"),
        },
        MergeCase {
            case: "the inside IPv4 block moved to another block of the published range",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![param("TunnelOptions.TunnelInsideCidr", "169.254.200.0/30")],
            expected: vec![("tunnelInsideCidr", "169.254.200.0/30")],
            expected_in_configuration: Some("<ip_address>169.254.200.1</ip_address>"),
        },
        MergeCase {
            case: "the inside IPv6 block of a connection whose tunnels process IPv6",
            created_with: vec![param("Options.TunnelInsideIpVersion", "ipv6")],
            tunnel: 1,
            fields: vec![param("TunnelOptions.TunnelInsideIpv6Cidr", "fd00::1:0/126")],
            expected: vec![("tunnelInsideIpv6Cidr", "fd00::1:0/126")],
            expected_in_configuration: Some("fd00::1:1"),
        },
        MergeCase {
            case: "the pre-shared key the two ends authenticate with",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![param("TunnelOptions.PreSharedKey", "Rotated.key_9")],
            expected: vec![("preSharedKey", "Rotated.key_9")],
            expected_in_configuration: Some("<pre_shared_key>Rotated.key_9</pre_shared_key>"),
        },
        MergeCase {
            case: "the tunnel endpoint lifecycle control flag, with the replacement skipped",
            created_with: Vec::new(),
            tunnel: 1,
            fields: vec![
                param("TunnelOptions.EnableTunnelLifecycleControl", "true"),
                param("SkipTunnelReplacement", "true"),
            ],
            expected: vec![("enableTunnelLifecycleControl", "true")],
            expected_in_configuration: None,
        },
        MergeCase {
            case: "the nested logging structure",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![
                param(
                    "TunnelOptions.LogOptions.CloudWatchLogOptions.LogEnabled",
                    "true",
                ),
                param(
                    "TunnelOptions.LogOptions.CloudWatchLogOptions.LogGroupArn",
                    "arn:aws:logs:us-east-1:123456789012:log-group:vpn",
                ),
            ],
            expected: vec![(
                "logOptions",
                "cloudWatchLogOptions=logEnabled=true;logGroupArn=arn:aws:logs:us-east-1:\
                 123456789012:log-group:vpn;bgpLogEnabled=false",
            )],
            expected_in_configuration: None,
        },
        MergeCase {
            case: "a request that re-states the value a member already carries changes nothing",
            created_with: Vec::new(),
            tunnel: 0,
            fields: vec![
                param("TunnelOptions.DPDTimeoutAction", "clear"),
                param("TunnelOptions.StartupAction", "add"),
            ],
            expected: Vec::new(),
            expected_in_configuration: Some("<action>clear</action>"),
        },
    ]
}

#[tokio::test]
async fn a_modify_applies_the_members_it_names_and_leaves_the_rest() {
    let (router, _engine) = super::ec2_query::emulator();
    for MergeCase {
        case,
        created_with,
        tunnel,
        fields,
        expected,
        expected_in_configuration,
    } in merge_cases()
    {
        let (vpn_connection_id, addresses) = create_connection(case, &router, &created_with).await;
        let address = addresses[tunnel].clone();
        let other = addresses[1 - tunnel].clone();
        let before = held_tunnel(case, &router, &vpn_connection_id, &address).await;
        let other_before = held_tunnel(case, &router, &vpn_connection_id, &other).await;

        // What the tunnel must report: what it reported before, with exactly the members this
        // row names replaced.
        let mut wanted = before.clone();
        for (member, value) in &expected {
            let held = wanted.insert((*member).to_string(), (*value).to_string());
            assert!(
                held.is_some(),
                "case {case:?}: the tunnel reported no {member} to modify, got {before:?}"
            );
        }

        let answered =
            modified_tunnel(case, &router, &vpn_connection_id, &address, &fields).await;
        assert_eq!(
            answered, wanted,
            "case {case:?}: expected the modify to answer {wanted:?}, got {answered:?}"
        );

        // The answer is the record as it was stored, so the describe reports it identically.
        let held = held_tunnel(case, &router, &vpn_connection_id, &address).await;
        assert_eq!(
            held, wanted,
            "case {case:?}: expected DescribeVpnConnections to report {wanted:?}, got {held:?}"
        );

        // "You can only modify one tunnel at a time": the other tunnel of the same connection
        // is left exactly as it was.
        let other_after = held_tunnel(case, &router, &vpn_connection_id, &other).await;
        assert_eq!(
            other_after, other_before,
            "case {case:?}: the tunnel at {other} was not named, so it must still report \
             {other_before:?}, got {other_after:?}"
        );

        // The configuration document the connection hands its network administrator is built
        // out of the options the tunnels are really running with.
        if let Some(fragment) = expected_in_configuration {
            let configuration = held_configuration(case, &router, &vpn_connection_id).await;
            assert!(
                configuration.contains(fragment),
                "case {case:?}: expected the configuration document to carry {fragment:?}, got \
                 {configuration:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_nested_logging_members_merge_one_at_a_time() {
    let case = "the BGP log group named after the tunnel log group";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
    let address = addresses[0].clone();

    let first = modified_tunnel(
        case,
        &router,
        &vpn_connection_id,
        &address,
        &[
            param(
                "TunnelOptions.LogOptions.CloudWatchLogOptions.LogEnabled",
                "true",
            ),
            param(
                "TunnelOptions.LogOptions.CloudWatchLogOptions.LogOutputFormat",
                "text",
            ),
        ],
    )
    .await;
    assert_eq!(
        first.get("logOptions").map(String::as_str),
        Some("cloudWatchLogOptions=logEnabled=true;logOutputFormat=text;bgpLogEnabled=false"),
        "case {case:?}: expected the two logging members the request named, got {first:?}"
    );

    // A second modify naming only the BGP members leaves the two already in force: the
    // members inside `LogOptions` merge the way the members beside it do.
    let second = modified_tunnel(
        case,
        &router,
        &vpn_connection_id,
        &address,
        &[
            param(
                "TunnelOptions.LogOptions.CloudWatchLogOptions.BgpLogEnabled",
                "true",
            ),
            param(
                "TunnelOptions.LogOptions.CloudWatchLogOptions.BgpLogGroupArn",
                "arn:aws:logs:us-east-1:123456789012:log-group:bgp",
            ),
        ],
    )
    .await;
    assert_eq!(
        second.get("logOptions").map(String::as_str),
        Some(
            "cloudWatchLogOptions=logEnabled=true;logOutputFormat=text;bgpLogEnabled=true;\
             bgpLogGroupArn=arn:aws:logs:us-east-1:123456789012:log-group:bgp"
        ),
        "case {case:?}: expected the first two logging members to stay in force, got {second:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 2: the tunnel the modify leaves behind satisfies every published bound
// ---------------------------------------------------------------------------

/// One row of the bounds table: the fields a request names and whether the tunnel they would
/// leave behind is one the published constraints admit.
struct BoundCase {
    /// What makes this row a different input.
    case: &'static str,
    /// The `TunnelOptions` fields the request names.
    fields: Vec<Param>,
    /// The `<Code>` EC2 answers, or `None` when the value is stored.
    refused_with: Option<&'static str>,
    /// For a row that is stored, the members the tunnel must then report differently, by the
    /// name the wire reports them under. Every member not named here must be exactly as it
    /// was — including a row whose value is the one the member already carried.
    expected: Vec<(&'static str, &'static str)>,
}

/// The rows: each published bound from the inside and from one step outside it, both of the
/// bounds that relate two members, every set-valued member given a value outside its published
/// set, and each clause of the pre-shared key's published form.
///
/// The bounds are the ones the members themselves publish
/// (`ModifyVpnTunnelOptionsSpecification$Phase1LifetimeSeconds` "a value between 900 and
/// 28,800", `$Phase2LifetimeSeconds` "a value between 900 and 3,600. The value must be less
/// than the value for Phase1LifetimeSeconds", `$RekeyMarginTimeSeconds` "a value between 60
/// and half of Phase2LifetimeSeconds", `$RekeyFuzzPercentage` "a value between 0 and 100",
/// `$ReplayWindowSize` "a value between 64 and 2048", `$DPDTimeoutSeconds` "a value greater
/// than or equal to 30", and the valid-value lists of `$DPDTimeoutAction`, `$StartupAction`,
/// `$IKEVersions`, the encryption and integrity algorithms and the Diffie-Hellman groups).
fn bound_cases() -> Vec<BoundCase> {
    vec![
        BoundCase {
            case: "the published maximum phase 1 lifetime",
            fields: vec![param("TunnelOptions.Phase1LifetimeSeconds", "28800")],
            refused_with: None,
            expected: vec![("phase1LifetimeSeconds", "28800")],
        },
        BoundCase {
            case: "one second past the maximum phase 1 lifetime",
            fields: vec![param("TunnelOptions.Phase1LifetimeSeconds", "28801")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "one second below the minimum phase 1 lifetime",
            fields: vec![param("TunnelOptions.Phase1LifetimeSeconds", "899")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the published minimum phase 2 lifetime, with the margin that fits under it",
            fields: vec![
                param("TunnelOptions.Phase2LifetimeSeconds", "900"),
                param("TunnelOptions.RekeyMarginTimeSeconds", "450"),
            ],
            refused_with: None,
            expected: vec![
                ("phase2LifetimeSeconds", "900"),
                ("rekeyMarginTimeSeconds", "450"),
            ],
        },
        BoundCase {
            case: "the published maximum phase 2 lifetime",
            fields: vec![param("TunnelOptions.Phase2LifetimeSeconds", "3600")],
            refused_with: None,
            expected: vec![("phase2LifetimeSeconds", "3600")],
        },
        BoundCase {
            case: "one second past the maximum phase 2 lifetime",
            fields: vec![param("TunnelOptions.Phase2LifetimeSeconds", "3601")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "a phase 1 lifetime the tunnel's own phase 2 lifetime would outlive",
            fields: vec![param("TunnelOptions.Phase1LifetimeSeconds", "3600")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "a phase 2 lifetime shorter than the phase 1 lifetime named beside it",
            fields: vec![
                param("TunnelOptions.Phase1LifetimeSeconds", "3601"),
                param("TunnelOptions.Phase2LifetimeSeconds", "3600"),
                param("TunnelOptions.RekeyMarginTimeSeconds", "1800"),
            ],
            refused_with: None,
            expected: vec![
                ("phase1LifetimeSeconds", "3601"),
                ("phase2LifetimeSeconds", "3600"),
                ("rekeyMarginTimeSeconds", "1800"),
            ],
        },
        BoundCase {
            case: "a rekey margin past half the phase 2 lifetime the request names beside it",
            fields: vec![
                param("TunnelOptions.Phase2LifetimeSeconds", "1800"),
                param("TunnelOptions.RekeyMarginTimeSeconds", "901"),
            ],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "one second below the minimum phase 2 lifetime",
            fields: vec![param("TunnelOptions.Phase2LifetimeSeconds", "899")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the published minimum rekey margin",
            fields: vec![param("TunnelOptions.RekeyMarginTimeSeconds", "60")],
            refused_with: None,
            expected: vec![("rekeyMarginTimeSeconds", "60")],
        },
        BoundCase {
            case: "one second below the minimum rekey margin",
            fields: vec![param("TunnelOptions.RekeyMarginTimeSeconds", "59")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the published minimum rekey fuzz percentage",
            fields: vec![param("TunnelOptions.RekeyFuzzPercentage", "0")],
            refused_with: None,
            expected: vec![("rekeyFuzzPercentage", "0")],
        },
        BoundCase {
            case: "one percent past the maximum rekey fuzz percentage",
            fields: vec![param("TunnelOptions.RekeyFuzzPercentage", "101")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the published minimum replay window size",
            fields: vec![param("TunnelOptions.ReplayWindowSize", "64")],
            refused_with: None,
            expected: vec![("replayWindowSize", "64")],
        },
        BoundCase {
            case: "the published maximum replay window size",
            fields: vec![param("TunnelOptions.ReplayWindowSize", "2048")],
            refused_with: None,
            expected: vec![("replayWindowSize", "2048")],
        },
        BoundCase {
            case: "one packet past the maximum replay window size",
            fields: vec![param("TunnelOptions.ReplayWindowSize", "2049")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "one packet below the minimum replay window size",
            fields: vec![param("TunnelOptions.ReplayWindowSize", "63")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the published minimum DPD timeout, which is also its published default",
            fields: vec![param("TunnelOptions.DPDTimeoutSeconds", "30")],
            refused_with: None,
            expected: Vec::new(),
        },
        BoundCase {
            case: "one second below the minimum DPD timeout",
            fields: vec![param("TunnelOptions.DPDTimeoutSeconds", "29")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "a DPD timeout action the member does not publish",
            fields: vec![param("TunnelOptions.DPDTimeoutAction", "reconnect")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the last DPD timeout action the member publishes",
            fields: vec![param("TunnelOptions.DPDTimeoutAction", "none")],
            refused_with: None,
            expected: vec![("dpdTimeoutAction", "none")],
        },
        BoundCase {
            case: "a startup action the member does not publish",
            fields: vec![param("TunnelOptions.StartupAction", "initiate")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an IKE version the member does not publish",
            fields: vec![param("TunnelOptions.IKEVersion.1.Value", "ikev3")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an encryption algorithm the member does not publish",
            fields: vec![param(
                "TunnelOptions.Phase2EncryptionAlgorithm.1.Value",
                "3DES",
            )],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the last integrity algorithm the member publishes",
            fields: vec![param(
                "TunnelOptions.Phase1IntegrityAlgorithm.1.Value",
                "SHA2-512",
            )],
            refused_with: None,
            expected: vec![("phase1IntegrityAlgorithmSet", "item=value=SHA2-512")],
        },
        BoundCase {
            case: "a Diffie-Hellman group phase 1 does not publish, though phase 2 does",
            fields: vec![param("TunnelOptions.Phase1DHGroupNumber.1.Value", "5")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "the same Diffie-Hellman group on the phase that does publish it",
            fields: vec![param("TunnelOptions.Phase2DHGroupNumber.1.Value", "5")],
            refused_with: None,
            expected: vec![("phase2DHGroupNumberSet", "item=value=5")],
        },
        BoundCase {
            case: "a pre-shared key shorter than the published minimum",
            fields: vec![param("TunnelOptions.PreSharedKey", "short12")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "a pre-shared key at the published minimum length",
            fields: vec![param("TunnelOptions.PreSharedKey", "eight123")],
            refused_with: None,
            expected: vec![("preSharedKey", "eight123")],
        },
        BoundCase {
            case: "a pre-shared key starting with zero",
            fields: vec![param("TunnelOptions.PreSharedKey", "0leadingzero")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "a pre-shared key carrying a character the charset does not allow",
            fields: vec![param("TunnelOptions.PreSharedKey", "has-a-hyphen1")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an inside block of the wrong size",
            fields: vec![param("TunnelOptions.TunnelInsideCidr", "169.254.200.0/29")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an inside block outside the published range",
            fields: vec![param("TunnelOptions.TunnelInsideCidr", "10.0.0.0/30")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an inside block the member publishes as reserved",
            fields: vec![param("TunnelOptions.TunnelInsideCidr", "169.254.169.252/30")],
            refused_with: Some(INVALID_PARAMETER_VALUE),
            expected: Vec::new(),
        },
        BoundCase {
            case: "an inside IPv6 block for a connection whose tunnels process IPv4",
            fields: vec![param("TunnelOptions.TunnelInsideIpv6Cidr", "fd00::1:0/126")],
            refused_with: Some(INVALID_PARAMETER_COMBINATION),
            expected: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn the_tunnel_a_modify_leaves_behind_satisfies_every_published_bound() {
    let (router, _engine) = super::ec2_query::emulator();
    for BoundCase {
        case,
        fields,
        refused_with,
        expected,
    } in bound_cases()
    {
        let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
        let address = addresses[0].clone();
        let before = held_tunnel(case, &router, &vpn_connection_id, &address).await;
        let (status, body) = modify(&router, &vpn_connection_id, &address, &fields).await;
        match refused_with {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a value the member publishes is stored, got {status} with \
                     body {body}"
                );
                // The value really is in force, and nothing beside it moved.
                let mut wanted = before.clone();
                for (member, value) in &expected {
                    let held = wanted.insert((*member).to_string(), (*value).to_string());
                    assert!(
                        held.is_some(),
                        "case {case:?}: the tunnel reported no {member} to modify, got \
                         {before:?}"
                    );
                }
                let after = held_tunnel(case, &router, &vpn_connection_id, &address).await;
                assert_eq!(
                    after, wanted,
                    "case {case:?}: expected the tunnel to report {wanted:?}, got {after:?}"
                );
            }
            Some(code) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with body {body}"
                );
                let actual = error_code(&body);
                assert_eq!(
                    actual, code,
                    "case {case:?}: expected the code {code}, got {actual} in {body}"
                );
                // A refused modify writes nothing.
                let after = held_tunnel(case, &router, &vpn_connection_id, &address).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused modify must leave the tunnel exactly as it was"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_bound_that_relates_two_members_holds_of_the_tunnel_as_it_will_run() {
    let case = "a rekey margin the phase 2 lifetime a later request names would not fit";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
    let address = addresses[0].clone();

    // A margin inside half the phase 2 lifetime in force (the published default, 3600).
    let held = modified_tunnel(
        case,
        &router,
        &vpn_connection_id,
        &address,
        &[param("TunnelOptions.RekeyMarginTimeSeconds", "1500")],
    )
    .await;
    assert_eq!(
        held.get("rekeyMarginTimeSeconds").map(String::as_str),
        Some("1500"),
        "case {case:?}: expected the margin to be in force, got {held:?}"
    );

    // Halving the phase 2 lifetime would leave that margin past half of it, so the request is
    // refused for the member it would move out from under — the bound is on the values the
    // tunnel RUNS with, not on the ones this request happens to carry.
    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &address,
        &[param("TunnelOptions.Phase2LifetimeSeconds", "1800")],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INVALID_PARAMETER_VALUE,
        "case {case:?}: expected the code {INVALID_PARAMETER_VALUE}, got {actual} in {body}"
    );
    let actual = error_message(&body);
    assert_eq!(
        actual,
        "Value (1500) for parameter rekeyMarginTimeSeconds is invalid. Expected: a value \
         between 60 and 900.",
        "case {case:?}: expected the refusal to name the member that no longer fits, got \
         {actual:?} in {body}"
    );

    // Naming both members at once, so the tunnel they leave behind satisfies the bound, is
    // stored.
    let held = modified_tunnel(
        case,
        &router,
        &vpn_connection_id,
        &address,
        &[
            param("TunnelOptions.Phase2LifetimeSeconds", "1800"),
            param("TunnelOptions.RekeyMarginTimeSeconds", "900"),
        ],
    )
    .await;
    assert_eq!(
        (
            held.get("phase2LifetimeSeconds").map(String::as_str),
            held.get("rekeyMarginTimeSeconds").map(String::as_str),
        ),
        (Some("1800"), Some("900")),
        "case {case:?}: expected both members in force, got {held:?}"
    );
}

#[tokio::test]
async fn an_inside_block_another_tunnel_is_running_on_is_refused() {
    let case = "the inside block of the connection's other tunnel";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
    let first = addresses[0].clone();
    let second = addresses[1].clone();
    let held = held_tunnel(case, &router, &vpn_connection_id, &second).await;
    let taken = held
        .get("tunnelInsideCidr")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the second tunnel reports no inside block"));

    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &first,
        &[param("TunnelOptions.TunnelInsideCidr", &taken)],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 for the block {taken}, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INVALID_PARAMETER_VALUE,
        "case {case:?}: expected the code {INVALID_PARAMETER_VALUE}, got {actual} in {body}"
    );

    // The tunnel's OWN block is not in the way of itself: re-stating it is stored.
    let case = "the block the tunnel named is already running on";
    let own = held_tunnel(case, &router, &vpn_connection_id, &first)
        .await
        .get("tunnelInsideCidr")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the first tunnel reports no inside block"));
    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &first,
        &[param("TunnelOptions.TunnelInsideCidr", &own)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for the block {own}, got {status} with body {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 3: what the operation refuses to apply to any tunnel
// ---------------------------------------------------------------------------

/// One row of the refusal table: the two members that name the tunnel, as the request sends
/// them, and the EC2 code it must be refused with.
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

/// The rows: every form a value that names no tunnel of a connection of the account can take,
/// in either member, plus the empty field in each, which names nothing at all.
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
            vpn_connection_id: Some("vgw-0123456789abcdef0"),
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
    let (held_id, addresses) = create_connection(case, &router, &[]).await;
    let held_address = addresses[0].clone();
    let before = held_tunnel(case, &router, &held_id, &held_address).await;
    // A second connection of the same account, so "an address of another connection's tunnel"
    // is a row about resolution rather than about an address nothing has.
    let (_other_id, other_addresses) = create_connection("another connection", &router, &[]).await;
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
        let (status, body) = modify(
            &router,
            requested_id,
            requested_address,
            &[param("TunnelOptions.Phase1LifetimeSeconds", "14400")],
        )
        .await;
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
                "Value ({requested_address}) for parameter vpnTunnelOutsideIpAddress is \
                 invalid. Expected: the outside IP address of a tunnel of the VPN connection \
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
    let (status, body) = modify(
        &router,
        &held_id,
        &other_address,
        &[param("TunnelOptions.Phase1LifetimeSeconds", "14400")],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INVALID_PARAMETER_VALUE,
        "case {case:?}: expected the code {INVALID_PARAMETER_VALUE}, got {actual} in {body}"
    );

    // None of those refusals wrote anything, and the pair that does resolve is still applied
    // after all of them.
    let after = held_tunnel(case, &router, &held_id, &held_address).await;
    assert_eq!(
        after, before,
        "case {case:?}: a refused modify must leave the tunnel exactly as it was"
    );
    let answered = modified_tunnel(
        case,
        &router,
        &held_id,
        &held_address,
        &[param("TunnelOptions.Phase1LifetimeSeconds", "14400")],
    )
    .await;
    assert_eq!(
        answered.get("phase1LifetimeSeconds").map(String::as_str),
        Some("14400"),
        "case {case:?}: expected the phase 1 lifetime to be in force, got {answered:?}"
    );
}

#[tokio::test]
async fn a_connection_whose_tunnels_are_going_away_has_no_tunnel_to_modify() {
    let case = "a tunnel of a connection a delete is taking away";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
    let address = addresses[0].clone();

    // Applied while the connection is there.
    modified_tunnel(
        case,
        &router,
        &vpn_connection_id,
        &address,
        &[param("TunnelOptions.ReplayWindowSize", "256")],
    )
    .await;

    let (status, body) = invoke(
        &router,
        "DeleteVpnConnection",
        &[param("VpnConnectionId", &vpn_connection_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteVpnConnection, got {status} with body \
         {body}"
    );

    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &address,
        &[param("TunnelOptions.ReplayWindowSize", "512")],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 once the tunnels are being torn down, got {status} \
         with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INCORRECT_STATE,
        "case {case:?}: expected the code {INCORRECT_STATE}, got {actual} in {body}"
    );
    let held = held_tunnel(case, &router, &vpn_connection_id, &address).await;
    assert_eq!(
        held.get("replayWindowSize").map(String::as_str),
        Some("256"),
        "case {case:?}: the refused modify must leave the tunnel as it was, got {held:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 4: a dry run writes nothing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_dry_run_reports_the_outcome_without_modifying_the_tunnel() {
    let case = "a dry run of a modify that would have succeeded";
    let (router, _engine) = super::ec2_query::emulator();
    let (vpn_connection_id, addresses) = create_connection(case, &router, &[]).await;
    let address = addresses[0].clone();
    let before = held_tunnel(case, &router, &vpn_connection_id, &address).await;

    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &address,
        &[
            param("TunnelOptions.Phase1LifetimeSeconds", "14400"),
            param("DryRun", "true"),
        ],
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
    let after = held_tunnel(case, &router, &vpn_connection_id, &address).await;
    assert_eq!(
        after, before,
        "case {case:?}: a dry run writes nothing, got {after:?} after {before:?}"
    );

    // A dry run naming a tunnel-option value no member admits is still answered for the
    // permission question: the flag asks whether the caller is permitted, not whether the
    // request would have been applied.
    let case = "a dry run naming a value no member admits";
    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &address,
        &[
            param("TunnelOptions.ReplayWindowSize", "4096"),
            param("DryRun", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 412,
        "case {case:?}: the permission question is answered first, got {status} with body \
         {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, DRY_RUN_OPERATION,
        "case {case:?}: expected the code {DRY_RUN_OPERATION}, got {actual} in {body}"
    );
    let after = held_tunnel(case, &router, &vpn_connection_id, &address).await;
    assert_eq!(
        after, before,
        "case {case:?}: a dry run writes nothing, got {after:?} after {before:?}"
    );
}
