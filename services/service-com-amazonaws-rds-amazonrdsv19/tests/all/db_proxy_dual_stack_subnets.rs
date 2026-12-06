// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS FAMILIES a DB proxy's placement has to offer: what `CreateDBProxy` and
//! `CreateDBProxyEndpoint` do with an `EndpointNetworkType` that answers on IPv6.
//!
//! RULE: `EndpointNetworkType` (`smithy_query(query="shape", shape="EndpointNetworkType")`:
//! `IPV4 | IPV6 | DUAL`, "Default: IPV4") publishes the constraint "If you specify IPV6 or DUAL,
//! the VPC and all subnets must have an IPv6 CIDR block" on both operations that place an
//! endpoint. WHETHER a subnet carries one is the fact of Amazon EC2, the service that owns
//! subnets, so it is read off EC2's own record of the subnets the request names: a create asking
//! for `IPV6` or `DUAL` over a subnet with no IPv6 CIDR block is refused with HTTP 400
//! `InvalidParameterCombination` and the fixed text `Subnet ` / ` is not a dual stack subnet`
//! around the FIRST subnet of the request's own list that carries none, and nothing is left behind
//! — the name reports no proxy (and no endpoint) afterwards. The same placement under the IPv4
//! default is served, as is an IPv6-capable one over subnets EC2 does address in IPv6.
//!
//! The rows differ along what the rule generalises over: the network type asked for (`DUAL`,
//! `IPV6`, `IPV4` and the request that names none), whether the VPC itself has an IPv6 block at
//! all (an IPv4-only VPC, and a dual-stack VPC whose subnets were never given a block of their
//! own), WHICH subnet of the list is the first without one (the first, the second), how many
//! subnets the list carries, the engine family behind the proxy, and both operations that place an
//! endpoint.
//!
//! EC2 is mounted beside Amazon RDS on ONE engine and driven through the AWS SDK over the router's
//! own in-process callback — the very seam the resolution under test reaches EC2 through — by the
//! shared harness `db_subnet_group_ec2_zones::Account`. Every subnet id below is one EC2 MINTED
//! and every IPv6 block is one EC2 associated, so no value in an assertion is composed the way the
//! code under test composes it.

use std::net::Ipv6Addr;

use crate::db_instances::{call_in, expect_error, expect_ok, text, REGION};
use crate::db_subnet_group_ec2_zones::Account;

/// The IPv4 block of the IPv4-only VPC these cases place proxies in.
const IPV4_ONLY_VPC_CIDR: &str = "10.61.0.0/16";

/// The IPv4 block of the dual-stack VPC, which also holds subnets that were never given an IPv6
/// block of their own.
const DUAL_VPC_CIDR: &str = "10.62.0.0/16";

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// The refusal an IPv6-capable endpoint placed in a subnet EC2 addresses only in IPv4 earns.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// That refusal's sentence, written out here as the literal text the API answers.
fn not_a_dual_stack_subnet(subnet_id: &str) -> String {
    format!("Subnet {subnet_id} is not a dual stack subnet")
}

/// The `/64` block at `index` of a VPC's Amazon-provided `/56`, which is the size a subnet's IPv6
/// block has ("an Amazon-provided IPv6 CIDR block with a /56 prefix length for the VPC",
/// `AssociateVpcCidrBlock$AmazonProvidedIpv6CidrBlock`; `AssociateSubnetCidrBlock` takes the
/// subnet's `/64` out of it).
fn subnet_ipv6_block(vpc_block: &str, index: u16) -> String {
    let base: Ipv6Addr = vpc_block
        .split('/')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or_else(|error| {
            panic!("setup: EC2's VPC block {vpc_block:?} must be an IPv6 address: {error:?}")
        });
    let mut groups = base.segments();
    // The /56 fixes everything above the low byte of the fourth group, so that byte selects the
    // subnet inside it.
    groups[3] |= index & 0xff;
    format!("{}/64", Ipv6Addr::from(groups))
}

/// The network every row is drawn from: an IPv4-only VPC with two subnets, and a dual-stack VPC
/// with two subnets EC2 addresses in IPv6 and two it does not.
struct Network {
    account: Account,
    /// Two subnets of a VPC that has no IPv6 block at all.
    ipv4_only: Vec<String>,
    /// Two subnets EC2 addresses in IPv6 as well as IPv4.
    dual_stack: Vec<String>,
    /// Two subnets of the dual-stack VPC that were never given an IPv6 block.
    not_addressed_in_ipv6: Vec<String>,
}

