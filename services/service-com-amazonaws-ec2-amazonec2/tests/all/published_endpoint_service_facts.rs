// SPDX-License-Identifier: CC0-1.0

//! The per-service facts `DescribeVpcEndpointServices` publishes for an endpoint service Amazon
//! Web Services offers, driven over the wire this service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rules under test, each a fact of the published SERVICE rather than something derived from
//! its name or from the way it is reached:
//!
//! * "The private DNS name for the service" (`ServiceDetail$PrivateDnsName`) is the host the
//!   catalogue records for that service under the domain its name family names — which is not
//!   always the host form of its endpoint service label — and "the private DNS names assigned to
//!   the VPC endpoint service" (`ServiceDetail$PrivateDnsNames`) is every name it answers that
//!   API on: that name, its dual-stack `api.aws` sibling when the service answers on IPv6, and
//!   the FIPS pair when the service answers a FIPS endpoint.
//! * "The supported IP address types" (`ServiceDetail$SupportedIpAddressTypes`) is exactly the
//!   address families the catalogue records for that service — so a service Amazon Web Services
//!   publishes for IPv4 alone is reported on IPv4 alone — and the dual-stack name above is
//!   published for exactly the services that report IPv6.
//! * A `service-name` filter answers every endpoint service of the catalogue whose name matches
//!   and nothing else, each with its own id: a family published as several endpoint services
//!   (a second plane, a FIPS endpoint) carries one entry per published member.
//!
//! The rows span what the rules generalise over: services from each of the three name families
//! Amazon Web Services publishes endpoint services under (`com.amazonaws`, `aws.api`, `api.aws`),
//! a global service, services whose published host differs from their label (one of them a
//! dotted host), a service published for IPv4 alone, a FIPS endpoint service beside the plain
//! service of the same family, a service that publishes no public name at all, and Regions with
//! three and four zones.
//!
//! The catalogue's source is the Amazon Web Services PrivateLink User Guide's list of the
//! services that integrate with PrivateLink, which gives each service's endpoint service name
//! beside the private DNS name it answers on; the rows below take services that guide lists
//! rather than the one service a recorded call happened to ask about.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, emulator, indexed};
use super::vpc_endpoint_services::is_derived_service_id;
use super::wire::{self, param};

/// `IpAddressType` enum members, as `ServiceDetail$SupportedIpAddressTypes` reports them.
const IPV4: &str = "ipv4";
const IPV6: &str = "ipv6";

/// Both families, in the order the enum declares its members.
const DUAL_STACK: &[&str] = &[IPV4, IPV6];

/// IPv4 alone, which is what a service Amazon Web Services publishes for IPv4 only reports.
const IPV4_ONLY: &[&str] = &[IPV4];

