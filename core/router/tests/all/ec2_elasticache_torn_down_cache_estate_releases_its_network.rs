// SPDX-License-Identifier: CC0-1.0

//! Tearing the NETWORK down after the cache that sat in it is gone.
//!
//! A client that built a VPC, placed a cache in it and then threw the whole estate away has to
//! be able to delete its own subnets and its own VPC. Two readings decide whether it can, and
//! this suite drives both over a SET of estates rather than one recorded request:
//!
//! RULE — a subnet (and so the VPC holding it) is held only by a resource that still OCCUPIES
//! it, which for a cache is the elastic network interface its node holds there; a record of
//! another service that merely NAMES the subnet — a cache subnet group listing it — occupies
//! nothing and holds neither the subnet nor its VPC. A cache's interfaces are released when
//! the cache's delete begins, so once the cache is gone the estate's `DeleteSubnet` and
//! `DeleteVpc` succeed on the FIRST attempt: every delete below is issued exactly once, in the
//! order a teardown issues them, and each one must answer 200. While the cache IS there the
//! same subnet is refused `DependencyViolation`, which is what says the gate still reads a real
//! occupant rather than nothing at all.
//!
//! The rows differ along what the rule generalises over: how many subnets the estate has and
//! how many Availability Zones they span, how many nodes the cache runs and how they spread
//! over those subnets, whether the cache is a replication group or a standalone cluster, which
//! engine it runs and whether its traffic is encrypted, and whether the cache subnet group is
//! deleted before the network or left behind naming subnets that no longer exist.
//!
//! This suite lives beside the router because the two halves belong to different services: the
//! VPC, the subnets, the gateway, the route table, the security group and the interfaces are
//! Amazon EC2's resources, and the cache and its subnet group are Amazon ElastiCache's, served
//! here over ONE shared engine exactly as `core/router/src/lib.rs` mounts them. Nothing reaches
//! into either service's state struct: every answer below is a wire answer.
//!
//! The plumbing is [`crate::elbv2_teardown_frees_the_subnets_its_interfaces_held`]'s: that
//! suite asserts the same rule for the interfaces ANOTHER service places in the account's
//! subnets, and its harness — the form-wire caller, the [`Reply`] its callers read, the EC2
//! callers, the [`seed_network`] every estate comes out of and the one-interface reader — is
//! `pub(crate)` so a second service's teardown reads the inventory exactly the way it does.
//! Only the emulator (which must mount ElastiCache) and the requester the interfaces are found
//! by are this suite's own.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_teardown_frees_the_subnets_its_interfaces_held::{
    borrowed, describe_interface, ec2, ec2_call, query, seed_network, Network, Reply,
    DRAIN_DEADLINE, LOOK_AGAIN_AFTER, SUBNET_IN_USE_CODE,
};
use crate::query_wire::{element, elements, opt_element, xml_escape};

/// `NetworkInterface$RequesterId` of an interface Amazon ElastiCache placed for a cache node of
/// the account: the handler's own value, read off the service rather than re-spelled, so the
/// read below cannot drift from what the service writes.
use service_com_amazonaws_elasticache_amazonelasticachev9::state::ec2_cache_node_interfaces::CACHE_INTERFACE_REQUESTER;

/// The API version an ElastiCache awsQuery client sends beside `Action`.
const ELASTICACHE_API_VERSION: &str = "2015-02-02";

/// The node type every cache in this suite runs on.
const NODE_TYPE: &str = "cache.t3.micro";

/// One emulator carrying Amazon EC2 and Amazon ElastiCache over ONE shared engine, exactly as
/// `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_elasticache_amazonelasticachev9::EmulatedService::new(engine),
    );
    router
}

