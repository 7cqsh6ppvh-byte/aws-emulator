// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyVpnConnectionOptions`, driven over the wire the service
//! actually speaks: `ec2Query`, an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! 1. A MODIFY IS A MERGE OF THE MEMBERS THE REQUEST NAMES: each connection-level member the
//!    request carries replaces the value the connection is running with, every member it
//!    leaves out keeps that value, and each network block is stored in canonical form. The
//!    answer is the connection as it was stored, so `DescribeVpnConnections` reports it
//!    identically, and "the VPN endpoint IP addresses on the Amazon Web Services side do not
//!    change, and the tunnel options do not change" — so the tunnels come through untouched.
//! 2. A NETWORK BLOCK BELONGS TO THE ADDRESS FAMILY THE CONNECTION'S TUNNELS PROCESS: a block
//!    of the other family is refused rather than stored where no reader of the connection
//!    would report it, in either direction.
//! 3. A REQUEST NAMING A VALUE THE API DOES NOT TAKE IS REFUSED, not applied: an id the
//!    account holds no connection for, an empty id field, a value that is no CIDR block of
//!    the connection's family, a bandwidth outside the published catalog, and a connection
//!    that is being torn down.
//! 4. A REFUSED OR DRY-RUN MODIFY WRITES NOTHING: the connection reads back exactly as it did.
//!
//! Each table row is a distinct input along what those rules generalise over: which member the
//! request names, how many of them at once, which address family the connection runs, whether
//! the block arrives canonical, which catalog entry the bandwidth names, and which form the
//! refused value takes.

use std::collections::BTreeMap;

use ec2::state::{
    DRY_RUN_OPERATION, INCORRECT_STATE, INVALID_PARAMETER_COMBINATION, INVALID_PARAMETER_VALUE,
    INVALID_VPN_CONNECTION_ID_NOT_FOUND, MISSING_PARAMETER,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message};
