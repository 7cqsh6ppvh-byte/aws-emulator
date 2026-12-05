// SPDX-License-Identifier: CC0-1.0

//! That an ELASTIC IP ADDRESS THE ACCOUNT ALLOCATED AND ASSOCIATED IS DISCOVERABLE, driven
//! end to end over the wire the service actually speaks — `ec2Query`, through the crate's
//! shared [`super::ec2_query`] harness.
//!
//! The rule under test: a resource a mutation created or changed is REPORTED BY EVERY READ
//! THAT COVERS IT, carrying every member the service stores for it — so the one Elastic IP
//! address `AllocateAddress` minted and `AssociateAddress` bound reads back through
//! `DescribeAddresses` with the members the allocation wrote (its address, allocation id,
//! network, pool, network border group and tags) beside the members the association wrote
//! (its association id, the interface, that interface's owning account, the private address
//! it is bound to, and the instance holding the interface when one does), and the SAME one
//! association reads back through `DescribeNetworkInterfaces`, on the interface and on the
//! private address the public address is bound to.
//!
//! Each row is a distinct input along what the rule generalises over — which member of the
//! request named the resource, whether the interface is held by an instance or by nothing,
//! whether the address is bound to a primary or to a secondary private address, which
//! network the resource sits in, and how many tags the allocation carried — and each row is
//! read back through every way a request selects the address. No row is the specification.

use service_com_amazonaws_ec2_amazonec2::state::{
    network_border_group_of_region, ADDRESS_DOMAIN_VPC, AMAZON_ADDRESS_POOL,
};
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query;
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for; the network border group every address is
/// expected in is derived from it.
const REGION: &str = "us-west-2";

/// The image every launch here uses; `RunInstances` only needs one that resolves.
const AMI: &str = "ami-0123456789abcdef0";

/// The CIDR of the VPC the rows that build a network of their own create, and of its subnet.
const OWN_VPC_CIDR: &str = "10.91.0.0/16";
const OWN_SUBNET_CIDR: &str = "10.91.1.0/24";

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = ec2_query::call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// A subnet of the Region's DEFAULT VPC — a network that "comes with an internet gateway",
/// which is the precondition `AssociateAddress` holds every association to.
async fn default_subnet(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "DescribeSubnets", &[]).await;
    ec2_query::required(case, &body, "subnetId")
}

/// A subnet of a VPC of the CALLER'S OWN, with a fresh internet gateway attached to it.
async fn own_subnet(case: &str, router: &MultiServiceRouter) -> String {
    let created = ok(case, router, "CreateVpc", &[param("CidrBlock", OWN_VPC_CIDR)]).await;
    let vpc_id = ec2_query::required(case, &created, "vpcId");
    let subnet = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", OWN_SUBNET_CIDR)],
    )
    .await;
    let subnet_id = ec2_query::required(case, &subnet, "subnetId");
    let gateway = ok(case, router, "CreateInternetGateway", &[]).await;
    let internet_gateway_id = ec2_query::required(case, &gateway, "internetGatewayId");
    ok(
        case,
        router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &internet_gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    subnet_id
}

/// One Elastic IP address the account holds, carrying `tags`, as `(allocation id, address)`.
async fn allocate(
    case: &str,
    router: &MultiServiceRouter,
    tags: &[(&str, &str)],
) -> (String, String) {
    let params = if tags.is_empty() {
        Vec::new()
    } else {
        ec2_query::tag_specification("elastic-ip", tags)
    };
    let body = ok(case, router, "AllocateAddress", &params).await;
    (
        ec2_query::required(case, &body, "allocationId"),
        ec2_query::required(case, &body, "publicIp"),
    )
}

/// One network interface in `subnet_id` with `extra` beside it, as its id and the private
/// addresses it was given, primary first.
async fn create_interface(
    case: &str,
    router: &MultiServiceRouter,
    subnet_id: &str,
    extra: &[Param],
) -> (String, Vec<String>) {
    let mut params = vec![param("SubnetId", subnet_id)];
    params.extend_from_slice(extra);
    let body = ok(case, router, "CreateNetworkInterface", &params).await;
    let network_interface_id = ec2_query::required(case, &body, "networkInterfaceId");
    let parsed = document(case, &body);
    let interface = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "networkInterfaceId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no interface element in {body}"));
    let mut held: Vec<(bool, String)> = set_items(interface, "privateIpAddressesSet")
        .into_iter()
        .filter_map(|item| {
            let address = child_text(item, "privateIpAddress")?;
            let primary = child_text(item, "primary").as_deref() == Some("true");
            Some((!primary, address))
        })
        .collect();
    held.sort();
    assert!(
        !held.is_empty(),
        "case {case:?}: a created interface must hold a private address: {body}"
    );
    (
        network_interface_id,
        held.into_iter().map(|(_, address)| address).collect(),
    )
}

