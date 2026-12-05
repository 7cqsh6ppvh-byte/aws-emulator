// SPDX-License-Identifier: CC0-1.0

//! An address a `SubnetMapping` pins belongs to the SUBNET it pins it in.
//!
//! A load balancer's node in a subnet is reached at an address of that subnet, so the private
//! IPv4 address `PrivateIPv4Address` pins there and the IPv6 address `IPv6Address` pins there
//! have to lie inside that subnet's own range of the matching family: `CreateLoadBalancer`
//! and `SetSubnets` refuse an address outside it with `ValidationError` (HTTP 400) and
//! persist nothing.
//!
//! Which ranges a subnet holds is EC2's to say, so this suite drives the two halves this
//! crate owns:
//!
//! * THE RULE ITSELF, tabled directly over what EC2 reports — the address family, where in
//!   the range the address sits (its first and last address, one below and one above them),
//!   which mapping of several carries it, a subnet EC2 reported no range of that family for,
//!   a value that is no address at all, and no EC2 to ask.
//! * THE WIRE PATH with no EC2 mounted, where nothing is known about the subnets and so
//!   nothing is refused on them: the create is served, because a refusal is grounded in what
//!   EC2 reported rather than assumed from silence.
//!
//! The whole rule end to end — a VPC and its subnets created through EC2, then a placement
//! pinning an address inside and outside one of them — needs both services on one engine and
//! is tabled in `core/router/tests/all/elbv2_mapped_address_in_subnet_range.rs`.
//!
//! The wire harness (`emulator`, `call`, `action`, `p`) comes from `provisioning_loop`;
//! nothing here restates it.

use crate::provisioning_loop::{action, call, emulator, p};
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::ops::types::SubnetMapping;
use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::{
    check_mapped_addresses, network::SubnetFacts,
};

/// One subnet as EC2 reports it, reduced to what this rule reads off it: its id and the
/// ranges it holds.
fn subnet(subnet_id: &str, cidrs: &[&str]) -> SubnetFacts {
    SubnetFacts {
        subnet_id: subnet_id.to_string(),
        vpc_id: None,
        availability_zone: None,
        cidrs: cidrs
            .iter()
            .map(|cidr| cidr.parse().expect("a CIDR block"))
            .collect(),
    }
}

/// A mapping pinning `private` and `ipv6` in the subnet `subnet_id`.
fn mapping(subnet_id: Option<&str>, private: Option<&str>, ipv6: Option<&str>) -> SubnetMapping {
    SubnetMapping {
        subnet_id: subnet_id.map(str::to_string),
        private_i_pv4_address: private.map(str::to_string),
        i_pv6_address: ipv6.map(str::to_string),
        ..SubnetMapping::default()
    }
}

/// A mapping pinning one private IPv4 address.
fn pins_private(subnet_id: &str, address: &str) -> SubnetMapping {
    mapping(Some(subnet_id), Some(address), None)
}

/// The sentence an address outside its subnet's range is refused with, spelled out here
/// rather than imported so a wrong constant in the implementation cannot make this suite
/// pass.
fn refusal(family: &str, address: &str) -> String {
    format!("{family} address {address} does not belong to the cidr block associated with the subnet")
}

/// One row of the rule table: the case, the subnets EC2 reported (`None` for no EC2 to ask),
/// the mappings the request carried, and the refusal they must earn, if any.
type Row = (
    &'static str,
    Option<Vec<SubnetFacts>>,
    Vec<SubnetMapping>,
    Option<String>,
);

