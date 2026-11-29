// SPDX-License-Identifier: CC0-1.0

//! The network interfaces a VPC-access domain's data nodes hold, and the hold they have on
//! the subnets they sit in.
//!
//! RULE: a domain created with `VPCOptions` runs inside the account's VPC, and its presence
//! there is one elastic network interface per DATA NODE in the subnets the request named —
//! created and managed by the service (`NetworkInterface$RequesterManaged`), described by the
//! fixed text `ES ` followed by the request's `DomainName`, holding a private address of the
//! subnet it sits in, and `in-use` while the domain exists. Those interfaces hold their
//! subnets the way anything else in a subnet does, so `ec2:DeleteSubnet` is refused with
//! `DependencyViolation` until the domain that placed them is deleted, and is served once it
//! is. A domain created with no `VPCOptions` is reached on a public endpoint and holds none.
//!
//! A network interface is Amazon EC2's resource, so this suite mounts Amazon EC2 beside this
//! service on ONE shared engine ([`Emulator::with_network`]) and reads every interface back
//! through EC2's own `DescribeNetworkInterfaces` — the inventory the interfaces live in —
//! rather than out of this service's store. The router's own
//! `opensearch_domain_vpc_network_interfaces` suite drives the other half of the rule, where
//! a change that re-provisions the cluster replaces them.
//!
//! The rows differ along what the rule generalises over: how many subnets the placement
//! names, how many data nodes the cluster runs, how many of them share a subnet, whether the
//! placement names a security group, and whether the domain is in a VPC at all.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;

use serde_json::{json, Value};

use super::domain_lifecycle::{Emulator, REGION};

/// The engine release every domain below runs.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The instance type every domain below runs its data nodes on.
const INSTANCE_TYPE: &str = "t3.small.search";

/// `NetworkInterface$Status` of an interface something holds, which is the status the
/// interfaces of a domain of the account are read under.
const IN_USE: &str = "in-use";

/// EC2's error code for a resource that still holds a place in what the request would
/// delete.
const DEPENDENCY_VIOLATION: &str = "DependencyViolation";

/// The address prefix the suite's VPC is created with; each subnet takes one `/24` of it.
const CIDR_PREFIX: &str = "10.150";

/// The zones the suite's subnets are created in, one subnet per zone.
const ZONES: &[&str] = &["us-east-1a", "us-east-1b"];

/// How the service describes the interfaces of one domain: the FIXED text `ES ` and the
/// `DomainName` the create named, written out here rather than read off the handler, so this
/// suite asserts the description AWS publishes rather than whatever the handler produces.
fn interface_description(domain_name: &str) -> String {
    format!("ES {domain_name}")
}

/// The Amazon EC2 client for this emulator, over the in-process callback — the same seam a
/// handler reaches another service through.
fn ec2(emulator: &Emulator) -> ::aws_sdk_ec2::Client {
    let callback = emulator.callback();
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}

/// The network every row below is placed in, minted through Amazon EC2 itself so every
/// identifier a request carries is one that service handed out: `(subnet ids, security group
/// id)`, one subnet per zone of [`ZONES`].
async fn given_network(client: &::aws_sdk_ec2::Client) -> (Vec<String>, String) {
    let vpc = client
        .create_vpc()
        .cidr_block(format!("{CIDR_PREFIX}.0.0/16"))
        .send()
        .await
        .expect("setup: EC2 must create the VPC")
        .vpc
        .and_then(|vpc| vpc.vpc_id)
        .expect("setup: the created VPC must carry an id");
    let mut subnets = Vec::new();
    for (index, zone) in ZONES.iter().enumerate() {
        subnets.push(
            client
                .create_subnet()
                .vpc_id(&vpc)
                .cidr_block(subnet_block(index))
                .availability_zone(*zone)
                .send()
                .await
                .expect("setup: EC2 must create the subnet")
                .subnet
                .and_then(|subnet| subnet.subnet_id)
                .expect("setup: the created subnet must carry an id"),
        );
    }
    let group = client
        .create_security_group()
        .group_name("opensearch-domain-nodes")
        .description("the group a VPC-access domain placement names")
        .vpc_id(&vpc)
        .send()
        .await
        .expect("setup: EC2 must create the security group")
        .group_id
        .expect("setup: the created group must carry an id");
    (subnets, group)
}

/// The CIDR block the `index`-th subnet of the suite's VPC is created with, which is the
/// range the address of an interface in it has to come out of.
fn subnet_block(index: usize) -> String {
    format!("{CIDR_PREFIX}.{}.0/24", index + 1)
}