/// One Amazon ElastiCache action over its awsQuery wire.
async fn elasticache(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> Reply {
    query(
        router,
        "elasticache",
        ELASTICACHE_API_VERSION,
        action,
        members,
    )
    .await
}

/// The error envelope's `Message`, or `""` when the answer carries no envelope — the reading
/// the shared [`Reply`] does not have, because only this suite asserts on the sentence.
fn error_message(reply: &Reply) -> String {
    crate::query_wire::blocks_of(&reply.body, "Error")
        .first()
        .and_then(|envelope| opt_element(envelope, "Message"))
        .unwrap_or_default()
}

/// Wait until `holds` is true of an ElastiCache answer, and answer with that reply.
///
/// The one place this suite waits for a move the clock owes: it looks again until the condition
/// holds or [`DRAIN_DEADLINE`] passes, and a deadline that passes fails with the last answer
/// quoted.
async fn poll_until(
    router: &MultiServiceRouter,
    case: &str,
    description: &str,
    action: &str,
    members: &[(&str, &str)],
    holds: impl Fn(&Reply) -> bool,
) -> Reply {
    let deadline = Instant::now() + DRAIN_DEADLINE;
    loop {
        let reply = elasticache(router, action, members).await;
        if holds(&reply) {
            return reply;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {description} never came about; the last {action} answered {} {}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The network a client built for itself, plus the route table of its own that the teardown has
/// to take away: [`Network`] carries the VPC, its subnets, a security group of its own and the
/// internet gateway attached to it.
struct Estate {
    network: Network,
    /// A route table of the VPC other than the main one the VPC came with, associated with the
    /// first subnet the way a client's own route table is.
    route_table: String,
}

/// Build one estate: the shared [`seed_network`] (a `/16` VPC, one `/24` subnet per entry of
/// `zones`, a security group of its own and an attached internet gateway), plus a route table of
/// its own associated with the first subnet.
///
/// Every identifier this suite hands ElastiCache is one the owner of these resources handed out.
async fn given_estate(router: &MultiServiceRouter, second_octet: u8, zones: &[&str]) -> Estate {
    let network = seed_network(
        router,
        second_octet,
        zones,
        "torn-down-estate",
        // The estate carries a gateway because the recorded teardown detaches and deletes one:
        // a gateway still attached is a resource "associated with the VPC" the caller takes away.
        true,
    )
    .await;
    let route_table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", network.vpc.as_str())]).await,
        "routeTableId",
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", route_table.as_str()),
            ("SubnetId", network.subnets[0].as_str()),
        ],
    )
    .await;
    Estate {
        network,
        route_table,
    }
}

/// `CreateCacheSubnetGroup` for `name` over every subnet of `estate`.
async fn given_subnet_group(router: &MultiServiceRouter, case: &str, name: &str, estate: &Estate) {
    let mut members: Vec<(String, String)> = vec![
        ("CacheSubnetGroupName".to_string(), name.to_string()),
        (
            "CacheSubnetGroupDescription".to_string(),
            format!("the placement of {name}"),
        ),
    ];
    for (index, subnet) in estate.network.subnets.iter().enumerate() {
        members.push((
            format!("SubnetIds.SubnetIdentifier.{}", index + 1),
            subnet.clone(),
        ));
    }
    let created = elasticache(router, "CreateCacheSubnetGroup", &borrowed(&members)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the cache subnet group must be created, got {} {}",
        created.status, created.body
    );
}

/// Which subnet of the VPC each interface Amazon ElastiCache placed there sits in, keyed by
/// interface id — the presence of a cache in the account's network, as the service that OWNS
/// network interfaces reports it.
///
/// Found by the two filters a client diagnosing its own VPC uses, and each interface then read
/// back on its own through the shared reader: an ec2Query answer nests `<item>` lists inside one
/// interface, so a reader that split the whole answer would tear one interface into several.
async fn cache_interfaces(router: &MultiServiceRouter, vpc: &str) -> BTreeMap<String, String> {
    let found = ec2(
        router,
        "DescribeNetworkInterfaces",
        &[
            ("Filter.1.Name", "vpc-id"),
            ("Filter.1.Value.1", vpc),
            ("Filter.2.Name", "requester-id"),
            ("Filter.2.Value.1", CACHE_INTERFACE_REQUESTER),
        ],
    )
    .await;
    let mut placed = BTreeMap::new();
    for id in elements(&found, "networkInterfaceId") {
        placed.insert(id.clone(), describe_interface(router, &id).await.subnet);
    }
    placed
}

/// What kind of cache sits in an estate's subnets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placed {
    /// A replication group, taken away by `DeleteReplicationGroup`.
    ReplicationGroup,
    /// A standalone cluster, taken away by `DeleteCacheCluster`.
    CacheCluster,
    /// None at all: the cache subnet group alone names the estate's subnets.
    Absent,
}

/// One row: the estate to build, the cache to place in it, and how the teardown goes.
struct Row {
    case: &'static str,
    /// The zones the estate's subnets sit in, one subnet per zone.
    zones: &'static [&'static str],
    /// The cache placed in those subnets.
    cache: Placed,
    /// What the create sends beside the identity, the node type and the placement.
    extra: &'static [(&'static str, &'static str)],
    /// How many nodes the cache ends up with — one managed interface each.
    nodes: usize,
    /// Whether the cache subnet group is left behind naming subnets that no longer exist, or
    /// deleted before the network is taken down.
    leave_group_behind: bool,
}

