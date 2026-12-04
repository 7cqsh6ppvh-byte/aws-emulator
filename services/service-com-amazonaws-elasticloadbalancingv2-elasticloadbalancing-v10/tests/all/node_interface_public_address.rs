// SPDX-License-Identifier: CC0-1.0

//! WHICH public address a load balancer's own NODE interfaces announce, against the address
//! the load balancer PUBLISHES for a client to reach it at.
//!
//! The rule under test: **"the nodes of an Internet-facing load balancer have public IP
//! addresses. The DNS name of an Internet-facing load balancer is publicly resolvable to the
//! public IP addresses of the nodes" (`LoadBalancer$Scheme`), and `LoadBalancer$DNSName` is
//! "the public DNS name of the load balancer" — so for a load balancer whose nodes carry
//! public addresses, the set of addresses its node interfaces announce
//! (`NetworkInterface$Association$PublicIp`, one interface per enabled Availability Zone,
//! described `ELB <family>/<name>/<id>`) is EXACTLY the set the published name resolves to:
//! the one address this emulator serves that load balancer at, which a connection is
//! accepted at. The nodes of an internal load balancer "have only private IP addresses", so
//! they announce none, and a family that carries no scheme at all announces none either.**
//!
//! The two values are minted from ONE: a client that resolves the published name and a
//! client that reads a zonal entry point out of the account's EC2 inventory — the documented
//! way to find one — are pointed at the same address, instead of at two addresses of which
//! at most one can be served.
//!
//! The rows differ along what the rule generalises over: the FAMILY (Application, Network,
//! and Gateway, which carries no scheme), the SCHEME (`internet-facing`, `internal`, and a
//! request that spells no scheme out, whose documented default is the public one), and HOW
//! MANY Availability Zones the load balancer is placed across (one, two) — and the set a row
//! is judged on is the WHOLE set of its node interfaces, which is what tells one address
//! shared by every node from an address minted per interface. A later `SetSubnets` is the
//! same rule over a zone added after the create.
//!
//! The interfaces are the account's EC2 records, so every read of them goes through EC2's
//! OWN `DescribeNetworkInterfaces` with that service mounted beside this one on one engine
//! (`target_security_group_health_check::emulator_with_ec2`), filtered by the description
//! Elastic Load Balancing gives them; the wire harness (`action`, `call`, `p`) is
//! `provisioning_loop`'s and the ARN's dimension form is `alb_request_metrics`'s.

use std::collections::BTreeSet;
use std::time::Duration;

use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::alb_request_metrics::load_balancer_dimension;
use crate::provisioning_loop::{action, call, p, Reply, REGION};
use crate::target_security_group_health_check::{ec2_ok, emulator_with_ec2, reported};

/// The network every row runs in: one VPC with an internet gateway attached — which AWS
/// requires of a public placement — and three subnets of it, one per zone, so a row can be
/// placed across one zone, two, or a third added later. The zones belong to the Region every
/// request of this crate's suites is signed for.
const VPC_CIDR: &str = "10.93.0.0/16";
const SUBNETS: [(&str, &str); 3] = [
    ("10.93.1.0/24", "us-west-2a"),
    ("10.93.2.0/24", "us-west-2b"),
    ("10.93.3.0/24", "us-west-2c"),
];

/// How long a dial of an announced address is waited for. Generous on purpose: the socket is
/// in this process and the connect returns the moment it is accepted, so the deadline is
/// only here to make a failure a failure rather than a hang.
const BUDGET: Duration = Duration::from_secs(60);

