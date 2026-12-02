// SPDX-License-Identifier: CC0-1.0

//! WHERE this service publishes a public IPv4 address, driven over the wire the service speaks
//! (`ec2Query`: an `application/x-www-form-urlencoded` POST answered with XML, README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! ONE RULE is under test: every public IPv4 address this service hands out of Amazon's own
//! pool is a GLOBALLY ROUTABLE one — an address outside every range IANA reserves for a special
//! purpose. "Amazon's pool of IPv4 addresses" (`AllocateAddress`) is a pool of addresses that
//! are reachable from the internet, and a client reads the value the API reports to decide
//! whether a resource HAS a public address at all, so an address out of loopback, the private
//! blocks, link-local, shared address space, a documentation block or reserved space would make
//! a resource that was given one indistinguishable from one that was given none. Each address is
//! still the account's own: no two resources are published at one address, and the hostname
//! reported beside an address names that address.
//!
//! The rows span what that generalises over — every path a public IPv4 address of this store
//! reaches a caller by: the address a subnet maps to a launch, the address a launch's own
//! interface asks for, the Elastic IP `AllocateAddress` hands the account, the address
//! `ModifyNetworkInterfaceAttribute` puts on an interface of its own and the fresh address a
//! start assigns after a stop. So no single recorded address is the specification.
//!
//! Every wait here is for the CONDITION rather than for a span of the clock: the poll looks
//! again until the instance has moved or a deadline far past the service's own transition span
//! has passed, so a loaded host only waits longer.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, primary_network_interface};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The image every launch names: `RunInstances` only has to accept the id, and which image an
/// instance was launched from has no bearing on the address it is published at.
const AMI: &str = "ami-0123456789abcdef0";

/// The network the rows that must NOT be given an address by their subnet create: a VPC
/// outside the default VPC's own range, and one subnet in it. `CreateSubnet` maps no public
/// address on launch, so such a subnet is what makes "the launch asked for one" a case of its
/// own.
const VPC_CIDR: &str = "10.91.0.0/16";
const SUBNET_CIDR: &str = "10.91.1.0/24";

/// How long a poll keeps looking before it gives up: far past the span the service moves an
/// instance over ([`ec2::state::TRANSITION_DELAY`]), so the deadline is generous on any host.
fn poll_deadline() -> Instant {
    Instant::now() + ec2::state::TRANSITION_DELAY * 240
}

/// How long the poll waits between two looks — a fraction of the service's own span, so a move
/// is seen soon after it falls due.
fn poll_interval() -> Duration {
    ec2::state::TRANSITION_DELAY / 20
}

/// One call that must be served, as its body.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// What one instance reports about its state, its public address and the hostname beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InstanceView {
    state: String,
    /// `ipAddress` — `None` when the member is absent, which is what an instance holding no
    /// public address reports.
    public_ip: Option<String>,
    /// `dnsName`, which is the EMPTY string for an instance holding no public hostname.
    public_dns: Option<String>,
}

/// What `DescribeInstances` reports for one instance.
async fn described(case: &str, router: &MultiServiceRouter, instance_id: &str) -> InstanceView {
    let body = ok(
        case,
        router,
        "DescribeInstances",
        &[param("InstanceId.1", instance_id)],
    )
    .await;
    let parsed = document(case, &body);
    let instance = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "instanceId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: {instance_id} must be reported: {body}"));
    InstanceView {
        state: child(instance, "instanceState")
            .and_then(|state| child_text(state, "name"))
            .unwrap_or_default(),
        public_ip: child_text(instance, "ipAddress"),
        public_dns: child_text(instance, "dnsName"),
    }
}

/// Look again until `instance_id` reports `wanted`, or a generous deadline passes.
async fn until_state(
    case: &str,
    router: &MultiServiceRouter,
    instance_id: &str,
    wanted: &str,
) -> InstanceView {
    let deadline = poll_deadline();
    loop {
        let view = described(case, router, instance_id).await;
        if view.state == wanted {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must reach {wanted:?}, got {view:?}"
        );
        tokio::time::sleep(poll_interval()).await;
    }
}