#[test]
fn a_pinned_address_belongs_to_its_subnet() {
    // The one subnet every IPv4 row is judged against: a /24, so its first and last
    // addresses are 10.70.1.0 and 10.70.1.255 and the addresses either side of them belong
    // to another range.
    let ipv4 = || vec![subnet("subnet-aaaa0001", &["10.70.1.0/24"])];
    let dual = || {
        vec![subnet(
            "subnet-aaaa0002",
            &["10.70.2.0/24", "2600:1f13:0:2::/64"],
        )]
    };

    let rows: Vec<Row> = vec![
        (
            "an address inside the subnet's range",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "10.70.1.10")],
            None,
        ),
        (
            "the first address of the range",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "10.70.1.0")],
            None,
        ),
        (
            "the last address of the range",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "10.70.1.255")],
            None,
        ),
        (
            "one address below the range",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "10.70.0.255")],
            Some(refusal("IPv4", "10.70.0.255")),
        ),
        (
            "one address above the range",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "10.70.2.0")],
            Some(refusal("IPv4", "10.70.2.0")),
        ),
        (
            "an address of another private range entirely",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "192.168.77.10")],
            Some(refusal("IPv4", "192.168.77.10")),
        ),
        (
            "the second of two mappings pinning an address outside its subnet",
            Some(vec![
                subnet("subnet-aaaa0001", &["10.70.1.0/24"]),
                subnet("subnet-aaaa0002", &["10.70.2.0/24"]),
            ]),
            vec![
                pins_private("subnet-aaaa0001", "10.70.1.9"),
                pins_private("subnet-aaaa0002", "10.70.1.9"),
            ],
            Some(refusal("IPv4", "10.70.1.9")),
        ),
        (
            "an IPv6 address inside the subnet's IPv6 range",
            Some(dual()),
            vec![mapping(
                Some("subnet-aaaa0002"),
                None,
                Some("2600:1f13:0:2::a"),
            )],
            None,
        ),
        (
            "an IPv6 address outside the subnet's IPv6 range",
            Some(dual()),
            vec![mapping(
                Some("subnet-aaaa0002"),
                None,
                Some("2600:1f13:0:3::a"),
            )],
            Some(refusal("IPv6", "2600:1f13:0:3::a")),
        ),
        (
            "an IPv4 address judged against a subnet that also holds an IPv6 range",
            Some(dual()),
            vec![pins_private("subnet-aaaa0002", "10.70.3.4")],
            Some(refusal("IPv4", "10.70.3.4")),
        ),
        (
            "an IPv6 address on a subnet EC2 reported no IPv6 range for",
            Some(ipv4()),
            vec![mapping(
                Some("subnet-aaaa0001"),
                None,
                Some("2600:1f13:0:9::a"),
            )],
            None,
        ),
        (
            "a subnet EC2 reported no range at all for",
            Some(vec![subnet("subnet-aaaa0001", &[])]),
            vec![pins_private("subnet-aaaa0001", "192.168.77.10")],
            None,
        ),
        (
            "a mapping naming a subnet EC2 was not asked about",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0009", "192.168.77.10")],
            None,
        ),
        (
            "a mapping that pins no address",
            Some(ipv4()),
            vec![mapping(Some("subnet-aaaa0001"), None, None)],
            None,
        ),
        (
            "a mapping that names no subnet",
            Some(ipv4()),
            vec![mapping(None, Some("192.168.77.10"), None)],
            None,
        ),
        (
            "a value that is no address at all",
            Some(ipv4()),
            vec![pins_private("subnet-aaaa0001", "not-an-address")],
            None,
        ),
        (
            "no EC2 to ask",
            None,
            vec![pins_private("subnet-aaaa0001", "192.168.77.10")],
            None,
        ),
        ("no mapping at all", Some(ipv4()), Vec::new(), None),
    ];

    for (case, resolved, mappings, expected) in rows {
        let got = check_mapped_addresses(&mappings, resolved.as_deref());
        assert_eq!(
            got,
            expected.clone().map_or(Ok(()), Err),
            "case {case:?}: expected {expected:?}, got {got:?}"
        );
    }
}

#[tokio::test]
async fn nothing_is_refused_on_subnets_there_is_no_ec2_to_ask_about() {
    let (router, _engine) = emulator();

    // With no EC2 mounted nothing is known about the subnet's ranges, so the create is
    // served and the load balancer carries the address the request pinned.
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", "pinned-no-ec2"));
    form.push(p("Type", "network"));
    form.push(p("Scheme", "internal"));
    form.push(p("SubnetMappings.member.1.SubnetId", "subnet-11111111"));
    form.push(p(
        "SubnetMappings.member.1.PrivateIPv4Address",
        "192.168.77.10",
    ));
    let reply = call(&router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case no EC2 to ask: expected the create to be served, got {} body {}",
        reply.status, reply.body
    );
}