/// The rows span what the rule generalises over: the number of subnets and zones, the node
/// count and its spread, the kind of cache, its engine and whether its traffic is encrypted,
/// and whether the cache subnet group outlives the network.
const ROWS: &[Row] = &[
    Row {
        case: "a transit-encrypted valkey group of one node over two zones",
        zones: &["us-east-1a", "us-east-1b"],
        cache: Placed::ReplicationGroup,
        extra: &[
            ("Engine", "valkey"),
            ("EngineVersion", "8.0"),
            ("NumCacheClusters", "1"),
            ("TransitEncryptionEnabled", "true"),
        ],
        nodes: 1,
        leave_group_behind: true,
    },
    Row {
        case: "a redis group with a replica in a single subnet",
        zones: &["us-east-1a"],
        cache: Placed::ReplicationGroup,
        extra: &[("Engine", "redis"), ("NumCacheClusters", "2")],
        nodes: 2,
        leave_group_behind: true,
    },
    Row {
        case: "a partitioned redis group whose subnet group goes first",
        zones: &["us-east-1a", "us-east-1b", "us-east-1c"],
        cache: Placed::ReplicationGroup,
        extra: &[
            ("Engine", "redis"),
            ("ClusterMode", "enabled"),
            ("NumNodeGroups", "2"),
            ("ReplicasPerNodeGroup", "1"),
        ],
        nodes: 4,
        leave_group_behind: false,
    },
    Row {
        case: "two memcached nodes spread over the group's two subnets",
        zones: &["us-east-1a", "us-east-1b"],
        cache: Placed::CacheCluster,
        extra: &[
            ("Engine", "memcached"),
            ("NumCacheNodes", "2"),
            ("AZMode", "cross-az"),
        ],
        nodes: 2,
        leave_group_behind: true,
    },
    Row {
        case: "a cache subnet group that never held a node",
        zones: &["us-east-1a", "us-east-1b"],
        cache: Placed::Absent,
        extra: &[],
        nodes: 0,
        leave_group_behind: true,
    },
    Row {
        case: "a cache subnet group over one subnet, deleted before the network",
        zones: &["us-east-1a"],
        cache: Placed::Absent,
        extra: &[],
        nodes: 0,
        leave_group_behind: false,
    },
];

/// Place `row`'s cache in `group`, wait until it reports itself available, and answer the
/// subnets its nodes' interfaces hold.
async fn given_available_cache(
    router: &MultiServiceRouter,
    row: &Row,
    identity: &str,
    group: &str,
    estate: &Estate,
) -> BTreeMap<String, String> {
    let case = row.case;
    let (action, report, status_path, id_member) = match row.cache {
        Placed::ReplicationGroup => (
            "CreateReplicationGroup",
            "DescribeReplicationGroups",
            "Status",
            "ReplicationGroupId",
        ),
        Placed::CacheCluster => (
            "CreateCacheCluster",
            "DescribeCacheClusters",
            "CacheClusterStatus",
            "CacheClusterId",
        ),
        Placed::Absent => return BTreeMap::new(),
    };
    let mut members: Vec<(String, String)> = vec![
        (id_member.to_string(), identity.to_string()),
        ("CacheNodeType".to_string(), NODE_TYPE.to_string()),
        ("CacheSubnetGroupName".to_string(), group.to_string()),
        (
            "SecurityGroupIds.SecurityGroupId.1".to_string(),
            estate.network.security_group.clone(),
        ),
    ];
    if row.cache == Placed::ReplicationGroup {
        members.push((
            "ReplicationGroupDescription".to_string(),
            "a cache of the account's own VPC".to_string(),
        ));
    }
    for (name, value) in row.extra {
        members.push(((*name).to_string(), (*value).to_string()));
    }
    let created = elasticache(router, action, &borrowed(&members)).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: {action} must answer 200, got {} {}",
        created.status, created.body
    );
    poll_until(
        router,
        case,
        "the cache settling at available",
        report,
        &[(id_member, identity)],
        |reply| opt_element(&reply.body, status_path).as_deref() == Some("available"),
    )
    .await;

    // The cache really occupies the account's network: one interface per node, each in a subnet
    // of the group it was placed in.
    let placed = cache_interfaces(router, &estate.network.vpc).await;
    assert_eq!(
        placed.len(),
        row.nodes,
        "case {case:?}: expected one interface per cache node ({}), got {placed:?}",
        row.nodes
    );
    placed
}

