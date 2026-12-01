// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `UnassignPrivateIpAddresses`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=UnassignPrivateIpAddresses`, answered with XML (README.md /
//! OPERATIONS.md "Wire protocol"). ec2Query is selected by the `ec2` signing name in the
//! request's SigV4 credential scope, so every call here carries one.
//!
//! The rule under test is that AN UNASSIGNMENT TAKES THE SECONDARY PRIVATE IPv4 ADDRESSES
//! THE REQUEST NAMES OFF THE NAMED NETWORK INTERFACE AND NOTHING ELSE: what it takes off
//! stops being reported by `DescribeNetworkInterfaces`, goes back to the subnet's
//! `AvailableIpAddressCount` and can be handed out again, while the primary address and
//! every address the request did not name stay exactly where they were. A request naming an
//! address that is not one of the interface's secondary addresses — the primary one, one the
//! interface never held, one another resource holds, one an earlier call already took off —
//! is refused whole, with the code that says why, and takes nothing off.
//!
//! Every table row is a distinct input along what that generalises over — how many addresses
//! one call names, in which order, named twice, where in the block they sit, which of the
//! two "not a secondary address of this interface" classes a refusal is — so no single call
//! is the specification.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message, indexed};
use super::wire::{Param, child_text, document, param, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The block the fixture VPC holds, out of which every subnet in this suite takes a `/24`.
const VPC_BLOCK: &str = "10.90.0.0/16";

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
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A VPC holding [`VPC_BLOCK`], as its id — the one every subnet of a test is cut out of.
async fn fixture_vpc(case: &str, router: &MultiServiceRouter) -> String {
    let created = ok(case, router, "CreateVpc", &[param("CidrBlock", VPC_BLOCK)]).await;
    member(case, &created, "vpcId")
}

/// A subnet of `vpc_id` with `cidr_block`, as its id.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
) -> String {
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", vpc_id), param("CidrBlock", cidr_block)],
    )
    .await;
    member(case, &body, "subnetId")
}

/// A network interface in `subnet_id` whose PRIMARY private address is `primary_address`, as
/// its id — so every other address of the block is free for the row to name.
async fn create_interface(
    case: &str,
    router: &MultiServiceRouter,
    subnet_id: &str,
    primary_address: &str,
) -> String {
    let body = ok(
        case,
        router,
        "CreateNetworkInterface",
        &[
            param("SubnetId", subnet_id),
            param("PrivateIpAddress", primary_address),
        ],
    )
    .await;
    member(case, &body, "networkInterfaceId")
}

/// Assign `addresses` to `network_interface_id` as secondary private addresses.
///
/// `PrivateIpAddresses` carries the `@ec2QueryName` `PrivateIpAddress`, so ec2Query spells
/// the list `PrivateIpAddress.N`
/// (`smithy_query(query="operation",operation="AssignPrivateIpAddresses")`) — the same
/// spelling the unassignment below sends.
async fn assign(case: &str, router: &MultiServiceRouter, network_interface_id: &str, addresses: &[&str]) {
    let mut params = vec![param("NetworkInterfaceId", network_interface_id)];
    params.extend(indexed("PrivateIpAddress", addresses));
    ok(case, router, "AssignPrivateIpAddresses", &params).await;
}

/// The form fields of one `UnassignPrivateIpAddresses` request.
fn unassign_params(network_interface_id: &str, addresses: &[&str]) -> Vec<Param> {
    let mut params = vec![param("NetworkInterfaceId", network_interface_id)];
    params.extend(indexed("PrivateIpAddress", addresses));
    params
}

/// The private IPv4 addresses `DescribeNetworkInterfaces` reports for one interface, paired
/// with whether each is reported as the interface's primary address — what a LATER CALLER
/// sees, read through the one implemented reader of these records.
async fn described_addresses(
    router: &MultiServiceRouter,
    case: &str,
    network_interface_id: &str,
) -> Vec<(String, bool)> {
    let body = ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &indexed("NetworkInterfaceId", &[network_interface_id]),
    )
    .await;
    let parsed = document(case, &body);
    let interface = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child_text(*node, "networkInterfaceId").as_deref() == Some(network_interface_id)
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no {network_interface_id} in the describe body {body}")
        });
    set_items(interface, "privateIpAddressesSet")
        .into_iter()
        .filter_map(|item| {
            let address = child_text(item, "privateIpAddress")?;
            let primary = child_text(item, "primary").as_deref() == Some("true");
            Some((address, primary))
        })
        .collect()
}