/// One row: an endpoint service of the catalogue and the facts it publishes.
struct Row {
    case: &'static str,
    region: &'static str,
    service_name: &'static str,
    /// The default public DNS name the service publishes, or `None` for one that publishes none.
    private_dns_name: Option<&'static str>,
    /// Every name the service reports as assigned to it, in the order it reports them.
    published: &'static [&'static str],
    /// The address families the service answers on.
    address_types: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        // Amazon Kinesis Data Streams publishes `com.amazonaws.<region>.kinesis-streams` and
        // answers its API on `kinesis.<region>.amazonaws.com`, so the published name is not the
        // host form of the label.
        case: "a service whose published host is not its label",
        region: "us-west-2",
        service_name: "com.amazonaws.us-west-2.kinesis-streams",
        private_dns_name: Some("kinesis.us-west-2.amazonaws.com"),
        published: &[
            "kinesis.us-west-2.amazonaws.com",
            "kinesis.us-west-2.api.aws",
            "kinesis-fips.us-west-2.amazonaws.com",
            "kinesis-fips.us-west-2.api.aws",
        ],
        address_types: DUAL_STACK,
    },
    Row {
        // Amazon Data Firehose, published as `com.amazonaws.<region>.kinesis-firehose` and
        // answered on `firehose.<region>.amazonaws.com`, described in a three-zone Region.
        case: "the same, in another Region",
        region: "eu-west-1",
        service_name: "com.amazonaws.eu-west-1.kinesis-firehose",
        private_dns_name: Some("firehose.eu-west-1.amazonaws.com"),
        published: &[
            "firehose.eu-west-1.amazonaws.com",
            "firehose.eu-west-1.api.aws",
            "firehose-fips.eu-west-1.amazonaws.com",
            "firehose-fips.eu-west-1.api.aws",
        ],
        address_types: DUAL_STACK,
    },
    Row {
        // The CloudWatch RUM data plane: published as `com.amazonaws.<region>.rum-dataplane`
        // and answered on the plane's own dotted host.
        case: "a data plane whose published host is dotted",
        region: "us-west-2",
        service_name: "com.amazonaws.us-west-2.rum-dataplane",
        private_dns_name: Some("dataplane.rum.us-west-2.amazonaws.com"),
        published: &[
            "dataplane.rum.us-west-2.amazonaws.com",
            "dataplane.rum.us-west-2.api.aws",
            "dataplane.rum-fips.us-west-2.amazonaws.com",
            "dataplane.rum-fips.us-west-2.api.aws",
        ],
        address_types: DUAL_STACK,
    },
    Row {
        // The Amazon EMR session service cell: one name, no FIPS endpoint, IPv4 only.
        case: "a service published for IPv4 alone",
        region: "us-west-2",
        service_name: "aws.api.us-west-2.emr-service-cell01",
        private_dns_name: Some("emr-service-cell01.us-west-2.api.aws"),
        published: &["emr-service-cell01.us-west-2.api.aws"],
        address_types: IPV4_ONLY,
    },
    Row {
        // The FIPS endpoint of AWS X-Ray, published as an endpoint service of its own: IPv4
        // only, so the dual-stack name is not among the names it publishes.
        case: "a FIPS endpoint service published for IPv4 alone",
        region: "us-west-2",
        service_name: "com.amazonaws.us-west-2.xray-fips",
        private_dns_name: Some("xray-fips.us-west-2.amazonaws.com"),
        published: &["xray-fips.us-west-2.amazonaws.com"],
        address_types: IPV4_ONLY,
    },
    Row {
        // The plain X-Ray service of the same family, which answers on both families and
        // publishes the FIPS pair beside its own names.
        case: "the dual-stack service of that same family",
        region: "us-west-2",
        service_name: "com.amazonaws.us-west-2.xray",
        private_dns_name: Some("xray.us-west-2.amazonaws.com"),
        published: &[
            "xray.us-west-2.amazonaws.com",
            "xray.us-west-2.api.aws",
            "xray-fips.us-west-2.amazonaws.com",
            "xray-fips.us-west-2.api.aws",
        ],
        address_types: DUAL_STACK,
    },
    Row {
        // Amazon CodeCatalyst answers from one global estate and has no FIPS endpoint, so it
        // publishes the one global name — reported from any Region's endpoint.
        case: "a global service with no FIPS endpoint",
        region: "us-west-2",
        service_name: "aws.api.global.codecatalyst",
        private_dns_name: Some("codecatalyst.global.api.aws"),
        published: &["codecatalyst.global.api.aws"],
        address_types: DUAL_STACK,
    },
    Row {
        // A service of the `api.aws` name family: its own name is already in the dual-stack
        // domain, so it has the one domain, and its FIPS name sits beside it there.
        case: "a service of the api.aws name family",
        region: "us-west-2",
        service_name: "api.aws.us-west-2.cassandra-streams",
        private_dns_name: Some("cassandra-streams.us-west-2.api.aws"),
        published: &[
            "cassandra-streams.us-west-2.api.aws",
            "cassandra-streams-fips.us-west-2.api.aws",
        ],
        address_types: DUAL_STACK,
    },
    Row {
        // The AWS IoT Core data plane publishes no default public DNS name at all, so it reports
        // neither the name nor a set of them.
        case: "a service that publishes no public name",
        region: "us-west-2",
        service_name: "com.amazonaws.us-west-2.iot.data",
        private_dns_name: None,
        published: &[],
        address_types: DUAL_STACK,
    },
];

