// SPDX-License-Identifier: CC0-1.0

//! An address a `SubnetMapping` pins belongs to the SUBNET it pins it in.
//!
//! A load balancer's node in a subnet is reached at an address of that subnet, so the
//! private IPv4 address `PrivateIPv4Address` pins there has to lie inside that subnet's own
//! range: `CreateLoadBalancer` refuses one outside it with `ValidationError` (HTTP 400) and
//! creates nothing, and `SetSubnets` refuses it and leaves the load balancer where it was.
//!
//! Which range a subnet holds is EC2's to say, so the rule is driven with both services on
//! one engine, here beside `elbv2_subnet_vpc_membership.rs` (whose request plumbing this
//! suite reuses) rather than in the ELBv2 crate, where the rule itself is tabled over what
//! EC2 reports (`tests/all/mapped_address_in_subnet_range.rs`).
//!
//! The rows vary what the rule generalises over: where in the subnet's range the address
//! sits (inside it, its first and last address, one either side of them, and another private
//! range entirely) and which of two mappings carries it.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_network_resolution::{ec2_ok, elbv2, Answer, BOOT_STACK_SIZE};
use crate::query_wire::{element, elements};

/// The awsQuery code this service answers an input it cannot accept with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence an address outside its subnet's range is refused with: fixed text naming the
/// address family and the address the request carried.
fn refusal(address: &str) -> String {
    format!("IPv4 address {address} does not belong to the cidr block associated with the subnet")
}

/// Drive one request whose parameters are owned strings.
fn call(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    action: &str,
    params: &[(String, String)],
) -> Answer {
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    elbv2(router, runtime, action, &borrowed)
}

/// The private addresses `DescribeLoadBalancers` reports for the load balancer `arn` names.
fn pinned_addresses(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    arn: &str,
) -> Vec<String> {
    let read = elbv2(
        router,
        runtime,
        "DescribeLoadBalancers",
        &[("LoadBalancerArns.member.1", arn)],
    );
    assert_eq!(
        read.status, 200,
        "the load balancer must be readable back, got {read:?}"
    );
    let mut addresses = elements(&read.text, "PrivateIPv4Address");
    addresses.sort();
    addresses
}

/// One row of the table: the case, the address the mapping pins, and whether it is accepted.
struct Row {
    case: &'static str,
    address: &'static str,
    accepted: bool,
}

/// Every row, judged against a subnet whose range is `10.106.1.0/24`: its first and last
/// addresses belong to it, and the addresses either side of them do not.
const ROWS: &[Row] = &[
    Row {
        case: "an address inside the subnet's range",
        address: "10.106.1.10",
        accepted: true,
    },
    Row {
        case: "the first address of the range",
        address: "10.106.1.0",
        accepted: true,
    },
    Row {
        case: "the last address of the range",
        address: "10.106.1.255",
        accepted: true,
    },
    Row {
        case: "one address below the range",
        address: "10.106.0.255",
        accepted: false,
    },
    Row {
        case: "one address above the range",
        address: "10.106.2.0",
        accepted: false,
    },
    Row {
        case: "an address of another private range entirely",
        address: "192.168.77.10",
        accepted: false,
    },
];

