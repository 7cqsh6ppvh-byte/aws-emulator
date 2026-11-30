// SPDX-License-Identifier: CC0-1.0

//! The DHCP option set a reported SUBNET carries, over a response that reports subnets of
//! SEVERAL VPCs at once — driven over the wire the service actually speaks (`ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness).
//!
//! The rule under test: a subnet holds no DHCP option set of its own, so every reported
//! subnet names the set ITS OWN VPC is associated with (`dhcpOptionsId`) and names that VPC
//! as the scope the set came from (`dhcpOptionsSource`) — resolved per subnet, from the VPC
//! that subnet belongs to, whatever else the same response carries. Neither element is in
//! this checkout's member list for `com.amazonaws.ec2#Subnet`, so the recorded wire is the
//! authority for both.
//!
//! `tests/all/recorded_response_members.rs` already pins the rule over the operations that
//! report a subnet, the selection forms that reach one and the pages of a walk — every row
//! there reads subnets of ONE VPC, so a response that carried one single option set for all
//! of its subnets would satisfy it. The rows here take that away: each response reports
//! subnets of VPCs pointed at DIFFERENT option sets, so the elements have to be resolved
//! per subnet, and moving one VPC's association moves that VPC's subnets and no others.
//!
//! Each row is a distinct input along what the rule generalises over — how many VPCs the
//! response spans, which set each of those VPCs is pointed at, how many subnets each VPC
//! holds, how the request selected them (everything, an interleaved id list, a filter, each
//! page of a paged walk) and whether the association has since been moved.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, emulator, filters, indexed, member};
use super::wire::{child, child_text, document};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The scope `dhcpOptionsSource` names for an option set associated with the VPC itself,
/// which is where every set this service associates is associated — and so the scope a
/// subnet of that VPC names for the set it inherits.
const DHCP_OPTIONS_SOURCE_VPC: &str = "vpc";

/// The page size the paged row asks for: the SMALLEST page `DescribeSubnets` publishes
/// (`DescribeSubnetsRequest$MaxResults`, `range 5..1000`), so the subnets seeded below spill
/// onto a second page and a page boundary falls inside one VPC's subnets.
const PAGE_SIZE: usize = 5;

/// More pages than the walk below can need: a walk that reaches this is not advancing.
const MOST_PAGES: usize = 8;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// One call that must succeed, answering its body.
async fn ok(router: &MultiServiceRouter, case: &str, action: &str, params: &Params) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One reported subnet, as the rule reads it: which subnet, which VPC it belongs to, the
/// option set the response named for it and the scope that set came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedSubnet {
    subnet_id: String,
    vpc_id: Option<String>,
    dhcp_options_id: Option<String>,
    dhcp_options_source: Option<String>,
}

/// Every subnet a response reports, read through the XML DOCUMENT so an element of the
/// SUBNET is never confused with one of the same name elsewhere in the body.
fn reported_subnets(case: &str, body: &str) -> Vec<ReportedSubnet> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "subnetId").is_some())
        .map(|node| ReportedSubnet {
            subnet_id: child_text(node, "subnetId").unwrap_or_default(),
            vpc_id: child_text(node, "vpcId"),
            dhcp_options_id: child_text(node, "dhcpOptionsId"),
            dhcp_options_source: child_text(node, "dhcpOptionsSource"),
        })
        .collect()
}

/// The option set each VPC of the Region is associated with, read back off the VPCs
/// themselves (`Vpc$DhcpOptionsId`) — the fact every assertion below compares a reported
/// subnet against, so no expected value is written by hand.
async fn vpc_option_sets(router: &MultiServiceRouter, case: &str) -> BTreeMap<String, String> {
    let body = ok(router, case, "DescribeVpcs", &Vec::new()).await;
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "vpcId").is_some())
        .filter_map(|node| Some((child_text(node, "vpcId")?, child_text(node, "dhcpOptionsId")?)))
        .collect()
}