/// Assert that `published` is a public address of the class AWS associates with a resource, and
/// answer it.
///
/// The whole of the rule: the value parses as an IPv4 address and that address is PUBLIC
/// address space — space a registry allocates, as opposed to the blocks the IANA IPv4
/// Special-Purpose Address Registry marks as not globally reachable (loopback, the private
/// blocks, link-local, shared address space, the documentation blocks, reserved space). That
/// question already has one answer in this service — the one a range brought to AWS is held to
/// (`ProvisionByoipCidr`, whose `Cidr` is "The public IPv4 or IPv6 address range") — so the
/// address is asked of THAT rather than of a second catalogue written here.
fn a_public_address(case: &str, published: &str) -> Ipv4Addr {
    let address: Ipv4Addr = published.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: {published:?} must be an IPv4 address: {error}")
    });
    assert!(
        ec2::state::cidr_block_is_public(&format!("{address}/32")),
        "case {case:?}: a public address this emulator publishes must be globally routable, \
         got {published:?}"
    );
    address
}

/// Assert that `hostname` is the public hostname of `address` — `ec2-<the address, dashed>` in
/// the Region's own public DNS domain — for an address whose VPC hands hostnames out at all.
fn names_the_address(case: &str, hostname: &str, address: &str) {
    if hostname.is_empty() {
        return;
    }
    let expected = format!("ec2-{}.", address.replace('.', "-"));
    assert!(
        hostname.starts_with(&expected),
        "case {case:?}: the public hostname of {address} must name that address, got \
         {hostname:?}"
    );
}

/// The `publicIp` the PRIMARY interface of `instance_id` reports in its association, and
/// `None` when it holds none at all.
async fn interface_address(
    case: &str,
    router: &MultiServiceRouter,
    network_interface_id: &str,
) -> Option<String> {
    let body = ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &[param("NetworkInterfaceId.1", network_interface_id)],
    )
    .await;
    let parsed = document(case, &body);
    let interface = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "networkInterfaceId").is_some())
        .unwrap_or_else(|| {
            panic!("case {case:?}: {network_interface_id} must be reported: {body}")
        })
        .to_owned();
    child(interface, "association").and_then(|association| child_text(association, "publicIp"))
}

