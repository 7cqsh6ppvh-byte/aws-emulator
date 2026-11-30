// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the path a client walks to explain an unreachable port: from a subnet
//! to the network ACL it is associated with, and from that ACL to the rule that denies the
//! traffic. Driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol"). ec2Query is selected by the `ec2` signing name
//! in the request's SigV4 credential scope, so every call here carries one.
//!
//! The rule under test: `DescribeNetworkAcls` reports, in a network ACL's `entrySet`, EVERY
//! rule that ACL holds — each carrying the rule number, action, direction, protocol, range and
//! port range it was written with — so a reader selecting entries by direction, action and port
//! range reads back exactly the rules that were written with those members, and an ACL whose
//! inbound rules deny a port is therefore distinguishable from one whose inbound rules allow
//! it.
//!
//! Each row builds its own estate — a VPC, a subnet, a network ACL the subnet is associated
//! with instead of the one its VPC came with, and a set of rules — and then asks that estate
//! the question a client asks: which inbound rule numbers deny traffic to a port. The rows
//! differ along everything the rule generalises over: the rule number (including each published
//! bound of the range a caller may write), the direction, the action, the protocol, the address
//! family, the port asked about (including each published bound of a port), the width of the
//! range a rule names, and how many rules answer at once — so no single recorded request is the
//! specification.
//!
//! What a write of one rule stores and what each operation on an ACL's entries refuses is
//! covered by [`super::network_acl_entries`]; the order and member presence of a reported entry
//! by [`super::network_acl_entry_set_projection`]; the filters, id lists and pages of the
//! describe by [`super::describe_network_acls`]. This suite asserts only that the SELECTION a
//! client makes over a reported entry set finds the rules the estate was built with.