/// Just the addresses of [`described_addresses`], in report order.
async fn described_address_list(
    router: &MultiServiceRouter,
    case: &str,
    network_interface_id: &str,
) -> Vec<String> {
    described_addresses(router, case, network_interface_id)
        .await
        .into_iter()
        .map(|(address, _)| address)
        .collect()
}

/// "The number of unused private IPv4 addresses in the subnet"
/// (`Subnet$AvailableIpAddressCount`) — the count an unassignment hands its addresses back
/// to.
async fn available_addresses(router: &MultiServiceRouter, case: &str, subnet_id: &str) -> i64 {
    let body = ok(case, router, "DescribeSubnets", &indexed("SubnetId", &[subnet_id])).await;
    member(case, &body, "availableIpAddressCount")
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: availableIpAddressCount must be a number"))
}

/// The envelope's success flag, as an unassignment's whole body: the operation's modelled
/// output declares no members at all, so `<return>true</return>` beside the `<requestId>` is
/// everything a success reports.
fn assert_answered_true(case: &str, body: &str) {
    let returned = super::ec2_query::member(body, "return");
    assert_eq!(
        returned.as_deref(),
        Some("true"),
        "case {case:?}: an unassignment must answer the envelope's return flag, got \
         {returned:?} in {body}"
    );
}

// ---------------------------------------------------------------------------
// What an unassignment takes off
// ---------------------------------------------------------------------------

/// One row of the unassignment table: the case, the secondary addresses the interface is
/// given, the addresses the request names, and the addresses the interface is left holding
/// beside its primary one.
type UnassignmentRow = (
    &'static str,
    Vec<&'static str>,
    Vec<&'static str>,
    Vec<&'static str>,
);