/// One row: the load balancer to create and whether its nodes carry public addresses.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The `Type` the create names (`LoadBalancerTypeEnum`).
    lb_type: &'static str,
    /// The `Scheme` the create names, or `None` for a request that spells none out.
    scheme: Option<&'static str>,
    /// How many of [`SUBNETS`] the load balancer is placed across, which is how many nodes —
    /// and therefore how many interfaces — it holds.
    zones: usize,
    /// Whether this load balancer's nodes carry public addresses at all.
    public_nodes: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "an internet-facing network load balancer in one zone",
        name: "node-addr-net-public-one",
        lb_type: "network",
        scheme: Some("internet-facing"),
        zones: 1,
        public_nodes: true,
    },
    Row {
        case: "an internet-facing network load balancer across two zones",
        name: "node-addr-net-public-two",
        lb_type: "network",
        scheme: Some("internet-facing"),
        zones: 2,
        public_nodes: true,
    },
    Row {
        case: "an internet-facing application load balancer across two zones",
        name: "node-addr-app-public",
        lb_type: "application",
        scheme: Some("internet-facing"),
        zones: 2,
        public_nodes: true,
    },
    Row {
        // "If `scheme` is not specified, the default is internet-facing"
        // (`CreateLoadBalancerInput$Scheme`), so this asks for a public placement too.
        case: "an application load balancer naming no scheme",
        name: "node-addr-app-default",
        lb_type: "application",
        scheme: None,
        zones: 2,
        public_nodes: true,
    },
    Row {
        case: "an internal network load balancer across two zones",
        name: "node-addr-net-private",
        lb_type: "network",
        scheme: Some("internal"),
        zones: 2,
        public_nodes: false,
    },
    Row {
        case: "an internal application load balancer across two zones",
        name: "node-addr-app-private",
        lb_type: "application",
        scheme: Some("internal"),
        zones: 2,
        public_nodes: false,
    },
    Row {
        // "You can't specify a scheme for a Gateway Load Balancer": that family's nodes
        // carry no public address whatever a request spelled out.
        case: "a gateway load balancer across two zones",
        name: "node-addr-gwy",
        lb_type: "gateway",
        scheme: None,
        zones: 2,
        public_nodes: false,
    },
];

/// The account's network: the VPC, its subnets and the security group a load balancer of it
/// is associated with, all made through EC2's own API.
struct Network {
    subnets: Vec<String>,
    security_group: String,
}

async fn seed_network(router: &MultiServiceRouter) -> Network {
    let created = ec2_ok(router, "setup", "CreateVpc", &[p("CidrBlock", VPC_CIDR)]).await;
    let vpc = reported("setup", &created, "vpcId");
    let gateway = ec2_ok(router, "setup", "CreateInternetGateway", &[]).await;
    let gateway = reported("setup", &gateway, "internetGatewayId");
    ec2_ok(
        router,
        "setup",
        "AttachInternetGateway",
        &[p("InternetGatewayId", &gateway), p("VpcId", &vpc)],
    )
    .await;
    let mut subnets: Vec<String> = Vec::new();
    for (cidr, zone) in SUBNETS {
        let created = ec2_ok(
            router,
            "setup",
            "CreateSubnet",
            &[
                p("VpcId", &vpc),
                p("CidrBlock", cidr),
                p("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(reported("setup", &created, "subnetId"));
    }
    let created = ec2_ok(
        router,
        "setup",
        "CreateSecurityGroup",
        &[
            p("VpcId", &vpc),
            p("GroupName", "node-address-group"),
            // `CreateSecurityGroupRequest$Description` travels under its own `xmlName`,
            // `GroupDescription`.
            p("GroupDescription", "a group of this suite"),
        ],
    )
    .await;
    let security_group = reported("setup", &created, "groupId");
    Network {
        subnets,
        security_group,
    }
}

/// What one row's load balancer published: its ARN and the `DNSName` a client is handed.
struct Published {
    arn: String,
    dns_name: String,
}

/// Create the load balancer `row` describes in `network` and answer what it published.
async fn create(router: &MultiServiceRouter, row: &Row, network: &Network) -> Published {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", row.name));
    form.push(p("Type", row.lb_type));
    if let Some(scheme) = row.scheme {
        form.push(p("Scheme", scheme));
    }
    for (index, subnet) in network.subnets.iter().take(row.zones).enumerate() {
        form.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    // A Gateway Load Balancer carries no security group at all.
    if row.lb_type != "gateway" {
        form.push(p("SecurityGroups.member.1", &network.security_group));
    }
    let created = call(router, &form).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: expected the create to be served, got {} body {}",
        row.case, created.status, created.body
    );
    published(row.case, &created)
}

/// The ARN and the `DNSName` of one reply, both of which a created load balancer reports.
fn published(case: &str, reply: &Reply) -> Published {
    Published {
        arn: reply
            .text("LoadBalancerArn")
            .unwrap_or_else(|| panic!("case {case:?}: no LoadBalancerArn in {}", reply.body)),
        dns_name: reply
            .text("DNSName")
            .unwrap_or_else(|| panic!("case {case:?}: no DNSName in {}", reply.body)),
    }
}

/// How the account's EC2 inventory describes an interface of the load balancer `arn` names:
/// `ELB` and the `<family>/<name>/<id>` resource path of its own ARN, which is also how a
/// client filters a describe for it.
fn interface_description(arn: &str) -> String {
    format!("ELB {}", load_balancer_dimension(arn))
}

/// An EC2 client over the in-process callback this emulator routes on: no socket is opened
/// and the endpoint URL is only the address that transport routes by.
fn ec2_client(router: &MultiServiceRouter) -> ::aws_sdk_ec2::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}

/// The node interfaces of the load balancer `arn` names, as EC2 reports them to a client
/// filtering by their description.
async fn node_interfaces(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    arn: &str,
) -> Vec<::aws_sdk_ec2::types::NetworkInterface> {
    let described = ec2
        .describe_network_interfaces()
        .filters(
            ::aws_sdk_ec2::types::Filter::builder()
                .name("description")
                .values(interface_description(arn))
                .build(),
        )
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must report the account's network interfaces: {error:?}")
        });
    described.network_interfaces.unwrap_or_default()
}

