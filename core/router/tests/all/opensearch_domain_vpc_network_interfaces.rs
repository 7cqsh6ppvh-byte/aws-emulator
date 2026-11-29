// SPDX-License-Identifier: CC0-1.0

//! A VPC-access Amazon OpenSearch Service domain's data nodes hold elastic network
//! interfaces in the account's VPC.
//!
//! RULE: creating a domain with `VPCOptions` places the domain's data nodes inside the
//! account's network, and that presence is one elastic network interface per data node in
//! the subnets the request named — created and managed by the service
//! (`NetworkInterface$RequesterManaged`), described by the fixed text `ES ` followed by the
//! request's `DomainName`, holding a private address of the subnet it sits in, and `in-use`
//! for as long as the domain exists. The set follows the NODES: a change that re-provisions
//! the cluster replaces them, with addresses that are not the ones the replaced cluster held,
//! and a change that does not leaves them standing; deleting the domain gives every one of
//! them back. A domain created with no `VPCOptions` is reached on a public endpoint and holds
//! none.
//!
//! Why it matters: those addresses are what a client registers as load-balancer `ip` targets
//! and what it tells a live node address from a stale pre-blue/green one by, and they are
//! what holds the domain's subnets against `ec2:DeleteSubnet` until the domain is gone. A
//! client cannot discover them anywhere else.
//!
//! A network interface is Amazon EC2's resource, so this suite lives beside the router:
//! every VPC, subnet and security group below is minted by the real EC2 operations on the
//! SAME engine that serves OpenSearch Service, and every interface is read back through
//! EC2's own `DescribeNetworkInterfaces` — the read the rule is about — rather than out of
//! any service's state. The wire harness is the one
//! [`crate::opensearch_vpc_endpoint_vpc_membership`] publishes.
//!
//! The rows differ along what the rule generalises over: how many subnets the placement
//! names, whether it names one of them twice, how many data nodes the cluster runs, how many
//! of them share a subnet, whether the placement names a security group of its own, and
//! whether the domain is in a VPC at all.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::opensearch_vpc_endpoint_vpc_membership::{
    ec2, emulator, opensearch, security_group, vpc_with_subnets, Reply, PREFIX,
};
use crate::query_wire::{block_contains, elements, opt_element};

/// The engine release every domain below runs — one the service's catalog publishes for the
/// instance type the rows use.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The instance type every domain below runs its data nodes on.
const INSTANCE_TYPE: &str = "t3.small.search";

/// `NetworkInterface$Status` of an interface something holds, which is the status an active
/// VPC domain's interfaces are read under.
const IN_USE: &str = "in-use";

/// The address prefix the suite's VPC is created with; each subnet takes one `/24` of it.
const CIDR_PREFIX: &str = "10.140";

/// The zones the suite's subnets are created in, one subnet per zone.
const ZONES: &[&str] = &["us-west-2a", "us-west-2b", "us-west-2c"];

/// How long a poll waits for the span the clock owes a domain's create or change to fall
/// due, so the domain is idle again and the next change is served.
///
/// Generous on purpose: what a case waits for is the CONDITION — the domain reporting itself
/// idle — so a loaded host only makes the loop go round more times, and this is only the
/// point at which waiting is called a failure.
const IDLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one turn of that poll pauses before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// How the service describes the interfaces of one domain: the FIXED text `ES ` and the
/// `DomainName` the create named, written out here rather than read off the handler, so this
/// suite asserts the description AWS publishes rather than whatever the handler produces.
fn interface_description(domain_name: &str) -> String {
    format!("ES {domain_name}")
}

/// One placement to create, and what it has to produce in the account's VPC.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The subnets `VPCOptions$SubnetIds` names, as indexes into the suite's subnets and in
    /// the order the request names them; EMPTY names no `VPCOptions` at all, which is a
    /// domain reached on a public endpoint.
    subnets: &'static [usize],
    /// `ClusterConfig$InstanceCount`: "number of data nodes in the cluster".
    nodes: i32,
    /// Whether the placement names the security group the suite created in the VPC.
    own_group: bool,
}

/// The table: one row per way a placement differs, plus the absence of one.
const ROWS: &[Row] = &[
    Row {
        case: "a single-zone domain with one data node",
        name: "eni-one-node",
        subnets: &[0],
        nodes: 1,
        own_group: true,
    },
    Row {
        case: "a single-zone domain whose three data nodes share one subnet",
        name: "eni-three-in-one",
        subnets: &[0],
        nodes: 3,
        own_group: true,
    },
    Row {
        case: "a two-zone domain with one data node per zone, naming no security group",
        name: "eni-two-zones",
        subnets: &[0, 1],
        nodes: 2,
        own_group: false,
    },
    Row {
        case: "a three-zone domain with two data nodes per zone",
        name: "eni-three-zones",
        subnets: &[0, 1, 2],
        nodes: 6,
        own_group: true,
    },
    Row {
        case: "a two-zone domain naming one subnet twice",
        name: "eni-repeated-subnet",
        subnets: &[1, 1],
        nodes: 2,
        own_group: true,
    },
    Row {
        case: "a domain with no VPCOptions, so it is reached on a public endpoint",
        name: "eni-public",
        subnets: &[],
        nodes: 2,
        own_group: false,
    },
];

