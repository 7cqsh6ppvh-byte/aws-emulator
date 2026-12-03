// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the IPv4 PREFIXES `CreateNetworkInterface` delegates to the interface
//! it creates, driven over the wire the service actually speaks — `ec2Query`, through the
//! crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test is that AN IPv4 PREFIX DELEGATED TO A NETWORK INTERFACE IS A RANGE OF
//! THAT INTERFACE'S SUBNET, HELD WHILE THE INTERFACE EXISTS AND RELEASED BACK TO THE SUBNET
//! WHEN IT IS DELETED: the request either names the prefixes or says how many, each one is a
//! block of the one size AWS delegates lying inside the assignable part of the subnet's IPv4
//! CIDR block, nothing else in the VPC can be handed an address the prefix covers while the
//! interface holds it, what the create reported reads back through
//! `DescribeNetworkInterfaces`, and deleting the interface frees the whole range again.
//!
//! Each table row is a distinct input along what the rule generalises over — named prefixes
//! against a count of them, how many, which prefix of the subnet, and which way a prefix can
//! fail to be one the subnet may delegate — so no single call is the specification. The
//! prefixes the SERVICE chooses are asserted as properties (the published size, inside the
//! subnet, above its reserved addresses, distinct from everything already handed out) rather
//! than as fixed text: which free range it picks is its own choice.

use std::net::Ipv4Addr;

use super::create_network_interface_ipv6::{call, fixtures, member, ok};
use super::ec2_query::{element, elements, error_code, error_message};
use super::wire::{param, Param};

use ec2::state::{INTERFACE_IPV4_PREFIX_LENGTH, MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

/// The IPv4 block of the fixture subnet every row of this suite places its interfaces in —
/// the subnet [`super::create_network_interface_ipv6::fixtures`] creates without an IPv6
/// range, since a delegated IPv4 prefix comes out of the IPv4 block alone.
const SUBNET_IPV4_BLOCK: &str = "10.150.2.0/24";

/// The form fields of one `Ipv4Prefixes` entry. The member carries no `@ec2QueryName`, so
/// ec2Query spells it with its `@xmlName`: `Ipv4Prefix.N.Ipv4Prefix`.
fn named_prefix(index: usize, prefix: &str) -> Param {
    param(&format!("Ipv4Prefix.{index}.Ipv4Prefix"), prefix)
}

/// The number an IPv4 address text names — the test's own arithmetic, so what the service
/// chose is judged against the block rather than against the service's own helpers.
fn address_number(case: &str, value: &str) -> u32 {
    u32::from(
        value
            .parse::<Ipv4Addr>()
            .unwrap_or_else(|_| panic!("case {case:?}: {value:?} must be an IPv4 address")),
    )
}

/// The first and last address of `block`, as numbers, and its prefix length.
fn block_bounds(case: &str, block: &str) -> (u32, u32, u32) {
    let (address, prefix_length) = block
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: {block:?} must be a CIDR block"));
    let prefix_length: u32 = prefix_length
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: {block:?} must carry a prefix length"));
    let base = address_number(case, address);
    let size = 1u32 << (32 - prefix_length);
    (base, base + size - 1, prefix_length)
}

/// What one row asks for and how many prefixes the interface it creates must then hold.
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The members beside `SubnetId`.
    members: Vec<Param>,
    /// How many IPv4 prefixes the interface must hold.
    prefixes: usize,
    /// A prefix the request NAMED, which the interface must hold as named.
    named: Option<&'static str>,
}