/// Every public address those interfaces ANNOUNCE, as a set: one address per node of the
/// load balancer, and nothing for a node that announces none.
fn announced(interfaces: &[::aws_sdk_ec2::types::NetworkInterface]) -> BTreeSet<String> {
    interfaces
        .iter()
        .filter_map(|interface| {
            interface
                .association()
                .and_then(|association| association.public_ip())
        })
        .map(str::to_string)
        .collect()
}

/// The published value split into the host a client resolves and the port the socket this
/// emulator serves the load balancer on answers at — `None` for a published name that is no
/// address of this emulator at all, which is what a family that gets no socket publishes.
fn served_address(dns_name: &str) -> Option<(String, u16)> {
    let address: std::net::SocketAddr = dns_name.parse().ok()?;
    Some((address.ip().to_string(), address.port()))
}

/// Assert that the address a node ANNOUNCES is an address of THIS machine, and that the
/// socket the load balancer publishes really answers on the port that published value carries.
///
/// What the announced address IS is decided by the caller's own equality assertion against the
/// published host; what this adds is that the value is an address of the loopback interface the
/// core binds its listeners on — never a routable-looking literal nothing here answers at — and
/// that a connection on the published port is accepted, so a published value behind which no
/// socket was opened fails the suite. Only the PORT is taken from the published value for the
/// dial, exactly as the crate's own exchange does
/// (`published_address_by_family_and_scheme::accepts_a_connection`) and as the router's own
/// suite does: the core binds its listeners on this machine, so the dial names the loopback
/// literal itself.
async fn accepts_a_connection(case: &str, address: &str, port: u16) {
    let announced: std::net::Ipv4Addr = address.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: expected an announced IPv4 address, got {address:?} ({error})")
    });
    assert!(
        announced.is_loopback(),
        "case {case:?}: expected an address on an interface of this machine, got {announced}"
    );
    let dialed = tokio::time::timeout(
        BUDGET,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await;
    assert!(
        matches!(dialed, Ok(Ok(_))),
        "case {case:?}: expected the announced node address {announced} to accept a connection \
         on port {port}, got {dialed:?}"
    );
}