/// One instance launched into `subnet_id`, as `(instance id, its primary private address)`.
async fn launch(case: &str, router: &MultiServiceRouter, subnet_id: &str) -> (String, String) {
    let params = [
        param("ImageId", AMI),
        param("MinCount", "1"),
        param("MaxCount", "1"),
        param("SubnetId", subnet_id),
    ];
    let body = ok(case, router, "RunInstances", &params).await;
    (
        ec2_query::required(case, &body, "instanceId"),
        ec2_query::required(case, &body, "privateIpAddress"),
    )
}

/// One Elastic IP address as `DescribeAddresses` reports it: every member of
/// `com.amazonaws.ec2#Address` this suite reads
/// (`smithy_query(query="shape",shape="Address")`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ReportedAddress {
    allocation_id: Option<String>,
    public_ip: Option<String>,
    domain: Option<String>,
    public_ipv4_pool: Option<String>,
    network_border_group: Option<String>,
    association_id: Option<String>,
    instance_id: Option<String>,
    network_interface_id: Option<String>,
    network_interface_owner_id: Option<String>,
    private_ip_address: Option<String>,
    tags: Vec<(String, String)>,
}

/// Every address one `DescribeAddresses` body reports, read off the `addressesSet` the
/// operation's output is modelled as (`DescribeAddressesResult$Addresses`, `xmlName`
/// `addressesSet`), so an element nested elsewhere in the envelope is never read as an
/// address's own.
fn reported_addresses(case: &str, body: &str) -> Vec<ReportedAddress> {
    let parsed = document(case, body);
    let items = set_items(parsed.root_element(), "addressesSet");
    items
        .into_iter()
        .map(|item| ReportedAddress {
            allocation_id: child_text(item, "allocationId"),
            public_ip: child_text(item, "publicIp"),
            domain: child_text(item, "domain"),
            public_ipv4_pool: child_text(item, "publicIpv4Pool"),
            network_border_group: child_text(item, "networkBorderGroup"),
            association_id: child_text(item, "associationId"),
            instance_id: child_text(item, "instanceId"),
            network_interface_id: child_text(item, "networkInterfaceId"),
            network_interface_owner_id: child_text(item, "networkInterfaceOwnerId"),
            private_ip_address: child_text(item, "privateIpAddress"),
            tags: set_items(item, "tagSet")
                .into_iter()
                .map(|tag| {
                    (
                        child_text(tag, "key").unwrap_or_default(),
                        child_text(tag, "value").unwrap_or_default(),
                    )
                })
                .collect(),
        })
        .collect()
}

/// One reported association, as `NetworkInterfaceAssociation` carries it beside the flag the
/// service renders for the translation an internet gateway performs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ReportedAssociation {
    allocation_id: Option<String>,
    association_id: Option<String>,
    ip_owner_id: Option<String>,
    public_ip: Option<String>,
    /// Present whenever the element is there at all, which is the difference a client
    /// reading it acts on — the name itself is the VPC's to give.
    public_dns_name: Option<String>,
    nat_enabled: Option<String>,
}

/// What `DescribeNetworkInterfaces` reports for the interface `network_interface_id`: the
/// association on the interface, the one on its `bound_to` private address, and the
/// interface's own public hostname element.
async fn interface_side(
    case: &str,
    router: &MultiServiceRouter,
    network_interface_id: &str,
    bound_to: &str,
) -> (
    Option<ReportedAssociation>,
    Option<ReportedAssociation>,
    Option<String>,
) {
    let params = [param("NetworkInterfaceId.1", network_interface_id)];
    let body = ok(case, router, "DescribeNetworkInterfaces", &params).await;
    let parsed = document(case, &body);
    let interface = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child_text(*node, "networkInterfaceId").as_deref() == Some(network_interface_id)
        })
        .unwrap_or_else(|| panic!("case {case:?}: no interface {network_interface_id} in {body}"));
    let read = |node: roxmltree::Node<'_, '_>| ReportedAssociation {
        allocation_id: child_text(node, "allocationId"),
        association_id: child_text(node, "associationId"),
        ip_owner_id: child_text(node, "ipOwnerId"),
        public_ip: child_text(node, "publicIp"),
        public_dns_name: child_text(node, "publicDnsName"),
        nat_enabled: child_text(node, "natEnabled"),
    };
    let on_interface = child(interface, "association").map(read);
    let on_address = set_items(interface, "privateIpAddressesSet")
        .into_iter()
        .find(|item| child_text(*item, "privateIpAddress").as_deref() == Some(bound_to))
        .and_then(|item| child(item, "association"))
        .map(read);
    (
        on_interface,
        on_address,
        child_text(interface, "publicDnsName"),
    )
}