/// The one `serviceDetailSet` item `DescribeVpcEndpointServices` answers in `region` for exactly
/// one service name, as that call's own 200 body.
async fn described(case: &str, router: &MultiServiceRouter, row: &Row) -> String {
    let (status, body) = call(
        router,
        row.region,
        "DescribeVpcEndpointServices",
        &indexed("ServiceName", &[row.service_name]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {}, got {status} with body {body}",
        row.service_name
    );
    body
}

/// The reported entries of the `set` member of the one service detail `body` carries, as the
/// text of each entry's `member` child (or of the entry itself when `member` is empty).
fn entries(case: &str, body: &str, set: &str, member: &str) -> Vec<String> {
    let document = wire::document(case, body);
    let detail = document
        .descendants()
        .find(|node| node.is_element() && wire::child(*node, "serviceName").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reported endpoint service in {body}"));
    wire::set_items(detail, set)
        .into_iter()
        .map(|item| {
            if member.is_empty() {
                item.text().unwrap_or_default().to_string()
            } else {
                wire::child_text(item, member).unwrap_or_default()
            }
        })
        .collect()
}

/// One scalar member of the one service detail `body` carries.
fn member_of(case: &str, body: &str, name: &str) -> Option<String> {
    let document = wire::document(case, body);
    let detail = document
        .descendants()
        .find(|node| node.is_element() && wire::child(*node, "serviceName").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reported endpoint service in {body}"));
    wire::child_text(detail, name)
}

/// Rule: the names a published endpoint service reports are the ones the catalogue records for
/// that service — its published host under the domain its name family names, the dual-stack
/// sibling when it answers on IPv6, and the FIPS pair when it answers a FIPS endpoint.
#[tokio::test]
async fn the_published_names_are_the_ones_the_catalog_records_for_the_service() {
    let (router, _engine) = emulator();

    for row in ROWS {
        let case = format!("{} ({})", row.case, row.service_name);
        let body = described(&case, &router, row).await;

        let reported = member_of(&case, &body, "privateDnsName");
        assert_eq!(
            reported.as_deref(),
            row.private_dns_name,
            "case {case:?}: expected privateDnsName {:?}, got {reported:?}",
            row.private_dns_name
        );

        let published = entries(&case, &body, "privateDnsNameSet", "privateDnsName");
        let expected: Vec<String> = row.published.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(
            published, expected,
            "case {case:?}: expected the assigned names {expected:?}, got {published:?}"
        );
    }
}

/// Rule: the address families a published endpoint service reports are exactly the ones the
/// catalogue records for it, and it publishes its dual-stack `api.aws` name in the domain its own
/// name does NOT sit in exactly when it answers on IPv6.
#[tokio::test]
async fn the_address_families_are_the_ones_the_catalog_records_for_the_service() {
    let (router, _engine) = emulator();

    for row in ROWS {
        let case = format!("{} ({})", row.case, row.service_name);
        let body = described(&case, &router, row).await;

        let reported = entries(&case, &body, "supportedIpAddressTypeSet", "");
        let expected: Vec<String> = row
            .address_types
            .iter()
            .map(|address_type| (*address_type).to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected supportedIpAddressTypeSet {expected:?}, got {reported:?}"
        );

        // The two readings of one fact: a service named under `amazonaws.com` answers its API on
        // the dual-stack `api.aws` domain exactly when it answers on IPv6.
        let answers_ipv6 = reported.iter().any(|address_type| address_type == IPV6);
        let named_in_dual_stack_domain = row
            .private_dns_name
            .is_some_and(|name| name.ends_with(".api.aws"));
        if !named_in_dual_stack_domain {
            let dual_stack_names = row
                .published
                .iter()
                .filter(|name| name.ends_with(".api.aws"))
                .count();
            assert_eq!(
                dual_stack_names > 0,
                answers_ipv6 && row.private_dns_name.is_some(),
                "case {case:?}: a service answering {reported:?} publishes a dual-stack name \
                 only when it answers on IPv6, got the names {:?}",
                entries(&case, &body, "privateDnsNameSet", "privateDnsName")
            );
        }
    }
}

/// One filter row: the `service-name` pattern a client narrows the catalogue by, and the names
/// every endpoint service it answers carries, in report order.
struct FilterRow {
    case: &'static str,
    pattern: &'static str,
    names: &'static [&'static str],
}

/// Families published as several endpoint services, each matched by one pattern.
const FILTER_ROWS: &[FilterRow] = &[
    FilterRow {
        case: "a service and its FIPS endpoint",
        pattern: "com.amazonaws.us-west-2.xray*",
        names: &[
            "com.amazonaws.us-west-2.xray",
            "com.amazonaws.us-west-2.xray-fips",
        ],
    },
    FilterRow {
        case: "a service, a second plane of it and its FIPS endpoint",
        pattern: "com.amazonaws.us-west-2.healthlake*",
        names: &[
            "com.amazonaws.us-west-2.healthlake",
            "com.amazonaws.us-west-2.healthlake-datatransformation",
            "com.amazonaws.us-west-2.healthlake-fips",
        ],
    },
    FilterRow {
        case: "two generations of one API",
        pattern: "com.amazonaws.us-west-2.waf*",
        names: &[
            "com.amazonaws.us-west-2.waf-regional",
            "com.amazonaws.us-west-2.wafv2",
        ],
    },
    FilterRow {
        // One pattern over two name FAMILIES: the table API under `com.amazonaws` and the
        // streams API under `api.aws`, reported in name order.
        case: "one pattern spanning two name families",
        pattern: "*cassandra*",
        names: &[
            "api.aws.us-west-2.cassandra-streams",
            "com.amazonaws.us-west-2.cassandra",
        ],
    },
];

/// Rule: a `service-name` filter answers every endpoint service of the catalogue whose name
/// matches it and nothing else, each with its own id, and reports the same selection as names.
#[tokio::test]
async fn a_service_name_filter_answers_every_published_member_of_the_family() {
    let (router, _engine) = emulator();

    for row in FILTER_ROWS {
        let case = format!("{} ({})", row.case, row.pattern);
        let (status, body) = call(
            &router,
            "us-west-2",
            "DescribeVpcEndpointServices",
            &[
                param("Filter.1.Name", "service-name"),
                param("Filter.1.Value.1", row.pattern),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );

        let document = wire::document(&case, &body);
        let root = document.root_element();
        let details = wire::set_items(root, "serviceDetailSet");
        let reported: Vec<String> = details
            .iter()
            .map(|detail| wire::child_text(*detail, "serviceName").unwrap_or_default())
            .collect();
        let expected: Vec<String> = row.names.iter().map(|name| (*name).to_string()).collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the endpoint services {expected:?}, got {reported:?}"
        );

        // "The supported services" (`DescribeVpcEndpointServicesResult$ServiceNames`) reports
        // the same selection as names.
        let names: Vec<String> = wire::set_items(root, "serviceNameSet")
            .into_iter()
            .map(|item| item.text().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected serviceNameSet {expected:?}, got {names:?}"
        );

        // Each matched endpoint service is a service of its own: its own published id, and no
        // two of them share one.
        let mut ids: Vec<String> = details
            .iter()
            .map(|detail| wire::child_text(*detail, "serviceId").unwrap_or_default())
            .collect();
        for (name, id) in reported.iter().zip(&ids) {
            assert!(
                is_derived_service_id(id),
                "case {case:?}: expected a published endpoint service id for {name}, got {id:?}"
            );
        }
        let reported_ids = ids.clone();
        ids.sort();
        ids.dedup();
        assert_eq!(
            ids.len(),
            reported.len(),
            "case {case:?}: expected one id per matched endpoint service, got {reported_ids:?}"
        );
    }
}