/// Judge one row's interfaces: how many there are, and the set of addresses they announce
/// against the set the published name resolves to.
async fn assert_nodes_announce_the_published_address(
    router: &MultiServiceRouter,
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    publication: &Published,
    zones: usize,
    public_nodes: bool,
) {
    let interfaces = node_interfaces(ec2, case, &publication.arn).await;
    assert_eq!(
        interfaces.len(),
        zones,
        "case {case:?}: expected one node interface per enabled zone, got {} described {:?}",
        interfaces.len(),
        interface_description(&publication.arn)
    );
    let announced = announced(&interfaces);
    let resolves_to: BTreeSet<String> = match (public_nodes, served_address(&publication.dns_name))
    {
        // A load balancer whose nodes carry public addresses publishes the address this
        // emulator serves it at, and that one address is what its name resolves to.
        (true, Some((host, _port))) => BTreeSet::from([host]),
        // A public placement this emulator serves at no address of its own would resolve to
        // the addresses of Amazon's pool its nodes were given, which a client cannot reach:
        // no row of this suite is in that position, so the published value is held to being
        // an address.
        (true, None) => panic!(
            "case {case:?}: expected the published value to be an address this emulator \
             serves, got {:?}",
            publication.dns_name
        ),
        // "The nodes of an internal load balancer have only private IP addresses", and a
        // Gateway Load Balancer's carry none either.
        (false, _) => BTreeSet::new(),
    };
    assert_eq!(
        announced, resolves_to,
        "case {case:?}: expected the nodes to announce exactly the address {:?} resolves to, \
         got {announced:?}",
        publication.dns_name
    );
    for address in &announced {
        let (_host, port) = served_address(&publication.dns_name)
            .unwrap_or_else(|| panic!("case {case:?}: no served port in {:?}", publication.dns_name));
        accepts_a_connection(case, address, port).await;
    }
    // The published value is one value: a later read of the load balancer reports the same
    // name the nodes were judged against.
    let mut form = action("DescribeLoadBalancers");
    form.push(p("LoadBalancerArns.member.1", &publication.arn));
    let read = call(router, &form).await;
    assert_eq!(
        read.text("DNSName").as_deref(),
        Some(publication.dns_name.as_str()),
        "case {case:?}: expected the stored load balancer to report the published name, got {}",
        read.body
    );
}

/// RULE: for every load balancer whose nodes carry public addresses, the set of addresses its
/// node interfaces announce is exactly the set its published `DNSName` resolves to — the one
/// address this emulator serves it at, which accepts a connection — and a load balancer whose
/// nodes carry none announces none.
#[tokio::test]
async fn a_nodes_announced_address_is_the_one_the_published_name_resolves_to() {
    let router = emulator_with_ec2();
    let network = seed_network(&router).await;
    let ec2 = ec2_client(&router);

    for row in ROWS {
        let publication = create(&router, row, &network).await;
        assert_nodes_announce_the_published_address(
            &router,
            &ec2,
            row.case,
            &publication,
            row.zones,
            row.public_nodes,
        )
        .await;
    }
}

/// RULE, over a zone added AFTER the create: a `SetSubnets` that attaches the load balancer
/// to a further subnet places a node there too, and that node announces the same published
/// address as the ones already placed — the name the load balancer publishes is unchanged, so
/// the two sets stay equal.
#[tokio::test]
async fn a_zone_added_later_announces_the_same_published_address() {
    let case = "an internet-facing application load balancer given a third zone";
    let router = emulator_with_ec2();
    let network = seed_network(&router).await;
    let ec2 = ec2_client(&router);

    let row = Row {
        case,
        name: "node-addr-app-resubnetted",
        lb_type: "application",
        scheme: Some("internet-facing"),
        zones: 2,
        public_nodes: true,
    };
    let publication = create(&router, &row, &network).await;
    assert_nodes_announce_the_published_address(
        &router, &ec2, case, &publication, row.zones, true,
    )
    .await;

    let mut form = action("SetSubnets");
    form.push(p("LoadBalancerArn", &publication.arn));
    for (index, subnet) in network.subnets.iter().enumerate() {
        form.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let resubnetted = call(&router, &form).await;
    assert_eq!(
        resubnetted.status, 200,
        "case {case:?}: expected SetSubnets to be served, got {} body {}",
        resubnetted.status, resubnetted.body
    );

    assert_nodes_announce_the_published_address(
        &router,
        &ec2,
        case,
        &publication,
        network.subnets.len(),
        true,
    )
    .await;
}
