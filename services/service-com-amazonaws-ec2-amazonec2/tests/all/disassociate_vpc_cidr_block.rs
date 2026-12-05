// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DisassociateVpcCidrBlock`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=<Operation>`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol"). ec2Query is selected by the `ec2` signing name in the request's SigV4
//! credential scope, so every call here carries one.
//!
//! The rule under test is that A VPC CIDR BLOCK ASSOCIATION IS LET GO OF BY ITS OWN
//! ASSOCIATION ID, WHEREVER IN THE ACCOUNT'S VPCs IT IS HELD AND WHICHEVER FAMILY OF BLOCK
//! IT IS AN ASSOCIATION OF: the call answers that association, and the VPC holding it, in
//! the non-terminal `disassociating` state — so the VPC stops holding the block at once and
//! the record reaches the terminal `disassociated` at the instant the clock owes — while the
//! block the VPC was created with cannot be let go of at all, a block a subnet is still cut
//! out of cannot be let go of yet, and an id the account holds no association for is refused
//! with the code that says why and nothing is written.
//!
//! Every table row is a distinct input along what that generalises over — which VPC holds
//! the association, which family of block it is an association of, how big that block is and
//! where inside the address space it sits, how the request that created it spelled it, where
//! the address space came from, and what kind of id a refused request named — so any one
//! recorded call is one row among many rather than the specification.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message, indexed};
use super::wire::{Param, child, child_text, document, param, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// How long a poll below is given before it reports that a block never finished leaving its
/// VPC — generously past [`ec2::state::TRANSITION_DELAY`], so a slow machine fails nothing,
/// while a state the loop's guard never leaves still ends the test instead of hanging.
const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// How long a poll waits between reads, as a client's own waiter does.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// EC2's error code for a request that is well formed, and that the account may make, but
/// that asks an action of a resource the action may not be asked of (EC2 API "Error codes",
/// `OperationNotPermitted`) — written here as the suite's own expectation rather than read
/// off the service.
const ERR_NOT_PERMITTED: &str = "OperationNotPermitted";

/// An IPv6 address pool id, for the blocks brought from the account's own address space
/// ("The ID of an IPv6 address pool from which to allocate the IPv6 CIDR block" —
/// `AssociateVpcCidrBlockRequest$Ipv6Pool`).
const IPV6_POOL: &str = "ipv6pool-ec2-0123456789abcdef0";

/// The output member an IPv4 block's association is reported in
/// (`DisassociateVpcCidrBlockResult$CidrBlockAssociation`), as ec2Query spells it.
const IPV4_MEMBER: &str = "cidrBlockAssociation";

/// The output member an IPv6 block's association is reported in
/// (`DisassociateVpcCidrBlockResult$Ipv6CidrBlockAssociation`), as ec2Query spells it.
const IPV6_MEMBER: &str = "ipv6CidrBlockAssociation";

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn first(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A VPC with `cidr_block`, as its id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateVpc",
        &[param("CidrBlock", cidr_block)],
    )
    .await;
    first(case, &body, "vpcId")
}

/// One `AssociateVpcCidrBlock` call on `vpc_id` carrying `params` beside the VPC id.
async fn associate(
    router: &MultiServiceRouter,
    vpc_id: &str,
    params: &[Param],
) -> (u16, String) {
    let mut all = vec![param("VpcId", vpc_id)];
    all.extend_from_slice(params);
    call(router, "AssociateVpcCidrBlock", &all).await
}

/// The association id and the block of a secondary association that has to be made.
async fn associated(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    params: &[Param],
    block_member: &str,
) -> (String, String) {
    let (status, body) = associate(router, vpc_id, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the fixture block must be associated with {vpc_id}, got {status} with \
         body {body}"
    );
    (
        first(case, &body, "associationId"),
        first(case, &body, block_member),
    )
}

/// One `DisassociateVpcCidrBlock` call naming `association_id`.
async fn disassociate(router: &MultiServiceRouter, association_id: &str) -> (u16, String) {
    call(
        router,
        "DisassociateVpcCidrBlock",
        &[param("AssociationId", association_id)],
    )
    .await
}

/// One `DisassociateVpcCidrBlock` call that has to succeed.
async fn disassociated(case: &str, router: &MultiServiceRouter, association_id: &str) -> String {
    let (status, body) = disassociate(router, association_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 letting go of {association_id}, got {status} with \
         body {body}"
    );
    body
}

