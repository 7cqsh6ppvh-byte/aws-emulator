// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the IPv6 CIDR BLOCK `CreateSubnet` gives the subnet it creates,
//! driven over the wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rule under test is that A SUBNET'S IPv6 CIDR BLOCK IS A BLOCK OF ONE ITS VPC HOLDS: a
//! create that names one is served when the block is a `/64` inside an IPv6 block the VPC
//! still holds and overlaps no other subnet of that VPC, and is refused `InvalidSubnet.Range`
//! — "The IPv6 CIDR '<block>' is invalid." — when it is not, creating no subnet. A VPC with no
//! IPv6 association at all has no block to cut one out of, so every IPv6 block is outside its
//! range.
//!
//! That rule is the ONE the later association of a block to an existing subnet is held to
//! ([`super::associate_subnet_cidr_block`]), so the same refusal wording and the same
//! containment question are asserted here for the create: a caller gets the same answer
//! whichever call asks for the block.
//!
//! Each table row is a distinct input along what the rule generalises over — which block, its
//! size, its spelling, whether the VPC holds an IPv6 range and whether another subnet already
//! holds the block — so no single call is the specification.

use super::ec2_query::{call, element, elements, error_code, error_message};
use super::wire::{param, Param};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The IPv6 block the dual-stack fixture VPC brings from the account's own address space, so
/// every block in this suite is a known value rather than one the emulator minted.
const VPC_IPV6_BLOCK: &str = "2001:db8:b::/56";

/// The IPv6 address pool that block is brought from.
const IPV6_POOL: &str = "ipv6pool-ec2-0123456789abcdef0";

/// EC2's code for a subnet CIDR block the range rules do not admit.
const INVALID_SUBNET_RANGE: &str = "InvalidSubnet.Range";

/// EC2's code for a subnet CIDR block that overlaps one already in the VPC.
const INVALID_SUBNET_CONFLICT: &str = "InvalidSubnet.Conflict";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn op(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A VPC with `cidr_block`, carrying [`VPC_IPV6_BLOCK`] when `with_ipv6`, as its id.
async fn vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str, with_ipv6: bool) -> String {
    let mut params = vec![param("CidrBlock", cidr_block)];
    if with_ipv6 {
        params.push(param("Ipv6CidrBlock", VPC_IPV6_BLOCK));
        params.push(param("Ipv6Pool", IPV6_POOL));
    }
    let created = ok(case, router, "CreateVpc", &params).await;
    member(case, &created, "vpcId")
}

/// THE RULE, served: a create that names a `/64` of its VPC's IPv6 block gets a dual-stack
/// subnet, and the block reads back through `DescribeSubnets`.
#[tokio::test]
async fn a_subnet_takes_its_ipv6_block_out_of_its_vpcs_range() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = vpc("the fixtures", &router, "10.160.0.0/16", true).await;

    // (case, the IPv4 block, the IPv6 block the request names, the block it must hold)
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        (
            "the first /64 of the VPC's block",
            "10.160.1.0/24",
            "2001:db8:b::/64",
            "2001:db8:b::/64",
        ),
        (
            "another /64 of the same block",
            "10.160.2.0/24",
            "2001:db8:b:1::/64",
            "2001:db8:b:1::/64",
        ),
        (
            "a block spelled in full",
            "10.160.3.0/24",
            "2001:0db8:000b:0002:0000:0000:0000:0000/64",
            "2001:db8:b:2::/64",
        ),
        (
            "a block whose host bits the request set",
            "10.160.4.0/24",
            "2001:db8:b:3::5/64",
            "2001:db8:b:3::/64",
        ),
    ];

    let mut held: Vec<String> = Vec::new();
    for (case, cidr_block, requested, expected) in rows {
        let created = ok(
            case,
            &router,
            "CreateSubnet",
            &[
                param("VpcId", &vpc_id),
                param("CidrBlock", cidr_block),
                param("Ipv6CidrBlock", requested),
            ],
        )
        .await;
        let subnet_id = member(case, &created, "subnetId");
        for body in [
            created.clone(),
            ok(
                case,
                &router,
                "DescribeSubnets",
                &[param("SubnetId.1", &subnet_id)],
            )
            .await,
        ] {
            assert_eq!(
                elements(&body, "ipv6CidrBlock"),
                vec![expected.to_string()],
                "case {case:?}: expected the subnet to hold {expected:?}, got {body}"
            );
            assert!(
                element(&body, "associationId").is_some(),
                "case {case:?}: an IPv6 block of a subnet is held by an association, got {body}"
            );
            assert_eq!(
                element(&body, "cidrBlock").as_deref(),
                Some(cidr_block),
                "case {case:?}: a dual-stack subnet keeps its IPv4 block too, got {body}"
            );
        }
        assert!(
            !held.contains(&expected.to_string()),
            "case {case:?}: {expected:?} was already held: {held:?}"
        );
        held.push(expected.to_string());
    }
    assert_eq!(
        held.len(),
        4,
        "the rows above must have created four dual-stack subnets, got {held:?}"
    );
}

