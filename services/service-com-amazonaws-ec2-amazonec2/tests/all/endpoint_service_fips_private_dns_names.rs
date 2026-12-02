// SPDX-License-Identifier: CC0-1.0

//! The FIPS counterpart of a published endpoint service's default public DNS name, driven over
//! the wire the service actually speaks: `ec2Query` (README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! The rule under test: "the private DNS names assigned to the VPC endpoint service"
//! (`smithy_query(query="doc",shape="ServiceDetail",member="PrivateDnsNames")`) is EVERY name
//! the service answers its API on, and one service answers on several because of two
//! independent facts of Amazon Web Services' naming:
//!
//! * the DOMAIN — a service named under `<host>.<region>.amazonaws.com` answers the same API on
//!   its dual-stack `<host>.<region>.api.aws` name, while a service whose own name is already
//!   under that domain has the one domain;
//! * the FIPS endpoint — a service answers it at `<service>-fips.<region>.<domain>` beside
//!   `<service>.<region>.<domain>`, where `<service>` is the component of the host next to the
//!   Region, unless the service's own name IS that endpoint's.
//!
//! The same DERIVATION answers what an interface endpoint with private DNS on intercepts for
//! its service, a private hosted zone carrying "a record set for the default public DNS name
//! for the service" (`CreateVpcEndpointRequest$PrivateDnsEnabled`) — but only that DEFAULT name,
//! on each domain the service answers it: the names its FIPS endpoint answers on are another
//! endpoint's, so the second test drives the create and counts the entries the endpoint carries
//! for the service rather than writing the names down twice. The HOST each entry announces is
//! `vpc_endpoint_announced_dns_entries.rs`'s rule.
//!
//! The rows span what the rule generalises over: a one-component label, a DOTTED label whose
//! host form reverses its components (so the `-fips` suffix lands on the component next to the
//! Region rather than at the front of the host), a label that already names a FIPS endpoint, a
//! service of the `api.aws` name family, and a service that publishes no default public name at
//! all.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, indexed};
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// One row: a published endpoint service and the names it must report as assigned to it, in
/// order, with `{region}` standing for the Region the call is made in.
struct Row {
    case: &'static str,
    service_name: &'static str,
    published: &'static [&'static str],
    /// How many of those names ONE ENDPOINT's private hosted zones answer: the service's
    /// DEFAULT public name on each domain it answers it — two for a service named under
    /// `amazonaws.com` (that name and its dual-stack `api.aws` sibling), one for a service whose
    /// own name is already under `api.aws` — and never the pair its FIPS endpoint answers on,
    /// which the catalog publishes beside them.
    intercepted: usize,
}

/// The services under test, with the names each publishes.
const ROWS: [Row; 5] = [
    Row {
        case: "a one-component label",
        service_name: "com.amazonaws.{region}.sqs",
        published: &[
            "sqs.{region}.amazonaws.com",
            "sqs.{region}.api.aws",
            "sqs-fips.{region}.amazonaws.com",
            "sqs-fips.{region}.api.aws",
        ],
        intercepted: 2,
    },
    Row {
        // `com.amazonaws.<region>.codeartifact.repositories` is the service reached at
        // `repositories.codeartifact.<region>.…`, so its FIPS endpoint is
        // `repositories.codeartifact-fips.<region>.…`.
        case: "a dotted label, whose host form reverses it",
        service_name: "com.amazonaws.{region}.codeartifact.repositories",
        published: &[
            "repositories.codeartifact.{region}.amazonaws.com",
            "repositories.codeartifact.{region}.api.aws",
            "repositories.codeartifact-fips.{region}.amazonaws.com",
            "repositories.codeartifact-fips.{region}.api.aws",
        ],
        intercepted: 2,
    },
    Row {
        // The FIPS endpoint of AWS KMS is published as an endpoint service of its own: it
        // already names that endpoint, so there is no second FIPS name beside it.
        case: "a label that already names a FIPS endpoint",
        service_name: "com.amazonaws.{region}.kms-fips",
        published: &["kms-fips.{region}.amazonaws.com", "kms-fips.{region}.api.aws"],
        intercepted: 2,
    },
    Row {
        case: "a service of the api.aws name family",
        service_name: "api.aws.{region}.cassandra-streams",
        published: &[
            "cassandra-streams.{region}.api.aws",
            "cassandra-streams-fips.{region}.api.aws",
        ],
        intercepted: 1,
    },
    Row {
        // A gateway service is reached through its prefix list in a route table: it publishes
        // no default public name, so it reports no name set at all.
        case: "a service that publishes no default public name",
        service_name: "com.amazonaws.{region}.dynamodb",
        published: &[],
        intercepted: 0,
    },
];