/// RULE: every public IPv4 address this service publishes — whichever path hands it out — is a
/// globally routable address, no two resources share one, and the public hostname reported
/// beside an address names that address.
#[tokio::test]
async fn every_published_public_address_is_globally_routable() {
    let (router, _engine) = super::ec2_query::emulator();

    // The network for the rows whose address does not come from the subnet they are in.
    let vpc_id = {
        let body = ok("the VPC", &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
        element(&body, "vpcId").unwrap_or_default()
    };
    let subnet_id = {
        let body = ok(
            "the subnet",
            &router,
            "CreateSubnet",
            &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
        )
        .await;
        element(&body, "subnetId").unwrap_or_default()
    };
    // "Only available if you've enabled DNS hostnames for your VPC" (`Instance$PublicDnsName`),
    // which a VPC a caller creates does not do until asked — so this one is asked, and the rows
    // in it can read the hostname beside the address each holds.
    ok(
        "the VPC's DNS hostnames",
        &router,
        "ModifyVpcAttribute",
        &[
            param("VpcId", &vpc_id),
            param("EnableDnsHostnames.Value", "true"),
        ],
    )
    .await;

    // Every address this suite saw published, by the resource it was published for, so no two
    // of them can be the same address.
    let mut published: BTreeMap<String, String> = BTreeMap::new();
    let mut record = |case: &str, owner: &str, address: &str| {
        let holder = published.insert(address.to_string(), owner.to_string());
        assert!(
            holder.is_none(),
            "case {case:?}: {address} is published for {owner} and for {holder:?}"
        );
    };

    // 1. The address the subnet of a launch that names none maps to it: the default VPC's own
    //    subnet "indicates whether instances launched in this subnet receive a public IPv4
    //    address" (`Subnet$MapPublicIpOnLaunch`).
    let case = "the address a subnet maps to a launch";
    let body = ok(
        case,
        &router,
        "RunInstances",
        &[
            param("ImageId", AMI),
            param("MinCount", "1"),
            param("MaxCount", "1"),
        ],
    )
    .await;
    let mapped_instance = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch reports its instance: {body}"));
    let running = until_state(case, &router, &mapped_instance, "running").await;
    let mapped_address = running.public_ip.clone().unwrap_or_else(|| {
        panic!("case {case:?}: a mapped instance reports its address, got {running:?}")
    });
    a_public_address(case, &mapped_address);
    names_the_address(
        case,
        running.public_dns.as_deref().unwrap_or_default(),
        &mapped_address,
    );
    record(case, &mapped_instance, &mapped_address);

    // 2. The address a launch's OWN interface asks for, in a subnet that maps none: "indicates
    //    whether to assign a public IPv4 address to an instance you launch in a VPC"
    //    (`InstanceNetworkInterfaceSpecification$AssociatePublicIpAddress`). The interface
    //    reports it in its association, so the two readings of one address are compared.
    let case = "the address a launch's own interface asks for";
    let body = ok(
        case,
        &router,
        "RunInstances",
        &[
            param("ImageId", AMI),
            param("MinCount", "1"),
            param("MaxCount", "1"),
            param("NetworkInterface.1.DeviceIndex", "0"),
            param("NetworkInterface.1.SubnetId", &subnet_id),
            param("NetworkInterface.1.AssociatePublicIpAddress", "true"),
        ],
    )
    .await;
    let asked_instance = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch reports its instance: {body}"));
    let running = until_state(case, &router, &asked_instance, "running").await;
    let asked_address = running.public_ip.clone().unwrap_or_else(|| {
        panic!("case {case:?}: an instance that asked for an address reports it, got {running:?}")
    });
    a_public_address(case, &asked_address);
    names_the_address(
        case,
        running.public_dns.as_deref().unwrap_or_default(),
        &asked_address,
    );
    let primary = primary_network_interface(&router, REGION, case, &asked_instance).await;
    assert_eq!(
        interface_address(case, &router, &primary).await.as_deref(),
        Some(asked_address.as_str()),
        "case {case:?}: the interface holding the address reports the same one"
    );
    record(case, &asked_instance, &asked_address);

    // 3. The Elastic IP the account allocates out of the same pool: "Amazon's pool of IPv4
    //    addresses" (`AllocateAddress`).
    let case = "the Elastic IP an allocation hands the account";
    let body = ok(case, &router, "AllocateAddress", &[]).await;
    let allocation_id = element(&body, "allocationId").unwrap_or_default();
    let elastic_address = element(&body, "publicIp")
        .unwrap_or_else(|| panic!("case {case:?}: the allocation reports its address: {body}"));
    a_public_address(case, &elastic_address);
    record(case, &allocation_id, &elastic_address);

    // 4. The address `ModifyNetworkInterfaceAttribute` puts on an interface of its own: "the
    //    public IPv4 address … will only apply to the primary network interface"
    //    (`ModifyNetworkInterfaceAttributeRequest$AssociatePublicIpAddress`).
    let case = "the address an interface attribute asks for";
    let body = ok(
        case,
        &router,
        "CreateNetworkInterface",
        &[param("SubnetId", &subnet_id)],
    )
    .await;
    let standalone = element(&body, "networkInterfaceId")
        .unwrap_or_else(|| panic!("case {case:?}: the create reports its interface: {body}"));
    ok(
        case,
        &router,
        "ModifyNetworkInterfaceAttribute",
        &[
            param("NetworkInterfaceId", &standalone),
            param("AssociatePublicIpAddress", "true"),
        ],
    )
    .await;
    let attribute_address = interface_address(case, &router, &standalone)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the interface must report its address"));
    a_public_address(case, &attribute_address);
    record(case, &standalone, &attribute_address);

    // 5. The FRESH address a start assigns the instance of row 1: "the public IPv4 address is
    //    released when you stop … your instance" and a new one is assigned when it starts
    //    again (the EC2 User Guide's "Public IPv4 addresses"), so the address after the stop is
    //    another address of this same machine rather than the one released.
    let case = "the fresh address a start assigns after a stop";
    ok(
        case,
        &router,
        "StopInstances",
        &[param("InstanceId.1", &mapped_instance)],
    )
    .await;
    until_state(case, &router, &mapped_instance, "stopped").await;
    ok(
        case,
        &router,
        "StartInstances",
        &[param("InstanceId.1", &mapped_instance)],
    )
    .await;
    let restarted = until_state(case, &router, &mapped_instance, "running").await;
    let reassigned = restarted.public_ip.clone().unwrap_or_else(|| {
        panic!("case {case:?}: a started instance reports its new address, got {restarted:?}")
    });
    a_public_address(case, &reassigned);
    names_the_address(
        case,
        restarted.public_dns.as_deref().unwrap_or_default(),
        &reassigned,
    );
    assert_ne!(
        reassigned, mapped_address,
        "case {case:?}: a start assigns a different address from the one the stop released"
    );
    record(case, &mapped_instance, &reassigned);

    assert_eq!(
        published.len(),
        5,
        "every row publishes an address of its own, got {published:?}"
    );
}