/// Whether `address` falls inside the `/24` block the `index`-th subnet holds.
///
/// Read off the octets rather than by text, so an address of another block cannot pass by
/// sharing a prefix string.
fn inside_subnet(index: usize, address: &str) -> bool {
    let Ok(parsed) = address.parse::<Ipv4Addr>() else {
        return false;
    };
    let octets = parsed.octets();
    let expected: Vec<u8> = CIDR_PREFIX
        .split('.')
        .filter_map(|part| part.parse::<u8>().ok())
        .collect();
    expected.len() == 2
        && octets[0] == expected[0]
        && octets[1] == expected[1]
        && usize::from(octets[2]) == index + 1
}

/// One placement to create, and what it has to produce in the account's VPC.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The subnets `VPCOptions$SubnetIds` names, as indexes into the suite's subnets; EMPTY
    /// names no `VPCOptions` at all, which is a domain reached on a public endpoint.
    subnets: &'static [usize],
    /// `ClusterConfig$InstanceCount`: "number of data nodes in the cluster".
    nodes: i32,
    /// Whether the placement names the security group the suite created.
    own_group: bool,
}

/// The table: one row per way a placement differs, plus the absence of one.
const ROWS: &[Row] = &[
    Row {
        case: "a single-zone domain with one data node",
        name: "vpc-eni-one",
        subnets: &[0],
        nodes: 1,
        own_group: true,
    },
    Row {
        case: "a single-zone domain whose two data nodes share one subnet",
        name: "vpc-eni-shared",
        subnets: &[1],
        nodes: 2,
        own_group: false,
    },
    Row {
        case: "a two-zone domain with one data node per zone",
        name: "vpc-eni-spread",
        subnets: &[0, 1],
        nodes: 2,
        own_group: true,
    },
    Row {
        case: "a two-zone domain with two data nodes per zone",
        name: "vpc-eni-doubled",
        subnets: &[0, 1],
        nodes: 4,
        own_group: true,
    },
    Row {
        case: "a domain with no VPCOptions, so it is reached on a public endpoint",
        name: "vpc-eni-public",
        subnets: &[],
        nodes: 2,
        own_group: false,
    },
];