/// THE OTHER HALF OF THE RULE: an IPv6 block the VPC cannot cut the subnet's out of is
/// refused, and no subnet is created — whichever way the block fails the rule.
#[tokio::test]
async fn an_ipv6_block_outside_the_vpcs_range_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let dual_stack = vpc("the dual-stack VPC", &router, "10.161.0.0/16", true).await;
    let ipv4_only = vpc("the IPv4-only VPC", &router, "10.162.0.0/16", false).await;
    // One subnet already holding a /64, for the conflict row.
    ok(
        "the subnet that holds a block",
        &router,
        "CreateSubnet",
        &[
            param("VpcId", &dual_stack),
            param("CidrBlock", "10.161.1.0/24"),
            param("Ipv6CidrBlock", "2001:db8:b:9::/64"),
        ],
    )
    .await;

    // (case, the VPC, the IPv4 block, the IPv6 block, the code, the message — empty where
    // only the code is this row's subject)
    let rows: Vec<(&str, &str, &str, &str, &str, String)> = vec![
        (
            "a VPC with no IPv6 association at all",
            &ipv4_only,
            "10.162.1.0/24",
            "2001:db8::/64",
            INVALID_SUBNET_RANGE,
            "The IPv6 CIDR '2001:db8::/64' is invalid.".to_string(),
        ),
        (
            "another block in a VPC with no IPv6 association",
            &ipv4_only,
            "10.162.2.0/24",
            "2001:db8:b:4::/64",
            INVALID_SUBNET_RANGE,
            "The IPv6 CIDR '2001:db8:b:4::/64' is invalid.".to_string(),
        ),
        (
            "a block outside the IPv6 block the VPC holds",
            &dual_stack,
            "10.161.2.0/24",
            "2001:db8:c::/64",
            INVALID_SUBNET_RANGE,
            "The IPv6 CIDR '2001:db8:c::/64' is invalid.".to_string(),
        ),
        (
            "a block larger than the one size a subnet's IPv6 block has",
            &dual_stack,
            "10.161.3.0/24",
            "2001:db8:b::/56",
            INVALID_SUBNET_RANGE,
            "The IPv6 CIDR '2001:db8:b::/56' is invalid.".to_string(),
        ),
        (
            "a block smaller than that size",
            &dual_stack,
            "10.161.4.0/24",
            "2001:db8:b::/80",
            INVALID_SUBNET_RANGE,
            "The IPv6 CIDR '2001:db8:b::/80' is invalid.".to_string(),
        ),
        (
            "a value that is no IPv6 CIDR block",
            &dual_stack,
            "10.161.5.0/24",
            "10.161.5.0/64",
            "InvalidParameterValue",
            String::new(),
        ),
        (
            "a block another subnet of the VPC already holds",
            &dual_stack,
            "10.161.6.0/24",
            "2001:db8:b:9::/64",
            INVALID_SUBNET_CONFLICT,
            String::new(),
        ),
    ];

    let before = described_subnet_ids(&router).await;
    for (case, vpc_id, cidr_block, ipv6_cidr_block, expected_code, expected_message) in rows {
        let (status, body) = op(
            &router,
            "CreateSubnet",
            &[
                param("VpcId", vpc_id),
                param("CidrBlock", cidr_block),
                param("Ipv6CidrBlock", ipv6_cidr_block),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            expected_code,
            "case {case:?}: expected the code {expected_code:?}, got {body}"
        );
        if !expected_message.is_empty() {
            assert_eq!(
                error_message(&body),
                expected_message,
                "case {case:?}: expected the sentence EC2 words for this, got {body}"
            );
        }
    }
    let after = described_subnet_ids(&router).await;
    assert_eq!(
        after, before,
        "the refused creates must have created no subnet"
    );
}

