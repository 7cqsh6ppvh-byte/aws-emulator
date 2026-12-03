// SPDX-License-Identifier: CC0-1.0

//! The DNS entries an interface VPC endpoint reports follow the endpoint network INTERFACES it
//! is served through, driven end to end over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! THE RULE: `VpcEndpoint$DnsEntries` is "(Interface endpoint) The DNS entries for the
//! endpoint" (`smithy_query(query="shape",shape="VpcEndpoint")`), and an interface endpoint is
//! REACHED through the endpoint network interfaces it stands up in the subnets it is placed in:
//! its endpoint-specific names resolve to those interfaces, and the private hosted zone that
//! intercepts the service's own published names answers them with those interfaces too. So the
//! entries are DERIVED from the interfaces the endpoint has — one endpoint-specific regional
//! entry, one per subnet it is placed in, and one per published name its private hosted zones
//! answer — and an endpoint that is served through NO interface reports an EMPTY entry list: a
//! name that resolves to no interface at all would announce an address nothing answers at. The
//! member is still reported as a list, as every other list of the record is, so "none" is an
//! answer rather than an absent member. The same derivation decides the entries whether the
//! interfaces arrived with the create or were added or taken away by `ModifyVpcEndpoint`.
//!
//! The rows differ along what the rule generalises over — how many subnets the endpoint is
//! placed in (none, one, two), whether a private hosted zone was asked for, and whether the
//! interfaces arrived with the create or through a modification — and every row is asserted on
//! BOTH the create answer and the later `DescribeVpcEndpoints` read, so the create reply and
//! the inventory read cannot disagree.
//!
//! What the siblings cover: `vpc_endpoint_announced_dns_entries.rs` owns the HOST each entry
//! announces, and `create_vpc_endpoint.rs` the order and hosted zones of the entries. This
//! suite is about WHEN there is an entry at all.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, indexed};
use super::wire::{Param, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The Availability Zones the subnets below are created in, in the order they are used.
const ZONES: [&str; 2] = ["us-west-2a", "us-west-2b"];

/// The endpoint service every endpoint here is created to: a service of the catalogue this
/// emulator publishes, which publishes two private DNS names an endpoint can intercept — its
/// default public name and that name's dual-stack sibling.
const SERVICE_NAME: &str = "com.amazonaws.us-west-2.ssm";

/// How many of that service's published names an endpoint WITH a private hosted zone
/// intercepts, which is how many entries it carries beyond its own.
const INTERCEPTED: usize = 2;

/// The host an emulator served on no port at all announces, which is what every entry of an
/// endpoint created in this in-process suite names.
const UNSERVED_HOST: &str = "emulator.invalid";

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = super::ec2_query::call(router, REGION, action, params).await;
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

/// The `dnsName` of every entry of the one `dnsEntrySet` a body carries — `None` when the body
/// carries NO `dnsEntrySet` member at all, which is the distinction the rule is about: an empty
/// list is an answer, an absent member is not.
fn dns_names(case: &str, body: &str) -> Option<Vec<String>> {
    let parsed = document(case, body);
    let set = parsed
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "dnsEntrySet")?;
    Some(
        set.children()
            .filter(|item| item.is_element() && item.tag_name().name() == "item")
            .map(|item| {
                item.children()
                    .find(|inner| inner.is_element() && inner.tag_name().name() == "dnsName")
                    .and_then(|found| found.text())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect(),
    )
}

/// The VPC and the subnets one row's endpoint is created in.
struct Network {
    vpc_id: String,
    /// One subnet per entry of [`ZONES`], in that order.
    subnets: Vec<String>,
}

/// Build the network through the API, so every endpoint below is created against resources this
/// emulator really stores. `octet` keeps each row's range — and so its private hosted zones —
/// to itself.
async fn network(case: &str, router: &MultiServiceRouter, octet: u8) -> Network {
    let body = ok(
        case,
        router,
        "CreateVpc",
        &[param("CidrBlock", &format!("10.{octet}.0.0/16"))],
    )
    .await;
    let vpc_id = member(case, &body, "vpcId");
    // "To use private DNS, the VPC must have DNS hostnames and DNS resolution enabled"
    // (`CreateVpcEndpointRequest$PrivateDnsEnabled`), and a VPC you create has hostnames off.
    ok(
        case,
        router,
        "ModifyVpcAttribute",
        &[
            param("VpcId", &vpc_id),
            param("EnableDnsHostnames.Value", "true"),
        ],
    )
    .await;
    let mut subnets = Vec::with_capacity(ZONES.len());
    for (index, zone) in ZONES.iter().enumerate() {
        let body = ok(
            case,
            router,
            "CreateSubnet",
            &[
                param("VpcId", &vpc_id),
                param("CidrBlock", &format!("10.{octet}.{}.0/24", index + 1)),
                param("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(member(case, &body, "subnetId"));
    }
    Network { vpc_id, subnets }
}

/// The `CreateVpcEndpoint` parameters for an interface endpoint placed in the first `subnets`
/// subnets of `built`, with private DNS asked for or asked against.
fn interface_params(built: &Network, subnets: usize, private_dns: bool) -> Vec<Param> {
    let mut params = vec![
        param("VpcId", &built.vpc_id),
        param("ServiceName", SERVICE_NAME),
        param("VpcEndpointType", "Interface"),
        param("PrivateDnsEnabled", if private_dns { "true" } else { "false" }),
    ];
    let named: Vec<&str> = built
        .subnets
        .iter()
        .take(subnets)
        .map(String::as_str)
        .collect();
    params.extend(indexed("SubnetId", &named));
    params
}

/// The entries `DescribeVpcEndpoints` reports for `endpoint_id` — what a LATER caller is told,
/// as against what the create answered.
async fn described(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> Option<Vec<String>> {
    let body = ok(
        case,
        router,
        "DescribeVpcEndpoints",
        &indexed("VpcEndpointId", &[endpoint_id]),
    )
    .await;
    dns_names(case, &body)
}

/// One row of the table: how many subnets the endpoint is placed in, whether it asked for a
/// private hosted zone, and how many entries it must therefore report.
struct Row {
    case: &'static str,
    subnets: usize,
    private_dns: bool,
}

impl Row {
    /// One regional entry and one per subnet, plus one per published name a private hosted zone
    /// answers — and NOTHING at all for an endpoint served through no interface.
    fn expected_entries(&self) -> usize {
        if self.subnets == 0 {
            return 0;
        }
        self.subnets + 1 + if self.private_dns { INTERCEPTED } else { 0 }
    }
}

/// The rows: an endpoint with no subnets with private DNS off and on — the second being the one
/// that pins that a private hosted zone with no interface to answer with announces nothing
/// either — and endpoints in one and in two subnets, with private DNS off and on.
const ROWS: [Row; 5] = [
    Row {
        case: "no subnets, private DNS off",
        subnets: 0,
        private_dns: false,
    },
    Row {
        case: "no subnets, private DNS on",
        subnets: 0,
        private_dns: true,
    },
    Row {
        case: "one subnet, private DNS off",
        subnets: 1,
        private_dns: false,
    },
    Row {
        case: "two subnets, private DNS off",
        subnets: 2,
        private_dns: false,
    },
    Row {
        case: "one subnet, private DNS on",
        subnets: 1,
        private_dns: true,
    },
];

/// THE RULE on the create path and on the read after it: an endpoint reports one entry per name
/// its interfaces answer, and an endpoint with no interface reports an empty set.
#[tokio::test]
async fn an_endpoints_dns_entries_follow_the_interfaces_it_is_served_through() {
    let router = super::ec2_query::emulator().0;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let built = network(case, &router, 200 + u8::try_from(index).unwrap_or_default()).await;
        let created = ok(
            case,
            &router,
            "CreateVpcEndpoint",
            &interface_params(&built, row.subnets, row.private_dns),
        )
        .await;
        let endpoint_id = member(case, &created, "vpcEndpointId");
        let announced = dns_names(case, &created);
        let expected = row.expected_entries();
        assert_eq!(
            announced.as_ref().map(Vec::len),
            Some(expected),
            "case {case:?}: expected the create to report {expected} DNS entries in a present \
             dnsEntrySet, got {announced:?} in {created}"
        );
        // Whatever entries there are announce the host this emulator is reached at, so no row's
        // expectation is met by a set of entries that name nothing reachable.
        for name in announced.iter().flatten() {
            assert_eq!(
                name, UNSERVED_HOST,
                "case {case:?}: expected every entry to announce {UNSERVED_HOST:?}, got \
                 {announced:?}"
            );
        }
        // The describe reports the record the create answered rather than a set assembled per
        // reply, so the two paths carry the same entries.
        let read_back = described(case, &router, &endpoint_id).await;
        assert_eq!(
            read_back, announced,
            "case {case:?}: expected the describe to report the same entries as the create, got \
             {read_back:?}"
        );
    }
}

/// THE SAME RULE under `ModifyVpcEndpoint`: the entries follow the interfaces the endpoint has
/// after the modification, so an endpoint that is given its first subnet starts reporting
/// entries and one whose last subnet is taken away stops.
#[tokio::test]
async fn adding_and_removing_the_last_interface_moves_the_entries_with_it() {
    let router = super::ec2_query::emulator().0;
    let case = "an endpoint created with no subnets";
    let built = network(case, &router, 210).await;

    let created = ok(
        case,
        &router,
        "CreateVpcEndpoint",
        &interface_params(&built, 0, false),
    )
    .await;
    let endpoint_id = member(case, &created, "vpcEndpointId");
    assert_eq!(
        dns_names(case, &created).as_ref().map(Vec::len),
        Some(0),
        "case {case:?}: an endpoint served through no interface reports an empty entry set, got \
         {created}"
    );

    // (case, the modification, how many entries the endpoint then reports)
    let steps: [(&str, Vec<Param>, usize); 3] = [
        (
            "its first subnet added",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("AddSubnetId.1", &built.subnets[0]),
            ],
            2,
        ),
        (
            "a second subnet added",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("AddSubnetId.1", &built.subnets[1]),
            ],
            3,
        ),
        (
            "both subnets taken away again",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("RemoveSubnetId.1", &built.subnets[0]),
                param("RemoveSubnetId.2", &built.subnets[1]),
            ],
            0,
        ),
    ];

    for (step, params, expected) in steps {
        ok(step, &router, "ModifyVpcEndpoint", &params).await;
        let reported = described(step, &router, &endpoint_id).await;
        assert_eq!(
            reported.as_ref().map(Vec::len),
            Some(expected),
            "case {step:?}: expected {expected} DNS entries in a present dnsEntrySet, got \
             {reported:?}"
        );
        for name in reported.iter().flatten() {
            assert_eq!(
                name, UNSERVED_HOST,
                "case {step:?}: expected every rebuilt entry to announce {UNSERVED_HOST:?}, got \
                 {reported:?}"
            );
        }
    }
}