/// THE RULE: the prefixes a create asks for come out of the subnet's own IPv4 block, are
/// recorded on the interface, read back through the describe, and hold every address they
/// cover while the interface exists.
#[tokio::test]
async fn an_interface_takes_its_ipv4_prefixes_out_of_its_subnets_range() {
    let fixtures = fixtures("the fixtures").await;
    let (block_first, block_last, _) = block_bounds("the subnet block", SUBNET_IPV4_BLOCK);
    // "AWS reserves five IP addresses in each subnet CIDR block" — the first four and the
    // last — so no prefix of the subnet may reach either end of it.
    let first_assignable = block_first + ec2::state::SUBNET_RESERVED_ADDRESSES - 1;

    let rows = vec![
        Row {
            case: "one prefix the service delegates",
            members: vec![param("Ipv4PrefixCount", "1")],
            prefixes: 1,
            named: None,
        },
        Row {
            case: "three prefixes the service delegates",
            members: vec![param("Ipv4PrefixCount", "3")],
            prefixes: 3,
            named: None,
        },
        Row {
            case: "one prefix the request names",
            members: vec![named_prefix(1, "10.150.2.128/28")],
            prefixes: 1,
            named: Some("10.150.2.128/28"),
        },
        Row {
            case: "two prefixes the request names",
            members: vec![
                named_prefix(1, "10.150.2.144/28"),
                named_prefix(2, "10.150.2.160/28"),
            ],
            prefixes: 2,
            named: Some("10.150.2.160/28"),
        },
        Row {
            case: "a prefix named with its host bits set",
            members: vec![named_prefix(1, "10.150.2.179/28")],
            prefixes: 1,
            named: Some("10.150.2.176/28"),
        },
        Row {
            case: "no prefix at all",
            members: Vec::new(),
            prefixes: 0,
            named: None,
        },
    ];

    // Every prefix this suite has handed out, so no two interfaces of the account are given
    // overlapping ranges.
    let mut handed_out: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let mut params = vec![param("SubnetId", &fixtures.ipv4_only_subnet)];
        params.extend(row.members.clone());
        let created = ok(case, &fixtures.router, "CreateNetworkInterface", &params).await;
        let network_interface_id = member(case, &created, "networkInterfaceId");

        for body in [
            created.clone(),
            described(case, &fixtures.router, &network_interface_id).await,
        ] {
            let prefixes = elements(&body, "ipv4Prefix");
            assert_eq!(
                prefixes.len(),
                row.prefixes,
                "case {case:?}: expected {} IPv4 prefixes, got {prefixes:?} from {body}",
                row.prefixes
            );
            for prefix in &prefixes {
                let (first, last, prefix_length) = block_bounds(case, prefix);
                assert_eq!(
                    prefix_length,
                    u32::from(INTERFACE_IPV4_PREFIX_LENGTH),
                    "case {case:?}: a delegated IPv4 prefix is a \
                     /{INTERFACE_IPV4_PREFIX_LENGTH} block, got {prefix:?}"
                );
                assert!(
                    first >= first_assignable && last < block_last,
                    "case {case:?}: expected the prefix {prefix:?} inside the assignable part \
                     of {SUBNET_IPV4_BLOCK}, got {first}..={last}"
                );
            }
            if let Some(named) = row.named {
                assert!(
                    prefixes.iter().any(|prefix| prefix == named),
                    "case {case:?}: expected the named prefix {named:?} among {prefixes:?}"
                );
            }
        }

        for prefix in elements(&created, "ipv4Prefix") {
            assert!(
                !handed_out.contains(&prefix),
                "case {case:?}: {prefix:?} was already handed out: {handed_out:?}"
            );
            handed_out.push(prefix);
        }
    }
    assert!(
        handed_out.len() >= 7,
        "the rows above must have delegated prefixes to assert on, got {handed_out:?}"
    );

    // A prefix an interface HOLDS holds every address it covers: nothing else in the VPC can
    // be given one of them, which is what makes the delegation real rather than a reported
    // string.
    let held = handed_out
        .first()
        .cloned()
        .expect("the rows above delegated at least one prefix");
    let (first, _, _) = block_bounds("the held prefix", &held);
    let inside = Ipv4Addr::from(first + 1).to_string();
    let (status, body) = call(
        &fixtures.router,
        "CreateNetworkInterface",
        &[
            param("SubnetId", &fixtures.ipv4_only_subnet),
            param("PrivateIpAddress", &inside),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "an address inside a delegated prefix is already held, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body).as_str(),
        "InvalidIPAddress.InUse",
        "expected the in-use code for {inside} inside {held}, got {body}"
    );
}