/// The rule, over one response: every subnet it reports names the set its own VPC holds and
/// names the VPC as the scope. Answers the subnets it checked.
fn assert_each_subnet_names_its_own_vpcs_set(
    case: &str,
    body: &str,
    sets: &BTreeMap<String, String>,
) -> Vec<ReportedSubnet> {
    let reported = reported_subnets(case, body);
    assert!(
        !reported.is_empty(),
        "case {case:?}: expected the response to report some subnet, got {body}"
    );
    for subnet in &reported {
        let vpc_id = subnet
            .vpc_id
            .as_deref()
            .unwrap_or_else(|| panic!("case {case:?}: no vpcId on the reported subnet {subnet:?}"));
        let expected = sets.get(vpc_id).unwrap_or_else(|| {
            panic!("case {case:?}: the subnet {subnet:?} names a VPC outside {sets:?}")
        });
        assert_eq!(
            subnet.dhcp_options_id.as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the set of the subnet's own VPC {vpc_id:?} \
             ({expected:?}), got {subnet:?}"
        );
        assert_eq!(
            subnet.dhcp_options_source.as_deref(),
            Some(DHCP_OPTIONS_SOURCE_VPC),
            "case {case:?}: expected the scope {DHCP_OPTIONS_SOURCE_VPC:?}, got {subnet:?}"
        );
    }
    reported
}

/// How many different option sets the subnets of one response named.
fn distinct_sets(reported: &[ReportedSubnet]) -> usize {
    reported
        .iter()
        .filter_map(|subnet| subnet.dhcp_options_id.clone())
        .collect::<std::collections::BTreeSet<String>>()
        .len()
}

/// An option set whose `domain-name-servers` is `name_server`, as the id the create minted.
async fn create_option_set(router: &MultiServiceRouter, case: &str, name_server: &str) -> String {
    let created = ok(
        router,
        case,
        "CreateDhcpOptions",
        &vec![
            p("DhcpConfiguration.1.Key", "domain-name-servers"),
            p("DhcpConfiguration.1.Value.1", name_server),
        ],
    )
    .await;
    element(&created, "dhcpOptionsId")
        .unwrap_or_else(|| panic!("case {case:?}: the create reported no option set: {created}"))
}

/// A subnet of `vpc_id`, as the id the create minted.
async fn create_subnet(
    router: &MultiServiceRouter,
    case: &str,
    vpc_id: &str,
    cidr_block: &str,
) -> String {
    let created = ok(
        router,
        case,
        "CreateSubnet",
        &vec![p("VpcId", vpc_id), p("CidrBlock", cidr_block)],
    )
    .await;
    element(&created, "subnetId")
        .unwrap_or_else(|| panic!("case {case:?}: the create reported no subnet: {created}"))
}

/// One seeded VPC: its id, the subnets created in it, and the second octet its CIDR blocks
/// are numbered from.
struct SeededVpc {
    vpc_id: String,
    subnet_ids: Vec<String>,
}

/// The VPCs the rows below read: each pointed at a different option set — one left on the
/// Region's default set, the others moved onto sets of their own — and each holding a
/// different number of subnets.
async fn seed(router: &MultiServiceRouter) -> Vec<SeededVpc> {
    // (the second octet of the VPC's CIDR block, how many subnets it holds, the name server
    // of the option set it is pointed at, or `None` to stay on the Region's default set).
    let plan: [(u8, usize, Option<&str>); 3] = [
        (50, 1, None),
        (51, 2, Some("10.51.0.2")),
        (52, 3, Some("10.52.0.2")),
    ];

    let mut seeded = Vec::new();
    for (octet, subnets, name_server) in plan {
        let case = format!("a VPC holding {subnets} subnet(s)");
        let created = ok(
            router,
            &case,
            "CreateVpc",
            &vec![p("CidrBlock", format!("10.{octet}.0.0/16"))],
        )
        .await;
        let vpc_id = element(&created, "vpcId")
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no VPC: {created}"));

        if let Some(name_server) = name_server {
            let options = create_option_set(router, &case, name_server).await;
            ok(
                router,
                &case,
                "AssociateDhcpOptions",
                &vec![p("VpcId", vpc_id.clone()), p("DhcpOptionsId", options)],
            )
            .await;
        }

        let mut subnet_ids = Vec::new();
        for nth in 1..=subnets {
            let cidr_block = format!("10.{octet}.{nth}.0/24");
            subnet_ids.push(create_subnet(router, &case, &vpc_id, &cidr_block).await);
        }
        seeded.push(SeededVpc { vpc_id, subnet_ids });
    }
    seeded
}