use ec2::state::{
    ALL_IPV4_ADDRESSES, ALL_IP_PROTOCOLS, MAX_PORT, NETWORK_ACL_ENTRY_RULE_NUMBERS,
    NETWORK_ACL_PROTOCOL_ICMP, NETWORK_ACL_PROTOCOL_TCP, NETWORK_ACL_PROTOCOL_UDP,
    RULE_ACTION_ALLOW, RULE_ACTION_DENY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::describe_network_acls::{create_acl, create_subnet, create_vpc, replace_association};
use super::ec2_query::{filters, indexed};
use super::network_acl_entries::{
    acl_body, create_entry, entry_params, expected_entry, reported_entries, EntryCase,
    ReportedEntry,
};

/// The Region every call here is signed for. A network ACL carries no Region member, and the
/// default VPC a fresh account already has is seeded for the emulator's default Region.
const REGION: &str = "us-east-1";

/// The protocol numbers the rules below are written with, spelled as a request sends them:
/// "the protocol number" (`CreateNetworkAclEntryRequest$Protocol`), so each is the IANA number
/// the crate names for that protocol — asserted against those constants by
/// [`the_protocol_spellings_are_the_numbers_the_crate_names`], so this table cannot drift from
/// them.
const TCP: &str = "6";
const UDP: &str = "17";
const ICMP: &str = "1";

/// The IPv6 range a rule of the other address family is written over: every IPv6 address, which
/// is already in the canonical form `CidrBlock`'s doc describes, so it reads back as written.
const ALL_IPV6_ADDRESSES: &str = "::/0";

/// The spellings above are the protocol numbers the crate names, so a row naming TCP is a row
/// about protocol 6 and not about a string that happens to look like one.
#[test]
fn the_protocol_spellings_are_the_numbers_the_crate_names() {
    for (case, spelled, number) in [
        ("TCP", TCP, NETWORK_ACL_PROTOCOL_TCP),
        ("UDP", UDP, NETWORK_ACL_PROTOCOL_UDP),
        ("ICMP", ICMP, NETWORK_ACL_PROTOCOL_ICMP),
    ] {
        assert_eq!(
            spelled,
            number.to_string(),
            "case {case:?}: expected the spelling of protocol {number}, got {spelled:?}"
        );
    }
}

/// One IPv4 rule of a row's ACL, over `protocol` with whatever that protocol needs beside the
/// range: the port range of a TCP or UDP rule, the type and code of an ICMP one, and neither
/// for a rule over every protocol.
fn rule(
    case: &'static str,
    rule_number: i32,
    egress: bool,
    rule_action: &'static str,
    protocol: &'static str,
    port_range: Option<(i32, i32)>,
    icmp_type_code: Option<(i32, i32)>,
) -> EntryCase {
    EntryCase {
        case,
        rule_number,
        egress,
        rule_action,
        protocol,
        requested_cidr: ALL_IPV4_ADDRESSES,
        ipv6: false,
        reported_cidr: ALL_IPV4_ADDRESSES,
        port_range,
        icmp_type_code,
    }
}

/// One TCP or UDP rule over every IPv6 address instead of every IPv4 one — the same rule in the
/// other address family.
fn ipv6_rule(
    case: &'static str,
    rule_number: i32,
    egress: bool,
    rule_action: &'static str,
    protocol: &'static str,
    port_range: (i32, i32),
) -> EntryCase {
    EntryCase {
        case,
        rule_number,
        egress,
        rule_action,
        protocol,
        requested_cidr: ALL_IPV6_ADDRESSES,
        ipv6: true,
        reported_cidr: ALL_IPV6_ADDRESSES,
        port_range: Some(port_range),
        icmp_type_code: None,
    }
}

/// One row of the table: an estate, the rules written onto its ACL, and the questions a client
/// asks of it — each a port, paired with the inbound rule numbers that must be reported as
/// denying it.
struct Journey {
    case: &'static str,
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
    rules: Vec<EntryCase>,
    asks: Vec<(i32, Vec<i32>)>,
}

/// The table: one estate per kind of rule set a client has to read an answer out of.
fn journeys() -> Vec<Journey> {
    let first_rule_number = *NETWORK_ACL_ENTRY_RULE_NUMBERS.start();
    let last_rule_number = *NETWORK_ACL_ENTRY_RULE_NUMBERS.end();
    vec![
        // One inbound deny among rules that allow everything else: the answer is that one rule
        // number, at a rule number far from any bound.
        Journey {
            case: "one inbound deny on ssh, among allows",
            vpc_cidr: "10.70.0.0/16",
            subnet_cidr: "10.70.1.0/24",
            rules: vec![
                rule("the ssh deny", 50, false, RULE_ACTION_DENY, TCP, Some((22, 22)), None),
                rule(
                    "everything else inbound",
                    100,
                    false,
                    RULE_ACTION_ALLOW,
                    ALL_IP_PROTOCOLS,
                    None,
                    None,
                ),
                rule(
                    "everything outbound",
                    100,
                    true,
                    RULE_ACTION_ALLOW,
                    ALL_IP_PROTOCOLS,
                    None,
                    None,
                ),
            ],
            asks: vec![(22, vec![50]), (3389, vec![])],
        },
        // The same rule number in each direction, an allow on the same port, a deny on another
        // port and a deny whose protocol has no ports at all: exactly one of them answers.
        Journey {
            case: "an inbound deny among rules that differ in one member each",
            vpc_cidr: "10.71.0.0/16",
            subnet_cidr: "10.71.1.0/24",
            rules: vec![
                rule("the allow on the same port", 90, false, RULE_ACTION_ALLOW, TCP, Some((3389, 3389)), None),
                rule("the inbound deny", 100, false, RULE_ACTION_DENY, TCP, Some((3389, 3389)), None),
                rule("the same number outbound", 100, true, RULE_ACTION_DENY, TCP, Some((3389, 3389)), None),
                rule("a deny on another port", 110, false, RULE_ACTION_DENY, UDP, Some((53, 53)), None),
                rule("a deny with no ports", 120, false, RULE_ACTION_DENY, ICMP, None, Some((8, -1))),
            ],
            asks: vec![(3389, vec![100]), (53, vec![110]), (22, vec![])],
        },
        // Two inbound denies on one port, at each published bound of the rule-number range a
        // caller may write ("Positive integer from 1 to 32766", `$RuleNumber`): both answer, in
        // ascending order.
        Journey {
            case: "two inbound denies at the published bounds of the rule-number range",
            vpc_cidr: "10.72.0.0/16",
            subnet_cidr: "10.72.1.0/24",
            rules: vec![
                rule("the first rule number", first_rule_number, false, RULE_ACTION_DENY, UDP, Some((53, 53)), None),
                rule("the last rule number", last_rule_number, false, RULE_ACTION_DENY, UDP, Some((53, 53)), None),
            ],
            asks: vec![(53, vec![first_rule_number, last_rule_number])],
        },
        // A rule's port range is reported as it was written, so the rule a client finds by the
        // range's FIRST port is the rule that names that port first, whatever span it covers.
        Journey {
            case: "denies over spans of ports",
            vpc_cidr: "10.73.0.0/16",
            subnet_cidr: "10.73.1.0/24",
            rules: vec![
                rule("a span ending at ssh", 200, false, RULE_ACTION_DENY, TCP, Some((20, 22)), None),
                rule("a span starting at ssh", 210, false, RULE_ACTION_DENY, TCP, Some((22, 1024)), None),
            ],
            asks: vec![(20, vec![200]), (22, vec![210]), (1024, vec![])],
        },
        // Each published bound of a port ("A port is between 0 and 65535"): a rule on either is
        // reported and found like any other.
        Journey {
            case: "denies on each published bound of a port",
            vpc_cidr: "10.74.0.0/16",
            subnet_cidr: "10.74.1.0/24",
            rules: vec![
                rule("the lowest port", 300, false, RULE_ACTION_DENY, TCP, Some((0, 0)), None),
                rule("the highest port", 310, false, RULE_ACTION_DENY, TCP, Some((MAX_PORT, MAX_PORT)), None),
            ],
            asks: vec![(0, vec![300]), (MAX_PORT, vec![310])],
        },
        // The other address family: a deny over every IPv6 address is a deny all the same.
        Journey {
            case: "an inbound deny over an IPv6 range",
            vpc_cidr: "10.75.0.0/16",
            subnet_cidr: "10.75.1.0/24",
            rules: vec![ipv6_rule("the ssh deny", 400, false, RULE_ACTION_DENY, TCP, (22, 22))],
            asks: vec![(22, vec![400])],
        },
        // The open path, which is what the answer above has to be distinguishable from: the
        // inbound rules on this port ALLOW, and the deny is outbound, so nothing inbound denies.
        Journey {
            case: "an ACL whose inbound rules allow the port",
            vpc_cidr: "10.76.0.0/16",
            subnet_cidr: "10.76.1.0/24",
            rules: vec![
                rule("the inbound allow", 100, false, RULE_ACTION_ALLOW, TCP, Some((22, 22)), None),
                rule("the outbound deny", 100, true, RULE_ACTION_DENY, TCP, Some((22, 22)), None),
            ],
            asks: vec![(22, vec![])],
        },
    ]
}

/// The inbound rule numbers of `entries` whose DENY starts at `port`: the selection a client
/// makes to explain why a port is unreachable — the entries that are not egress rules, whose
/// action is `deny`, and whose port range names that port FIRST — in ascending order.
///
/// The range's first port, not every port the range covers: what this pins is that each member
/// a rule was written with is reported as written, so the selection is made on the stored
/// `PortRange.From` rather than on an interval this test would have to compute.
fn inbound_deny_rule_numbers_starting_at(entries: &[ReportedEntry], port: i32) -> Vec<i32> {
    let mut denies: Vec<i32> = entries
        .iter()
        .filter(|entry| entry.egress != "true" && entry.rule_action == RULE_ACTION_DENY)
        .filter(|entry| {
            entry
                .port_range
                .as_ref()
                .and_then(|(from, _)| from.as_deref())
                .and_then(|from| from.parse::<i32>().ok())
                == Some(port)
        })
        .filter_map(|entry| entry.rule_number.parse::<i32>().ok())
        .collect();
    denies.sort_unstable();
    denies
}

/// The id of the association between `subnet_id` and the network ACL governing it now, read off
/// the ACL the `association.subnet-id` filter reports for that subnet.
///
/// A subnet is associated with exactly one ACL, and that ACL reports the association, so this is
/// the hop a client makes from a subnet to the rules in force on it — taken through the sibling
/// suite's one reading of a reported ACL ([`super::describe_network_acls::acl_of_subnet`]).
async fn association_of_subnet(
    router: &MultiServiceRouter,
    case: &str,
    subnet_id: &str,
) -> String {
    let acl = super::describe_network_acls::acl_of_subnet(router, case, subnet_id).await;
    acl.associations
        .iter()
        .find(|(_, associated_subnet)| associated_subnet == subnet_id)
        .map(|(association_id, _)| association_id.clone())
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected {subnet_id} to be reported as an association of \
                 {acl:?}"
            )
        })
}