/// The association a `DisassociateVpcCidrBlock` answer carries: the output member reporting
/// it, its id, the block it names and its own state.
fn answered(case: &str, body: &str) -> (String, String, String, String) {
    let parsed = document(case, body);
    let root = parsed.root_element();
    for (member, block, state) in [
        (IPV4_MEMBER, "cidrBlock", "cidrBlockState"),
        (IPV6_MEMBER, "ipv6CidrBlock", "ipv6CidrBlockState"),
    ] {
        if let Some(item) = child(root, member) {
            return (
                member.to_string(),
                child_text(item, "associationId").unwrap_or_default(),
                child_text(item, block).unwrap_or_default(),
                child(item, state)
                    .and_then(|state| child_text(state, "state"))
                    .unwrap_or_default(),
            );
        }
    }
    panic!("case {case:?}: no CIDR block association in {body}")
}

/// The `DescribeVpcs` body for the one VPC `vpc_id` names.
async fn describe_vpc(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    ok(case, router, "DescribeVpcs", &indexed("VpcId", &[vpc_id])).await
}

/// Every CIDR block association `DescribeVpcs` reports for the one VPC in `body`, as the set
/// it was reported in, its id, its block and its own state.
///
/// Read through the XML tree, so a member of an association is never confused with one of
/// the VPC's own: the VPC carries a `<state>` and a `<cidrBlock>` too.
fn described(case: &str, body: &str) -> Vec<(String, String, String, String)> {
    let parsed = document(case, body);
    let vpc = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "vpcId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no VPC (no <vpcId>) in {body}"));
    let mut found = Vec::new();
    for (set, member, block, state) in [
        (
            "cidrBlockAssociationSet",
            IPV4_MEMBER,
            "cidrBlock",
            "cidrBlockState",
        ),
        (
            "ipv6CidrBlockAssociationSet",
            IPV6_MEMBER,
            "ipv6CidrBlock",
            "ipv6CidrBlockState",
        ),
    ] {
        for item in set_items(vpc, set) {
            found.push((
                member.to_string(),
                child_text(item, "associationId").unwrap_or_default(),
                child_text(item, block).unwrap_or_default(),
                child(item, state)
                    .and_then(|state| child_text(state, "state"))
                    .unwrap_or_default(),
            ));
        }
    }
    found
}

/// The state `DescribeVpcs` reports for the association `association_id` of `vpc_id`, or
/// `None` when it reports no such association.
async fn described_state(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    association_id: &str,
) -> Option<String> {
    let body = describe_vpc(case, router, vpc_id).await;
    described(case, &body)
        .into_iter()
        .find(|(_, id, _, _)| id == association_id)
        .map(|(_, _, _, state)| state)
}

/// The state `DescribeVpcs` reports for `association_id`, or a panic naming the case.
async fn state_of(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    association_id: &str,
) -> String {
    described_state(case, router, vpc_id, association_id)
        .await
        .unwrap_or_else(|| {
            panic!("case {case:?}: DescribeVpcs reports no association {association_id:?}")
        })
}

/// Whether an association in this state still HOLDS the block it names: one on its way in or
/// already in does, one on its way out or already out does not (`VpcCidrBlockStateCode`, as
/// the suite's own reading of it rather than the service's).
fn holds_its_block(state: &str) -> bool {
    state == ec2::state::CIDR_BLOCK_STATE_ASSOCIATING
        || state == ec2::state::CIDR_BLOCK_STATE_ASSOCIATED
}

/// The blocks the one VPC in `body` still holds, in the order it reported them.
fn held_blocks(case: &str, body: &str) -> Vec<String> {
    described(case, body)
        .into_iter()
        .filter(|(_, _, _, state)| holds_its_block(state))
        .map(|(_, _, block, _)| block)
        .collect()
}

/// Poll `DescribeVpcs` while the association `association_id` reports `while_state`, as a
/// client's own waiter does, and answer the state it finally reported.
///
/// The CONDITION is what the loop waits for — never a fixed span — so a slow machine reads
/// the same answer a fast one does.
async fn poll_while(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    association_id: &str,
    while_state: &str,
) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut state = state_of(case, router, vpc_id, association_id).await;
    while state == while_state && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
        state = state_of(case, router, vpc_id, association_id).await;
    }
    state
}