/// The same rule on the LATER association of a block to a subnet that already exists: a block
/// outside the VPC's range is refused with the same code and the same sentence, so a caller
/// reads one answer whichever call asks for the block.
#[tokio::test]
async fn the_same_refusal_words_a_later_association_of_a_block() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = vpc("the fixtures", &router, "10.163.0.0/16", true).await;
    let created = ok(
        "the subnet",
        &router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", "10.163.1.0/24")],
    )
    .await;
    let subnet_id = member("the subnet", &created, "subnetId");

    for (case, block) in [
        ("a block outside the VPC's range", "2001:db8:c::/64"),
        ("a block of another size", "2001:db8:b::/80"),
    ] {
        let (status, body) = op(
            &router,
            "AssociateSubnetCidrBlock",
            &[param("SubnetId", &subnet_id), param("Ipv6CidrBlock", block)],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_SUBNET_RANGE),
            "case {case:?}: expected {INVALID_SUBNET_RANGE}, got {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("The IPv6 CIDR '{block}' is invalid."),
            "case {case:?}: expected the sentence EC2 words for an IPv6 block, got {body}"
        );
    }

    // And the block that IS inside the VPC's range is served, which is what makes the
    // refusals above about the block rather than about the operation.
    let associated = ok(
        "a block of the VPC's range",
        &router,
        "AssociateSubnetCidrBlock",
        &[
            param("SubnetId", &subnet_id),
            param("Ipv6CidrBlock", "2001:db8:b:7::/64"),
        ],
    )
    .await;
    assert_eq!(
        element(&associated, "ipv6CidrBlock").as_deref(),
        Some("2001:db8:b:7::/64"),
        "the association must report the block it took, got {associated}"
    );
}

/// An IPv6-ONLY subnet is a different resource: this slice stores a subnet's IPv4 block as a
/// fact of every record it holds, so the request is answered as unwritten rather than with a
/// subnet that silently has an IPv4 range it was not asked for.
#[tokio::test]
async fn an_ipv6_only_subnet_is_reported_as_unwritten() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = vpc("the fixtures", &router, "10.164.0.0/16", true).await;
    let (status, body) = op(
        &router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("Ipv6CidrBlock", "2001:db8:b:5::/64"),
            param("Ipv6Native", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 501,
        "an IPv6-only subnet is not written yet, so the honest answer is a 501, got {status} \
         with body {body}"
    );
    assert_eq!(
        error_code(&body).as_str(),
        "NotImplemented",
        "expected the scaffold's own code, got {body}"
    );
}

/// Every subnet id the account holds, as the describe reports them.
async fn described_subnet_ids(router: &MultiServiceRouter) -> Vec<String> {
    let body = ok(
        "the subnets the account holds",
        router,
        "DescribeSubnets",
        &[],
    )
    .await;
    let mut ids = elements(&body, "subnetId");
    ids.sort();
    ids
}

/// The one published size an IPv6 subnet block has, as this crate declares it — pinned here
/// so a row above that names a `/64` and the rule the handler enforces cannot drift apart.
#[test]
fn the_published_subnet_ipv6_block_size_is_the_one_the_rows_name() {
    assert_eq!(
        ec2::state::SUBNET_IPV6_PREFIX_LENGTH,
        64,
        "the rows above name /64 blocks because that is the one size a subnet's IPv6 block \
         has"
    );
}