#[test]
fn an_address_pinned_outside_its_subnet_is_refused() {
    std::thread::Builder::new()
        .name("elbv2-mapped-address-in-subnet-range".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                // The IO and TIME drivers, as the sibling suites enable them: a service this
                // router mounts may use either on a background task of the request it
                // served, and a runtime without those drivers panics inside tokio when it
                // does.
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // The network every row runs against, created through EC2 itself so every id and
            // every range below is one EC2 holds.
            let vpc = element(
                &ec2_ok(
                    &router,
                    &runtime,
                    "CreateVpc",
                    &[("CidrBlock", "10.106.0.0/16")],
                ),
                "vpcId",
            );
            let first = element(
                &ec2_ok(
                    &router,
                    &runtime,
                    "CreateSubnet",
                    &[
                        ("VpcId", vpc.as_str()),
                        ("CidrBlock", "10.106.1.0/24"),
                        ("AvailabilityZone", "us-west-2a"),
                    ],
                ),
                "subnetId",
            );
            let second = element(
                &ec2_ok(
                    &router,
                    &runtime,
                    "CreateSubnet",
                    &[
                        ("VpcId", vpc.as_str()),
                        ("CidrBlock", "10.106.2.0/24"),
                        ("AvailabilityZone", "us-west-2b"),
                    ],
                ),
                "subnetId",
            );

            // -----------------------------------------------------------------
            // A create pinning an address outside the subnet creates nothing.
            // -----------------------------------------------------------------
            for (index, row) in ROWS.iter().enumerate() {
                let name = format!("pinned-create-{index}");
                let params = vec![
                    ("Name".to_string(), name.clone()),
                    ("Type".to_string(), "network".to_string()),
                    ("Scheme".to_string(), "internal".to_string()),
                    (
                        "SubnetMappings.member.1.SubnetId".to_string(),
                        first.clone(),
                    ),
                    (
                        "SubnetMappings.member.1.PrivateIPv4Address".to_string(),
                        row.address.to_string(),
                    ),
                ];
                let answer = call(&router, &runtime, "CreateLoadBalancer", &params);
                if row.accepted {
                    assert_eq!(
                        answer.status, 200,
                        "case {:?}: expected the create to be accepted, got {answer:?}",
                        row.case
                    );
                } else {
                    assert_eq!(
                        (answer.status, answer.code(), answer.message()),
                        (400, VALIDATION_ERROR.to_string(), refusal(row.address)),
                        "case {:?}: expected 400 {VALIDATION_ERROR} {:?}, got {answer:?}",
                        row.case,
                        refusal(row.address)
                    );
                    // A refused create stores nothing: the name is still free.
                    let read = elbv2(
                        &router,
                        &runtime,
                        "DescribeLoadBalancers",
                        &[("Names.member.1", name.as_str())],
                    );
                    assert_eq!(
                        (read.status, read.code()),
                        (400, "LoadBalancerNotFound".to_string()),
                        "case {:?}: a refused create must store no load balancer, got {read:?}",
                        row.case
                    );
                }
            }

            // -----------------------------------------------------------------
            // Nor does a replacement pin an address the new subnet does not hold.
            // -----------------------------------------------------------------
            let created = call(
                &router,
                &runtime,
                "CreateLoadBalancer",
                &[
                    ("Name".to_string(), "pinned-replaced".to_string()),
                    ("Type".to_string(), "network".to_string()),
                    ("Scheme".to_string(), "internal".to_string()),
                    (
                        "SubnetMappings.member.1.SubnetId".to_string(),
                        first.clone(),
                    ),
                    (
                        "SubnetMappings.member.1.PrivateIPv4Address".to_string(),
                        "10.106.1.20".to_string(),
                    ),
                ],
            );
            assert_eq!(
                created.status, 200,
                "setup: the load balancer must be created, got {created:?}"
            );
            let arn = element(&created.text, "LoadBalancerArn");

            // The second mapping pins an address of the FIRST subnet's range in the SECOND
            // subnet, so the address is the only thing wrong with the placement.
            let before = pinned_addresses(&router, &runtime, &arn);
            let replaced = call(
                &router,
                &runtime,
                "SetSubnets",
                &[
                    ("LoadBalancerArn".to_string(), arn.clone()),
                    (
                        "SubnetMappings.member.1.SubnetId".to_string(),
                        first.clone(),
                    ),
                    (
                        "SubnetMappings.member.1.PrivateIPv4Address".to_string(),
                        "10.106.1.21".to_string(),
                    ),
                    (
                        "SubnetMappings.member.2.SubnetId".to_string(),
                        second.clone(),
                    ),
                    (
                        "SubnetMappings.member.2.PrivateIPv4Address".to_string(),
                        "10.106.1.22".to_string(),
                    ),
                ],
            );
            assert_eq!(
                (replaced.status, replaced.code(), replaced.message()),
                (
                    400,
                    VALIDATION_ERROR.to_string(),
                    refusal("10.106.1.22")
                ),
                "case a replacement pinning an address of another subnet: expected 400 \
                 {VALIDATION_ERROR}, got {replaced:?}"
            );
            let after = pinned_addresses(&router, &runtime, &arn);
            assert_eq!(
                after, before,
                "case a replacement pinning an address of another subnet: expected the load \
                 balancer to keep {before:?}, got {after:?}"
            );

            // And the same replacement with each address inside its own subnet is served.
            let served = call(
                &router,
                &runtime,
                "SetSubnets",
                &[
                    ("LoadBalancerArn".to_string(), arn.clone()),
                    (
                        "SubnetMappings.member.1.SubnetId".to_string(),
                        first.clone(),
                    ),
                    (
                        "SubnetMappings.member.1.PrivateIPv4Address".to_string(),
                        "10.106.1.21".to_string(),
                    ),
                    (
                        "SubnetMappings.member.2.SubnetId".to_string(),
                        second.clone(),
                    ),
                    (
                        "SubnetMappings.member.2.PrivateIPv4Address".to_string(),
                        "10.106.2.22".to_string(),
                    ),
                ],
            );
            assert_eq!(
                served.status, 200,
                "case a replacement inside both subnets: expected it to be accepted, got \
                 {served:?}"
            );
            let after = pinned_addresses(&router, &runtime, &arn);
            assert_eq!(
                after,
                vec!["10.106.1.21".to_string(), "10.106.2.22".to_string()],
                "case a replacement inside both subnets: expected the pinned addresses to be \
                 stored, got {after:?}"
            );
        })
        .expect("the suite thread starts")
        .join()
        .expect("the suite thread completes");
}