/// THE SECOND HALF OF THE RULE: deleting the interface releases the whole prefix back to the
/// subnet, so the same range can be delegated again — and while it is held, a second
/// interface cannot have it.
#[tokio::test]
async fn deleting_the_interface_releases_its_prefixes_to_the_subnet() {
    let fixtures = fixtures("the fixtures").await;

    // (case, the prefix the row asks for by name or `None` for a counted one)
    let rows: Vec<(&str, Option<&str>)> = vec![
        ("a prefix the request names", Some("10.150.2.192/28")),
        ("another prefix the request names", Some("10.150.2.208/28")),
        ("a prefix the service chooses", None),
    ];

    for (case, named) in rows {
        let mut params = vec![param("SubnetId", &fixtures.ipv4_only_subnet)];
        match named {
            Some(prefix) => params.push(named_prefix(1, prefix)),
            None => params.push(param("Ipv4PrefixCount", "1")),
        }
        let created = ok(case, &fixtures.router, "CreateNetworkInterface", &params).await;
        let network_interface_id = member(case, &created, "networkInterfaceId");
        let prefix = member(case, &created, "ipv4Prefix");
        if let Some(named) = named {
            assert_eq!(
                prefix, named,
                "case {case:?}: expected the named prefix, got {prefix:?}"
            );
        }

        // While the interface holds it, another interface cannot be delegated the same range.
        let (status, body) = call(
            &fixtures.router,
            "CreateNetworkInterface",
            &[
                param("SubnetId", &fixtures.ipv4_only_subnet),
                named_prefix(1, &prefix),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the second delegation of {prefix} to be refused, got \
             {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            "InvalidParameterValue",
            "case {case:?}: expected InvalidParameterValue, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "The prefix {prefix} in subnet {subnet} overlaps with assigned prefixes.",
                subnet = fixtures.ipv4_only_subnet,
            ),
            "case {case:?}: expected the sentence EC2 words for an overlapping prefix, got \
             {body}"
        );

        // The delete hands the whole range back, so the very same prefix can be delegated
        // again afterwards — to a new interface, which is what "released on delete" means.
        ok(
            case,
            &fixtures.router,
            "DeleteNetworkInterface",
            &[param("NetworkInterfaceId", &network_interface_id)],
        )
        .await;
        let again = ok(
            case,
            &fixtures.router,
            "CreateNetworkInterface",
            &[
                param("SubnetId", &fixtures.ipv4_only_subnet),
                named_prefix(1, &prefix),
            ],
        )
        .await;
        assert_eq!(
            member(case, &again, "ipv4Prefix"),
            prefix,
            "case {case:?}: the released prefix must be delegable again, got {again}"
        );
        // And an address of the released range is assignable again too: the release is of the
        // whole prefix, not of the one record that named it.
        let reused = member(case, &again, "networkInterfaceId");
        ok(
            case,
            &fixtures.router,
            "DeleteNetworkInterface",
            &[param("NetworkInterfaceId", &reused)],
        )
        .await;
        let (first, _, _) = block_bounds(case, &prefix);
        let inside = Ipv4Addr::from(first + 2).to_string();
        let addressed = ok(
            case,
            &fixtures.router,
            "CreateNetworkInterface",
            &[
                param("SubnetId", &fixtures.ipv4_only_subnet),
                param("PrivateIpAddress", &inside),
            ],
        )
        .await;
        assert_eq!(
            element(&addressed, "privateIpAddress").as_deref(),
            Some(inside.as_str()),
            "case {case:?}: an address of the released prefix must be assignable again, got \
             {addressed}"
        );
        let addressed_id = member(case, &addressed, "networkInterfaceId");
        ok(
            case,
            &fixtures.router,
            "DeleteNetworkInterface",
            &[param("NetworkInterfaceId", &addressed_id)],
        )
        .await;
    }
}

/// The combination rules the two prefix members carry, and the rules the subnet's own block
/// imposes on a prefix: each refused with the code that says why, with nothing created.
#[tokio::test]
async fn a_prefix_request_the_subnet_or_the_members_cannot_serve_is_refused() {
    let fixtures = fixtures("the fixtures").await;

    // (case, the members beside SubnetId, the code the refusal carries)
    let rows: Vec<(&str, Vec<Param>, &str)> = vec![
        (
            "named prefixes beside a count of them",
            vec![
                named_prefix(1, "10.150.2.16/28"),
                param("Ipv4PrefixCount", "1"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a prefix beside private addresses the request names",
            vec![
                named_prefix(1, "10.150.2.16/28"),
                param("PrivateIpAddresses.1.PrivateIpAddress", "10.150.2.5"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a prefix beside a count of private addresses",
            vec![
                param("Ipv4PrefixCount", "1"),
                param("SecondaryPrivateIpAddressCount", "2"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a prefix on an interface type that carries no addresses",
            vec![
                param("InterfaceType", "efa-only"),
                param("Ipv4PrefixCount", "1"),
            ],
            "InvalidParameterCombination",
        ),
        (
            "a prefix count below zero",
            vec![param("Ipv4PrefixCount", "-1")],
            "InvalidParameterValue",
        ),
        (
            "more prefixes than one interface holds",
            vec![param(
                "Ipv4PrefixCount",
                &(MAX_PRIVATE_IPS_PER_NETWORK_INTERFACE + 1).to_string(),
            )],
            "InvalidParameterValue",
        ),
        (
            "a prefix of another size",
            vec![named_prefix(1, "10.150.2.64/27")],
            "InvalidParameterValue",
        ),
        (
            "a prefix of the whole subnet",
            vec![named_prefix(1, SUBNET_IPV4_BLOCK)],
            "InvalidParameterValue",
        ),
        (
            "a value that is no CIDR block",
            vec![named_prefix(1, "10.150.2.64")],
            "InvalidParameterValue",
        ),
        (
            "a value that is no address at all",
            vec![named_prefix(1, "not-a-prefix/28")],
            "InvalidParameterValue",
        ),
        (
            "a prefix outside the subnet's block",
            vec![named_prefix(1, "10.150.9.16/28")],
            "InvalidParameterValue",
        ),
        (
            "a prefix covering the addresses the subnet reserves",
            vec![named_prefix(1, "10.150.2.0/28")],
            "InvalidParameterValue",
        ),
        (
            "a prefix covering the subnet's last address",
            vec![named_prefix(1, "10.150.2.240/28")],
            "InvalidParameterValue",
        ),
        (
            "one prefix named twice",
            vec![
                named_prefix(1, "10.150.2.32/28"),
                named_prefix(2, "10.150.2.32/28"),
            ],
            "InvalidParameterValue",
        ),
        (
            "a prefix count no subnet of this size can serve",
            vec![param("Ipv4PrefixCount", "15")],
            "InsufficientFreeAddressesInSubnet",
        ),
    ];

    let before = described_ids(&fixtures.router).await;
    for (case, members, expected) in rows {
        let mut params = vec![param("SubnetId", &fixtures.ipv4_only_subnet)];
        params.extend(members);
        let (status, body) = call(&fixtures.router, "CreateNetworkInterface", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            expected,
            "case {case:?}: expected the code {expected:?}, got {body}"
        );
    }
    let after = described_ids(&fixtures.router).await;
    assert_eq!(
        after, before,
        "the refused requests must have created no interface"
    );
}

/// The body `DescribeNetworkInterfaces` answers for the one interface `network_interface_id`
/// names.
async fn described(case: &str, router: &MultiServiceRouter, network_interface_id: &str) -> String {
    ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &[param("NetworkInterfaceId.1", network_interface_id)],
    )
    .await
}

/// Every network interface id the account holds, as the describe reports them.
async fn described_ids(router: &MultiServiceRouter) -> Vec<String> {
    let body = ok(
        "the interfaces the account holds",
        router,
        "DescribeNetworkInterfaces",
        &[],
    )
    .await;
    elements(&body, "networkInterfaceId")
}
