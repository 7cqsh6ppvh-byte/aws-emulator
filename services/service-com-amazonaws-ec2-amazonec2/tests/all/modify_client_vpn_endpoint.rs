// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ModifyClientVpnEndpoint`, driven over the wire the service actually
//! speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=ModifyClientVpnEndpoint`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rules under test:
//!
//! 1. THE MODIFICATION IS WHAT THE ENDPOINT THEN HOLDS: "modifies the specified Client VPN
//!    endpoint" — every member the request STATES is written onto the stored endpoint and
//!    reported by `DescribeClientVpnEndpoints` afterwards, and `Return=true` is answered;
//! 2. ONLY WHAT THE REQUEST STATES CHANGES: a member the request is silent about keeps the
//!    value the endpoint already held, so one modification never rewrites the rest of the
//!    endpoint;
//! 3. THE GROUPS GO ONTO THE TARGET NETWORK TOO: "the IDs of one or more security groups to
//!    apply to the target network" (`$SecurityGroupIds`), so the groups a modification states
//!    are reported by `DescribeClientVpnTargetNetworks` for the endpoint's association as well
//!    as by `DescribeClientVpnEndpoints` for the endpoint — the two cannot disagree about which
//!    groups govern that network;
//! 4. EVERY RESOURCE AND VALUE THE REQUEST NAMES IS RESOLVED FIRST: an endpoint the account
//!    does not hold is refused `InvalidClientVpnEndpointId.NotFound`, a VPC it does not hold
//!    `InvalidVpcID.NotFound`, a security group of another VPC for the group it is, and a port,
//!    a session duration or a DNS server outside what the member publishes for itself — and a
//!    refused modification leaves the endpoint exactly as it stood;
//! 5. `DryRun` is answered 412 `DryRunOperation` and modifies nothing.
//!
//! Each table's rows differ along what its rule generalises over: which member is modified and
//! to which of the values it publishes, whether a list is replaced or emptied, how many groups
//! are applied, and the kind of value a refusal is for. No row is the specification.

use std::collections::BTreeSet;

