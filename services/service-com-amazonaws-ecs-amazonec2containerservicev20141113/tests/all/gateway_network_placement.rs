// SPDX-License-Identifier: CC0-1.0

//! WHERE the load balancers a gateway manages run, and what a gateway read reports about that
//! placement — driven end to end over HTTP, with the account's network built through Amazon
//! EC2's OWN API.
//!
//! The rules under test:
//!
//! 1. The network configuration a gateway read reports is the one its load balancers RUN, not
//!    the half of it a request happened to spell. `GatewayElbNetworkConfiguration$subnets`
//!    documents the default — "The subnets for the load balancers that the gateway manages. The
//!    default is the subnets in the default VPC" — so a create that names subnets runs in
//!    exactly those, and one that names none runs in the account's default VPC, whose default
//!    subnets a read reports.
//! 2. `$ipAddressType` is the family those load balancers can SERVE. "The default is
//!    `dualstack`" is the family a placement whose subnets carry an IPv6 CIDR block takes; an
//!    Application Load Balancer serves IPv6 only where every subnet it is placed in has one
//!    (Elastic Load Balancing User Guide, "IP address type"), so a placement with none runs
//!    `ipv4`. A value the request NAMES is kept whatever the placement is: a documented default
//!    applies only to a member the caller left out.
//! 3. Every gateway read reports `resourceManagementType`: a gateway created through
//!    `CreateGateway` is the customer's (`CUSTOMER`), as the service the caller creates is.
//!
//! The network each row places into is created through Amazon EC2's own API — `CreateVpc`,
//! `CreateSubnet` — and the default VPC's own subnets are read back through that service's
//! `DescribeSubnets`, so what the gateway reports is checked against the service that OWNS
//! those records rather than against a list written here.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    ec2, ec2_element, ec2_form, emulator_with_ec2, list, ok, string, xml_elements, SIGNED_REGION,
};
use crate::express_gateway_services::infrastructure_role;

/// The address family the load balancers of a placement that carries no IPv6 CIDR block serve.
const IPV4: &str = "ipv4";

/// The family a placement that carries one takes when the request names none — the documented
/// default of `GatewayElbNetworkConfiguration$ipAddressType`.
const DUALSTACK: &str = "dualstack";

/// The third value the enum publishes
/// (`smithy_query(query="shape",shape="GatewayElbIpAddressType")` -> ipv4, dualstack,
/// dualstack-without-public-ipv4), so a row can name a family beyond the two the resolution
/// chooses between and still have it kept.
const DUALSTACK_WITHOUT_PUBLIC_IPV4: &str = "dualstack-without-public-ipv4";

/// `ResourceManagementType` of a resource the CALLER created, as the recorded gateway read
/// carries it.
const CUSTOMER: &str = "CUSTOMER";

/// The prefix length `CreateVpcRequest$AmazonProvidedIpv6CidrBlock` hands a VPC ("an
/// Amazon-provided IPv6 CIDR block with a /56 prefix length for the VPC"), and the one a subnet
/// of that VPC takes a block of.
const VPC_IPV6_PREFIX: &str = "/56";
const SUBNET_IPV6_PREFIX: &str = "/64";

/// Create one gateway named `name` with the `hostSharedAlb` configuration `configuration`, and
/// read it back through `DescribeGateway`.
async fn created_and_read(
    router: &MultiServiceRouter,
    name: &str,
    configuration: Value,
    case: &str,
) -> Value {
    ok(
        router,
        "CreateGateway",
        json!({
            "name": name,
            "infrastructureRoleArn": infrastructure_role(),
            "configuration": { "hostSharedAlb": configuration },
        }),
        case,
    )
    .await;
    let body = ok(router, "DescribeGateway", json!({ "gateway": name }), case).await;
    body["gateway"].clone()
}

/// The `networkConfiguration` a gateway read reports, asserting the union carries the
/// `hostSharedAlb` variant.
fn network_configuration(gateway: &Value, case: &str) -> Value {
    let configuration = gateway["configuration"]["hostSharedAlb"].clone();
    assert!(
        configuration.is_object(),
        "case {case:?}: expected a hostSharedAlb configuration, got {gateway}"
    );
    configuration["networkConfiguration"].clone()
}

/// The subnet ids a `networkConfiguration` reports, in the order it reported them.
fn reported_subnets(network: &Value, case: &str) -> Vec<String> {
    list(network, "subnets", case)
        .iter()
        .map(|subnet| {
            subnet
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a subnet id, got {subnet}"))
                .to_string()
        })
        .collect()
}