/// `value` with `{region}` replaced by the Region under test.
fn in_region(value: &str) -> String {
    value.replace("{region}", REGION)
}

/// The names `DescribeVpcEndpointServices` reports as assigned to `service_name`, in the order
/// it reports them — read out of each `privateDnsNameSet` so the service's own
/// `privateDnsName` member is never mistaken for one of them.
async fn published_names(
    case: &str,
    router: &MultiServiceRouter,
    service_name: &str,
) -> Vec<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeVpcEndpointServices",
        &indexed("ServiceName", &[service_name]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {service_name}, got {status} with body {body}"
    );
    elements(&body, "privateDnsNameSet")
        .iter()
        .flat_map(|set| elements(set, "privateDnsName"))
        .collect()
}

/// Rule: the catalog reports every name the service answers on — each domain it is named in,
/// and the FIPS endpoint's name beside its own.
#[tokio::test]
async fn the_catalog_reports_each_services_fips_name_beside_its_own() {
    let router = super::ec2_query::emulator().0;

    for row in &ROWS {
        let service_name = in_region(row.service_name);
        let case = format!("{} ({service_name})", row.case);
        let expected: Vec<String> = row.published.iter().map(|name| in_region(name)).collect();
        let reported = published_names(&case, &router, &service_name).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the assigned names {expected:?}, got {reported:?}"
        );
    }
}

/// Rule: an interface endpoint with private DNS on intercepts the service's DEFAULT public name
/// on each domain it answers it — one entry per such name beside the endpoint's own regional and
/// zonal entries — and never the names the service's FIPS endpoint answers on, which the catalog
/// publishes beside them.
#[tokio::test]
async fn an_interface_endpoint_intercepts_the_services_default_name_on_each_domain() {
    let router = super::ec2_query::emulator().0;
    let case = "the network";

    let (status, body) = call(
        &router,
        REGION,
        "CreateVpc",
        &[param("CidrBlock", "10.93.0.0/16")],
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: expected a VPC, got {body}");
    let vpc_id = element(&body, "vpcId").expect("the created VPC carries an id");
    // A VPC you create has DNS hostnames off, and a private hosted zone needs them on.
    let (status, body) = call(
        &router,
        REGION,
        "ModifyVpcAttribute",
        &[
            param("VpcId", &vpc_id),
            param("EnableDnsHostnames.Value", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the attribute set, got {body}"
    );
    let (status, body) = call(
        &router,
        REGION,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("CidrBlock", "10.93.1.0/24"),
            param("AvailabilityZone", &format!("{REGION}a")),
        ],
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: expected a subnet, got {body}");
    let subnet_id = element(&body, "subnetId").expect("the created subnet carries an id");

    // Every row whose service publishes names at all, each reached through an interface
    // endpoint of its own in the one network.
    for row in ROWS.iter().filter(|row| !row.published.is_empty()) {
        let service_name = in_region(row.service_name);
        let case = format!("an endpoint to {service_name}");
        let published = published_names(&case, &router, &service_name).await;
        let (status, body) = call(
            &router,
            REGION,
            "CreateVpcEndpoint",
            &[
                param("VpcId", &vpc_id),
                param("ServiceName", &service_name),
                param("VpcEndpointType", "Interface"),
                param("PrivateDnsEnabled", "true"),
                param("SubnetId.1", &subnet_id),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the endpoint to be created, got {status} with {body}"
        );
        let endpoint_id = element(&body, "vpcEndpointId").expect("the endpoint carries an id");
        let answered = elements(&body, "dnsName");
        // One regional entry, one for the endpoint's one subnet, and one per name its private
        // hosted zones answer. Every entry announces the host this emulator is reached at
        // (`vpc_endpoint_announced_dns_entries.rs`), so the count is what says which names the
        // endpoint intercepts — and none of the names the SERVICE publishes is ever announced
        // as that address.
        let expected_entries = 2 + row.intercepted;
        assert_eq!(
            answered.len(),
            expected_entries,
            "case {case:?}: expected {expected_entries} DNS entries for the {} name(s) this \
             endpoint intercepts of {published:?}, got {answered:?}",
            row.intercepted
        );
        for name in &published {
            assert!(
                !answered.contains(name),
                "case {case:?}: the published name {name:?} is the service's own host and must \
                 not be announced as an address, got {answered:?}"
            );
        }
        assert!(
            !endpoint_id.is_empty(),
            "case {case:?}: expected the created endpoint to carry an id, got {body}"
        );
    }
}