use ec2::state::{CLIENT_VPN_PORTS, CLIENT_VPN_SESSION_TIMEOUT_HOURS};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::create_client_vpn_endpoint::{certificate, emulator, p};
use super::ec2_query::{call, element, error_code, error_message};
use super::wire::{child_text, document, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The ec2Query action under test.
const ACTION: &str = "ModifyClientVpnEndpoint";

/// A Client VPN endpoint id of the form EC2 issues that the account holds no endpoint for.
const UNKNOWN_ENDPOINT: &str = "cvpn-endpoint-00000000000000000";

/// The `ClientVpnAuthenticationType` every endpoint here authenticates with.
const CERTIFICATE_AUTHENTICATION: &str = "certificate-authentication";

/// EC2's answer to an authorized dry run, the status it carries it on, and its sentence.
const DRY_RUN_CODE: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// The status every refusal in this suite is carried on.
const REFUSAL_STATUS: u16 = 400;

/// The fields one call carries beside the action.
type Fields = Vec<(String, String)>;

/// One endpoint created over the wire, with the certificates it presents taken from
/// Certificate Manager itself: the id, and the server certificate ARN it was created with.
async fn create_endpoint(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let server = certificate(router, case, "vpn.example.test").await;
    let client_root = certificate(router, case, "clients.example.test").await;
    let (status, body) = call(
        router,
        REGION,
        "CreateClientVpnEndpoint",
        &[
            p("ClientCidrBlock", "10.100.0.0/22"),
            p("ServerCertificateArn", &server),
            p("Authentication.1.Type", CERTIFICATE_AUTHENTICATION),
            p(
                "Authentication.1.MutualAuthentication.ClientRootCertificateChainArn",
                &client_root,
            ),
            p("ConnectionLogOptions.Enabled", "false"),
            p("Description", "the endpoint a modification is applied to"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateClientVpnEndpoint must answer HTTP 200, got {status} with body \
         {body}"
    );
    let id = element(&body, "clientVpnEndpointId")
        .unwrap_or_else(|| panic!("case {case:?}: no endpoint id in {body}"));
    (id, server)
}

/// Create one VPC and answer its id.
async fn create_vpc(router: &MultiServiceRouter, case: &str, cidr: &str) -> String {
    let (status, body) = call(router, REGION, "CreateVpc", &[p("CidrBlock", cidr)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpc must answer HTTP 200, got {status} with body {body}"
    );
    element(&body, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no vpc id in {body}"))
}

/// Create one security group in `vpc_id` and answer its id.
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    vpc_id: &str,
    group_name: &str,
) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateSecurityGroup",
        &[
            p("GroupName", group_name),
            p("GroupDescription", "a group a Client VPN endpoint applies"),
            p("VpcId", vpc_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSecurityGroup must answer HTTP 200, got {status} with body {body}"
    );
    element(&body, "groupId").unwrap_or_else(|| panic!("case {case:?}: no group id in {body}"))
}

/// Create one subnet of `vpc_id` and answer its id.
async fn create_subnet(router: &MultiServiceRouter, case: &str, vpc_id: &str, cidr: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateSubnet",
        &[
            p("VpcId", vpc_id),
            p("CidrBlock", cidr),
            p("AvailabilityZone", format!("{REGION}a")),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSubnet must answer HTTP 200, got {status} with body {body}"
    );
    element(&body, "subnetId").unwrap_or_else(|| panic!("case {case:?}: no subnet id in {body}"))
}

/// Associate `subnet_id` with `endpoint_id` as a target network, the way a caller makes the
/// endpoint reachable — over the wire, so the association the modification writes onto is one
/// the service itself created.
async fn associate(router: &MultiServiceRouter, case: &str, endpoint_id: &str, subnet_id: &str) {
    let (status, body) = call(
        router,
        REGION,
        "AssociateClientVpnTargetNetwork",
        &[
            p("ClientVpnEndpointId", endpoint_id),
            p("SubnetId", subnet_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssociateClientVpnTargetNetwork must answer HTTP 200, got {status} with \
         body {body}"
    );
}

/// One `ModifyClientVpnEndpoint` call for `endpoint_id` carrying `fields`.
async fn modify(
    router: &MultiServiceRouter,
    endpoint_id: &str,
    fields: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![p("ClientVpnEndpointId", endpoint_id)];
    params.extend(fields.iter().cloned());
    call(router, REGION, ACTION, &params).await
}

/// The body `DescribeClientVpnEndpoints` answers for exactly one endpoint.
async fn described(router: &MultiServiceRouter, case: &str, endpoint_id: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "DescribeClientVpnEndpoints",
        &[p("ClientVpnEndpointId.1", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeClientVpnEndpoints must answer HTTP 200, got {status} with body \
         {body}"
    );
    body
}

/// A member of the one endpoint a describe reports: a direct child of the `<item>`, or a child
/// of the sub-structure `inside` names.
fn reported(case: &str, body: &str, inside: Option<&str>, name: &str) -> Option<String> {
    let parsed = document(case, body);
    let endpoint = parsed
        .descendants()
        .find(|node| node.is_element() && child_text(*node, "clientVpnEndpointId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no Client VPN endpoint in {body}"));
    match inside {
        None => child_text(endpoint, name),
        Some(structure) => super::wire::child(endpoint, structure)
            .and_then(|node| child_text(node, name)),
    }
}

/// The `name` set of the one endpoint a describe reports, as the set of its entries' texts.
fn reported_set(case: &str, body: &str, name: &str) -> BTreeSet<String> {
    let parsed = document(case, body);
    let endpoint = parsed
        .descendants()
        .find(|node| node.is_element() && child_text(*node, "clientVpnEndpointId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no Client VPN endpoint in {body}"));
    set_items(endpoint, name)
        .into_iter()
        .map(|item| item.text().unwrap_or_default().to_string())
        .collect()
}

/// The security groups `DescribeClientVpnTargetNetworks` reports for one endpoint's
/// association, as a set.
async fn association_groups(
    router: &MultiServiceRouter,
    case: &str,
    endpoint_id: &str,
) -> BTreeSet<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeClientVpnTargetNetworks",
        &[p("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeClientVpnTargetNetworks must answer HTTP 200, got {status} with \
         body {body}"
    );
    let parsed = document(case, &body);
    let association = parsed
        .descendants()
        .find(|node| node.is_element() && child_text(*node, "associationId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no target network association in {body}"));
    set_items(association, "securityGroups")
        .into_iter()
        .map(|item| item.text().unwrap_or_default().to_string())
        .collect()
}

/// Assert the modification was served and reported `Return=true`.
fn assert_served(case: &str, status: u16, body: &str) {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        element(body, "return").as_deref(),
        Some("true"),
        "case {case:?}: expected <return>true</return>, got {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 1: every member the modification states is what the endpoint then holds
// ---------------------------------------------------------------------------

/// One row: the case, the members the modification states, and the `(sub-structure, member,
/// value)` triples the describe must report afterwards.
type ModificationRow = (
    &'static str,
    Fields,
    Vec<(Option<&'static str>, &'static str, Option<String>)>,
);

/// Each row modifies a different member — to a different one of the values that member
/// publishes for itself — and the describe reports exactly what the modification stated.
#[tokio::test]
async fn every_member_a_modification_states_is_reported_back() {
    let rows: Vec<ModificationRow> = vec![
        (
            "a new description",
            vec![p("Description", "the modified endpoint")],
            vec![(None, "description", Some("the modified endpoint".to_string()))],
        ),
        (
            "an empty description, which takes it off",
            vec![p("Description", "")],
            vec![(None, "description", None)],
        ),
        (
            "the other published port",
            vec![p("VpnPort", CLIENT_VPN_PORTS[1].to_string())],
            vec![(
                None,
                "vpnPort",
                Some(CLIENT_VPN_PORTS[1].to_string()),
            )],
        ),
        (
            "the shortest published session duration",
            vec![p(
                "SessionTimeoutHours",
                CLIENT_VPN_SESSION_TIMEOUT_HOURS[0].to_string(),
            )],
            vec![(
                None,
                "sessionTimeoutHours",
                Some(CLIENT_VPN_SESSION_TIMEOUT_HOURS[0].to_string()),
            )],
        ),
        (
            "split tunnel on",
            vec![p("SplitTunnel", "true")],
            vec![(None, "splitTunnel", Some("true".to_string()))],
        ),
        (
            "reconnecting instead of disconnecting at the session timeout",
            vec![p("DisconnectOnSessionTimeout", "false")],
            vec![(
                None,
                "disconnectOnSessionTimeout",
                Some("false".to_string()),
            )],
        ),
        (
            "connection logging on, with a log group and a stream",
            vec![
                p("ConnectionLogOptions.Enabled", "true"),
                p("ConnectionLogOptions.CloudwatchLogGroup", "client-vpn"),
                p("ConnectionLogOptions.CloudwatchLogStream", "connections"),
                p(
                    "ConnectionLogOptions.IncludeAuthorizationPolicyContext",
                    "true",
                ),
            ],
            vec![
                (Some("connectionLogOptions"), "Enabled", Some("true".to_string())),
                (
                    Some("connectionLogOptions"),
                    "CloudwatchLogGroup",
                    Some("client-vpn".to_string()),
                ),
                (
                    Some("connectionLogOptions"),
                    "CloudwatchLogStream",
                    Some("connections".to_string()),
                ),
                (
                    Some("connectionLogOptions"),
                    "IncludeAuthorizationPolicyContext",
                    Some("true".to_string()),
                ),
            ],
        ),
        (
            "client connect options naming the function that authorizes a connection",
            vec![
                p("ClientConnectOptions.Enabled", "true"),
                p(
                    "ClientConnectOptions.LambdaFunctionArn",
                    "arn:aws:lambda:us-west-2:000000000000:function:AWSClientVPN-authorize",
                ),
            ],
            vec![
                (Some("clientConnectOptions"), "enabled", Some("true".to_string())),
                (
                    Some("clientConnectOptions"),
                    "lambdaFunctionArn",
                    Some(
                        "arn:aws:lambda:us-west-2:000000000000:function:AWSClientVPN-authorize"
                            .to_string(),
                    ),
                ),
            ],
        ),
        (
            "a login banner",
            vec![
                p("ClientLoginBannerOptions.Enabled", "true"),
                p("ClientLoginBannerOptions.BannerText", "Authorized use only"),
            ],
            vec![
                (
                    Some("clientLoginBannerOptions"),
                    "enabled",
                    Some("true".to_string()),
                ),
                (
                    Some("clientLoginBannerOptions"),
                    "bannerText",
                    Some("Authorized use only".to_string()),
                ),
            ],
        ),
        (
            "client route enforcement on",
            vec![p("ClientRouteEnforcementOptions.Enforced", "true")],
            vec![(
                Some("clientRouteEnforcementOptions"),
                "enforced",
                Some("true".to_string()),
            )],
        ),
    ];

    for (case, fields, expected) in rows {
        let router = emulator();
        let (endpoint_id, _) = create_endpoint(&router, case).await;

        let (status, body) = modify(&router, &endpoint_id, &fields).await;
        assert_served(case, status, &body);

        let body = described(&router, case, &endpoint_id).await;
        for (inside, member, value) in expected {
            let held = reported(case, &body, inside, member);
            assert_eq!(
                held, value,
                "case {case:?}: expected {member} {value:?}, got {held:?} in {body}"
            );
        }
    }
}

/// The DNS servers a modification states replace the ones the endpoint holds, and
/// `Enabled=false` deletes them: "specify False to delete the existing DNS servers".
#[tokio::test]
async fn the_dns_servers_a_modification_states_replace_the_ones_in_force() {
    // The rows differ along how many servers are named and whether the modification turns them
    // off: one, the documented maximum of two, and the deletion.
    let rows: [(&str, Fields, Vec<&str>); 4] = [
        (
            "one DNS server",
            vec![
                p("DnsServers.Enabled", "true"),
                p("DnsServers.CustomDnsServers.1", "10.100.0.2"),
            ],
            vec!["10.100.0.2"],
        ),
        (
            "two DNS servers, the documented maximum",
            vec![
                p("DnsServers.Enabled", "true"),
                p("DnsServers.CustomDnsServers.1", "10.100.0.2"),
                p("DnsServers.CustomDnsServers.2", "10.100.0.3"),
            ],
            vec!["10.100.0.2", "10.100.0.3"],
        ),
        (
            "servers named without saying anything about Enabled",
            vec![p("DnsServers.CustomDnsServers.1", "192.0.2.53")],
            vec!["192.0.2.53"],
        ),
        (
            "the deletion of the servers in force",
            vec![p("DnsServers.Enabled", "false")],
            Vec::new(),
        ),
    ];

    for (case, fields, expected) in rows {
        let router = emulator();
        let (endpoint_id, _) = create_endpoint(&router, case).await;
        // Every row starts from an endpoint that already has a DNS server, so a row that
        // replaces the list and one that deletes it are both a CHANGE.
        let (status, body) = modify(
            &router,
            &endpoint_id,
            &[
                p("DnsServers.Enabled", "true"),
                p("DnsServers.CustomDnsServers.1", "10.100.0.9"),
            ],
        )
        .await;
        assert_served(case, status, &body);

        let (status, body) = modify(&router, &endpoint_id, &fields).await;
        assert_served(case, status, &body);

        let body = described(&router, case, &endpoint_id).await;
        let held = reported_set(case, &body, "dnsServer");
        let wanted: BTreeSet<String> = expected.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(
            held, wanted,
            "case {case:?}: expected the DNS servers {wanted:?}, got {held:?} in {body}"
        );
    }
}

/// The server certificate a modification states is the one the endpoint then presents, read
/// back off the describe — and it has to be a certificate Certificate Manager holds.
#[tokio::test]
async fn the_server_certificate_a_modification_states_is_the_one_reported() {
    let case = "a second certificate of the account";
    let router = emulator();
    let (endpoint_id, created_with) = create_endpoint(&router, case).await;
    let replacement = certificate(&router, case, "vpn2.example.test").await;
    assert_ne!(
        replacement, created_with,
        "the replacement must be a different certificate from the one the create used"
    );

    let (status, body) = modify(
        &router,
        &endpoint_id,
        &[p("ServerCertificateArn", &replacement)],
    )
    .await;
    assert_served(case, status, &body);

    let body = described(&router, case, &endpoint_id).await;
    assert_eq!(
        reported(case, &body, None, "serverCertificateArn"),
        Some(replacement),
        "case {case:?}: expected the endpoint to present the certificate the modification \
         named, got {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 2: a member the request is silent about keeps its value
// ---------------------------------------------------------------------------

/// Modifying ONE member leaves every other member of the endpoint exactly where the create put
/// it, and a second modification of another member keeps the first one's value.
#[tokio::test]
async fn a_member_the_modification_is_silent_about_keeps_its_value() {
    let case = "one member at a time";
    let router = emulator();
    let (endpoint_id, server) = create_endpoint(&router, case).await;

    // What the create left behind, read off the describe rather than assumed.
    let created = described(&router, case, &endpoint_id).await;
    let created_cidr = reported(case, &created, None, "clientCidrBlock");
    let created_protocol = reported(case, &created, None, "transportProtocol");
    let created_timeout = reported(case, &created, None, "sessionTimeoutHours");
    let created_status = reported(case, &created, None, "status");

    // One modification, of the port alone.
    let (status, body) = modify(
        &router,
        &endpoint_id,
        &[p("VpnPort", CLIENT_VPN_PORTS[1].to_string())],
    )
    .await;
    assert_served(case, status, &body);

    let body = described(&router, case, &endpoint_id).await;
    for (member, expected) in [
        ("clientCidrBlock", created_cidr.clone()),
        ("transportProtocol", created_protocol.clone()),
        ("sessionTimeoutHours", created_timeout.clone()),
        ("status", created_status.clone()),
        ("serverCertificateArn", Some(server.clone())),
    ] {
        let held = reported(case, &body, None, member);
        assert_eq!(
            held, expected,
            "case {case:?}: expected {member} to stay {expected:?}, got {held:?}"
        );
    }
    assert_eq!(
        reported(case, &body, None, "vpnPort"),
        Some(CLIENT_VPN_PORTS[1].to_string()),
        "case {case:?}: expected the port the modification stated, got {body}"
    );

    // A second modification, of the description alone, keeps the port the first one set.
    let (status, body) = modify(&router, &endpoint_id, &[p("Description", "renamed")]).await;
    assert_served(case, status, &body);
    let body = described(&router, case, &endpoint_id).await;
    assert_eq!(
        reported(case, &body, None, "vpnPort"),
        Some(CLIENT_VPN_PORTS[1].to_string()),
        "case {case:?}: expected the port set earlier to survive, got {body}"
    );
    assert_eq!(
        reported(case, &body, None, "description"),
        Some("renamed".to_string()),
        "case {case:?}: expected the new description, got {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 3: the groups apply to the target network as well as to the endpoint
// ---------------------------------------------------------------------------

/// The security groups a modification states are reported for the endpoint AND for its target
/// network association in that VPC, however many groups are applied.
#[tokio::test]
async fn the_groups_a_modification_states_reach_the_target_network() {
    // The rows differ along how many groups are applied, and whether the VPC is named by the
    // modification or already held by the endpoint — the association pins it either way.
    for (case, groups_wanted, name_the_vpc) in [
        ("one group, the VPC named by the modification", 1, true),
        ("two groups, the VPC named by the modification", 2, true),
        ("two groups, the VPC the association pinned", 2, false),
    ] {
        let router = emulator();
        let (endpoint_id, _) = create_endpoint(&router, case).await;
        let vpc_id = create_vpc(&router, case, "10.80.0.0/16").await;
        let subnet_id = create_subnet(&router, case, &vpc_id, "10.80.1.0/24").await;
        let mut groups: Vec<String> = Vec::new();
        for index in 0..groups_wanted {
            groups.push(create_group(&router, case, &vpc_id, &format!("vpn-{index}")).await);
        }
        // The association is what makes the endpoint's traffic leave through that VPC, and it
        // is what the groups a modification states have to reach.
        associate(&router, case, &endpoint_id, &subnet_id).await;

        let mut fields: Fields = groups
            .iter()
            .enumerate()
            .map(|(index, group)| p(&format!("SecurityGroupId.{}", index + 1), group))
            .collect();
        if name_the_vpc {
            fields.push(p("VpcId", &vpc_id));
        }

        let (status, body) = modify(&router, &endpoint_id, &fields).await;
        assert_served(case, status, &body);

        let wanted: BTreeSet<String> = groups.iter().cloned().collect();
        let body = described(&router, case, &endpoint_id).await;
        let on_endpoint = reported_set(case, &body, "securityGroupIdSet");
        assert_eq!(
            on_endpoint, wanted,
            "case {case:?}: expected the endpoint to report the groups {wanted:?}, got \
             {on_endpoint:?}"
        );
        let on_association = association_groups(&router, case, &endpoint_id).await;
        assert_eq!(
            on_association, wanted,
            "case {case:?}: expected the association to report the groups {wanted:?}, got \
             {on_association:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 4: what cannot be served is refused, and nothing is written
// ---------------------------------------------------------------------------

/// An id the account holds no Client VPN endpoint for is refused by LOOKUP, with the one code
/// and sentence this surface answers for an endpoint id — whichever members the modification
/// carries beside it.
#[tokio::test]
async fn an_endpoint_the_account_does_not_hold_is_reported_not_found() {
    // The rows differ along the FORM of the value and along what else the modification states:
    // the id form the mint issues, a short id, a value of another resource's prefix, and a
    // value that is no id at all — this surface refuses them all by lookup, there being no
    // `.Malformed` counterpart for a Client VPN endpoint id.
    let ids = [
        UNKNOWN_ENDPOINT,
        "cvpn-endpoint-0123456789abcdef0",
        "cvpn-endpoint-1",
        "cvpn-assoc-0123456789abcdef0",
        "not-an-endpoint-id",
    ];
    let modifications: [(&str, Fields); 3] = [
        ("a new description", vec![p("Description", "renamed")]),
        (
            "a new port",
            vec![p("VpnPort", CLIENT_VPN_PORTS[1].to_string())],
        ),
        ("nothing but the id", Vec::new()),
    ];

    for id in ids {
        for (what, fields) in &modifications {
            let case = format!("{id:?} with {what}");
            let router = emulator();
            let (status, body) = modify(&router, id, fields).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidClientVpnEndpointId.NotFound",
                "case {case:?}: expected InvalidClientVpnEndpointId.NotFound, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("Endpoint {id} does not exist"),
                "case {case:?}: unexpected message in {body}"
            );
        }
    }
}

/// Every other row the modification cannot be served for: the resource or the value it names,
/// the code it is refused with, and the endpoint left exactly as it stood.
#[tokio::test]
async fn a_modification_that_cannot_be_served_changes_nothing() {
    for (case, fields, code) in refusal_rows() {
        let router = emulator();
        let (endpoint_id, _) = create_endpoint(&router, case).await;
        let before = described(&router, case, &endpoint_id).await;

        let (status, body) = modify(&router, &endpoint_id, &fields).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected {code}, got {body}"
        );

        // Nothing the modification asked for was written: the describe reports exactly what it
        // reported before the call.
        let after = described(&router, case, &endpoint_id).await;
        for member in [
            "description",
            "vpnPort",
            "sessionTimeoutHours",
            "splitTunnel",
            "serverCertificateArn",
            "vpcId",
        ] {
            assert_eq!(
                reported(case, &after, None, member),
                reported(case, &before, None, member),
                "case {case:?}: expected {member} to be left as it was, got {after}"
            );
        }
    }
}

/// The rows of the refusal table: each is a value or a resource the modification cannot be
/// served for, with the code EC2 answers it.
fn refusal_rows() -> Vec<(&'static str, Fields, &'static str)> {
    vec![
        (
            "a VPC the account does not hold",
            vec![p("VpcId", "vpc-00000000000000000")],
            "InvalidVpcID.NotFound",
        ),
        (
            "a port outside the two the member publishes",
            vec![p("VpnPort", "8443")],
            "InvalidParameterValue",
        ),
        (
            "a session duration outside the four the member publishes",
            vec![p("SessionTimeoutHours", "9")],
            "InvalidParameterValue",
        ),
        (
            "a DNS server that is neither an address nor a range",
            vec![
                p("DnsServers.Enabled", "true"),
                p("DnsServers.CustomDnsServers.1", "not-a-dns-server"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a third DNS server, one past the documented maximum",
            vec![
                p("DnsServers.Enabled", "true"),
                p("DnsServers.CustomDnsServers.1", "10.100.0.2"),
                p("DnsServers.CustomDnsServers.2", "10.100.0.3"),
                p("DnsServers.CustomDnsServers.3", "10.100.0.4"),
            ],
            "InvalidParameterValue",
        ),
        (
            "connection logging on with nowhere to log to",
            vec![p("ConnectionLogOptions.Enabled", "true")],
            "MissingParameter",
        ),
        (
            "security groups with no VPC to resolve them against",
            vec![p("SecurityGroupId.1", "sg-0123456789abcdef0")],
            "InvalidParameterCombination",
        ),
        (
            "a security group named beside a VPC the account does not hold",
            vec![
                p("SecurityGroupId.1", "sg-00000000000000000"),
                p("VpcId", "vpc-00000000000000000"),
            ],
            "InvalidVpcID.NotFound",
        ),
        (
            "a Transit Gateway configuration, which this surface does not support",
            vec![p(
                "TransitGatewayConfiguration.TransitGatewayId",
                "tgw-0123456789abcdef0",
            )],
            "UnsupportedOperation",
        ),
    ]
}

/// A security group of ANOTHER VPC could never govern this endpoint's traffic, so it is
/// refused for the group it is — and the endpoint keeps the groups it held.
#[tokio::test]
async fn a_group_of_another_vpc_cannot_be_applied() {
    let case = "a group of another VPC";
    let router = emulator();
    let (endpoint_id, _) = create_endpoint(&router, case).await;
    let vpc_id = create_vpc(&router, case, "10.80.0.0/16").await;
    let other_vpc_id = create_vpc(&router, case, "10.90.0.0/16").await;
    let foreign_group = create_group(&router, case, &other_vpc_id, "elsewhere").await;

    let (status, body) = modify(
        &router,
        &endpoint_id,
        &[p("VpcId", &vpc_id), p("SecurityGroupId.1", &foreign_group)],
    )
    .await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValue",
        "case {case:?}: expected InvalidParameterValue, got {body}"
    );
    assert_eq!(
        error_message(&body),
        format!(
            "The security group '{foreign_group}' and the VPC '{vpc_id}' belong to different \
             networks"
        ),
        "case {case:?}: unexpected message in {body}"
    );
    let body = described(&router, case, &endpoint_id).await;
    assert_eq!(
        reported(case, &body, None, "vpcId"),
        None,
        "case {case:?}: a refused modification must not pin the endpoint to a VPC, got {body}"
    );
}

// ---------------------------------------------------------------------------
// RULE 5: a dry run modifies nothing
// ---------------------------------------------------------------------------

/// A `DryRun` modification is answered `DryRunOperation` and writes nothing — whether the
/// request would have been served or refused — and the same call without the flag is the one
/// that modifies the endpoint.
#[tokio::test]
async fn a_dry_run_modifies_nothing() {
    // The rows differ along what the dry run would have done: a modification that would have
    // been served, and one naming an endpoint the account does not hold.
    let router = emulator();
    let case = "a dry run of a modification that would have been served";
    let (endpoint_id, _) = create_endpoint(&router, case).await;
    let before = described(&router, case, &endpoint_id).await;

    let (status, body) = modify(
        &router,
        &endpoint_id,
        &[p("Description", "renamed by a dry run"), p("DryRun", "true")],
    )
    .await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "case {case:?}: expected HTTP {DRY_RUN_STATUS}, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        DRY_RUN_CODE,
        "case {case:?}: expected {DRY_RUN_CODE}, got {body}"
    );
    assert_eq!(
        error_message(&body),
        DRY_RUN_MESSAGE,
        "case {case:?}: unexpected message in {body}"
    );
    let after = described(&router, case, &endpoint_id).await;
    assert_eq!(
        reported(case, &after, None, "description"),
        reported(case, &before, None, "description"),
        "case {case:?}: a dry run must leave the description as it was, got {after}"
    );

    // The flag is about the CALLER, so even a modification of an endpoint the account does not
    // hold is answered the verdict rather than the lookup's refusal.
    let (status, body) = modify(
        &router,
        UNKNOWN_ENDPOINT,
        &[p("Description", "renamed"), p("DryRun", "true")],
    )
    .await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "case {case:?}: expected HTTP {DRY_RUN_STATUS} for an endpoint the account does not \
         hold, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        DRY_RUN_CODE,
        "case {case:?}: expected {DRY_RUN_CODE}, got {body}"
    );

    // Without the flag the same modification is the one that lands.
    let (status, body) = modify(
        &router,
        &endpoint_id,
        &[p("Description", "renamed for real"), p("DryRun", "false")],
    )
    .await;
    assert_served(case, status, &body);
    let after = described(&router, case, &endpoint_id).await;
    assert_eq!(
        reported(case, &after, None, "description"),
        Some("renamed for real".to_string()),
        "case {case:?}: expected the modification without the flag to land, got {after}"
    );
}