/// The default subnets of the account's default VPC in [`SIGNED_REGION`], as Amazon EC2's own
/// `DescribeSubnets` reports them — the list the gateway's own answer is checked against.
async fn default_vpc_subnets(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let described = ec2(
        router,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
        case,
    )
    .await;
    let mut subnets = xml_elements(&described, "subnetId");
    subnets.sort();
    subnets
}

/// A VPC of `cidr_block` with one subnet in it, created through Amazon EC2's own API — with an
/// Amazon-provided IPv6 CIDR block on both when `ipv6` is set.
async fn subnet_in_new_vpc(
    router: &MultiServiceRouter,
    cidr_block: &str,
    subnet_cidr: &str,
    ipv6: bool,
    case: &str,
) -> String {
    let mut vpc_request: Vec<(&str, String)> = vec![("CidrBlock", cidr_block.to_string())];
    if ipv6 {
        vpc_request.push(("AmazonProvidedIpv6CidrBlock", "true".to_string()));
    }
    let borrowed: Vec<(&str, &str)> = vpc_request
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let created = ec2_form(router, "CreateVpc", &borrowed, case).await;
    let vpc = ec2_element(&created, "vpcId", case);

    let mut subnet_request: Vec<(&str, String)> = vec![
        ("VpcId", vpc.clone()),
        ("CidrBlock", subnet_cidr.to_string()),
        ("AvailabilityZone", format!("{SIGNED_REGION}a")),
    ];
    if ipv6 {
        // A subnet's IPv6 block is a block OF its VPC's, so it is cut out of the one Amazon
        // provided: the same address at the subnet prefix length the API takes.
        let vpc_block = ec2_element(&created, "ipv6CidrBlock", case);
        subnet_request.push((
            "Ipv6CidrBlock",
            vpc_block.replace(VPC_IPV6_PREFIX, SUBNET_IPV6_PREFIX),
        ));
    }
    let borrowed: Vec<(&str, &str)> = subnet_request
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    ec2_element(
        &ec2_form(router, "CreateSubnet", &borrowed, case).await,
        "subnetId",
        case,
    )
}

#[tokio::test]
async fn a_gateway_that_names_no_subnets_runs_in_the_accounts_default_vpc() {
    // The rows differ along what else the create spells beside leaving the whole network
    // configuration to its defaults: nothing, the scheme alone (the recorded shape of such a
    // create), a listener the model allows, and a security group named inside the network
    // configuration — which names no subnet either.
    let rows: [(&str, &str, Value); 4] = [
        ("nothing beyond the required members", "edge", json!({})),
        ("the scheme alone", "internal-gw", json!({ "scheme": "internal" })),
        (
            "the listener the model allows",
            "listener-gw",
            json!({ "port": 443, "protocol": "HTTPS" }),
        ),
        (
            "an inbound security group and no subnet",
            "group-gw",
            json!({ "networkConfiguration": { "inboundSecurityGroup": "sg-0123456789abcdef0" } }),
        ),
    ];

    for (case, name, configuration) in rows {
        let router = emulator_with_ec2();
        let gateway = created_and_read(&router, name, configuration, case).await;
        let network = network_configuration(&gateway, case);

        // The subnets the account's default VPC holds, as the service that owns them reports
        // them: the gateway's load balancers run in exactly those.
        let expected = default_vpc_subnets(&router, case).await;
        assert!(
            !expected.is_empty(),
            "case {case:?}: expected the account to hold a default VPC with default subnets, \
             got none"
        );
        let mut reported = reported_subnets(&network, case);
        reported.sort();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the default VPC's subnets, got {network}"
        );

        // Those subnets carry no IPv6 CIDR block, so the load balancers in them can serve only
        // IPv4 whatever the member's documented default says.
        assert_eq!(
            string(&network, "ipAddressType", case),
            IPV4,
            "case {case:?}: expected an IPv4-only placement to run {IPV4}, got {network}"
        );
        assert_eq!(
            string(&gateway, "resourceManagementType", case),
            CUSTOMER,
            "case {case:?}: expected a gateway the caller created to report {CUSTOMER}, got \
             {gateway}"
        );
    }
}

/// One row of the named-placement table: the subnets the create names, whether they carry an
/// IPv6 CIDR block, the `ipAddressType` the create names (if any), and the family the gateway
/// then reports.
struct PlacementRow {
    case: &'static str,
    name: &'static str,
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
    ipv6: bool,
    names_ip_address_type: Option<&'static str>,
    reports: &'static str,
}