use super::wire::{Param, child, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The code the REQUEST BOUNDARY answers a value outside a modelled enum with, before any
/// handler runs: `TunnelBandwidth` targets the `VpnTunnelBandwidth` enum, so the catalog it
/// publishes is enforced there rather than in the operation.
const BOUNDARY_ENUM_VIOLATION: &str = "ValidationError";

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
/// fields `extra`: its `VpnConnectionId`.
async fn create_connection(case: &str, router: &MultiServiceRouter, extra: &[Param]) -> String {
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
    create_resource(
        case,
        router,
        "CreateVpnConnection",
        &params,
        "vpnConnectionId",
    )
    .await
}

/// The connection element of a body that carries one.
fn connection<'a, 'i>(case: &str, parsed: &'a roxmltree::Document<'i>) -> roxmltree::Node<'a, 'i> {
    parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpnConnectionId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no VPN connection in the body"))
}

/// The `options` element of the connection a body carries.
fn options<'a, 'i>(case: &str, parsed: &'a roxmltree::Document<'i>) -> roxmltree::Node<'a, 'i> {
    child(connection(case, parsed), "options")
        .unwrap_or_else(|| panic!("case {case:?}: the connection reports no options"))
}

/// Every CONNECTION-LEVEL member of the options of `body`'s connection, by the name the wire
/// reports it under.
///
/// `tunnelOptionSet` is left out: it is the per-tunnel surface, which this suite reads as a
/// whole through [`tunnels_rendered`] instead.
fn options_view(case: &str, body: &str) -> BTreeMap<String, String> {
    let parsed = document(case, body);
    options(case, &parsed)
        .children()
        .filter(roxmltree::Node::is_element)
        .filter(|member| member.tag_name().name() != "tunnelOptionSet")
        .map(|member| {
            (
                member.tag_name().name().to_string(),
                member.text().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// One element as comparable text: its own character data, or its children rendered
/// `name=value`, so a whole tunnel set compares as one value.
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

/// The tunnels of `body`'s connection as one comparable value.
fn tunnels_rendered(case: &str, body: &str) -> String {
    let parsed = document(case, body);
    child(options(case, &parsed), "tunnelOptionSet")
        .map(rendered)
        .unwrap_or_default()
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

/// The connection-level options as the account's own record of the connection reports them.
async fn held_options(
    case: &str,
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
) -> BTreeMap<String, String> {
    let body = described(case, router, vpn_connection_id).await;
    options_view(case, &body)
}

/// One `ModifyVpnConnectionOptions` call, as its HTTP status and XML body.
async fn modify(
    router: &MultiServiceRouter,
    vpn_connection_id: &str,
    params: &[Param],
) -> (u16, String) {
    let mut fields = vec![param("VpnConnectionId", vpn_connection_id)];
    fields.extend(params.iter().cloned());
    invoke(router, "ModifyVpnConnectionOptions", &fields).await
}

// ---------------------------------------------------------------------------
// RULE 1: a modify is a merge of the members the request names
// ---------------------------------------------------------------------------

/// One row of the merge table: the fields the request names, and the members the connection
/// must then report differently.
struct MergeCase {
    /// What makes this row a different input.
    case: &'static str,
    /// The extra `CreateVpnConnection` fields, for a row about a connection brought up
    /// differently.
    created_with: Vec<Param>,
    /// The `ModifyVpnConnectionOptions` fields beside the one that names the connection.
    fields: Vec<Param>,
    /// The members that must change, by the name the wire reports them under, and the text
    /// they must now carry. Every member NOT named here must be exactly as it was.
    expected: Vec<(&'static str, &'static str)>,
}

/// The rows: one member of each kind the request carries (each of the four network blocks and
/// the tunnel bandwidth), several at once, a block whose host bits are set, both families of
/// connection, both entries of the published bandwidth catalog
/// (`smithy_query(query="shape",shape="VpnTunnelBandwidth")`: `large` | `standard`, neither of
/// them named by the recorded request), and a value the connection already holds.
fn merge_cases() -> Vec<MergeCase> {
    vec![
        MergeCase {
            case: "one member: the IPv4 block on the customer gateway side",
            created_with: Vec::new(),
            fields: vec![param("LocalIpv4NetworkCidr", "192.168.10.0/24")],
            expected: vec![("localIpv4NetworkCidr", "192.168.10.0/24")],
        },
        MergeCase {
            case: "one member: the IPv4 block on the Amazon Web Services side",
            created_with: Vec::new(),
            fields: vec![param("RemoteIpv4NetworkCidr", "172.16.0.0/12")],
            expected: vec![("remoteIpv4NetworkCidr", "172.16.0.0/12")],
        },
        MergeCase {
            case: "both IPv4 blocks in one request",
            created_with: Vec::new(),
            fields: vec![
                param("LocalIpv4NetworkCidr", "10.1.0.0/16"),
                param("RemoteIpv4NetworkCidr", "10.2.0.0/16"),
            ],
            expected: vec![
                ("localIpv4NetworkCidr", "10.1.0.0/16"),
                ("remoteIpv4NetworkCidr", "10.2.0.0/16"),
            ],
        },
        MergeCase {
            case: "a block whose host bits are set is stored in canonical form",
            created_with: Vec::new(),
            fields: vec![param("LocalIpv4NetworkCidr", "192.168.7.9/24")],
            expected: vec![("localIpv4NetworkCidr", "192.168.7.0/24")],
        },
        MergeCase {
            case: "a single-address block, the longest IPv4 prefix there is",
            created_with: Vec::new(),
            fields: vec![param("RemoteIpv4NetworkCidr", "10.9.8.7/32")],
            expected: vec![("remoteIpv4NetworkCidr", "10.9.8.7/32")],
        },
        MergeCase {
            case: "the bandwidth alone, the catalog entry that is not the default",
            created_with: Vec::new(),
            fields: vec![param("TunnelBandwidth", "large")],
            expected: vec![("tunnelBandwidth", "large")],
        },
        MergeCase {
            case: "the bandwidth back to the other catalog entry",
            created_with: vec![param("Options.TunnelBandwidth", "large")],
            fields: vec![param("TunnelBandwidth", "standard")],
            expected: vec![("tunnelBandwidth", "standard")],
        },
        MergeCase {
            case: "a block and the bandwidth in one request",
            created_with: Vec::new(),
            fields: vec![
                param("LocalIpv4NetworkCidr", "198.18.0.0/15"),
                param("TunnelBandwidth", "large"),
            ],
            expected: vec![
                ("localIpv4NetworkCidr", "198.18.0.0/15"),
                ("tunnelBandwidth", "large"),
            ],
        },
        MergeCase {
            case: "the IPv6 block on the customer gateway side of an IPv6 connection",
            created_with: vec![param("Options.TunnelInsideIpVersion", "ipv6")],
            fields: vec![param("LocalIpv6NetworkCidr", "fd00:1234::/48")],
            expected: vec![("localIpv6NetworkCidr", "fd00:1234::/48")],
        },
        MergeCase {
            case: "both IPv6 blocks of an IPv6 connection, one of them non-canonical",
            created_with: vec![param("Options.TunnelInsideIpVersion", "ipv6")],
            fields: vec![
                param("LocalIpv6NetworkCidr", "2001:db8:a::/56"),
                param("RemoteIpv6NetworkCidr", "2001:db8:b:5::1/64"),
            ],
            expected: vec![
                ("localIpv6NetworkCidr", "2001:db8:a::/56"),
                ("remoteIpv6NetworkCidr", "2001:db8:b:5::/64"),
            ],
        },
        MergeCase {
            case: "a value the connection already holds leaves it as it is",
            created_with: Vec::new(),
            fields: vec![param("LocalIpv4NetworkCidr", "0.0.0.0/0")],
            expected: Vec::new(),
        },
        MergeCase {
            case: "a request naming no member at all leaves every one of them",
            created_with: Vec::new(),
            fields: Vec::new(),
            expected: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn a_modify_applies_the_members_it_names_and_leaves_the_rest() {
    let (router, _engine) = super::ec2_query::emulator();
    for MergeCase {
        case,
        created_with,
        fields,
        expected,
    } in merge_cases()
    {
        let vpn_connection_id = create_connection(case, &router, &created_with).await;
        let before = described(case, &router, &vpn_connection_id).await;
        let held = options_view(case, &before);
        let held_tunnels = tunnels_rendered(case, &before);

        let (status, body) = modify(&router, &vpn_connection_id, &fields).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ModifyVpnConnectionOptions, got {status} \
             with body {body}"
        );
        let reported = options_view(case, &body);

        // Every member the row names carries its new value, and every member it does not name
        // is exactly as the connection already had it.
        let mut wanted = held.clone();
        for (member, value) in &expected {
            assert!(
                wanted.insert((*member).to_string(), (*value).to_string())
                    != Some((*value).to_string()),
                "case {case:?}: {member} already reported {value} before the modify, so the row \
                 proves nothing"
            );
        }
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the options {wanted:?}, got {reported:?} in {body}"
        );

        // The answer is the record as it was stored, so the describe reports it identically,
        // and the tunnels the connection was brought up with are untouched.
        let read_back = described(case, &router, &vpn_connection_id).await;
        let described_options = options_view(case, &read_back);
        assert_eq!(
            described_options, reported,
            "case {case:?}: DescribeVpnConnections must report what the modify answered, got \
             {described_options:?} after {reported:?}"
        );
        let tunnels_now = tunnels_rendered(case, &read_back);
        assert_eq!(
            tunnels_now, held_tunnels,
            "case {case:?}: a modify of the connection options leaves the tunnels as they are, \
             got {tunnels_now} after {held_tunnels}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2 and 3: a value the API does not take is refused, and nothing is written
// ---------------------------------------------------------------------------

/// Which connection a refusal row asks about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Subject {
    /// The connection whose tunnels process IPv4 traffic, the published default.
    Ipv4Connection,
    /// The connection whose tunnels process IPv6 traffic.
    Ipv6Connection,
    /// An id of the right form that this account holds no connection for.
    UnheldId,
    /// No id at all — the field present and empty.
    EmptyId,
}

/// One row of the refusal table.
struct RefusalCase {
    /// What makes this row a different input.
    case: &'static str,
    /// The connection the request names.
    subject: Subject,
    /// The `ModifyVpnConnectionOptions` fields beside the one that names the connection.
    fields: Vec<Param>,
    /// The EC2 error code the request must be answered with.
    expected_code: &'static str,
    /// A fragment the message must carry, so the sentence names what the request got wrong.
    expected_in_message: &'static str,
}

/// The rows: an id naming no connection and an id field with nothing in it, a network block of
/// the family the connection's tunnels do not process in BOTH directions, a value that is no
/// CIDR block (no prefix at all, a prefix no address has, text that is no address), one good
/// member beside one of those, and a bandwidth outside the catalog the model publishes
/// (`smithy_query(query="shape",shape="VpnTunnelBandwidth")`), including one differing only in
/// case.
fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            case: "an id this account holds no connection for",
            subject: Subject::UnheldId,
            fields: vec![param("LocalIpv4NetworkCidr", "10.0.0.0/8")],
            expected_code: INVALID_VPN_CONNECTION_ID_NOT_FOUND,
            expected_in_message: "vpn-00000000000000000",
        },
        RefusalCase {
            case: "the id field present and empty",
            subject: Subject::EmptyId,
            fields: vec![param("LocalIpv4NetworkCidr", "10.0.0.0/8")],
            expected_code: MISSING_PARAMETER,
            expected_in_message: "vpnConnectionId",
        },
        RefusalCase {
            case: "an IPv6 block on a connection whose tunnels process IPv4",
            subject: Subject::Ipv4Connection,
            fields: vec![param("LocalIpv6NetworkCidr", "fd00:1::/48")],
            expected_code: INVALID_PARAMETER_COMBINATION,
            expected_in_message: "localIpv6NetworkCidr",
        },
        RefusalCase {
            case: "an IPv4 block on a connection whose tunnels process IPv6",
            subject: Subject::Ipv6Connection,
            fields: vec![param("RemoteIpv4NetworkCidr", "10.0.0.0/8")],
            expected_code: INVALID_PARAMETER_COMBINATION,
            expected_in_message: "remoteIpv4NetworkCidr",
        },
        RefusalCase {
            case: "a block with no prefix length at all",
            subject: Subject::Ipv4Connection,
            fields: vec![param("LocalIpv4NetworkCidr", "10.0.0.0")],
            expected_code: INVALID_PARAMETER_VALUE,
            expected_in_message: "an IPv4 CIDR block",
        },
        RefusalCase {
            case: "a prefix length longer than an IPv4 address",
            subject: Subject::Ipv4Connection,
            fields: vec![param("RemoteIpv4NetworkCidr", "10.0.0.0/33")],
            expected_code: INVALID_PARAMETER_VALUE,
            expected_in_message: "10.0.0.0/33",
        },
        RefusalCase {
            case: "text that is no address",
            subject: Subject::Ipv4Connection,
            fields: vec![param("LocalIpv4NetworkCidr", "the office network/24")],
            expected_code: INVALID_PARAMETER_VALUE,
            expected_in_message: "localIpv4NetworkCidr",
        },
        RefusalCase {
            case: "a prefix length longer than an IPv6 address",
            subject: Subject::Ipv6Connection,
            fields: vec![param("LocalIpv6NetworkCidr", "fd00::/129")],
            expected_code: INVALID_PARAMETER_VALUE,
            expected_in_message: "an IPv6 CIDR block",
        },
        RefusalCase {
            case: "a bandwidth outside the published catalog",
            subject: Subject::Ipv4Connection,
            fields: vec![param("TunnelBandwidth", "medium")],
            expected_code: BOUNDARY_ENUM_VIOLATION,
            expected_in_message: "tunnelBandwidth",
        },
        RefusalCase {
            case: "a catalog entry differing only in case",
            subject: Subject::Ipv4Connection,
            fields: vec![param("TunnelBandwidth", "Standard")],
            expected_code: BOUNDARY_ENUM_VIOLATION,
            expected_in_message: "Standard",
        },
        RefusalCase {
            case: "one good member beside one the API does not take",
            subject: Subject::Ipv4Connection,
            fields: vec![
                param("LocalIpv4NetworkCidr", "10.3.0.0/16"),
                param("RemoteIpv4NetworkCidr", "10.3.0.0/40"),
            ],
            expected_code: INVALID_PARAMETER_VALUE,
            expected_in_message: "10.3.0.0/40",
        },
    ]
}

#[tokio::test]
async fn a_request_naming_a_value_the_api_does_not_take_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let ipv4_connection = create_connection("the IPv4 connection", &router, &[]).await;
    let ipv6_connection = create_connection(
        "the IPv6 connection",
        &router,
        &[param("Options.TunnelInsideIpVersion", "ipv6")],
    )
    .await;
    for RefusalCase {
        case,
        subject,
        fields,
        expected_code,
        expected_in_message,
    } in refusal_cases()
    {
        let named = match subject {
            Subject::Ipv4Connection => ipv4_connection.clone(),
            Subject::Ipv6Connection => ipv6_connection.clone(),
            // A `VpnConnectionId` is a plain string in the model, so the one thing that makes
            // this id unresolvable is that nothing was ever stored under it.
            Subject::UnheldId => "vpn-00000000000000000".to_string(),
            Subject::EmptyId => String::new(),
        };
        let held_ipv4 = held_options(case, &router, &ipv4_connection).await;
        let held_ipv6 = held_options(case, &router, &ipv6_connection).await;

        let (status, body) = modify(&router, &named, &fields).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let actual = error_code(&body);
        assert_eq!(
            actual, expected_code,
            "case {case:?}: expected the code {expected_code}, got {actual} in {body}"
        );
        let message = error_message(&body);
        assert!(
            message.contains(expected_in_message),
            "case {case:?}: expected a message naming {expected_in_message:?}, got {message:?}"
        );

        // A refused modify writes nothing, on either connection.
        let now_ipv4 = held_options(case, &router, &ipv4_connection).await;
        let now_ipv6 = held_options(case, &router, &ipv6_connection).await;
        assert_eq!(
            now_ipv4, held_ipv4,
            "case {case:?}: a refused modify must leave the IPv4 connection as it was, got \
             {now_ipv4:?} after {held_ipv4:?}"
        );
        assert_eq!(
            now_ipv6, held_ipv6,
            "case {case:?}: a refused modify must leave the IPv6 connection as it was, got \
             {now_ipv6:?} after {held_ipv6:?}"
        );
    }
}

#[tokio::test]
async fn a_connection_being_torn_down_has_no_options_to_modify() {
    let case = "a connection a delete is taking away";
    let (router, _engine) = super::ec2_query::emulator();
    let vpn_connection_id = create_connection(case, &router, &[]).await;

    // Applied while the connection is there.
    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &[param("LocalIpv4NetworkCidr", "10.4.0.0/16")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ModifyVpnConnectionOptions, got {status} with \
         body {body}"
    );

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

    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &[param("LocalIpv4NetworkCidr", "10.5.0.0/16")],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 once the connection is being torn down, got {status} \
         with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, INCORRECT_STATE,
        "case {case:?}: expected the code {INCORRECT_STATE}, got {actual} in {body}"
    );
    let held = held_options(case, &router, &vpn_connection_id).await;
    assert_eq!(
        held.get("localIpv4NetworkCidr").map(String::as_str),
        Some("10.4.0.0/16"),
        "case {case:?}: the refused modify must leave the connection as it was, got {held:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 4: a dry run writes nothing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_dry_run_reports_the_outcome_without_modifying_the_connection() {
    let case = "a dry run of a modify that would have succeeded";
    let (router, _engine) = super::ec2_query::emulator();
    let vpn_connection_id = create_connection(case, &router, &[]).await;
    let before = held_options(case, &router, &vpn_connection_id).await;

    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &[
            param("LocalIpv4NetworkCidr", "10.6.0.0/16"),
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
    let after = held_options(case, &router, &vpn_connection_id).await;
    assert_eq!(
        after, before,
        "case {case:?}: a dry run writes nothing, got {after:?} after {before:?}"
    );

    // A dry run naming a value the operation would have refused is still answered for the
    // permission question: the flag asks whether the caller is permitted, not whether the
    // request would have been applied.
    let case = "a dry run naming a block that is no CIDR block";
    let (status, body) = modify(
        &router,
        &vpn_connection_id,
        &[
            param("LocalIpv4NetworkCidr", "10.6.0.0/99"),
            param("DryRun", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 412,
        "case {case:?}: the permission question is answered first, got {status} with body {body}"
    );
    let actual = error_code(&body);
    assert_eq!(
        actual, DRY_RUN_OPERATION,
        "case {case:?}: expected the code {DRY_RUN_OPERATION}, got {actual} in {body}"
    );
    let after = held_options(case, &router, &vpn_connection_id).await;
    assert_eq!(
        after, before,
        "case {case:?}: a dry run writes nothing, got {after:?} after {before:?}"
    );
}