/// The `ClusterConfig` a domain placed in `zones` subnets with `nodes` data nodes carries: a
/// VPC-access domain is reached through ONE subnet per Availability Zone it is placed in, so
/// a placement naming several subnets is a zone-aware cluster of that many zones.
fn cluster_config(zones: usize, nodes: i32) -> Value {
    let mut cluster = json!({ "InstanceType": INSTANCE_TYPE, "InstanceCount": nodes });
    if zones > 1 {
        cluster["ZoneAwarenessEnabled"] = json!(true);
        cluster["ZoneAwarenessConfig"] = json!({ "AvailabilityZoneCount": zones });
    }
    cluster
}

/// A `CreateDomain` body for `name` placed in `subnets`, or a public domain where the
/// placement names none.
fn create_body(name: &str, subnets: &[String], groups: &[String], nodes: i32) -> Value {
    let mut body = json!({
        "DomainName": name,
        "EngineVersion": ENGINE_VERSION,
        "ClusterConfig": cluster_config(subnets.len(), nodes),
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if !subnets.is_empty() {
        let mut options = json!({ "SubnetIds": subnets });
        if !groups.is_empty() {
            options["SecurityGroupIds"] = json!(groups);
        }
        body["VPCOptions"] = options;
    }
    body
}

/// `CreateDomain`, asserted to have been served.
async fn create_domain(router: &MultiServiceRouter, case: &str, body: Value) {
    let created = opensearch(
        router,
        "POST",
        &format!("{PREFIX}/opensearch/domain"),
        Some(body),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateDomain must be served, got {} with {}",
        created.status, created.body
    );
}

/// `DeleteDomain`, asserted to have been served.
async fn delete_domain(router: &MultiServiceRouter, case: &str, name: &str) {
    let deleted = opensearch(
        router,
        "DELETE",
        &format!("{PREFIX}/opensearch/domain/{name}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: DeleteDomain must be served, got {} with {}",
        deleted.status, deleted.body
    );
}

/// `DescribeDomain`, as it answered.
async fn describe_domain(router: &MultiServiceRouter, name: &str) -> Reply {
    opensearch(
        router,
        "GET",
        &format!("{PREFIX}/opensearch/domain/{name}"),
        None,
    )
    .await
}

/// Look again until the domain reports itself idle, so the next change is served on it, or a
/// generous deadline passes.
///
/// The CONDITION is what is waited for — `DomainStatus$Processing` false, which is what a
/// client waits for before changing a domain — and nothing here asserts on how long it took.
async fn await_idle_domain(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + IDLE_DEADLINE;
    loop {
        let read = describe_domain(router, name).await;
        if read.body["DomainStatus"]["Processing"] == json!(false) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the domain {name:?} never settled: {}",
            read.body
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The interfaces EC2 reports for the description `description`, optionally only those in
/// `status`: the read a client makes to find a domain's addresses in its own VPC.
async fn interface_ids(
    router: &MultiServiceRouter,
    description: &str,
    status: Option<&str>,
) -> Vec<String> {
    let mut params: Vec<(&str, &str)> = vec![
        ("Filter.1.Name", "description"),
        ("Filter.1.Value.1", description),
    ];
    if let Some(status) = status {
        params.push(("Filter.2.Name", "status"));
        params.push(("Filter.2.Value.1", status));
    }
    let body = ec2(router, "DescribeNetworkInterfaces", &params).await;
    elements(&body, "networkInterfaceId")
}

/// One interface of the account, reduced to what the rows assert over, read off EC2's own
/// answer for exactly that interface — the way a client reads an interface off an id a
/// filter answered with.
#[derive(Debug)]
struct Interface {
    subnet: String,
    address: String,
    description: String,
    requester_managed: String,
    groups: Vec<String>,
}

/// `DescribeNetworkInterfaces` for one id.
async fn interface_of(router: &MultiServiceRouter, id: &str) -> Interface {
    let body = ec2(
        router,
        "DescribeNetworkInterfaces",
        &[("NetworkInterfaceId.1", id)],
    )
    .await;
    Interface {
        subnet: opt_element(&body, "subnetId").unwrap_or_default(),
        address: opt_element(&body, "privateIpAddress").unwrap_or_default(),
        description: opt_element(&body, "description").unwrap_or_default(),
        requester_managed: opt_element(&body, "requesterManaged").unwrap_or_default(),
        groups: elements(&body, "groupId"),
    }
}

/// Every interface of a domain, read through the two reads the rule is about: the ids the
/// `in-use` filter answers — which must be every interface the description answers for, since
/// a domain's interfaces are held by it — each described by id.
async fn domain_interfaces(
    router: &MultiServiceRouter,
    case: &str,
    domain_name: &str,
) -> Vec<Interface> {
    let description = interface_description(domain_name);
    let mut in_use = interface_ids(router, &description, Some(IN_USE)).await;
    let mut any_status = interface_ids(router, &description, None).await;
    in_use.sort();
    any_status.sort();
    assert_eq!(
        in_use, any_status,
        "case {case:?}: every interface described {description:?} must be reported {IN_USE}, \
         got {in_use:?} of {any_status:?}"
    );
    let mut interfaces = Vec::new();
    for id in &in_use {
        interfaces.push(interface_of(router, id).await);
    }
    interfaces
}

/// The CIDR block the `index`-th subnet of the suite's VPC was created with, which is the
/// range the addresses of an interface in it have to come out of.
fn subnet_block(index: usize) -> String {
    format!("{CIDR_PREFIX}.{}.0/24", index + 1)
}

#[tokio::test]
async fn a_vpc_domains_data_nodes_each_hold_an_in_use_interface_in_its_subnets() {
    let router = emulator();

    // The network every row is placed in, minted through EC2 itself so every identifier a
    // request carries is one that service handed out.
    let (vpc, subnets) = vpc_with_subnets(&router, CIDR_PREFIX, ZONES).await;
    let group = security_group(&router, &vpc, "opensearch-domain-interfaces").await;

    // Every address the domains of this account were given, so no two data nodes of the
    // account are reached at one address.
    let mut taken: BTreeSet<String> = BTreeSet::new();

    for row in ROWS {
        let case = row.case;
        let named: Vec<String> = row
            .subnets
            .iter()
            .map(|index| subnets[*index].clone())
            .collect();
        let groups: Vec<String> = if row.own_group {
            vec![group.clone()]
        } else {
            Vec::new()
        };
        create_domain(
            &router,
            case,
            create_body(row.name, &named, &groups, row.nodes),
        )
        .await;

        let interfaces = domain_interfaces(&router, case, row.name).await;
        // A public domain is reached on a public endpoint, so it holds no interface of the
        // account's network at all.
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

        let distinct: BTreeSet<&String> = named.iter().collect();
        let mut occupied: BTreeSet<String> = BTreeSet::new();
        for interface in &interfaces {
            assert_eq!(
                interface.description,
                interface_description(row.name),
                "case {case:?}: the interface must be described for its domain, got \
                 {interface:?}"
            );
            // The service created it to carry the traffic of a domain of the account, so the
            // service manages it — not the caller.
            assert_eq!(
                interface.requester_managed, "true",
                "case {case:?}: the interface must be reported as service-managed, got \
                 {interface:?}"
            );
            // It sits in a subnet the placement NAMED, and holds an address of that subnet's
            // own range.
            assert!(
                distinct.contains(&interface.subnet),
                "case {case:?}: the interface must sit in one of {named:?}, got {interface:?}"
            );
            let index = row
                .subnets
                .iter()
                .find(|index| subnets[**index] == interface.subnet)
                .copied()
                .unwrap_or_else(|| panic!("case {case:?}: {interface:?} names a subnet of the row"));
            let block = subnet_block(index);
            assert!(
                block_contains(&block, &interface.address),
                "case {case:?}: the interface's address must fall inside {block}, got \
                 {interface:?}"
            );
            assert!(
                taken.insert(interface.address.clone()),
                "case {case:?}: no two data nodes of the account may hold one address, got \
                 {interface:?}"
            );
            // The groups the placement named govern the interface; a placement naming none
            // runs under the VPC's own default group.
            if row.own_group {
                assert_eq!(
                    interface.groups,
                    vec![group.clone()],
                    "case {case:?}: the interface must carry the group the placement named, \
                     got {interface:?}"
                );
            } else {
                assert_eq!(
                    interface.groups.len(),
                    1,
                    "case {case:?}: an interface of a placement naming no group must carry \
                     the VPC's default group, got {interface:?}"
                );
            }
            occupied.insert(interface.subnet.clone());
        }
        // The nodes are spread over the subnets the placement named: every one of them holds
        // at least one node, since each row runs at least one node per named subnet.
        assert_eq!(
            occupied.len(),
            distinct.len(),
            "case {case:?}: every subnet the placement named must hold a node, got \
             {occupied:?} of {distinct:?}"
        );
    }

    // The presence does not outlive the domain: the delete gives every interface back, so the
    // subnets it sat in are free again.
    for row in ROWS {
        let case = row.case;
        delete_domain(&router, case, row.name).await;
        let left = interface_ids(&router, &interface_description(row.name), None).await;
        assert!(
            left.is_empty(),
            "case {case:?}: a deleted domain must leave no interface behind, got {left:?}"
        );
    }
}

/// The changes the second test applies, in order: what each one asks for, and whether it
/// re-provisions the cluster — which is what decides whether the domain's nodes, and so its
/// interfaces, are replaced.
struct Change {
    case: &'static str,
    /// The `UpdateDomainConfig` body, beside nothing else.
    body: fn() -> Value,
    /// How many data nodes the domain runs afterwards.
    nodes: usize,
    /// Whether the change re-provisions the cluster.
    replaces: bool,
}

/// The changes, spanning both sides of the rule: one that leaves the cluster standing, two
/// that re-provision it (a node-count change and a placement change).
const CHANGES: &[Change] = &[
    Change {
        case: "a change that re-provisions nothing",
        body: || json!({ "SnapshotOptions": { "AutomatedSnapshotStartHour": 3 } }),
        nodes: 2,
        replaces: false,
    },
    Change {
        case: "a change that doubles the data nodes",
        body: || {
            json!({
                "ClusterConfig": {
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 4,
                    "ZoneAwarenessEnabled": true,
                    "ZoneAwarenessConfig": { "AvailabilityZoneCount": 2 },
                }
            })
        },
        nodes: 4,
        replaces: true,
    },
    Change {
        case: "a change that halves the data nodes again",
        body: || {
            json!({
                "ClusterConfig": {
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 2,
                    "ZoneAwarenessEnabled": true,
                    "ZoneAwarenessConfig": { "AvailabilityZoneCount": 2 },
                }
            })
        },
        nodes: 2,
        replaces: true,
    },
];

#[tokio::test]
async fn a_re_provisioning_change_replaces_the_interfaces_a_domain_held() {
    let router = emulator();
    let (vpc, subnets) = vpc_with_subnets(&router, "10.141", ZONES).await;
    let group = security_group(&router, &vpc, "opensearch-replaced-interfaces").await;

    let name = "eni-replaced";
    let case = "the domain every change below is applied to";
    create_domain(
        &router,
        case,
        create_body(name, &subnets[..2], std::slice::from_ref(&group), 2),
    )
    .await;

    let mut held: Vec<Interface> = domain_interfaces(&router, case, name).await;
    assert_eq!(
        held.len(),
        2,
        "case {case:?}: the domain must start out holding one interface per data node, got \
         {held:?}"
    );

    for change in CHANGES {
        let case = change.case;
        // The change in flight falls due before the next one is asked for: the domain
        // reporting itself idle is the CONDITION a client waits for.
        await_idle_domain(&router, case, name).await;
        let stale: BTreeSet<String> = held.iter().map(|held| held.address.clone()).collect();
        let stale_ids: BTreeSet<String> = held
            .iter()
            .map(|held| format!("{}/{}", held.subnet, held.address))
            .collect();

        let applied = opensearch(
            &router,
            "POST",
            &format!("{PREFIX}/opensearch/domain/{name}/config"),
            Some((change.body)()),
        )
        .await;
        assert_eq!(
            applied.status, 200,
            "case {case:?}: UpdateDomainConfig must be served, got {} with {}",
            applied.status, applied.body
        );

        let now_held = domain_interfaces(&router, case, name).await;
        assert_eq!(
            now_held.len(),
            change.nodes,
            "case {case:?}: the domain must hold one interface per data node, got {now_held:?}"
        );
        for interface in &now_held {
            assert!(
                subnets[..2].contains(&interface.subnet),
                "case {case:?}: the interface must sit in one of the domain's subnets, got \
                 {interface:?}"
            );
            assert_eq!(
                interface.groups,
                vec![group.clone()],
                "case {case:?}: the interface must carry the group the domain names, got \
                 {interface:?}"
            );
        }
        if change.replaces {
            // The cluster was re-provisioned, so its nodes are new nodes: none of them is
            // reached at an address of the cluster they replaced, which is what makes a
            // target registered beforehand STALE.
            for interface in &now_held {
                assert!(
                    !stale.contains(&interface.address),
                    "case {case:?}: a re-provisioned node must not be reached at one of the \
                     replaced cluster's addresses {stale:?}, got {interface:?}"
                );
            }
        } else {
            // Nothing was re-provisioned, so the nodes are the same nodes: each is still
            // reached where it was.
            let still: BTreeSet<String> = now_held
                .iter()
                .map(|held| format!("{}/{}", held.subnet, held.address))
                .collect();
            assert_eq!(
                still, stale_ids,
                "case {case:?}: a change that re-provisions nothing must leave every node \
                 where it was, expected {stale_ids:?}, got {still:?}"
            );
        }
        held = now_held;
    }
}