/// What one row's request names as the resource the Elastic IP address binds to.
#[derive(Debug, Clone, Copy)]
enum Target {
    /// The INSTANCE, which binds the address to the interface its launch created.
    Instance,
    /// An interface nothing holds, bound to its primary private address.
    Interface,
    /// An interface nothing holds, bound to a SECONDARY private address of it.
    InterfaceSecondaryAddress,
}

/// Which network the resource the association binds to sits in.
#[derive(Debug, Clone, Copy)]
enum Network {
    /// The Region's default VPC, which comes with an internet gateway.
    Default,
    /// A VPC of the caller's own, with a gateway attached to it.
    Own,
}

/// One row of the discovery table.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    target: Target,
    network: Network,
    /// The tags the allocation carried, which the stored record has to round-trip.
    tags: &'static [(&'static str, &'static str)],
}

/// THE RULE: the Elastic IP address an account allocated and associated is reported with its
/// whole stored record by every `DescribeAddresses` that covers it, and the same association
/// is reported from the interface side.
#[tokio::test]
async fn an_allocated_and_associated_address_reads_back_through_both_reports() {
    let rows = [
        Row {
            case: "the instance, whose launch created the interface the address binds to",
            target: Target::Instance,
            network: Network::Default,
            tags: &[("Name", "edge")],
        },
        Row {
            case: "an interface nothing holds, in the Region's default VPC",
            target: Target::Interface,
            network: Network::Default,
            tags: &[],
        },
        Row {
            case: "a secondary private address of an interface nothing holds",
            target: Target::InterfaceSecondaryAddress,
            network: Network::Default,
            tags: &[("Name", "edge"), ("Owner", "TeamA"), ("empty", "")],
        },
        Row {
            case: "an interface in a VPC of the caller's own, with a gateway attached",
            target: Target::Interface,
            network: Network::Own,
            tags: &[("Tier", "web")],
        },
    ];

    let account_id = engine::emulator_account_id().to_string();
    let border_group = network_border_group_of_region(REGION);

    for row in rows {
        let case = row.case;
        let (router, _engine) = ec2_query::emulator();
        let subnet_id = match row.network {
            Network::Default => default_subnet(case, &router).await,
            Network::Own => own_subnet(case, &router).await,
        };
        let (allocation_id, public_ip) = allocate(case, &router, row.tags).await;

        // The resource the request names, the interface the association binds to, and the
        // private address it is bound to.
        let (target, network_interface_id, private_ip, instance_id) = match row.target {
            Target::Instance => {
                let (instance_id, private_ip) = launch(case, &router, &subnet_id).await;
                let network_interface_id =
                    ec2_query::primary_network_interface(&router, REGION, case, &instance_id).await;
                (
                    vec![param("InstanceId", &instance_id)],
                    network_interface_id,
                    private_ip,
                    Some(instance_id),
                )
            }
            Target::Interface => {
                let (network_interface_id, held) =
                    create_interface(case, &router, &subnet_id, &[]).await;
                let private_ip = held[0].clone();
                (
                    vec![param("NetworkInterfaceId", &network_interface_id)],
                    network_interface_id,
                    private_ip,
                    None,
                )
            }
            Target::InterfaceSecondaryAddress => {
                let (network_interface_id, held) = create_interface(
                    case,
                    &router,
                    &subnet_id,
                    &[param("SecondaryPrivateIpAddressCount", "1")],
                )
                .await;
                assert!(
                    held.len() > 1,
                    "case {case:?}: the interface must hold a secondary private address, \
                     got {held:?}"
                );
                (
                    vec![
                        param("NetworkInterfaceId", &network_interface_id),
                        param("PrivateIpAddress", &held[1]),
                    ],
                    network_interface_id,
                    held[1].clone(),
                    None,
                )
            }
        };
        let mut params = target;
        params.push(param("AllocationId", &allocation_id));
        let associated = ok(case, &router, "AssociateAddress", &params).await;
        let association_id = ec2_query::required(case, &associated, "associationId");

        // What every read of this address has to report: the allocation's own members beside
        // the ones the association wrote.
        let expected = ReportedAddress {
            allocation_id: Some(allocation_id.clone()),
            public_ip: Some(public_ip.clone()),
            domain: Some(ADDRESS_DOMAIN_VPC.to_string()),
            public_ipv4_pool: Some(AMAZON_ADDRESS_POOL.to_string()),
            network_border_group: Some(border_group.clone()),
            association_id: Some(association_id.clone()),
            instance_id: instance_id.clone(),
            network_interface_id: Some(network_interface_id.clone()),
            network_interface_owner_id: Some(account_id.clone()),
            private_ip_address: Some(private_ip.clone()),
            tags: row
                .tags
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
        };

        // Every way a request selects this one address: not at all, by either member that
        // names one, and by filters on the values the association wrote.
        let selections: Vec<(&str, Vec<Param>)> = vec![
            ("no narrowing at all", Vec::new()),
            (
                "the allocation id",
                ec2_query::indexed("AllocationId", &[allocation_id.as_str()]),
            ),
            (
                "the public address",
                ec2_query::indexed("PublicIp", &[public_ip.as_str()]),
            ),
            (
                "the association-id filter",
                ec2_query::filters(&[("association-id", &[association_id.as_str()])]),
            ),
            (
                "the network-interface-id filter",
                ec2_query::filters(&[("network-interface-id", &[network_interface_id.as_str()])]),
            ),
            (
                "the private-ip-address filter",
                ec2_query::filters(&[("private-ip-address", &[private_ip.as_str()])]),
            ),
        ];
        for (selection, narrowing) in &selections {
            let body = ok(case, &router, "DescribeAddresses", narrowing).await;
            let reported = reported_addresses(case, &body);
            assert_eq!(
                reported,
                vec![expected.clone()],
                "case {case:?}, selected by {selection:?}: DescribeAddresses must report the \
                 whole stored address, got {reported:?} in {body}"
            );
        }

        // The same one association, read from the interface side.
        let (on_interface, on_address, interface_hostname) =
            interface_side(case, &router, &network_interface_id, &private_ip).await;
        let on_interface = on_interface.unwrap_or_else(|| {
            panic!(
                "case {case:?}: the interface {network_interface_id} must report the \
                 association of the address bound to it"
            )
        });
        for (member, actual, want) in [
            (
                "allocationId",
                on_interface.allocation_id.as_deref(),
                Some(allocation_id.as_str()),
            ),
            (
                "associationId",
                on_interface.association_id.as_deref(),
                Some(association_id.as_str()),
            ),
            (
                "ipOwnerId",
                on_interface.ip_owner_id.as_deref(),
                Some(account_id.as_str()),
            ),
            (
                "publicIp",
                on_interface.public_ip.as_deref(),
                Some(public_ip.as_str()),
            ),
            ("natEnabled", on_interface.nat_enabled.as_deref(), Some("true")),
        ] {
            assert_eq!(
                actual, want,
                "case {case:?}: the reported association must carry <{member}> {want:?}, \
                 got {actual:?} in {on_interface:?}"
            );
        }
        assert!(
            on_interface.public_dns_name.is_some(),
            "case {case:?}: the reported association must carry the public hostname of the \
             Elastic IP bound to it, got {on_interface:?}"
        );
        // The private address the Elastic IP is bound to reports the same association, minus
        // the hostname: a public hostname is reported beside a private address for the address
        // AWS ASSIGNED the interface, and an Elastic IP's name is reported where the address
        // itself is associated — on the interface and on the instance holding it.
        assert_eq!(
            on_address.as_ref(),
            Some(&ReportedAssociation {
                public_dns_name: None,
                ..on_interface.clone()
            }),
            "case {case:?}: the private address the Elastic IP is bound to must report the \
             same association without a public hostname, got {on_address:?}"
        );
        assert!(
            interface_hostname.is_some(),
            "case {case:?}: the interface must report its own public hostname member, \
             got {interface_hostname:?}"
        );
    }
}