/// The `CreateDomain` body for one row: a VPC-access domain is reached through ONE subnet per
/// Availability Zone it is placed in, so a placement naming several subnets is a zone-aware
/// cluster of that many zones.
fn create_body(row: &Row, subnets: &[String], group: &str) -> Value {
    let mut cluster = json!({ "InstanceType": INSTANCE_TYPE, "InstanceCount": row.nodes });
    if subnets.len() > 1 {
        cluster["ZoneAwarenessEnabled"] = json!(true);
        cluster["ZoneAwarenessConfig"] = json!({ "AvailabilityZoneCount": subnets.len() });
    }
    let mut body = json!({
        "DomainName": row.name,
        "EngineVersion": ENGINE_VERSION,
        "ClusterConfig": cluster,
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if !subnets.is_empty() {
        let mut options = json!({ "SubnetIds": subnets });
        if row.own_group {
            options["SecurityGroupIds"] = json!([group]);
        }
        body["VPCOptions"] = options;
    }
    body
}

/// The interfaces EC2 reports for the domain `domain_name`, read through the two filters the
/// rule is about: the description the service gives them, and the status they are held in.
///
/// The `in-use` read must answer for every interface the description answers for, since a
/// domain's interfaces are held by it for as long as it exists.
async fn domain_interfaces(
    client: &::aws_sdk_ec2::Client,
    case: &str,
    domain_name: &str,
) -> Vec<::aws_sdk_ec2::types::NetworkInterface> {
    let description = interface_description(domain_name);
    let described = |status: Option<&str>| {
        let mut request = client.describe_network_interfaces().filters(
            ::aws_sdk_ec2::types::Filter::builder()
                .name("description")
                .values(description.clone())
                .build(),
        );
        if let Some(status) = status {
            request = request.filters(
                ::aws_sdk_ec2::types::Filter::builder()
                    .name("status")
                    .values(status)
                    .build(),
            );
        }
        request.send()
    };
    let in_use = described(Some(IN_USE))
        .await
        .expect("EC2 must report the account's network interfaces");
    let any_status = described(None)
        .await
        .expect("EC2 must report the account's network interfaces");
    let ids = |reported: &::aws_sdk_ec2::operation::describe_network_interfaces::DescribeNetworkInterfacesOutput| {
        let mut ids: Vec<String> = reported
            .network_interfaces()
            .iter()
            .filter_map(|interface| interface.network_interface_id.clone())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(
        ids(&in_use),
        ids(&any_status),
        "case {case:?}: every interface described {description:?} must be reported {IN_USE}"
    );
    in_use.network_interfaces.unwrap_or_default()
}

#[tokio::test]
async fn every_data_node_of_a_vpc_domain_holds_an_in_use_interface_in_its_subnet() {
    let emulator = Emulator::with_network();
    let client = ec2(&emulator);
    let (subnets, group) = given_network(&client).await;

    // Every address the data nodes of this account were given, so no two of them are reached
    // at one address.
    let mut taken: BTreeSet<String> = BTreeSet::new();

    for row in ROWS {
        let case = row.case;
        let named: Vec<String> = row
            .subnets
            .iter()
            .map(|index| subnets[*index].clone())
            .collect();
        let created = emulator.create(create_body(row, &named, &group)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateDomain must be served, got {} with {}",
            created.status, created.body
        );

        let interfaces = domain_interfaces(&client, case, row.name).await;
        // A domain outside a VPC is reached on a public endpoint, so it holds no interface of
        // the account's network at all.
        if row.subnets.is_empty() {
            assert!(
                interfaces.is_empty(),
                "case {case:?}: a domain outside a VPC must hold no interface, got \
                 {interfaces:?}"
            );
            continue;
        }

        // One interface per DATA NODE, whatever the number of subnets they are spread over.
        assert_eq!(
            interfaces.len(),
            usize::try_from(row.nodes).expect("a positive node count"),
            "case {case:?}: the domain must hold one interface per data node, got \
             {interfaces:?}"
        );
        let mut occupied: BTreeSet<&str> = BTreeSet::new();
        for interface in &interfaces {
            assert_eq!(
                interface.description(),
                Some(interface_description(row.name).as_str()),
                "case {case:?}: the interface must be described for its domain, got \
                 {interface:?}"
            );
            // The service created it to carry the traffic of a domain of the account, so the
            // service manages it — not the caller.
            assert_eq!(
                interface.requester_managed(),
                Some(true),
                "case {case:?}: the interface must be reported as service-managed, got \
                 {interface:?}"
            );
            // It sits in a subnet the placement NAMED, and holds an address of that subnet's
            // own range.
            let subnet = interface
                .subnet_id()
                .unwrap_or_else(|| panic!("case {case:?}: {interface:?} names no subnet"));
            let index = row
                .subnets
                .iter()
                .copied()
                .find(|index| subnets[*index] == subnet)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the interface must sit in one of {named:?}, got {subnet}")
                });
            let address = interface
                .private_ip_address()
                .unwrap_or_else(|| panic!("case {case:?}: {interface:?} holds no address"));
            assert!(
                inside_subnet(index, address),
                "case {case:?}: the address must fall inside {}, got {address}",
                subnet_block(index)
            );
            assert!(
                taken.insert(address.to_string()),
                "case {case:?}: no two data nodes of the account may hold one address, got \
                 {address}"
            );
            // The groups the placement named govern the interface; a placement naming none
            // runs under the VPC's own default group.
            let groups: Vec<&str> = interface
                .groups()
                .iter()
                .filter_map(|held| held.group_id())
                .collect();
            if row.own_group {
                assert_eq!(
                    groups,
                    vec![group.as_str()],
                    "case {case:?}: the interface must carry the group the placement named, \
                     got {groups:?}"
                );
            } else {
                assert_eq!(
                    groups.len(),
                    1,
                    "case {case:?}: an interface of a placement naming no group must carry \
                     the VPC's default group, got {groups:?}"
                );
            }
            occupied.insert(subnet);
        }
        // The nodes are spread over the subnets the placement named: every one of them holds
        // at least one node, since each row runs at least one node per named subnet.
        let distinct: BTreeSet<&str> = named.iter().map(String::as_str).collect();
        assert_eq!(
            occupied, distinct,
            "case {case:?}: every subnet the placement named must hold a node"
        );
    }

    // Those interfaces hold their subnets: a client cannot take the network away under a
    // domain that is still there.
    let refused = client
        .delete_subnet()
        .subnet_id(&subnets[0])
        .send()
        .await
        .expect_err("a subnet a domain's interfaces sit in must not be deleted");
    assert_eq!(
        ::aws_smithy_types::error::metadata::ProvideErrorMetadata::code(&refused),
        Some(DEPENDENCY_VIOLATION),
        "a held subnet must be refused with {DEPENDENCY_VIOLATION}, got {}",
        ::aws_smithy_types::error::display::DisplayErrorContext(&refused)
    );

    // ... and they do not outlive the domains either: once every domain placed in them is
    // gone, so is its presence in the network, and the subnet deletes.
    for row in ROWS {
        let case = row.case;
        let deleted = emulator.delete(row.name).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: DeleteDomain must be served, got {} with {}",
            deleted.status, deleted.body
        );
        let left = domain_interfaces(&client, case, row.name).await;
        assert!(
            left.is_empty(),
            "case {case:?}: a deleted domain must leave no interface behind, got {left:?}"
        );
    }
    client
        .delete_subnet()
        .subnet_id(&subnets[0])
        .send()
        .await
        .expect("a subnet nothing holds any longer must be deleted");
}