/// Take `row`'s cache away and wait until the service reports it gone, the way a teardown does
/// before it touches the network.
async fn when_the_cache_is_gone(router: &MultiServiceRouter, row: &Row, identity: &str) {
    let case = row.case;
    let (action, members, report, gone_code): (_, Vec<(&str, &str)>, _, _) = match row.cache {
        Placed::ReplicationGroup => (
            "DeleteReplicationGroup",
            vec![
                ("ReplicationGroupId", identity),
                ("RetainPrimaryCluster", "false"),
            ],
            "DescribeReplicationGroups",
            "ReplicationGroupNotFoundFault",
        ),
        Placed::CacheCluster => (
            "DeleteCacheCluster",
            vec![("CacheClusterId", identity)],
            "DescribeCacheClusters",
            "CacheClusterNotFound",
        ),
        Placed::Absent => return,
    };
    let deleted = elasticache(router, action, &members).await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: {action} must answer 200, got {} {}",
        deleted.status, deleted.body
    );
    let read = vec![members[0]];
    poll_until(
        router,
        case,
        "the cache no longer being reported at all",
        report,
        &read,
        |reply| reply.error_code() == gone_code,
    )
    .await;
}

/// Take `estate` away in the order a teardown issues the deletes, each ONCE: every subnet, then
/// the internet gateway, then the route table of its own, then the security group of its own,
/// then the VPC. Each one must answer 200 — that is the whole point of the rule.
async fn then_the_network_deletes_on_the_first_pass(
    router: &MultiServiceRouter,
    case: &str,
    estate: &Estate,
) {
    for subnet in &estate.network.subnets {
        let reply = ec2_call(router, "DeleteSubnet", &[("SubnetId", subnet.as_str())]).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: DeleteSubnet on {subnet} must answer 200 on the first pass, got {} {}",
            reply.status, reply.body
        );
    }
    let gateway = estate
        .network
        .gateway
        .as_deref()
        .expect("the estate is seeded with an internet gateway");
    for (action, members) in [
        (
            "DetachInternetGateway",
            vec![
                ("InternetGatewayId", gateway),
                ("VpcId", estate.network.vpc.as_str()),
            ],
        ),
        (
            "DeleteInternetGateway",
            vec![("InternetGatewayId", gateway)],
        ),
        (
            "DeleteRouteTable",
            vec![("RouteTableId", estate.route_table.as_str())],
        ),
        (
            "DeleteSecurityGroup",
            vec![("GroupId", estate.network.security_group.as_str())],
        ),
    ] {
        let reply = ec2_call(router, action, &members).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: {action} must answer 200 on the first pass, got {} {}",
            reply.status, reply.body
        );
    }
    let reply = ec2_call(router, "DeleteVpc", &[("VpcId", estate.network.vpc.as_str())]).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: DeleteVpc on {} must answer 200 on the first pass, got {} {}",
        estate.network.vpc, reply.status, reply.body
    );
    // And the VPC really is gone: its owner stops reporting it.
    let described = ec2_call(
        router,
        "DescribeVpcs",
        &[("VpcId.1", estate.network.vpc.as_str())],
    )
    .await;
    assert_eq!(
        described.error_code(),
        "InvalidVpcID.NotFound",
        "case {case:?}: the deleted VPC must stop being reported, got {} {}",
        described.status,
        described.body
    );
}