impl Network {
    async fn build() -> Self {
        let account = Account::new();
        let zones = account.zones().await;
        let ipv4_vpc = account.create_vpc(IPV4_ONLY_VPC_CIDR).await;
        let dual_vpc = account.create_vpc(DUAL_VPC_CIDR).await;
        // A subnet's IPv6 block has to sit inside one its VPC holds, so the dual-stack VPC takes
        // an Amazon-provided block first.
        let vpc_ipv6 = account
            .ec2
            .associate_vpc_cidr_block()
            .vpc_id(&dual_vpc)
            .amazon_provided_ipv6_cidr_block(true)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("setup: EC2 must give {dual_vpc} an Amazon-provided IPv6 block: {error:?}")
            })
            .ipv6_cidr_block_association()
            .and_then(|association| association.ipv6_cidr_block().map(str::to_string))
            .unwrap_or_else(|| panic!("setup: EC2 must report the IPv6 block it gave {dual_vpc}"));

        let mut ipv4_only = Vec::new();
        let mut dual_stack = Vec::new();
        let mut not_addressed_in_ipv6 = Vec::new();
        for (index, zone) in zones.iter().take(2).enumerate() {
            ipv4_only.push(
                account
                    .create_subnet(&ipv4_vpc, &format!("10.61.{index}.0/24"), zone)
                    .await,
            );
            not_addressed_in_ipv6.push(
                account
                    .create_subnet(&dual_vpc, &format!("10.62.{index}.0/24"), zone)
                    .await,
            );
            let both = account
                .create_subnet(&dual_vpc, &format!("10.62.{}.0/24", index + 10), zone)
                .await;
            let block = subnet_ipv6_block(&vpc_ipv6, u16::try_from(index + 10).unwrap_or(10));
            account
                .ec2
                .associate_subnet_cidr_block()
                .subnet_id(&both)
                .ipv6_cidr_block(&block)
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("setup: EC2 must associate {block} with {both}: {error:?}")
                });
            dual_stack.push(both);
        }
        Self {
            account,
            ipv4_only,
            dual_stack,
            not_addressed_in_ipv6,
        }
    }

    /// `CreateDBProxy` over `subnets`, asking for `network_type` where a row names one.
    async fn create_proxy(
        &self,
        name: &str,
        engine_family: &str,
        subnets: &[String],
        network_type: Option<&str>,
    ) -> (u16, String) {
        let mut params: Vec<(String, String)> = vec![
            ("DBProxyName".to_string(), name.to_string()),
            ("EngineFamily".to_string(), engine_family.to_string()),
            ("RoleArn".to_string(), PROXY_ROLE_ARN.to_string()),
            // What `DefaultAuthScheme` requires of a create that asks for no end-to-end IAM
            // authentication: one authentication setting of the `SECRETS` scheme.
            ("Auth.member.1.AuthScheme".to_string(), "SECRETS".to_string()),
            ("Auth.member.1.IAMAuth".to_string(), "DISABLED".to_string()),
        ];
        for (index, subnet) in subnets.iter().enumerate() {
            params.push((
                format!("VpcSubnetIds.member.{}", index + 1),
                subnet.clone(),
            ));
        }
        if let Some(network_type) = network_type {
            params.push((
                "EndpointNetworkType".to_string(),
                network_type.to_string(),
            ));
        }
        call_in(&self.account.router, REGION, "CreateDBProxy", &params).await
    }

    /// `CreateDBProxyEndpoint` on `proxy`, over `subnets` and asking for `network_type`.
    async fn create_endpoint(
        &self,
        proxy: &str,
        name: &str,
        subnets: &[String],
        network_type: Option<&str>,
    ) -> (u16, String) {
        let mut params: Vec<(String, String)> = vec![
            ("DBProxyName".to_string(), proxy.to_string()),
            ("DBProxyEndpointName".to_string(), name.to_string()),
        ];
        for (index, subnet) in subnets.iter().enumerate() {
            params.push((
                format!("VpcSubnetIds.member.{}", index + 1),
                subnet.clone(),
            ));
        }
        if let Some(network_type) = network_type {
            params.push((
                "EndpointNetworkType".to_string(),
                network_type.to_string(),
            ));
        }
        call_in(
            &self.account.router,
            REGION,
            "CreateDBProxyEndpoint",
            &params,
        )
        .await
    }

    /// `DescribeDBProxies` for one name.
    async fn describe_proxy(&self, name: &str) -> (u16, String) {
        call_in(
            &self.account.router,
            REGION,
            "DescribeDBProxies",
            &[("DBProxyName".to_string(), name.to_string())],
        )
        .await
    }

    /// `DescribeDBProxyEndpoints` for one name.
    async fn describe_endpoint(&self, name: &str) -> (u16, String) {
        call_in(
            &self.account.router,
            REGION,
            "DescribeDBProxyEndpoints",
            &[("DBProxyEndpointName".to_string(), name.to_string())],
        )
        .await
    }
}