/// The rule, over the selection forms that reach subnets of SEVERAL VPCs in one response.
#[tokio::test]
async fn every_reported_subnet_names_the_option_set_of_its_own_vpc() {
    let (router, _engine) = emulator();
    let seeded = seed(&router).await;
    // Read after the seeding, so the Region's ambient default VPC — which nothing here
    // created, and whose subnets the unselected row also reports — is in the map too.
    let sets = vpc_option_sets(&router, "the option set each VPC holds").await;

    let every_vpc: Vec<&str> = seeded.iter().map(|vpc| vpc.vpc_id.as_str()).collect();
    // One subnet of each VPC, named in the reverse order the VPCs were created in, so the
    // response's order is not the order the ids arrived in.
    let interleaved: Vec<&str> = seeded
        .iter()
        .rev()
        .map(|vpc| {
            vpc.subnet_ids
                .last()
                .expect("every seeded VPC holds a subnet")
                .as_str()
        })
        .collect();

    // Rows: how the request selected the subnets, and how many DIFFERENT option sets the
    // answer must therefore span. The VPC left on the Region's default set shares that set
    // with the Region's ambient default VPC, so a row reaching both spans three sets, not
    // four.
    let rows: [(&str, Params, usize); 4] = [
        ("every subnet of the Region", Vec::new(), 3),
        (
            "an id list interleaving the VPCs",
            indexed("SubnetId", &interleaved),
            3,
        ),
        (
            "a filter naming two of the VPCs",
            filters(&[("vpc-id", &every_vpc[1..])]),
            2,
        ),
        (
            "a filter on a value every subnet shares",
            filters(&[("state", &["available"])]),
            3,
        ),
    ];
    for (case, params, expected_sets) in rows {
        let body = ok(&router, case, "DescribeSubnets", &params).await;
        let reported = assert_each_subnet_names_its_own_vpcs_set(case, &body, &sets);
        let spanned = distinct_sets(&reported);
        assert_eq!(
            spanned, expected_sets,
            "case {case:?}: expected the answer to span {expected_sets} option set(s), got \
             {spanned} across {reported:?}"
        );
    }
}

