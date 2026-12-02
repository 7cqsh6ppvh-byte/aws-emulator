// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the SCOPE a private IPv4 address is unique in, driven over the wire
//! the service speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=<Operation>`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rule under test: a private IPv4 address identifies a resource only WITHIN ITS VPC —
//! "the IPv4 address of the network interface within the subnet"
//! (`NetworkInterface$PrivateIpAddress`) — so an address is "in use" only against the VPC the
//! request is about: the same address may be held in two VPCs at once, while a second resource
//! of ONE VPC cannot be given an address that VPC already holds, and an address a VPC's holder
//! gives back is free in that VPC again.
//!
//! The rows of each table differ along what the rule generalises over: which address is asked
//! for, how wide the subnet it comes out of is, which VPC holds it, and whether the address was
//! named by the request or chosen by the service.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// EC2's code for an address something already holds.
const INVALID_IP_ADDRESS_IN_USE: &str = "InvalidIPAddress.InUse";

/// One `(name, value)` request member.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call of `action` that must have been served, and the body it answered.
async fn served(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One VPC of `cidr_block` with one subnet of `subnet_cidr` in it, as the ids a request names
/// them by.
async fn network(
    case: &str,
    router: &MultiServiceRouter,
    cidr_block: &str,
    subnet_cidr: &str,
) -> (String, String) {
    let vpc = served(case, router, "CreateVpc", &[p("CidrBlock", cidr_block)]).await;
    let vpc_id = element(&vpc, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: the created VPC reports an id"));
    let subnet = served(
        case,
        router,
        "CreateSubnet",
        &[p("VpcId", &vpc_id), p("CidrBlock", subnet_cidr)],
    )
    .await;
    let subnet_id = element(&subnet, "subnetId")
        .unwrap_or_else(|| panic!("case {case:?}: the created subnet reports an id"));
    (vpc_id, subnet_id)
}

/// The `NetworkInterfaceId` of an interface created in `subnet_id` holding `address`.
async fn interface_holding(
    case: &str,
    router: &MultiServiceRouter,
    subnet_id: &str,
    address: &str,
) -> String {
    let body = served(
        case,
        router,
        "CreateNetworkInterface",
        &[p("SubnetId", subnet_id), p("PrivateIpAddress", address)],
    )
    .await;
    let reported = element(&body, "privateIpAddress");
    assert_eq!(
        reported.as_deref(),
        Some(address),
        "case {case:?}: expected the interface to hold {address:?}, got {reported:?}"
    );
    element(&body, "networkInterfaceId")
        .unwrap_or_else(|| panic!("case {case:?}: the created interface reports an id"))
}

/// The private addresses `DescribeNetworkInterfaces` reports for the interface `id`.
async fn read_back(case: &str, router: &MultiServiceRouter, id: &str) -> Option<String> {
    let body = served(
        case,
        router,
        "DescribeNetworkInterfaces",
        &[p("NetworkInterfaceId.1", id)],
    )
    .await;
    element(&body, "privateIpAddress")
}

// ---------------------------------------------------------------------------
// The same address in two VPCs
// ---------------------------------------------------------------------------

/// One address is free in every VPC that does not hold it: two VPCs with overlapping space
/// each take the same address, and each interface reads back holding it.
#[tokio::test]
async fn two_vpcs_each_hold_the_same_private_address() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the VPC block, the subnet block inside it and the address asked for in it — the
    // address is the SAME in both VPCs of each row, and the rows differ in how wide the
    // subnet is and where in it the address sits.
    let rows = [
        ("10.241.0.0/16", "10.241.1.0/24", "10.241.1.10"),
        ("10.241.0.0/16", "10.241.2.0/23", "10.241.3.200"),
        ("172.20.0.0/16", "172.20.0.0/20", "172.20.5.5"),
    ];
    for (vpc_cidr, subnet_cidr, address) in rows {
        let case = format!("{address} in two VPCs of {vpc_cidr}");
        let mut interfaces: Vec<String> = Vec::new();
        for which in ["the first VPC", "the second VPC"] {
            let case = format!("{case} ({which})");
            let (_, subnet_id) = network(&case, &router, vpc_cidr, subnet_cidr).await;
            let interface = interface_holding(&case, &router, &subnet_id, address).await;
            let reported = read_back(&case, &router, &interface).await;
            assert_eq!(
                reported.as_deref(),
                Some(address),
                "case {case:?}: expected a read of {interface} to report {address:?}, got \
                 {reported:?}"
            );
            interfaces.push(interface);
        }
        assert_ne!(
            interfaces[0], interfaces[1],
            "case {case:?}: expected two interfaces, got {interfaces:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// One address is taken only inside the VPC that holds it
// ---------------------------------------------------------------------------

/// Inside ONE VPC an address is held once: a second interface of the same VPC asking for it is
/// refused, whichever subnet of that VPC it comes out of — and the refusal leaves the address
/// with the interface that holds it.
#[tokio::test]
async fn an_address_one_vpc_holds_is_taken_in_that_vpc() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "an address held twice in one VPC";
    let vpc = served(case, &router, "CreateVpc", &[p("CidrBlock", "10.50.0.0/16")]).await;
    let vpc_id = element(&vpc, "vpcId").expect("the created VPC reports an id");
    let mut subnets: Vec<String> = Vec::new();
    for subnet_cidr in ["10.50.1.0/24", "10.50.2.0/24"] {
        let body = served(
            case,
            &router,
            "CreateSubnet",
            &[p("VpcId", &vpc_id), p("CidrBlock", subnet_cidr)],
        )
        .await;
        subnets.push(element(&body, "subnetId").expect("the created subnet reports an id"));
    }

    // Rows: the address and the subnet of this VPC it is held in and asked for again from —
    // a VPC's subnets hold disjoint ranges, so an address is asked for from the subnet whose
    // range admits it, and the rows cover both subnets of the VPC.
    let rows = [
        ("10.50.1.10", 0usize),
        ("10.50.1.200", 0usize),
        ("10.50.2.10", 1usize),
    ];
    for (address, subnet) in rows {
        let case = format!("{address} held in subnet {subnet} of one VPC");
        let holder = interface_holding(&case, &router, &subnets[subnet], address).await;
        let (status, body) = invoke(
            &router,
            "CreateNetworkInterface",
            &[
                p("SubnetId", &subnets[subnet]),
                p("PrivateIpAddress", address),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for an address this VPC holds, got {status} with \
             body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_IP_ADDRESS_IN_USE,
            "case {case:?}: expected {INVALID_IP_ADDRESS_IN_USE}, got {code:?} in {body}"
        );
        let reported = read_back(&case, &router, &holder).await;
        assert_eq!(
            reported.as_deref(),
            Some(address),
            "case {case:?}: expected the holder {holder} to keep {address:?}, got {reported:?}"
        );
    }
}

/// An address its holder gives back is free in that VPC again, and taking it back leaves the
/// same address in the other VPC alone.
#[tokio::test]
async fn an_address_a_vpc_gives_back_is_free_in_that_vpc() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "an address given back";
    let address = "10.60.1.10";
    let (_, first_subnet) = network(case, &router, "10.60.0.0/16", "10.60.1.0/24").await;
    let (_, second_subnet) = network(case, &router, "10.60.0.0/16", "10.60.1.0/24").await;
    let in_first = interface_holding(case, &router, &first_subnet, address).await;
    let in_second = interface_holding(case, &router, &second_subnet, address).await;

    served(
        case,
        &router,
        "DeleteNetworkInterface",
        &[p("NetworkInterfaceId", &in_first)],
    )
    .await;

    // The first VPC can be given the address again, and the second VPC's interface is
    // untouched by either the delete or the second take.
    let again = interface_holding(case, &router, &first_subnet, address).await;
    assert_ne!(
        again, in_first,
        "case {case:?}: expected a new interface to hold the address, got {again}"
    );
    let reported = read_back(case, &router, &in_second).await;
    assert_eq!(
        reported.as_deref(),
        Some(address),
        "case {case:?}: expected the other VPC's interface to keep {address:?}, got {reported:?}"
    );
}

/// An address the SERVICE chooses comes out of the VPC the subnet belongs to: two VPCs with the
/// same subnet block are each given the same first free address, so neither VPC's choice is
/// bounded by what the other holds.
#[tokio::test]
async fn a_service_chosen_address_is_drawn_from_its_own_vpc() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "a service-chosen address in two VPCs";
    let mut chosen: Vec<String> = Vec::new();
    for which in ["the first VPC", "the second VPC"] {
        let case = format!("{case} ({which})");
        let (_, subnet_id) = network(&case, &router, "10.70.0.0/16", "10.70.1.0/24").await;
        let body = served(
            &case,
            &router,
            "CreateNetworkInterface",
            &[p("SubnetId", &subnet_id)],
        )
        .await;
        let address = element(&body, "privateIpAddress")
            .unwrap_or_else(|| panic!("case {case:?}: the created interface reports an address"));
        assert!(
            address.starts_with("10.70.1."),
            "case {case:?}: expected an address of the subnet's own block, got {address:?}"
        );
        chosen.push(address);
    }
    assert_eq!(
        chosen[0], chosen[1],
        "case {case:?}: expected each VPC to be given the same first free address of its own \
         subnet, got {chosen:?}"
    );
}