/// One create a row drives: the proxy it asks for, where it is placed, and the network type it
/// asks for (`None` where the request names none and takes the documented default).
struct Placement {
    case: &'static str,
    proxy: &'static str,
    engine_family: &'static str,
    subnets: Vec<String>,
    network_type: Option<&'static str>,
}

/// RULE: an IPv6-capable `EndpointNetworkType` over a subnet EC2 addresses only in IPv4 is refused
/// naming that subnet, and leaves no proxy behind; the same placement under IPv4, and an
/// IPv6-capable one over dual-stack subnets, are served.
#[tokio::test]
async fn an_ipv6_capable_proxy_needs_every_subnet_to_carry_an_ipv6_block() {
    let net = Network::build().await;

    // Each refused create, with the subnet its refusal must name: the FIRST of the request's own
    // list that EC2 reports no IPv6 block for.
    let refused: Vec<(Placement, String)> = vec![
        (
            Placement {
                case: "DUAL over the subnets of an IPv4-only VPC",
                proxy: "emu-dual-v4only",
                engine_family: "MYSQL",
                subnets: net.ipv4_only.clone(),
                network_type: Some("DUAL"),
            },
            net.ipv4_only[0].clone(),
        ),
        (
            Placement {
                case: "IPV6 over the subnets of an IPv4-only VPC",
                proxy: "emu-dual-v4only-six",
                engine_family: "POSTGRESQL",
                subnets: net.ipv4_only.clone(),
                network_type: Some("IPV6"),
            },
            net.ipv4_only[0].clone(),
        ),
        (
            Placement {
                case: "DUAL over a dual-stack VPC's subnets that carry no block of their own",
                proxy: "emu-dual-noblock",
                engine_family: "MYSQL",
                subnets: net.not_addressed_in_ipv6.clone(),
                network_type: Some("DUAL"),
            },
            net.not_addressed_in_ipv6[0].clone(),
        ),
        (
            Placement {
                case: "DUAL where the FIRST subnet carries a block and the second does not",
                proxy: "emu-dual-second",
                engine_family: "SQLSERVER",
                subnets: vec![
                    net.dual_stack[0].clone(),
                    net.not_addressed_in_ipv6[1].clone(),
                ],
                network_type: Some("DUAL"),
            },
            net.not_addressed_in_ipv6[1].clone(),
        ),
        (
            Placement {
                case: "IPV6 over one subnet that carries no block",
                proxy: "emu-dual-single",
                engine_family: "MYSQL",
                subnets: vec![net.ipv4_only[1].clone()],
                network_type: Some("IPV6"),
            },
            net.ipv4_only[1].clone(),
        ),
    ];

    for (placement, named) in &refused {
        let case = placement.case;
        let body = expect_error(
            case,
            net.create_proxy(
                placement.proxy,
                placement.engine_family,
                &placement.subnets,
                placement.network_type,
            )
            .await,
            400,
            INVALID_PARAMETER_COMBINATION,
        );
        let message = text(&body, "Message");
        let expected = not_a_dual_stack_subnet(named);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        // Nothing was left behind: the refused name reports no proxy at all.
        expect_error(
            case,
            net.describe_proxy(placement.proxy).await,
            404,
            "DBProxyNotFoundFault",
        );
    }

    let served: Vec<Placement> = vec![
        Placement {
            case: "DUAL over subnets EC2 addresses in IPv6",
            proxy: "emu-dual-served",
            engine_family: "MYSQL",
            subnets: net.dual_stack.clone(),
            network_type: Some("DUAL"),
        },
        Placement {
            case: "IPV6 over subnets EC2 addresses in IPv6",
            proxy: "emu-dual-served-six",
            engine_family: "POSTGRESQL",
            subnets: net.dual_stack.clone(),
            network_type: Some("IPV6"),
        },
        Placement {
            case: "IPV4 over the subnets of an IPv4-only VPC",
            proxy: "emu-dual-served-four",
            engine_family: "MYSQL",
            subnets: net.ipv4_only.clone(),
            network_type: Some("IPV4"),
        },
        Placement {
            case: "a request that names no network type at all",
            proxy: "emu-dual-served-default",
            engine_family: "SQLSERVER",
            subnets: net.ipv4_only.clone(),
            network_type: None,
        },
    ];

    for placement in &served {
        let case = placement.case;
        let body = expect_ok(
            case,
            net.create_proxy(
                placement.proxy,
                placement.engine_family,
                &placement.subnets,
                placement.network_type,
            )
            .await,
        );
        assert_eq!(
            text(&body, "DBProxyName"),
            placement.proxy,
            "case {case:?}: expected the created proxy to be reported, got {body}"
        );
        assert_eq!(
            text(&body, "EndpointNetworkType"),
            placement.network_type.unwrap_or("IPV4"),
            "case {case:?}: expected the proxy to report the network type it was created on, \
             got {body}"
        );
        // And the proxy really is there, which is what makes the refusals above a statement
        // about the placement rather than about the call.
        let reported = expect_ok(case, net.describe_proxy(placement.proxy).await);
        assert_eq!(
            text(&reported, "DBProxyName"),
            placement.proxy,
            "case {case:?}: expected the stored proxy to be reported, got {reported}"
        );
    }
}