/// The rule, over each page of a paged walk whose page boundary falls inside one VPC's
/// subnets: a page carries the sets of the VPCs ITS subnets belong to, not the sets of the
/// selection as a whole.
#[tokio::test]
async fn every_page_of_a_walk_names_each_subnets_own_option_set() {
    let (router, _engine) = emulator();
    let seeded = seed(&router).await;
    let sets = vpc_option_sets(&router, "the option set each VPC holds").await;
    let every_vpc: Vec<&str> = seeded.iter().map(|vpc| vpc.vpc_id.as_str()).collect();
    let mut seeded_subnets: Vec<String> = seeded
        .iter()
        .flat_map(|vpc| vpc.subnet_ids.iter().cloned())
        .collect();
    seeded_subnets.sort();

    let case = "a paged walk of three VPCs' subnets";
    let mut walked: Vec<String> = Vec::new();
    let mut pages = 0usize;
    let mut sets_seen = std::collections::BTreeSet::new();
    let mut token: Option<String> = None;
    loop {
        let mut params: Params = filters(&[("vpc-id", &every_vpc)]);
        params.push(p("MaxResults", PAGE_SIZE.to_string()));
        if let Some(held) = token.clone() {
            params.push(p("NextToken", held));
        }
        let body = ok(&router, case, "DescribeSubnets", &params).await;
        let reported = assert_each_subnet_names_its_own_vpcs_set(case, &body, &sets);
        assert!(
            reported.len() <= PAGE_SIZE,
            "case {case:?}: expected at most {PAGE_SIZE} subnet(s) a page, got {reported:?}"
        );
        for subnet in &reported {
            walked.push(subnet.subnet_id.clone());
            sets_seen.extend(subnet.dhcp_options_id.clone());
        }
        pages += 1;
        assert!(
            pages <= MOST_PAGES,
            "case {case:?}: the walk did not end within {MOST_PAGES} pages, got {walked:?}"
        );
        match member(&body, "nextToken") {
            Some(next) => token = Some(next),
            None => break,
        }
    }

    walked.sort();
    assert_eq!(
        walked, seeded_subnets,
        "case {case:?}: expected the walk to report every seeded subnet, got {walked:?}"
    );
    assert!(
        pages > 1,
        "case {case:?}: expected the limit {PAGE_SIZE} to spill the walk onto a second page, \
         got {pages} page(s) for {walked:?}"
    );
    assert_eq!(
        sets_seen.len(),
        3,
        "case {case:?}: expected the walk to span the three VPCs' option sets, got {sets_seen:?}"
    );
}

/// The rule, over a move: pointing ONE VPC at another option set moves that VPC's subnets
/// and leaves every other VPC's subnets on the set they already named — the elements being
/// read off each subnet's own VPC on every read rather than written onto the subnets.
#[tokio::test]
async fn moving_one_vpcs_association_moves_only_that_vpcs_subnets() {
    let (router, _engine) = emulator();
    let seeded = seed(&router).await;
    let before = vpc_option_sets(&router, "before the move").await;
    let every_vpc: Vec<&str> = seeded.iter().map(|vpc| vpc.vpc_id.as_str()).collect();
    let selection: Params = filters(&[("vpc-id", &every_vpc)]);

    let read = ok(&router, "before the move", "DescribeSubnets", &selection).await;
    assert_each_subnet_names_its_own_vpcs_set("before the move", &read, &before);

    let moved_vpc = &seeded[0].vpc_id;
    let moved_to = create_option_set(&router, "after the move", "10.50.0.2").await;
    ok(
        &router,
        "after the move",
        "AssociateDhcpOptions",
        &vec![
            p("VpcId", moved_vpc.clone()),
            p("DhcpOptionsId", moved_to.clone()),
        ],
    )
    .await;

    let after_sets = vpc_option_sets(&router, "after the move").await;
    assert_eq!(
        after_sets.get(moved_vpc.as_str()),
        Some(&moved_to),
        "case \"after the move\": expected the VPC to hold the set it was pointed at, got \
         {after_sets:?}"
    );
    let read = ok(&router, "after the move", "DescribeSubnets", &selection).await;
    let reported = assert_each_subnet_names_its_own_vpcs_set("after the move", &read, &after_sets);

    // What moved, and what did not: only the subnets of the VPC the association was moved on
    // report the new set, and every other VPC's subnets report what they reported before.
    for subnet in &reported {
        let in_moved_vpc = subnet.vpc_id.as_deref() == Some(moved_vpc.as_str());
        assert_eq!(
            subnet.dhcp_options_id.as_deref() == Some(moved_to.as_str()),
            in_moved_vpc,
            "case \"after the move\": expected only the moved VPC's subnets to name \
             {moved_to:?}, got {subnet:?}"
        );
        if !in_moved_vpc {
            let vpc_id = subnet.vpc_id.as_deref().unwrap_or_default();
            assert_eq!(
                subnet.dhcp_options_id.as_deref(),
                before.get(vpc_id).map(String::as_str),
                "case \"after the move\": expected an untouched VPC's subnet to keep its set, \
                 got {subnet:?}"
            );
        }
    }
}