#[tokio::test]
async fn the_address_family_a_gateway_reports_is_the_one_its_placement_serves() {
    // The rows differ along the two things the resolution turns on — whether the subnets the
    // create names carry IPv6, and whether the request names the family itself — so each of the
    // four combinations is covered, plus a named family the resolution would never choose.
    let rows = [
        PlacementRow {
            case: "subnets with no IPv6 block, family left out",
            name: "ipv4-gw",
            vpc_cidr: "10.1.0.0/16",
            subnet_cidr: "10.1.1.0/24",
            ipv6: false,
            names_ip_address_type: None,
            reports: IPV4,
        },
        PlacementRow {
            case: "subnets with an IPv6 block, family left out",
            name: "dualstack-gw",
            vpc_cidr: "10.2.0.0/16",
            subnet_cidr: "10.2.1.0/24",
            ipv6: true,
            names_ip_address_type: None,
            reports: DUALSTACK,
        },
        PlacementRow {
            case: "subnets with no IPv6 block, dualstack named",
            name: "named-dualstack-gw",
            vpc_cidr: "10.3.0.0/16",
            subnet_cidr: "10.3.1.0/24",
            ipv6: false,
            names_ip_address_type: Some(DUALSTACK),
            reports: DUALSTACK,
        },
        PlacementRow {
            case: "subnets with an IPv6 block, ipv4 named",
            name: "named-ipv4-gw",
            vpc_cidr: "10.4.0.0/16",
            subnet_cidr: "10.4.1.0/24",
            ipv6: true,
            names_ip_address_type: Some(IPV4),
            reports: IPV4,
        },
        PlacementRow {
            case: "a family the resolution never chooses, named",
            name: "no-public-ipv4-gw",
            vpc_cidr: "10.5.0.0/16",
            subnet_cidr: "10.5.1.0/24",
            ipv6: true,
            names_ip_address_type: Some(DUALSTACK_WITHOUT_PUBLIC_IPV4),
            reports: DUALSTACK_WITHOUT_PUBLIC_IPV4,
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator_with_ec2();
        let subnet = subnet_in_new_vpc(
            &router,
            row.vpc_cidr,
            row.subnet_cidr,
            row.ipv6,
            case,
        )
        .await;
        let mut network = json!({ "subnets": [subnet.clone()] });
        if let Some(named) = row.names_ip_address_type {
            network["ipAddressType"] = json!(named);
        }
        let gateway = created_and_read(
            &router,
            row.name,
            json!({ "networkConfiguration": network }),
            case,
        )
        .await;
        let reported = network_configuration(&gateway, case);

        assert_eq!(
            reported_subnets(&reported, case),
            vec![subnet.clone()],
            "case {case:?}: expected the subnets the create named, got {reported}"
        );
        assert_eq!(
            string(&reported, "ipAddressType", case),
            row.reports,
            "case {case:?}: expected the gateway to report {}, got {reported}",
            row.reports
        );
        assert_eq!(
            string(&gateway, "resourceManagementType", case),
            CUSTOMER,
            "case {case:?}: expected a gateway the caller created to report {CUSTOMER}, got \
             {gateway}"
        );
    }
}

#[tokio::test]
async fn one_subnet_without_an_ipv6_block_keeps_the_gateway_on_ipv4() {
    // An Application Load Balancer serves IPv6 only where EVERY subnet it is placed in has an
    // IPv6 CIDR block, so a placement that mixes the two is IPv4-only — asserted beside the
    // all-IPv6 placement of the same two VPCs, so the difference is the mixing alone.
    let case = "one IPv6 subnet and one without";
    let router = emulator_with_ec2();
    let with_ipv6 = subnet_in_new_vpc(&router, "10.6.0.0/16", "10.6.1.0/24", true, case).await;
    let without_ipv6 = subnet_in_new_vpc(&router, "10.7.0.0/16", "10.7.1.0/24", false, case).await;

    let mixed = created_and_read(
        &router,
        "mixed-gw",
        json!({
            "networkConfiguration": { "subnets": [with_ipv6.clone(), without_ipv6.clone()] },
        }),
        case,
    )
    .await;
    let network = network_configuration(&mixed, case);
    assert_eq!(
        reported_subnets(&network, case),
        vec![with_ipv6.clone(), without_ipv6.clone()],
        "case {case:?}: expected both subnets the create named, got {network}"
    );
    assert_eq!(
        string(&network, "ipAddressType", case),
        IPV4,
        "case {case:?}: expected a placement one of whose subnets carries no IPv6 block to run \
         {IPV4}, got {network}"
    );

    let case = "the IPv6 subnet alone";
    let only_ipv6 = created_and_read(
        &router,
        "ipv6-only-gw",
        json!({ "networkConfiguration": { "subnets": [with_ipv6.clone()] } }),
        case,
    )
    .await;
    assert_eq!(
        string(&network_configuration(&only_ipv6, case), "ipAddressType", case),
        DUALSTACK,
        "case {case:?}: expected the same subnet alone to carry the documented default, got \
         {only_ipv6}"
    );
}