/// RULE, on the second operation that places an endpoint: the same constraint holds for an
/// endpoint added to a proxy, and a refused endpoint leaves none behind.
#[tokio::test]
async fn an_ipv6_capable_proxy_endpoint_needs_every_subnet_to_carry_an_ipv6_block() {
    let net = Network::build().await;
    let proxy = "emu-dual-endpoint-host";
    expect_ok(
        "the proxy the endpoints are added to",
        net.create_proxy(proxy, "MYSQL", &net.dual_stack, Some("DUAL"))
            .await,
    );

    // (case, endpoint name, the subnets, the network type asked for, the subnet the refusal names)
    let refused: Vec<(&str, &str, Vec<String>, &str, String)> = vec![
        (
            "DUAL over the subnets of an IPv4-only VPC",
            "emu-dual-ep-v4only",
            net.ipv4_only.clone(),
            "DUAL",
            net.ipv4_only[0].clone(),
        ),
        (
            "IPV6 over a dual-stack VPC's subnets that carry no block of their own",
            "emu-dual-ep-noblock",
            net.not_addressed_in_ipv6.clone(),
            "IPV6",
            net.not_addressed_in_ipv6[0].clone(),
        ),
        (
            "DUAL where only the second subnet carries no block",
            "emu-dual-ep-second",
            vec![
                net.dual_stack[1].clone(),
                net.not_addressed_in_ipv6[0].clone(),
            ],
            "DUAL",
            net.not_addressed_in_ipv6[0].clone(),
        ),
    ];

    for (case, endpoint, subnets, network_type, named) in &refused {
        let body = expect_error(
            case,
            net.create_endpoint(proxy, endpoint, subnets, Some(network_type))
                .await,
            400,
            INVALID_PARAMETER_COMBINATION,
        );
        let message = text(&body, "Message");
        let expected = not_a_dual_stack_subnet(named);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        expect_error(
            case,
            net.describe_endpoint(endpoint).await,
            404,
            "DBProxyEndpointNotFoundFault",
        );
    }

    // The contrast: the same two operations serve a placement whose subnets EC2 does address in
    // IPv6, and one that asks for no IPv6 reachability at all.
    for (case, endpoint, subnets, network_type) in [
        (
            "DUAL over subnets EC2 addresses in IPv6",
            "emu-dual-ep-served",
            net.dual_stack.clone(),
            Some("DUAL"),
        ),
        (
            "no network type over subnets that carry no block",
            "emu-dual-ep-default",
            net.not_addressed_in_ipv6.clone(),
            None,
        ),
    ] {
        let body = expect_ok(
            case,
            net.create_endpoint(proxy, endpoint, &subnets, network_type)
                .await,
        );
        assert_eq!(
            text(&body, "DBProxyEndpointName"),
            endpoint,
            "case {case:?}: expected the created endpoint to be reported, got {body}"
        );
        let reported = expect_ok(case, net.describe_endpoint(endpoint).await);
        assert_eq!(
            text(&reported, "DBProxyEndpointName"),
            endpoint,
            "case {case:?}: expected the stored endpoint to be reported, got {reported}"
        );
    }
}