/// The id of the network ACL governing `subnet_id` now.
async fn acl_of_subnet(router: &MultiServiceRouter, case: &str, subnet_id: &str) -> String {
    super::describe_network_acls::acl_of_subnet(router, case, subnet_id)
        .await
        .network_acl_id
}

/// Every rule a row declares is reported by the ACL it was written on, so the inbound denies a
/// client derives for a port are exactly the rule numbers written as inbound denies on it.
#[tokio::test]
async fn an_inbound_deny_is_reported_so_a_blocked_port_names_its_rule() {
    let (router, _engine) = super::ec2_query::emulator();

    for journey in journeys() {
        let Journey {
            case,
            vpc_cidr,
            subnet_cidr,
            rules,
            asks,
        } = journey;

        let vpc_id = create_vpc(&router, case, vpc_cidr).await;
        let subnet_id = create_subnet(&router, case, &vpc_id, subnet_cidr).await;
        let acl_id = create_acl(&router, case, &vpc_id, &[]).await;
        // The subnet starts on the ACL its VPC came with, so it is MOVED onto the ACL under
        // test — the estate the rules below are written on.
        let association_id = association_of_subnet(&router, case, &subnet_id).await;
        replace_association(&router, case, &association_id, &acl_id).await;

        for row in &rules {
            let (status, body) = create_entry(&router, &entry_params(&acl_id, row)).await;
            assert_eq!(
                status, 200,
                "case {case:?} / rule {rule:?}: expected HTTP 200, got {status} with body {body}",
                rule = row.case
            );
        }

        // The hop a client makes: from the subnet to the ACL governing it now.
        let governing_acl_id = acl_of_subnet(&router, case, &subnet_id).await;
        assert_eq!(
            governing_acl_id, acl_id,
            "case {case:?}: expected {subnet_id} to be governed by {acl_id}, got \
             {governing_acl_id}"
        );

        // And the entries of that ACL, read by its id: every rule the row wrote is among them…
        let described = acl_body(&router, case, &governing_acl_id).await;
        let entries = reported_entries(case, &described);
        for row in &rules {
            let expected = expected_entry(row);
            assert!(
                entries.contains(&expected),
                "case {case:?} / rule {rule:?}: expected {expected:?} on {governing_acl_id}, \
                 got {entries:?}",
                rule = row.case
            );
        }

        // …so the question a client asks of that entry set has the answer the estate was built
        // with, for each port asked about.
        for (port, expected_denies) in &asks {
            let denies = inbound_deny_rule_numbers_starting_at(&entries, *port);
            assert_eq!(
                &denies, expected_denies,
                "case {case:?}: expected the inbound denies starting at port {port} of \
                 {governing_acl_id} to be {expected_denies:?}, got {denies:?} from {entries:?}"
            );
        }
    }
}

