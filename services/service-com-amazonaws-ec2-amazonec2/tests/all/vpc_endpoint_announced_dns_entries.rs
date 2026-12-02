// SPDX-License-Identifier: CC0-1.0

//! The HOST an interface VPC endpoint ANNOUNCES in its DNS entries, driven end to end over the
//! wire the service speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST answered
//! with XML; README.md / OPERATIONS.md "Wire protocol").
//!
//! RULE: `DnsEntry$DnsName` is "the DNS name"
//! (`smithy_query(query="shape",shape="DnsEntry")`) of an entry a client RESOLVES and then
//! DIALS — it feeds it to a resolver, writes it in a `Host` header, uses it as a TLS server
//! name and stores it as the target of a record beside the `hostedZoneId` it was handed with
//! it — so every entry of an endpoint announces the HOST THIS EMULATOR IS REACHED AT, and never
//! a host Amazon Web Services publishes an endpoint at nor a name composed under the address a
//! caller reaches this process at. The ENTRY COMPOSITION Amazon Web Services reports is kept:
//! one regional entry, one per subnet the endpoint is placed in, and one per private DNS name
//! the endpoint's hosted zones answer — the service's default public DNS name on each domain it
//! answers it, which is NOT the pair its FIPS endpoint answers on.
//!
//! The rows differ along what the rule generalises over: which endpoint service (a one-label
//! service name, a dotted one whose host form reverses it, one of the `api.aws` name family,
//! one that publishes no private DNS name at all), how many subnets the endpoint is placed in,
//! whether private DNS was asked for, and — in the second test — which address the caller
//! reached this emulator at, which is the only thing that moves the announced host.
//!
//! What the siblings cover: `create_vpc_endpoint.rs` pins the order and the hosted zones of the
//! entries, `endpoint_service_fips_private_dns_names.rs` the names the CATALOGUE publishes for a
//! service, and `vpc_endpoint_private_dns_domains.rs` the one-hosted-zone-per-VPC-per-service
//! rule. This suite is about the HOST each entry announces and the number of entries.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, indexed};
use super::wire::{child, document, param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The Availability Zones the subnets below are created in, in the order they are used.
const ZONES: [&str; 2] = ["us-west-2a", "us-west-2b"];

/// The host an emulator served on NO port at all announces: the host of the base
/// `smithy_server_runtime::UNSERVED_URL_BASE` names, which is what
/// `smithy_server_runtime::OperationContext::endpoint` reports for a service mounted in a
/// process that opened no listener — the case every in-process suite runs in. RFC 2606 reserves
/// the `.invalid` TLD against resolution, so even this host leads no caller out of this process.
const UNSERVED_HOST: &str = "emulator.invalid";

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

/// The same call as [`ok`], presented as having reached this emulator at `reached` — the
/// address a forwarding front end states the client dialled, which is the only statement of it
/// that survives the hop (`service_common::data_plane_addressing::FORWARDED_HOST_HEADER`).
async fn ok_reached_at(
    case: &str,
    router: &MultiServiceRouter,
    reached: &str,
    action: &str,
    params: &[Param],
) -> String {
    let mut body = format!(
        "Action={action}&Version={version}",
        version = super::ec2_query::API_VERSION
    );
    for (name, value) in params {
        body.push('&');
        body.push_str(&super::ec2_query::form_encode(name));
        body.push('=');
        body.push_str(&super::ec2_query::form_encode(value));
    }
    let (status, _content_type, answered) = super::ec2_query::call_raw(
        router,
        REGION,
        &[("x-forwarded-host", reached)],
        &body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action} reached at {reached:?}, got {status} \
         with body {answered}"
    );
    answered
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// Every `dnsName` of a response's `dnsEntrySet`, read through the XML parser so one set's
/// entries are never read as another's.
fn dns_names(case: &str, body: &str) -> Vec<String> {
    entry_members(case, body, "dnsName")
}

/// Every `hostedZoneId` of a response's `dnsEntrySet`, in the same order.
fn hosted_zone_ids(case: &str, body: &str) -> Vec<String> {
    entry_members(case, body, "hostedZoneId")
}

/// The `member` of every `<item>` of the first `dnsEntrySet` a body carries.
fn entry_members(case: &str, body: &str, member: &str) -> Vec<String> {
    document(case, body)
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "dnsEntrySet")
        .map(|set| {
            set.children()
                .filter(|item| item.is_element() && item.tag_name().name() == "item")
                .filter_map(|item| child(item, member))
                .map(|found| found.text().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The VPC and the subnets one row's endpoint is created in.
struct Network {
    vpc_id: String,
    /// One subnet per entry of [`ZONES`], in that order.
    subnets: Vec<String>,
}

/// Build the network through the API, so every endpoint below is created against resources
/// this emulator really stores. `octet` keeps each row's range to itself, which is what keeps
/// one row's private hosted zone from claiming a domain another row's holds.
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

/// The `CreateVpcEndpoint` parameters for an interface endpoint to `service_name` in the first
/// `subnets` subnets of `built`.
fn interface_params(built: &Network, service_name: &str, subnets: usize) -> Vec<Param> {
    let mut params = vec![
        param("VpcId", &built.vpc_id),
        param("ServiceName", service_name),
        param("VpcEndpointType", "Interface"),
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

/// One row of the composition table.
struct Row {
    case: &'static str,
    /// The endpoint service the endpoint is created to.
    service_name: &'static str,
    /// How many subnets it is placed in, which is how many zonal entries it carries.
    subnets: usize,
    /// How many of the service's names the endpoint's private hosted zones answer: its default
    /// public DNS name on each domain that service answers it — two for a service named under
    /// `amazonaws.com` (that name and its dual-stack `api.aws` sibling), one for a service whose
    /// own name is already under `api.aws`, and none for a service that publishes no default
    /// public name at all. Written out here rather than derived, so the suite pins the number of
    /// entries and not the code that builds them; the names the CATALOGUE publishes for the same
    /// services, which carry the FIPS endpoint's pair beside these, are asserted against this
    /// number below.
    intercepted: usize,
}

/// The rows: a one-label service name, a dotted one whose host form reverses it, one of the
/// `api.aws` name family (whose default public name is already in that domain, so the endpoint
/// answers one name for it), and the AWS IoT Core data plane, which publishes no default public
/// DNS name at all. Two of them are placed in one subnet and two in two, since a zonal entry is
/// one per subnet.
const ROWS: [Row; 4] = [
    Row {
        case: "a one-label service name in one subnet",
        service_name: "com.amazonaws.us-west-2.ssm",
        subnets: 1,
        intercepted: 2,
    },
    Row {
        case: "a dotted service name in two subnets",
        service_name: "com.amazonaws.us-west-2.ecr.dkr",
        subnets: 2,
        intercepted: 2,
    },
    Row {
        case: "a service of the api.aws name family in one subnet",
        service_name: "api.aws.us-west-2.cassandra-streams",
        subnets: 1,
        intercepted: 1,
    },
    Row {
        case: "a service that publishes no private DNS name, in two subnets",
        service_name: "com.amazonaws.us-west-2.iot.data",
        subnets: 2,
        intercepted: 0,
    },
];

/// The names `DescribeVpcEndpointServices` reports as assigned to `service_name` — the names
/// the SERVICE publishes, which is what each announced entry must NOT be.
async fn published_names(
    case: &str,
    router: &MultiServiceRouter,
    service_name: &str,
) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeVpcEndpointServices",
        &indexed("ServiceName", &[service_name]),
    )
    .await;
    elements(&body, "privateDnsNameSet")
        .iter()
        .flat_map(|set| elements(set, "privateDnsName"))
        .collect()
}

/// RULE: every entry of an interface endpoint announces the host this emulator is reached at —
/// on the create and on the describe that reads the record back — while the number of entries
/// stays the one Amazon Web Services reports: one regional, one per subnet, one per name the
/// endpoint's private hosted zones answer.
#[tokio::test]
async fn every_announced_dns_entry_names_the_host_this_emulator_is_reached_at() {
    let router = super::ec2_query::emulator().0;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let built = network(case, &router, 160 + u8::try_from(index).unwrap_or_default()).await;
        let created = ok(
            case,
            &router,
            "CreateVpcEndpoint",
            &interface_params(&built, row.service_name, row.subnets),
        )
        .await;
        let endpoint_id = member(case, &created, "vpcEndpointId");
        let announced = dns_names(case, &created);

        // The composition: one regional entry, one per subnet, one per intercepted name.
        let expected_entries = row.subnets + 1 + row.intercepted;
        assert_eq!(
            announced.len(),
            expected_entries,
            "case {case:?}: expected {expected_entries} DNS entries, got {announced:?}"
        );
        // Every one of them announces the host this emulator is reached at, which for a
        // service mounted in this process is the host of its unserved base.
        for name in &announced {
            assert_eq!(
                name, UNSERVED_HOST,
                "case {case:?}: expected every entry to announce the host this emulator is \
                 reached at ({UNSERVED_HOST:?}), got {announced:?}"
            );
            assert!(
                !service_common::data_plane_addressing::addresses_an_aws_endpoint(name),
                "case {case:?}: no entry may announce a host AWS publishes an endpoint at, got \
                 {name:?}"
            );
        }

        // The names the SERVICE publishes are the catalogue's, and none of them is announced as
        // an address: the catalogue publishes the FIPS endpoint's pair beside the names an
        // endpoint intercepts, so there are more of them than there are service entries here.
        let published = published_names(case, &router, row.service_name).await;
        for name in &published {
            assert!(
                !announced.contains(name),
                "case {case:?}: the published name {name:?} is the service's own host and must \
                 not be announced as an address, got {announced:?}"
            );
        }
        assert!(
            published.len() >= row.intercepted,
            "case {case:?}: expected the catalogue to publish at least the {} name(s) the \
             endpoint intercepts, got {published:?}",
            row.intercepted
        );

        // The hosted zones are what still tells the entries apart: one zone of the endpoint's
        // own answers its regional and zonal entries, and each intercepted name is reported as
        // not published yet while the endpoint is still being provisioned.
        let zones = hosted_zone_ids(case, &created);
        assert_eq!(
            zones.len(),
            announced.len(),
            "case {case:?}: expected a hosted zone per entry, got {zones:?}"
        );
        let own = row.subnets + 1;
        assert!(
            zones[..own].iter().all(|zone| zone == &zones[0]
                && zone.starts_with('Z')
                && zone != ec2::state::HOSTED_ZONE_ID_PENDING),
            "case {case:?}: expected the endpoint's own entries in one hosted zone of its own, \
             got {zones:?}"
        );
        assert!(
            zones[own..]
                .iter()
                .all(|zone| zone == ec2::state::HOSTED_ZONE_ID_PENDING),
            "case {case:?}: expected each intercepted name reported as unpublished, got \
             {zones:?}"
        );

        // The describe reports the record the create answered rather than a set assembled per
        // reply, so the read path announces the same hosts.
        let described = ok(
            case,
            &router,
            "DescribeVpcEndpoints",
            &indexed("VpcEndpointId", &[endpoint_id.as_str()]),
        )
        .await;
        assert_eq!(
            dns_names(case, &described),
            announced,
            "case {case:?}: the describe must report the same entries, got {described}"
        );
    }
}

/// RULE: the announced host follows the address the CALLER reached this emulator at — a host
/// and nothing else, with no port and no name composed under it — and falls back to the address
/// this process is served at for a caller that addressed one of AWS's own hosts.
#[tokio::test]
async fn the_announced_host_is_the_address_the_caller_reached() {
    let router = super::ec2_query::emulator().0;

    // (case, the address a front end states the client dialled, the host every entry announces)
    let rows: [(&str, &str, &str); 6] = [
        ("a loopback literal with a port", "127.0.0.1:9297", "127.0.0.1"),
        ("the loopback name with a port", "localhost:39355", "localhost"),
        ("the loopback name with no port", "localhost", "localhost"),
        ("a bracketed IPv6 literal", "[::1]:9297", "[::1]"),
        ("a routable address", "198.51.100.7:8443", "198.51.100.7"),
        // A caller that resolves AWS's own hostnames reached no endpoint of this emulator, so
        // the address this process is served at is announced in its place.
        (
            "a host of AWS's own",
            "ec2.us-west-2.amazonaws.com",
            UNSERVED_HOST,
        ),
    ];
    for (index, (row, reached, expected)) in rows.into_iter().enumerate() {
        // One network per row, each with a range of its own: a VPC holds one private hosted
        // zone per endpoint service, so no row's endpoint can take the domain another's holds.
        let built = network(row, &router, 170 + u8::try_from(index).unwrap_or_default()).await;
        let created = ok_reached_at(
            row,
            &router,
            reached,
            "CreateVpcEndpoint",
            &interface_params(&built, "com.amazonaws.us-west-2.ssm", 1),
        )
        .await;
        let announced = dns_names(row, &created);
        assert_eq!(
            announced.len(),
            4,
            "case {row:?}: expected one regional entry, one zonal entry and the two names the \
             endpoint intercepts, got {announced:?}"
        );
        for name in &announced {
            assert_eq!(
                name, expected,
                "case {row:?}: expected every entry to announce {expected:?} for a caller that \
                 reached {reached:?}, got {announced:?}"
            );
        }
    }
}

/// RULE: an endpoint created WITHOUT a private hosted zone intercepts no name of the service at
/// all, so it carries only its own entries — and turning private DNS off again takes those
/// entries away, whatever host they announce.
#[tokio::test]
async fn an_endpoint_without_private_dns_carries_only_its_own_entries() {
    let router = super::ec2_query::emulator().0;
    let case = "private DNS off";
    let built = network(case, &router, 180).await;

    let mut params = interface_params(&built, "com.amazonaws.us-west-2.ssm", 2);
    params.push(param("PrivateDnsEnabled", "false"));
    let created = ok(case, &router, "CreateVpcEndpoint", &params).await;
    let endpoint_id = member(case, &created, "vpcEndpointId");
    let announced = dns_names(case, &created);
    assert_eq!(
        announced.len(),
        3,
        "case {case:?}: expected the regional entry and one per subnet, got {announced:?}"
    );
    for name in &announced {
        assert_eq!(
            name, UNSERVED_HOST,
            "case {case:?}: expected every entry to announce {UNSERVED_HOST:?}, got {announced:?}"
        );
    }

    // Turning it on adds one entry per intercepted name, and turning it off takes them away
    // again: the rebuilt entries announce the same host either way.
    for (row, asked, expected_entries) in [
        ("private DNS turned on", "true", 5),
        ("private DNS turned off", "false", 3),
    ] {
        ok(
            row,
            &router,
            "ModifyVpcEndpoint",
            &[
                param("VpcEndpointId", &endpoint_id),
                param("PrivateDnsEnabled", asked),
            ],
        )
        .await;
        let described = ok(
            row,
            &router,
            "DescribeVpcEndpoints",
            &indexed("VpcEndpointId", &[endpoint_id.as_str()]),
        )
        .await;
        let announced = dns_names(row, &described);
        assert_eq!(
            announced.len(),
            expected_entries,
            "case {row:?}: expected {expected_entries} entries, got {announced:?}"
        );
        for name in &announced {
            assert_eq!(
                name, UNSERVED_HOST,
                "case {row:?}: expected every rebuilt entry to announce {UNSERVED_HOST:?}, got \
                 {announced:?}"
            );
        }
    }
}