/// The rule: the addresses a request names come off the interface, every other address stays,
/// the subnet gets the freed ones back, and a freed address can be handed out again.
///
/// The rows differ along what the rule generalises over: how many addresses one call names
/// (one, several, every secondary address the interface holds), the order it names them in
/// (which is not the order they were assigned), the same address named twice in one request,
/// and where in the block the addresses sit (the lowest assignable address and the highest).
/// Each row gets a subnet and an interface of its own, so a row's addresses are free
/// addresses of its own block.
#[tokio::test]
async fn an_unassignment_takes_the_named_secondary_addresses_off_the_interface() {
    let case = "unassignment";
    let (router, _engine) = super::ec2_query::emulator();
    let router = &router;
    let vpc_id = fixture_vpc(case, router).await;

    let cases: Vec<UnassignmentRow> = vec![
        (
            "one of one",
            vec!["10.90.1.10"],
            vec!["10.90.1.10"],
            vec![],
        ),
        (
            "one of three",
            vec!["10.90.2.10", "10.90.2.11", "10.90.2.12"],
            vec!["10.90.2.11"],
            vec!["10.90.2.10", "10.90.2.12"],
        ),
        (
            "two of three, named in the reverse order",
            vec!["10.90.3.10", "10.90.3.11", "10.90.3.12"],
            vec!["10.90.3.12", "10.90.3.10"],
            vec!["10.90.3.11"],
        ),
        (
            "every secondary address the interface holds",
            vec!["10.90.4.10", "10.90.4.11"],
            vec!["10.90.4.10", "10.90.4.11"],
            vec![],
        ),
        (
            // An address named twice names ONE address to take off, so the call takes it off
            // once and the interface is left with the rest.
            "the same address twice in one request",
            vec!["10.90.5.10", "10.90.5.11"],
            vec!["10.90.5.10", "10.90.5.10"],
            vec!["10.90.5.11"],
        ),
        (
            // The ends of the block's assignable window: "AWS reserves five IP addresses in
            // each subnet CIDR block" (`ec2::state::SUBNET_RESERVED_ADDRESSES`), so the
            // lowest assignable address of a `/24` is `.4` and the highest is `.254`.
            "the lowest and the highest assignable address of the block",
            vec!["10.90.6.4", "10.90.6.254"],
            vec!["10.90.6.4", "10.90.6.254"],
            vec![],
        ),
    ];

    for (index, (row, given, named, left)) in cases.into_iter().enumerate() {
        let block = format!("10.90.{}.0/24", index + 1);
        let subnet = create_subnet(row, router, &vpc_id, &block).await;
        let primary = format!("10.90.{}.100", index + 1);
        let interface = create_interface(row, router, &subnet, &primary).await;
        assign(row, router, &interface, &given).await;
        let available_before = available_addresses(router, row, &subnet).await;

        let body = ok(
            row,
            router,
            "UnassignPrivateIpAddresses",
            &unassign_params(&interface, &named),
        )
        .await;
        assert_answered_true(row, &body);

        // The round trip: what a later caller sees is the primary address the interface was
        // created with, followed by the addresses the call did not take off — and only the
        // primary one is reported as primary.
        let described = described_addresses(router, row, &interface).await;
        let mut expected = vec![(primary.clone(), true)];
        expected.extend(left.iter().map(|address| ((*address).to_string(), false)));
        assert_eq!(
            described, expected,
            "case {row:?}: DescribeNetworkInterfaces reported {described:?}, expected \
             {expected:?}"
        );

        // The addresses went back to the subnet: "the number of unused private IPv4 addresses
        // in the subnet" (`Subnet$AvailableIpAddressCount`) is up by exactly what came off.
        let available_after = available_addresses(router, row, &subnet).await;
        let freed = available_after - available_before;
        let taken_off = i64::try_from(given.len() - left.len()).expect("a small count");
        assert_eq!(
            freed, taken_off,
            "case {row:?}: expected the subnet to get {taken_off} addresses back, it went \
             from {available_before} to {available_after}"
        );

        // And a freed address is free: the pool can hand the first of them out again, which
        // is what makes the unassignment the exact reverse of the assignment.
        let reclaimed = named[0];
        assign(row, router, &interface, &[reclaimed]).await;
        let holds = described_address_list(router, row, &interface).await;
        assert!(
            holds.contains(&reclaimed.to_string()),
            "case {row:?}: an address an unassignment freed must be assignable again, the \
             interface holds {holds:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// What is refused, and that a refusal takes nothing off
// ---------------------------------------------------------------------------

/// Every refusal of the rule, in one table: each row is a request that asks for something the
/// rule does not admit, and each is answered with the EC2 code that says why.
///
/// The rows differ along what each refusal generalises over: which member is missing or
/// malformed, what is wrong with a named address (not an address at all, of another family,
/// outside the block, never held, held by something else, already taken off), and the
/// interface's own PRIMARY address, which it cannot be left without. After the table the
/// subject interface and its subnet are read back: a refused unassignment takes nothing off.
#[tokio::test]
async fn a_refused_unassignment_says_why_and_takes_nothing_off() {
    let case = "refusals";
    let (router, _engine) = super::ec2_query::emulator();
    let router = &router;
    let vpc_id = fixture_vpc(case, router).await;
    let subnet = create_subnet(case, router, &vpc_id, "10.90.31.0/24").await;
    let subject = create_interface(case, router, &subnet, "10.90.31.100").await;
    assign(case, router, &subject, &["10.90.31.10", "10.90.31.11"]).await;
    // Another interface of the same subnet, holding a secondary address of its own, so "an
    // address something else holds" is a real row.
    let holder = create_interface(case, router, &subnet, "10.90.31.110").await;
    assign(case, router, &holder, &["10.90.31.111"]).await;
    // An address this subject held and an earlier call already took off, so "already
    // unassigned" is a real row — and the one case that proves an unassignment is not
    // idempotent: the second call is refused rather than answered as a no-op.
    let subject_spare = create_interface(case, router, &subnet, "10.90.31.120").await;
    assign(case, router, &subject_spare, &["10.90.31.121"]).await;
    ok(
        case,
        router,
        "UnassignPrivateIpAddresses",
        &unassign_params(&subject_spare, &["10.90.31.121"]),
    )
    .await;
    // Another subnet of the VPC, whose addresses are of no interest to the subject.
    let other_subnet = create_subnet(case, router, &vpc_id, "10.90.32.0/24").await;
    let _ = create_interface(case, router, &other_subnet, "10.90.32.100").await;

    // (case, the request's fields, the EC2 error code)
    let cases: Vec<(&str, Vec<Param>, &str)> = vec![
        (
            "a value that is no interface id at all",
            unassign_params("not-an-id", &["10.90.31.10"]),
            "InvalidNetworkInterfaceId.Malformed",
        ),
        (
            "another resource kind's id",
            unassign_params("subnet-0123456789abcdef0", &["10.90.31.10"]),
            "InvalidNetworkInterfaceId.Malformed",
        ),
        (
            "a long id the account holds no interface for",
            unassign_params("eni-0123456789abcdef0", &["10.90.31.10"]),
            "InvalidNetworkInterfaceID.NotFound",
        ),
        (
            // The all-zero suffix is WELL FORMED for an interface id, so it is answered as
            // not found rather than as malformed.
            "the all-zero long id",
            unassign_params("eni-00000000000000000", &["10.90.31.10"]),
            "InvalidNetworkInterfaceID.NotFound",
        ),
        (
            "no addresses at all",
            unassign_params(&subject, &[]),
            "MissingParameter",
        ),
        (
            "a value that is no address at all",
            unassign_params(&subject, &["not-an-address"]),
            "InvalidParameterValue",
        ),
        (
            "an IPv6 address",
            unassign_params(&subject, &["2001:db8::1"]),
            "InvalidParameterValue",
        ),
        (
            "an address of the block the interface never held",
            unassign_params(&subject, &["10.90.31.50"]),
            "InvalidParameterValue",
        ),
        (
            "an address outside the subnet's block",
            unassign_params(&subject, &["10.99.99.99"]),
            "InvalidParameterValue",
        ),
        (
            "an address of another subnet of the VPC",
            unassign_params(&subject, &["10.90.32.100"]),
            "InvalidParameterValue",
        ),
        (
            "an address another interface holds as a secondary one",
            unassign_params(&subject, &["10.90.31.111"]),
            "InvalidParameterValue",
        ),
        (
            "the interface's own primary address",
            unassign_params(&subject, &["10.90.31.100"]),
            "InvalidParameterValue",
        ),
        (
            // The whole call is refused, so the secondary address named beside the primary one
            // stays on the interface too — asserted by the read-back below.
            "the primary address beside a secondary one",
            unassign_params(&subject, &["10.90.31.10", "10.90.31.100"]),
            "InvalidParameterValue",
        ),
        (
            "an address an earlier call already took off",
            unassign_params(&subject_spare, &["10.90.31.121"]),
            "InvalidParameterValue",
        ),
    ];

    let available_before = available_addresses(router, case, &subnet).await;
    for (row, params, expected_code) in cases {
        let (status, body) = call(router, "UnassignPrivateIpAddresses", &params).await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, expected_code,
            "case {row:?}: expected error code {expected_code:?}, got {code:?} in {body}"
        );
    }

    // Nothing above came off: each interface still holds exactly what it held, and the
    // subnet's count never moved.
    for (row, interface, expected) in [
        (
            "the subject",
            &subject,
            vec!["10.90.31.100", "10.90.31.10", "10.90.31.11"],
        ),
        ("the holder", &holder, vec!["10.90.31.110", "10.90.31.111"]),
        ("the spare", &subject_spare, vec!["10.90.31.120"]),
    ] {
        let described = described_address_list(router, row, interface).await;
        let expected = super::ec2_query::owned(&expected);
        assert_eq!(
            described, expected,
            "case {row:?}: a refused unassignment takes nothing off, expected {expected:?}, \
             got {described:?}"
        );
    }
    let available_after = available_addresses(router, case, &subnet).await;
    assert_eq!(
        available_before, available_after,
        "a refused unassignment hands no address back to the subnet: the count went from \
         {available_before} to {available_after}"
    );

    // The wording of the refusals a client reads to tell one cause from another: the two id
    // refusals, which separate a typo from a resource the account does not hold, the absent
    // parameter, and an address the interface does not hold as a secondary one.
    for (row, params, expected_message) in [
        (
            "a malformed id",
            unassign_params("not-an-id", &["10.90.31.10"]),
            "The interface ID 'not-an-id' is malformed".to_string(),
        ),
        (
            "a well-formed id naming nothing",
            unassign_params("eni-0123456789abcdef0", &["10.90.31.10"]),
            "The networkInterface ID 'eni-0123456789abcdef0' does not exist".to_string(),
        ),
        (
            "no addresses at all",
            unassign_params(&subject, &[]),
            "The request must contain the parameter privateIpAddress".to_string(),
        ),
        (
            "an address the interface does not hold",
            unassign_params(&subject, &["10.90.31.50"]),
            format!("Some of the specified addresses are not assigned to interface {subject}"),
        ),
    ] {
        let (_, body) = call(router, "UnassignPrivateIpAddresses", &params).await;
        let message = error_message(&body);
        assert_eq!(
            message, expected_message,
            "case {row:?}: expected the message {expected_message:?}, got {message:?}"
        );
    }

    // And the two classes of address this call cannot take off are told APART: the primary
    // address of the interface is its own refusal, not an address the interface does not
    // hold — a client that reads the sentence has to be able to tell "retry without this
    // address" from "this address is the one the interface cannot be left without".
    let (_, not_held) = call(
        router,
        "UnassignPrivateIpAddresses",
        &unassign_params(&subject, &["10.90.31.50"]),
    )
    .await;
    let (_, primary) = call(
        router,
        "UnassignPrivateIpAddresses",
        &unassign_params(&subject, &["10.90.31.100"]),
    )
    .await;
    let (not_held, primary) = (error_message(&not_held), error_message(&primary));
    assert_ne!(
        primary, not_held,
        "the primary address must be refused as its own class, both answered {primary:?}"
    );
    assert!(
        primary.contains(&subject),
        "case \"the primary address\": the refusal must name the interface the request asked \
         about, got {primary:?}"
    );

    // A request that omits the interface entirely never reaches the operation:
    // `NetworkInterfaceId` is required, so the boundary validator refuses it first.
    let (status, body) = call(
        router,
        "UnassignPrivateIpAddresses",
        &indexed("PrivateIpAddress", &["10.90.31.10"]),
    )
    .await;
    assert_eq!(
        status, 400,
        "a request with no NetworkInterfaceId must be refused with HTTP 400, got {status} \
         with body {body}"
    );
}

// ---------------------------------------------------------------------------
// The Elastic IP address bound to an address that comes off
// ---------------------------------------------------------------------------

/// An Elastic IP address bound to a secondary private address goes back to being merely
/// ALLOCATED when that private address comes off the interface: "the existing address is
/// disassociated from the instance, but remains allocated to your account"
/// (`AssociateAddress`) is the state an ended association leaves an Elastic IP in, and no
/// reader may be left reporting an association over a private address the interface no longer
/// holds.
///
/// Both halves of the association are read back — the account's own address record
/// (`DescribeAddresses`) and the interface's (`DescribeNetworkInterfaces`) — because the
/// association is stored on both.
#[tokio::test]
async fn an_elastic_ip_bound_to_an_unassigned_address_goes_back_to_allocated() {
    let case = "elastic ip";
    let (router, _engine) = super::ec2_query::emulator();
    let router = &router;
    let vpc_id = fixture_vpc(case, router).await;
    let subnet = create_subnet(case, router, &vpc_id, "10.90.41.0/24").await;
    let interface = create_interface(case, router, &subnet, "10.90.41.100").await;
    let secondary = "10.90.41.10";
    assign(case, router, &interface, &[secondary]).await;

    // "An Elastic IP address … requires an internet gateway on the VPC" — the association
    // below is refused without one, so the fixture VPC gets one first.
    let gateway = ok(case, router, "CreateInternetGateway", &[]).await;
    let gateway = member(case, &gateway, "internetGatewayId");
    ok(
        case,
        router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &gateway),
            param("VpcId", &vpc_id),
        ],
    )
    .await;

    let allocated = ok(case, router, "AllocateAddress", &[]).await;
    let allocation_id = member(case, &allocated, "allocationId");
    let associated = ok(
        case,
        router,
        "AssociateAddress",
        &[
            param("AllocationId", &allocation_id),
            param("NetworkInterfaceId", &interface),
            param("PrivateIpAddress", secondary),
        ],
    )
    .await;
    let association_id = member(case, &associated, "associationId");
    assert!(
        !association_id.is_empty(),
        "case {case:?}: the association must carry an id, got {associated}"
    );

    ok(
        case,
        router,
        "UnassignPrivateIpAddresses",
        &unassign_params(&interface, &[secondary]),
    )
    .await;

    // Side one: the account's address record still holds the address, bound to nothing.
    let described = ok(
        case,
        router,
        "DescribeAddresses",
        &indexed("AllocationId", &[allocation_id.as_str()]),
    )
    .await;
    let parsed = document(case, &described);
    let record = parsed
        .descendants()
        .find(|node| {
            node.is_element() && child_text(*node, "allocationId").as_deref() == Some(&allocation_id)
        })
        .unwrap_or_else(|| panic!("case {case:?}: no {allocation_id} in {described}"));
    for member_name in ["associationId", "networkInterfaceId", "privateIpAddress"] {
        let reported = child_text(record, member_name);
        assert_eq!(
            reported, None,
            "case {case:?}: an Elastic IP whose private address came off the interface must \
             report no {member_name}, got {reported:?} in {described}"
        );
    }

    // Side two: the interface reports no association either, and holds only its primary
    // address.
    let holds = described_address_list(router, case, &interface).await;
    assert_eq!(
        holds,
        super::ec2_query::owned(&["10.90.41.100"]),
        "case {case:?}: the interface must be left holding only its primary address, got \
         {holds:?}"
    );
    let interface_body = ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &indexed("NetworkInterfaceId", &[interface.as_str()]),
    )
    .await;
    assert!(
        element(&interface_body, "associationId").is_none(),
        "case {case:?}: the interface must report no Elastic IP association, got \
         {interface_body}"
    );
}