/// The derivation is a READ, and reads the same ACL whichever way the request reached it:
/// asking twice, asking through the subnet's association and asking by id all answer the same
/// rule numbers, so a client that found the ACL by one route explains the blocked port the
/// same way as one that found it by another.
#[tokio::test]
async fn the_derivation_is_the_same_however_the_acl_is_read() {
    let (router, _engine) = super::ec2_query::emulator();

    let journey = journeys()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("the table is not empty"));
    let vpc_id = create_vpc(&router, journey.case, journey.vpc_cidr).await;
    let subnet_id = create_subnet(&router, journey.case, &vpc_id, journey.subnet_cidr).await;
    let acl_id = create_acl(&router, journey.case, &vpc_id, &[]).await;
    let association_id = association_of_subnet(&router, journey.case, &subnet_id).await;
    replace_association(&router, journey.case, &association_id, &acl_id).await;
    for row in &journey.rules {
        let (status, body) = create_entry(&router, &entry_params(&acl_id, row)).await;
        assert_eq!(
            status, 200,
            "rule {rule:?}: expected HTTP 200, got {status} with body {body}",
            rule = row.case
        );
    }

    // Three readings of the same ACL: by id twice, and off the subnet-filtered report.
    let first = reported_entries("by id", &acl_body(&router, "by id", &acl_id).await);
    let again = reported_entries("by id again", &acl_body(&router, "by id again", &acl_id).await);
    assert_eq!(
        first, again,
        "expected a second read of {acl_id} to report the same entries, got {again:?} after \
         {first:?}"
    );

    let params = filters(&[("association.subnet-id", &[subnet_id.as_str()])]);
    let (status, body) =
        super::ec2_query::call(&router, REGION, "DescribeNetworkAcls", &params).await;
    assert_eq!(
        status, 200,
        "the subnet-filtered read: expected HTTP 200, got {status} with body {body}"
    );
    let filtered = reported_entries("the subnet-filtered read", &body);
    assert_eq!(
        filtered, first,
        "expected the subnet-filtered read of {acl_id} to report the same entries, got \
         {filtered:?} after {first:?}"
    );

    // The ids list is one more way in, and the derivation over it answers the same.
    let params = indexed("NetworkAclId", &[acl_id.as_str()]);
    let (status, body) =
        super::ec2_query::call(&router, REGION, "DescribeNetworkAcls", &params).await;
    assert_eq!(
        status, 200,
        "the id-listed read: expected HTTP 200, got {status} with body {body}"
    );
    let listed = reported_entries("the id-listed read", &body);
    for (port, expected_denies) in &journey.asks {
        let denies = inbound_deny_rule_numbers_starting_at(&listed, *port);
        assert_eq!(
            &denies, expected_denies,
            "expected the inbound denies starting at port {port} of {acl_id} to be \
             {expected_denies:?}, got {denies:?} from {listed:?}"
        );
    }
}