/// Poll `DescribeVpcs` until the association `association_id` is no longer on its way out —
/// it has reached a terminal state, or its record has been evicted — and answer the state it
/// last reported, `None` for a record the VPC no longer carries.
///
/// The CONDITION is what the loop waits for, not a fixed span.
async fn poll_until_settled(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    association_id: &str,
) -> Option<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let state = described_state(case, router, vpc_id, association_id).await;
        let settled = state
            .as_deref()
            .is_none_or(|state| state != ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING);
        if settled || Instant::now() >= deadline {
            return state;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ---------------------------------------------------------------------------
// The rule: a secondary association is let go of by its own id
// ---------------------------------------------------------------------------

/// One row of the table below: a secondary block associated with a VPC, and what the
/// disassociation of it has to answer.
struct Row {
    case: &'static str,
    /// Which of the two VPCs below holds it.
    second_vpc: bool,
    /// The `AssociateVpcCidrBlock` parameters that create it, beside the VPC id.
    params: Vec<Param>,
    /// The member the associate and the disassociate report the block in.
    block_member: &'static str,
    /// The output member the association itself is reported in.
    association_member: &'static str,
    /// The block as the service stores it, or `None` when the service mints it (an
    /// Amazon-provided block) and the row reads it off the associate instead.
    canonical: Option<&'static str>,
}

/// The rows: three IPv4 blocks differing in size, position and spelling, and three IPv6
/// blocks differing in where the address space came from — spread over two VPCs, because
/// which VPC holds an association is not what decides any of this.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a secondary IPv4 /16",
            second_vpc: false,
            params: vec![param("CidrBlock", "10.201.0.0/16")],
            block_member: "cidrBlock",
            association_member: IPV4_MEMBER,
            canonical: Some("10.201.0.0/16"),
        },
        Row {
            // "We modify the specified CIDR block to its canonical form"
            // (`AssociateVpcCidrBlockRequest$CidrBlock`), so the host bits are cleared
            // rather than the value refused.
            case: "a secondary IPv4 /28 asked for with host bits set",
            second_vpc: false,
            params: vec![param("CidrBlock", "10.202.0.9/28")],
            block_member: "cidrBlock",
            association_member: IPV4_MEMBER,
            canonical: Some("10.202.0.0/28"),
        },
        Row {
            case: "a secondary IPv4 /20 of another VPC",
            second_vpc: true,
            params: vec![param("CidrBlock", "10.203.16.0/20")],
            block_member: "cidrBlock",
            association_member: IPV4_MEMBER,
            canonical: Some("10.203.16.0/20"),
        },
        Row {
            // "Requests an Amazon-provided IPv6 CIDR block with a /56 prefix length for the
            // VPC. You cannot specify the range of IPv6 addresses"
            // (`AmazonProvidedIpv6CidrBlock`), so the row reads the block the service minted.
            case: "an Amazon-provided IPv6 block",
            second_vpc: false,
            params: vec![param("AmazonProvidedIpv6CidrBlock", "true")],
            block_member: "ipv6CidrBlock",
            association_member: IPV6_MEMBER,
            canonical: None,
        },
        Row {
            case: "an IPv6 block from the account's own pool",
            second_vpc: true,
            params: vec![
                param("Ipv6CidrBlock", "2001:db8:a1::/56"),
                param("Ipv6Pool", IPV6_POOL),
            ],
            block_member: "ipv6CidrBlock",
            association_member: IPV6_MEMBER,
            canonical: Some("2001:db8:a1::/56"),
        },
        Row {
            case: "a second IPv6 block of the same VPC",
            second_vpc: true,
            params: vec![
                param("Ipv6CidrBlock", "2001:db8:a2::/56"),
                param("Ipv6Pool", IPV6_POOL),
            ],
            block_member: "ipv6CidrBlock",
            association_member: IPV6_MEMBER,
            canonical: Some("2001:db8:a2::/56"),
        },
    ]
}