/// Drive one row end to end: build the estate, place the cache, prove the occupied subnets are
/// held while it is there, take the cache away and take the network down in one pass.
async fn drive(row: &Row, index: usize) {
    let case = row.case;
    let router = emulator();
    let second_octet = 70 + u8::try_from(index).unwrap_or(0);
    let estate = given_estate(&router, second_octet, row.zones).await;
    let group = "torn-down-estate-subnets";
    given_subnet_group(&router, case, group, &estate).await;
    let identity = "torn-down-estate-cache";
    let occupied = given_available_cache(&router, row, identity, group, &estate).await;

    // While the cache occupies a subnet, that subnet is held: the gate reads a real occupant,
    // so a teardown that skipped the cache would be refused rather than quietly succeeding.
    for subnet in occupied.values() {
        let refused = ec2_call(&router, "DeleteSubnet", &[("SubnetId", subnet.as_str())]).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: DeleteSubnet on {subnet}, which holds a cache node, must be refused, \
             got {} {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            SUBNET_IN_USE_CODE,
            "case {case:?}: DeleteSubnet on the occupied {subnet} must be refused \
             {SUBNET_IN_USE_CODE}, got {}",
            refused.body
        );
        // Compared as the answer SPELLS it: the message is XML text, so the quotes around the
        // identifier arrive escaped.
        assert_eq!(
            error_message(&refused),
            xml_escape(&format!(
                "The subnet '{subnet}' has dependencies and cannot be deleted."
            )),
            "case {case:?}: the refusal of the occupied {subnet} must name the subnet the request \
             named, got {}",
            refused.body
        );
    }

    when_the_cache_is_gone(&router, row, identity).await;

    // The presence the cache had in the account's network went with it, which is why the
    // teardown below converges in one pass.
    let left = cache_interfaces(&router, &estate.network.vpc).await;
    assert!(
        left.is_empty(),
        "case {case:?}: no interface of the deleted cache may be left in {}, got {left:?}",
        estate.network.vpc
    );

    if !row.leave_group_behind {
        let deleted = elasticache(
            &router,
            "DeleteCacheSubnetGroup",
            &[("CacheSubnetGroupName", group)],
        )
        .await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: DeleteCacheSubnetGroup must answer 200, got {} {}",
            deleted.status, deleted.body
        );
    }

    then_the_network_deletes_on_the_first_pass(&router, case, &estate).await;

    // A cache subnet group the teardown never deleted still names the subnets that are gone —
    // and naming them held nothing, which is what the pass above just showed.
    let described = elasticache(
        &router,
        "DescribeCacheSubnetGroups",
        &[("CacheSubnetGroupName", group)],
    )
    .await;
    match row.leave_group_behind {
        true => assert_eq!(
            described.status, 200,
            "case {case:?}: the cache subnet group must outlive the network it named, got {} {}",
            described.status, described.body
        ),
        false => assert_eq!(
            described.error_code(),
            "CacheSubnetGroupNotFoundFault",
            "case {case:?}: the deleted cache subnet group must stop being reported, got {} {}",
            described.status,
            described.body
        ),
    }
}

/// Every row whose cache is `kind`, driven end to end.
async fn drive_every(kind: Placed) {
    for (index, row) in ROWS.iter().enumerate() {
        if row.cache == kind {
            drive(row, index).await;
        }
    }
}

/// The rows whose cache is a REPLICATION GROUP, the shape the recorded teardown used.
#[tokio::test]
async fn a_deleted_replication_groups_subnets_and_vpc_delete_on_the_first_pass() {
    drive_every(Placed::ReplicationGroup).await;
}

/// The same rule for a STANDALONE cluster: what releases the network is the cache's delete,
/// whichever operation took the cache away.
#[tokio::test]
async fn a_deleted_cache_clusters_subnets_and_vpc_delete_on_the_first_pass() {
    drive_every(Placed::CacheCluster).await;
}

/// And the other half of the rule: a cache subnet group that merely NAMES the subnets holds
/// neither them nor their VPC, whether it is deleted first or left behind.
#[tokio::test]
async fn a_cache_subnet_group_alone_holds_none_of_the_subnets_it_names() {
    drive_every(Placed::Absent).await;
}