// ---------------------------------------------------------------------------
// The members this slice does not hold
// ---------------------------------------------------------------------------

/// IPv4 Prefix Delegation is NOT written yet: no interface of this store holds a delegated
/// prefix, so a request that asks for one to be taken off is answered as unimplemented rather
/// than as though a prefix had been removed — the same answer `CreateNetworkInterface` and
/// `AssignPrivateIpAddresses` give the same members. The addresses the interface holds are
/// untouched.
#[tokio::test]
async fn a_request_naming_ipv4_prefixes_is_not_written_yet() {
    let case = "prefixes";
    let (router, _engine) = super::ec2_query::emulator();
    let router = &router;
    let vpc_id = fixture_vpc(case, router).await;
    let subnet = create_subnet(case, router, &vpc_id, "10.90.51.0/24").await;
    let interface = create_interface(case, router, &subnet, "10.90.51.100").await;
    assign(case, router, &interface, &["10.90.51.10"]).await;

    for (row, prefixes) in [
        ("one prefix", vec!["10.90.51.32/28"]),
        ("two prefixes", vec!["10.90.51.32/28", "10.90.51.64/28"]),
    ] {
        let mut params = vec![param("NetworkInterfaceId", &interface)];
        params.extend(indexed("Ipv4Prefix", &prefixes));
        let (status, body) = call(router, "UnassignPrivateIpAddresses", &params).await;
        assert_eq!(
            status, 501,
            "case {row:?}: expected HTTP 501 for a prefix this emulator does not hold, got \
             {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, "NotImplemented",
            "case {row:?}: expected error code \"NotImplemented\", got {code:?} in {body}"
        );
    }

    let holds = described_address_list(router, case, &interface).await;
    assert_eq!(
        holds,
        super::ec2_query::owned(&["10.90.51.100", "10.90.51.10"]),
        "a refused prefix request takes nothing off, got {holds:?}"
    );
    // The reserved addresses of a `/24` this suite's arithmetic rests on, read off the crate's
    // own published count so the two cannot drift.
    assert_eq!(
        ec2::state::SUBNET_RESERVED_ADDRESSES, 5,
        "AWS reserves five IP addresses in each subnet CIDR block"
    );
}