/// The rule: the association the request names is let go of, whichever VPC holds it and
/// whichever family of block it is an association of — answered with that VPC and with the
/// association as stored, in the non-terminal `disassociating` state, in the output member of
/// its own family, and reported that way by `DescribeVpcs`.
#[tokio::test]
async fn disassociate_vpc_cidr_block_lets_go_of_the_association_it_names() {
    let router = emulator();
    let first_vpc = create_vpc("the first network", &router, "10.200.0.0/16").await;
    let second_vpc = create_vpc("the second network", &router, "10.204.0.0/16").await;

    for row in rows() {
        let case = row.case;
        let vpc_id = if row.second_vpc {
            &second_vpc
        } else {
            &first_vpc
        };
        let (association_id, stored) =
            associated(case, &router, vpc_id, &row.params, row.block_member).await;
        let expected_block = row.canonical.unwrap_or(stored.as_str()).to_string();
        assert_eq!(
            stored, expected_block,
            "case {case:?}: expected AssociateVpcCidrBlock to store {expected_block:?}, got \
             {stored:?}"
        );

        let body = disassociated(case, &router, &association_id).await;
        let reported_vpc = first(case, &body, "vpcId");
        assert_eq!(
            &reported_vpc, vpc_id,
            "case {case:?}: expected the VPC that held the association ({vpc_id:?}), got \
             {reported_vpc:?}"
        );
        let (member, reported_id, reported_block, reported_state) = answered(case, &body);
        assert_eq!(
            member, row.association_member,
            "case {case:?}: expected the association reported in <{expected}>, got <{member}>: \
             {body}",
            expected = row.association_member,
        );
        assert_eq!(
            reported_id, association_id,
            "case {case:?}: expected the association the request named ({association_id:?}), got \
             {reported_id:?}"
        );
        assert_eq!(
            reported_block, expected_block,
            "case {case:?}: expected the block as stored ({expected_block:?}), got \
             {reported_block:?}"
        );
        assert_eq!(
            reported_state,
            ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING,
            "case {case:?}: expected a block the clock still owes the end of, got \
             {reported_state:?}"
        );

        // What a LATER CALLER sees: the same association, in the same transient state, and a
        // VPC that no longer holds the block.
        let described_body = describe_vpc(case, &router, vpc_id).await;
        let read_back = described(case, &described_body)
            .into_iter()
            .find(|(_, id, _, _)| *id == association_id)
            .unwrap_or_else(|| {
                panic!("case {case:?}: no association {association_id:?} in {described_body}")
            });
        assert_eq!(
            (
                read_back.0.as_str(),
                read_back.2.as_str(),
                read_back.3.as_str()
            ),
            (
                row.association_member,
                expected_block.as_str(),
                ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING
            ),
            "case {case:?}: DescribeVpcs must report what DisassociateVpcCidrBlock answered, \
             got {read_back:?}"
        );
        let held = held_blocks(case, &described_body);
        assert!(
            !held.contains(&expected_block),
            "case {case:?}: expected the VPC to hold {expected_block:?} no longer, got {held:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The block the VPC was created with
// ---------------------------------------------------------------------------

/// The rule: "you cannot disassociate the CIDR block with which you originally created the
/// VPC (the primary CIDR block)" — the call is refused with the code EC2 answers an action a
/// resource may not be asked of, nothing of the VPC moves, and a SECONDARY block of the very
/// same VPC is still let go of.
///
/// The rows differ in the size of the primary block (each published bound of the VPC block
/// size, and one in between) and in whether the VPC holds secondary blocks beside it, so the
/// primary one is told from them by the block it names rather than by its position.
#[tokio::test]
async fn the_primary_cidr_block_of_a_vpc_cannot_be_disassociated() {
    let router = emulator();

    // (case, the VPC's own block, the secondary blocks associated with it) — the primary
    // sizes are the published bounds of a VPC's IPv4 block
    // ([`ec2::state::MIN_VPC_IPV4_PREFIX`]..=[`ec2::state::MAX_VPC_IPV4_PREFIX`]) and one in
    // between.
    let cases: [(&str, &str, &[&str]); 4] = [
        ("the largest primary block", "10.210.0.0/16", &[]),
        (
            "a primary block with secondary blocks beside it",
            "10.211.0.0/20",
            &["10.212.0.0/20", "10.213.0.0/24"],
        ),
        ("the smallest primary block", "10.214.0.0/28", &[]),
        (
            "a primary block of a VPC that also holds IPv6",
            "10.215.0.0/16",
            &[],
        ),
    ];

    for (case, primary, secondaries) in cases {
        let vpc_id = create_vpc(case, &router, primary).await;
        let mut secondary_ids = Vec::new();
        for secondary in secondaries {
            let (id, _) = associated(
                case,
                &router,
                &vpc_id,
                &[param("CidrBlock", secondary)],
                "cidrBlock",
            )
            .await;
            secondary_ids.push((id, (*secondary).to_string()));
        }
        if case == "a primary block of a VPC that also holds IPv6" {
            let (id, block) = associated(
                case,
                &router,
                &vpc_id,
                &[param("AmazonProvidedIpv6CidrBlock", "true")],
                "ipv6CidrBlock",
            )
            .await;
            secondary_ids.push((id, block));
        }

        // The primary association is the entry of the VPC's own IPv4 set that names the
        // block the VPC record carries.
        let described_body = describe_vpc(case, &router, &vpc_id).await;
        let primary_id = described(case, &described_body)
            .into_iter()
            .find(|(member, _, block, _)| member == IPV4_MEMBER && block == primary)
            .map(|(_, id, _, _)| id)
            .unwrap_or_else(|| {
                panic!("case {case:?}: no association for {primary:?} in {described_body}")
            });

        let (status, body) = disassociate(&router, &primary_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 refusing the primary block, got {status} with \
             body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, ERR_NOT_PERMITTED,
            "case {case:?}: expected {ERR_NOT_PERMITTED} refusing the primary block, got \
             {code:?} ({message:?})",
            message = error_message(&body),
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            format!(
                "The vpc CIDR block with association ID {primary_id} may not be disassociated. \
                 It is the primary IPv4 CIDR block of the VPC"
            ),
            "case {case:?}: expected the refusal to name the association the request named \
             ({primary_id:?}) as the primary block of its VPC"
        );

        // Nothing moved: the VPC still holds the primary block, in the state it was in.
        let state = state_of(case, &router, &vpc_id, &primary_id).await;
        assert_eq!(
            state,
            ec2::state::CIDR_BLOCK_STATE_ASSOCIATED,
            "case {case:?}: expected the primary block to stay associated, got {state:?}"
        );

        // And the refusal is about the PRIMARY block, not about the VPC: every secondary
        // block of the same VPC is still let go of.
        for (association_id, block) in secondary_ids {
            let body = disassociated(case, &router, &association_id).await;
            let (_, _, reported_block, reported_state) = answered(case, &body);
            assert_eq!(
                (reported_block.as_str(), reported_state.as_str()),
                (block.as_str(), ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING),
                "case {case:?}: expected the secondary block {block:?} to be let go of, got \
                 {reported_block:?} in {reported_state:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// What is still cut out of the block
// ---------------------------------------------------------------------------

/// The rule: "you must detach or delete all gateways and resources that are associated with
/// the CIDR block before you can disassociate it" — a block one of the VPC's subnets is cut
/// out of is refused with `DependencyViolation`, nothing moves, and the same call succeeds
/// once nothing is cut out of it any more. A subnet cut out of ANOTHER block of the same VPC
/// is not a dependency of this one.
#[tokio::test]
async fn a_block_a_subnet_is_cut_out_of_cannot_be_disassociated_yet() {
    let case = "an IPv4 block a subnet is cut out of";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.220.0.0/16").await;
    let (occupied_id, occupied) = associated(
        case,
        &router,
        &vpc_id,
        &[param("CidrBlock", "10.221.0.0/16")],
        "cidrBlock",
    )
    .await;
    let (free_id, free) = associated(
        case,
        &router,
        &vpc_id,
        &[param("CidrBlock", "10.222.0.0/16")],
        "cidrBlock",
    )
    .await;
    let subnet_body = ok(
        case,
        &router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("CidrBlock", "10.221.7.0/24"),
        ],
    )
    .await;
    let subnet_id = first(case, &subnet_body, "subnetId");

    let (status, body) = disassociate(&router, &occupied_id).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 refusing {occupied}, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code,
        ec2::state::INVALID_CIDR_BLOCK_IN_USE,
        "case {case:?}: expected {expected} refusing a block {subnet_id} is cut out of, got \
         {code:?} ({message:?})",
        expected = ec2::state::INVALID_CIDR_BLOCK_IN_USE,
        message = error_message(&body),
    );
    let message = error_message(&body);
    assert_eq!(
        message,
        format!(
            "The vpc CIDR block with association ID {occupied_id} may not be disassociated. The \
             CIDR block {occupied} is in use by a subnet"
        ),
        "case {case:?}: expected the refusal to name the association the request named \
         ({occupied_id:?}) and the range that is occupied ({occupied:?})"
    );
    let state = state_of(case, &router, &vpc_id, &occupied_id).await;
    assert_eq!(
        state,
        ec2::state::CIDR_BLOCK_STATE_ASSOCIATED,
        "case {case:?}: expected the refused block to stay associated, got {state:?}"
    );

    // A block the subnet is NOT cut out of is let go of while that subnet stands: the
    // dependency is the block's, not the VPC's.
    let body = disassociated(case, &router, &free_id).await;
    let (_, _, reported_block, _) = answered(case, &body);
    assert_eq!(
        reported_block, free,
        "case {case:?}: expected {free:?} to be let go of, got {reported_block:?}"
    );

    // And once nothing is cut out of it, the same call succeeds.
    ok(
        case,
        &router,
        "DeleteSubnet",
        &[param("SubnetId", &subnet_id)],
    )
    .await;
    let body = disassociated(case, &router, &occupied_id).await;
    let (_, _, reported_block, reported_state) = answered(case, &body);
    assert_eq!(
        (reported_block.as_str(), reported_state.as_str()),
        (
            occupied.as_str(),
            ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING
        ),
        "case {case:?}: expected {occupied:?} to be let go of once nothing sits in it, got \
         {reported_block:?} in {reported_state:?}"
    );
}

/// The same rule on the IPv6 side: a VPC IPv6 block one of its subnets holds a `/64` out of
/// is refused, and let go of once that subnet holds it no longer — so the dependency is read
/// per family rather than off the VPC as a whole.
#[tokio::test]
async fn an_ipv6_block_a_subnet_holds_part_of_cannot_be_disassociated_yet() {
    let case = "an IPv6 block a subnet holds part of";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.230.0.0/16").await;
    let (association_id, block) = associated(
        case,
        &router,
        &vpc_id,
        &[
            param("Ipv6CidrBlock", "2001:db8:b0::/56"),
            param("Ipv6Pool", IPV6_POOL),
        ],
        "ipv6CidrBlock",
    )
    .await;
    let subnet_body = ok(
        case,
        &router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("CidrBlock", "10.230.1.0/24"),
            param("Ipv6CidrBlock", "2001:db8:b0:1::/64"),
        ],
    )
    .await;
    let subnet_id = first(case, &subnet_body, "subnetId");
    let subnet_association = first(case, &subnet_body, "associationId");

    let (status, body) = disassociate(&router, &association_id).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 refusing {block}, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code,
        ec2::state::INVALID_CIDR_BLOCK_IN_USE,
        "case {case:?}: expected {expected} refusing a block {subnet_id} holds part of, got \
         {code:?} ({message:?})",
        expected = ec2::state::INVALID_CIDR_BLOCK_IN_USE,
        message = error_message(&body),
    );

    // The subnet holds its own block no longer, so nothing of the VPC's block is taken.
    ok(
        case,
        &router,
        "DisassociateSubnetCidrBlock",
        &[param("AssociationId", &subnet_association)],
    )
    .await;
    let body = disassociated(case, &router, &association_id).await;
    let (member, _, reported_block, reported_state) = answered(case, &body);
    assert_eq!(
        (
            member.as_str(),
            reported_block.as_str(),
            reported_state.as_str()
        ),
        (
            IPV6_MEMBER,
            block.as_str(),
            ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING
        ),
        "case {case:?}: expected {block:?} to be let go of once no subnet holds part of it, \
         got {member}/{reported_block:?} in {reported_state:?}"
    );
}

// ---------------------------------------------------------------------------
// The clock-owed end of a disassociation
// ---------------------------------------------------------------------------

/// The rule: a block on its way out is no longer HELD, so the VPC may be given the same
/// range again at once; and the association reaches the terminal `disassociated` at the
/// instant the clock owes it, whether or not anybody calls again. A repeat of the call
/// answers the association as it stands rather than a second refusal.
#[tokio::test]
async fn a_disassociating_block_is_no_longer_held_and_reaches_disassociated_when_it_falls_due() {
    let case = "the clock-owed end of a disassociation";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.240.0.0/16").await;
    let range = "10.241.0.0/16";
    let (association_id, _) = associated(
        case,
        &router,
        &vpc_id,
        &[param("CidrBlock", range)],
        "cidrBlock",
    )
    .await;

    let body = disassociated(case, &router, &association_id).await;
    let (_, _, _, reported_state) = answered(case, &body);
    assert_eq!(
        reported_state,
        ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING,
        "case {case:?}: expected the transient state to be answered, got {reported_state:?}"
    );
    // A read straight after the call still sees the transient state, and the VPC already
    // holds the range no longer.
    let described_body = describe_vpc(case, &router, &vpc_id).await;
    let state = state_of(case, &router, &vpc_id, &association_id).await;
    assert_eq!(
        state,
        ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING,
        "case {case:?}: expected the transient state to be visible, got {state:?}"
    );
    let held = held_blocks(case, &described_body);
    assert!(
        !held.contains(&range.to_string()),
        "case {case:?}: expected the VPC to hold {range:?} no longer, got {held:?}"
    );

    // The range is free again at once: the ceiling and the overlap are asked of the blocks
    // the VPC still HOLDS, and this one is on its way out.
    let (again_id, again_block) = associated(
        case,
        &router,
        &vpc_id,
        &[param("CidrBlock", range)],
        "cidrBlock",
    )
    .await;
    assert_eq!(
        again_block, range,
        "case {case:?}: expected {range:?} to be associated again, got {again_block:?}"
    );
    assert_ne!(
        again_id, association_id,
        "case {case:?}: expected an association of its own for {range:?}, got the first one's id"
    );

    // A second disassociation of the SAME association is the call it already is: the same
    // record, in the same state, rather than a second refusal.
    let body = disassociated(case, &router, &association_id).await;
    let (_, repeated_id, _, repeated_state) = answered(case, &body);
    assert_eq!(
        (repeated_id.as_str(), repeated_state.as_str()),
        (
            association_id.as_str(),
            ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING
        ),
        "case {case:?}: expected the repeat to answer the association as it stands, got \
         {repeated_id:?} in {repeated_state:?}"
    );

    // The clock-owed terminal state, waited for by looking again rather than by sleeping a
    // fixed span.
    let settled = poll_while(
        case,
        &router,
        &vpc_id,
        &association_id,
        ec2::state::CIDR_BLOCK_STATE_DISASSOCIATING,
    )
    .await;
    assert_eq!(
        settled,
        ec2::state::CIDR_BLOCK_STATE_DISASSOCIATED,
        "case {case:?}: expected the clock-owed `disassociated`, got {settled:?}"
    );
    // And the range the VPC holds is the one it was given again, once.
    let described_body = describe_vpc(case, &router, &vpc_id).await;
    let held = held_blocks(case, &described_body);
    assert_eq!(
        held,
        vec!["10.240.0.0/16".to_string(), range.to_string()],
        "case {case:?}: expected the VPC to hold its primary block and {range:?} once, got \
         {held:?}"
    );
    // A call naming an association that has already finished answers it as it stands: its
    // state is terminal, so there is nothing left to start.
    let body = disassociated(case, &router, &association_id).await;
    let (_, _, _, finished_state) = answered(case, &body);
    assert_eq!(
        finished_state,
        ec2::state::CIDR_BLOCK_STATE_DISASSOCIATED,
        "case {case:?}: expected the terminal state to stand, got {finished_state:?}"
    );
}

// ---------------------------------------------------------------------------
// An id that names no association of this kind
// ---------------------------------------------------------------------------

/// The rule: an `AssociationId` the account holds no VPC CIDR block association for is
/// refused with that resource's own `NotFound` code, naming the id the request named, and a
/// request that carried no association id at all is refused as the missing parameter it is —
/// with nothing of the account's state moving either way.
///
/// The rows are the ways an id can name no association of this kind: one of the right form
/// that was never issued, the id of another resource of this service (a VPC, a subnet, a
/// subnet's own CIDR association), a value that is no EC2 id at all, and no value at all.
#[tokio::test]
async fn an_association_id_naming_no_vpc_cidr_block_association_is_refused() {
    let case = "refusals";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.250.0.0/16").await;
    let (association_id, block) = associated(
        case,
        &router,
        &vpc_id,
        &[param("CidrBlock", "10.251.0.0/16")],
        "cidrBlock",
    )
    .await;
    let subnet_body = ok(
        case,
        &router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("CidrBlock", "10.250.1.0/24"),
        ],
    )
    .await;
    let subnet_id = first(case, &subnet_body, "subnetId");

    let not_found = ec2::state::INVALID_VPC_CIDR_BLOCK_ASSOCIATION_ID_NOT_FOUND;
    let rows: [(&str, String, &str); 6] = [
        (
            "an association id of the right form that was never issued",
            "vpc-cidr-assoc-0123456789abcdef0".to_string(),
            not_found,
        ),
        (
            "the id of the VPC that holds one",
            vpc_id.clone(),
            not_found,
        ),
        ("a subnet id", subnet_id.clone(), not_found),
        (
            "a subnet's own CIDR block association id",
            "subnet-cidr-assoc-0123456789abcdef0".to_string(),
            not_found,
        ),
        (
            "no EC2 id at all",
            "not-an-association".to_string(),
            not_found,
        ),
        ("no association id at all", String::new(), ec2::state::MISSING_PARAMETER),
    ];

    for (row, named, expected) in rows {
        let (status, body) = disassociate(&router, &named).await;
        assert_eq!(
            status, 400,
            "case {case:?}/{row:?}: expected HTTP 400 for {named:?}, got {status} with body \
             {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, expected,
            "case {case:?}/{row:?}: expected {expected} for {named:?}, got {code:?} \
             ({message:?})",
            message = error_message(&body),
        );
        if expected == not_found {
            let message = error_message(&body);
            assert!(
                message.contains(&named),
                "case {case:?}/{row:?}: expected the refusal to name {named:?}, got {message:?}"
            );
        }
    }

    // Nothing moved: the association the account does hold is still held, with its block.
    let state = state_of(case, &router, &vpc_id, &association_id).await;
    assert_eq!(
        state,
        ec2::state::CIDR_BLOCK_STATE_ASSOCIATED,
        "case {case:?}: expected the held association to stay associated, got {state:?}"
    );
    let described_body = describe_vpc(case, &router, &vpc_id).await;
    let held = held_blocks(case, &described_body);
    assert!(
        held.contains(&block),
        "case {case:?}: expected the VPC to still hold {block:?}, got {held:?}"
    );
}

// ---------------------------------------------------------------------------
// What the VPC keeps of the blocks it has finished with
// ---------------------------------------------------------------------------

/// The rule: a record of a block the VPC has FINISHED letting go of is kept only while its
/// association set has room for it, so a caller that associates and disassociates blocks in a
/// loop leaves the set — and the `DescribeVpcs` answer built from it — inside the published
/// ceiling of CIDR blocks per VPC, however many times it goes round; while the ceiling itself
/// still refuses a VPC that HOLDS that many blocks.
///
/// The rows are the turns of the loop: each one a different range, run more times than the
/// ceiling allows, so a set that kept every record would outgrow it.
#[tokio::test]
async fn the_records_of_blocks_a_vpc_has_finished_with_stay_inside_the_ceiling() {
    let case = "repeated association and disassociation";
    let router = emulator();
    let primary = "10.60.0.0/16";
    let vpc_id = create_vpc(case, &router, primary).await;
    let ceiling = ec2::state::MAX_CIDR_BLOCKS_PER_VPC;

    for turn in 0..(ceiling * 2) {
        let block = format!("10.{octet}.0.0/16", octet = 61 + turn);
        let (association_id, _) = associated(
            case,
            &router,
            &vpc_id,
            &[param("CidrBlock", &block)],
            "cidrBlock",
        )
        .await;
        disassociated(case, &router, &association_id).await;
        poll_until_settled(case, &router, &vpc_id, &association_id).await;

        let described_body = describe_vpc(case, &router, &vpc_id).await;
        let records = described(case, &described_body)
            .into_iter()
            .filter(|(member, _, _, _)| member == IPV4_MEMBER)
            .count();
        assert!(
            records <= ceiling,
            "case {case:?}/turn {turn}: expected at most {ceiling} IPv4 association records \
             after letting go of {block}, got {records}"
        );
        // The block the VPC HOLDS is never one of the records dropped to make room: that
        // record is the association.
        let held = held_blocks(case, &described_body);
        assert_eq!(
            held,
            vec![primary.to_string()],
            "case {case:?}/turn {turn}: expected the VPC to hold only {primary:?}, got {held:?}"
        );
    }

    // And the ceiling still refuses: a VPC that HOLDS the published maximum takes no more,
    // which is the limit the eviction above never lets a settled record consume.
    for extra in 0..(ceiling - 1) {
        associated(
            case,
            &router,
            &vpc_id,
            &[param("CidrBlock", &format!("10.{octet}.0.0/16", octet = 90 + extra))],
            "cidrBlock",
        )
        .await;
    }
    let (status, body) = associate(&router, &vpc_id, &[param("CidrBlock", "10.99.0.0/16")]).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 past the ceiling of {ceiling} blocks, got {status} \
         with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code,
        ec2::state::CIDR_LIMIT_EXCEEDED,
        "case {case:?}: expected {expected} past the ceiling of {ceiling} blocks, got {code:?} \
         ({message:?})",
        expected = ec2::state::CIDR_LIMIT_EXCEEDED,
        message = error_message(&body),
    );
}
