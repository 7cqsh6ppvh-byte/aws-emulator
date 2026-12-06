// SPDX-License-Identifier: CC0-1.0

//! A cache subnet group PINS the subnets its caches occupy.
//!
//! RULE: a cache node placed in a cache subnet group sits in one of that group's subnets and
//! holds a place in it, so `ModifyCacheSubnetGroup` cannot take that subnet out of the group:
//! a `SubnetIds` list that drops a subnet a cache node occupies is the modelled `SubnetInUse`
//! refusal (`smithy_query(query="operation",operation="ModifyCacheSubnetGroup")`: `SubnetInUse`
//! -> HTTP 400), worded `The subnet ID <subnet-id> is in use.`, and it leaves the group's
//! membership exactly as it was. A list that keeps every occupied subnet is applied, whichever
//! unoccupied subnets it drops — and a group no cache is placed in takes any membership at all,
//! which is what says the gate reads a real occupant rather than refusing every modify.
//!
//! Which subnet a node occupies is read out of Amazon EC2's own interface inventory
//! (`DescribeNetworkInterfaces` filtered by the requester that manages a cache node's
//! interface), never assumed here, so the refusal is asserted against the placement the owner
//! of subnets reports.
//!
//! This suite lives beside the router because the two halves belong to different services: the
//! VPC, the subnets and the interfaces are Amazon EC2's resources, minted and read through
//! EC2's own operations on the same engine that serves ElastiCache, and the caches and their
//! subnet group are ElastiCache's. Nothing reaches into either service's state struct; every
//! assertion is a wire answer.
//!
//! The rows differ along what the rule generalises over: how many member clusters the cache has
//! and so how many of the group's subnets are occupied, which of the group's subnets the
//! request keeps, and whether the subnets it names belong to the group's own VPC or to another
//! one the account holds.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request below is signed for, and so the Region the resources belong to.
const REGION: &str = "us-east-1";

/// The API version an ec2Query client sends beside `Action`.
const EC2_API_VERSION: &str = "2016-11-15";

/// The API version an ElastiCache awsQuery client sends beside `Action`.
const ELASTICACHE_API_VERSION: &str = "2015-02-02";

/// `NetworkInterface$RequesterId` of an interface Amazon ElastiCache placed for a cache node of
/// the account: the handler's own value, read off the service rather than re-spelled, so the
/// read below cannot drift from what the service writes.
use service_com_amazonaws_elasticache_amazonelasticachev9::state::ec2_cache_node_interfaces::CACHE_INTERFACE_REQUESTER;

/// The node type every cache below runs on.
pub(crate) const NODE_TYPE: &str = "cache.t3.micro";

/// How long this suite is willing to wait for something the CLOCK owes, and how often it looks
/// again while it waits. Generous: it waits for the CONDITION rather than for a fixed time, so
/// what it asserts does not depend on how fast or how loaded the host is.
pub(crate) const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
/// See [`SETTLE_DEADLINE`].
pub(crate) const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// One emulator carrying Amazon EC2 and Amazon ElastiCache over ONE shared engine, exactly as
/// `core/router/src/lib.rs` mounts them.
pub(crate) fn emulator() -> MultiServiceRouter {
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

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One query-protocol answer, reduced to what a client branches on.
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: String,
}

impl Reply {
    /// The query error envelope's `Code`, or `""` when the answer carries no envelope.
    pub(crate) fn error_code(&self) -> String {
        crate::query_wire::blocks_of(&self.body, "Error")
            .first()
            .and_then(|envelope| opt_element(envelope, "Code"))
            .unwrap_or_default()
    }

    /// The query error envelope's `Message`, or `""` when the answer carries no envelope.
    pub(crate) fn error_message(&self) -> String {
        crate::query_wire::blocks_of(&self.body, "Error")
            .first()
            .and_then(|envelope| opt_element(envelope, "Message"))
            .unwrap_or_default()
    }
}

/// Call one query-protocol operation of `signing_name`, at `version`, with these form members.
pub(crate) async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> Reply {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Reply {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// Call one Amazon EC2 action, whatever it answers.
pub(crate) async fn ec2_call(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Reply {
    query(router, "ec2", EC2_API_VERSION, action, members).await
}

/// One ec2Query action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let reply = ec2_call(router, action, members).await;
    assert_eq!(
        reply.status, 200,
        "EC2 {action} must succeed, got {} with {}",
        reply.status, reply.body
    );
    reply.body
}

/// Call one Amazon ElastiCache operation over its awsQuery wire.
pub(crate) async fn elasticache(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Reply {
    query(
        router,
        "elasticache",
        ELASTICACHE_API_VERSION,
        action,
        members,
    )
    .await
}

/// One VPC of the account: its id and the subnets EC2 minted in it, in zone order.
pub(crate) struct Vpc {
    pub(crate) id: String,
    pub(crate) subnets: Vec<String>,
}

/// Create one VPC with one subnet per entry of `zones`, through EC2's own operations, so every
/// identifier this suite hands ElastiCache is one the owner of subnets handed out.
pub(crate) async fn ec2_vpc(
    router: &MultiServiceRouter,
    second_octet: u8,
    zones: &[&str],
) -> Vpc {
    let cidr = format!("10.{second_octet}.0.0/16");
    let id = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", cidr.as_str())]).await,
        "vpcId",
    );
    let mut subnets = Vec::with_capacity(zones.len());
    for (index, zone) in zones.iter().enumerate() {
        let subnet_cidr = format!("10.{second_octet}.{}.0/24", index + 1);
        let body = ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", id.as_str()),
                ("CidrBlock", subnet_cidr.as_str()),
                ("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(element(&body, "subnetId"));
    }
    Vpc { id, subnets }
}

/// `CreateCacheSubnetGroup` for `name` over `subnets`, which must be accepted.
pub(crate) async fn create_subnet_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    subnets: &[String],
) {
    let mut members: Vec<(String, String)> = vec![
        ("CacheSubnetGroupName".to_string(), name.to_string()),
        (
            "CacheSubnetGroupDescription".to_string(),
            format!("the placement of {name}"),
        ),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        members.push((
            format!("SubnetIds.SubnetIdentifier.{}", index + 1),
            subnet.clone(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let created = elasticache(router, "CreateCacheSubnetGroup", &borrowed).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the cache subnet group must be created over EC2's own subnets, got {} \
         with {}",
        created.status, created.body
    );
}

/// `ModifyCacheSubnetGroup` for `name`, naming `subnets` as the group's membership.
async fn modify_subnet_group(
    router: &MultiServiceRouter,
    name: &str,
    subnets: &[String],
) -> Reply {
    let mut members: Vec<(String, String)> =
        vec![("CacheSubnetGroupName".to_string(), name.to_string())];
    for (index, subnet) in subnets.iter().enumerate() {
        members.push((
            format!("SubnetIds.SubnetIdentifier.{}", index + 1),
            subnet.clone(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    elasticache(router, "ModifyCacheSubnetGroup", &borrowed).await
}

/// The subnet identifiers `DescribeCacheSubnetGroups` reports the group `name` holding.
async fn stored_subnets(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<String> {
    let read = elasticache(
        router,
        "DescribeCacheSubnetGroups",
        &[("CacheSubnetGroupName", name)],
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the group must be readable, got {} with {}",
        read.status, read.body
    );
    let mut held = elements(&read.body, "SubnetIdentifier");
    held.sort();
    held
}

/// The subnet of EVERY interface Amazon ElastiCache placed and manages in `vpc`: one per
/// cache node of the account, as EC2's own inventory records it, so a subnet two nodes sit
/// in appears twice.
pub(crate) async fn cache_interface_subnets(router: &MultiServiceRouter, vpc: &str) -> Vec<String> {
    let body = ec2(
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
    let mut subnets = elements(&body, "subnetId");
    subnets.sort();
    subnets
}

/// Look again until `nodes` cache interfaces stand in `vpc`, and answer the DISTINCT subnets
/// they sit in — the subnets the account's caches occupy.
///
/// A node's interface is placed as the cache is created, so this waits for the CONDITION the
/// placement brings about rather than for a span.
async fn occupied_subnets_until(
    router: &MultiServiceRouter,
    case: &str,
    vpc: &str,
    nodes: usize,
) -> Vec<String> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let mut placed = cache_interface_subnets(router, vpc).await;
        if placed.len() == nodes {
            placed.dedup();
            return placed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {nodes} cache interface(s) must stand in the VPC; EC2 reports \
             {placed:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row: how many member clusters the replication group has, and so how many of the group's
/// subnets its nodes occupy.
struct Row {
    case: &'static str,
    /// The zones the placement spans, one subnet per zone.
    zones: &'static [&'static str],
    /// `NumCacheClusters`: the primary plus its replicas, each one node in one subnet.
    members: usize,
}

/// The rows span the occupancy: one node in a two-subnet placement (one subnet occupied, one
/// free), and a primary with a replica in a two-subnet placement (both occupied).
const ROWS: &[Row] = &[
    Row {
        case: "one member cluster in a two-subnet placement",
        zones: &["us-east-1a", "us-east-1b"],
        members: 1,
    },
    Row {
        case: "a primary and a replica filling both subnets of the placement",
        zones: &["us-east-1a", "us-east-1b"],
        members: 2,
    },
];

#[tokio::test]
async fn a_subnet_a_cache_node_occupies_cannot_be_modified_out_of_its_group() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let vpc = ec2_vpc(&router, 70 + u8::try_from(index).unwrap_or(0), row.zones).await;
        // A second VPC of the account, so one row can ask for the group to be re-pointed at a
        // network its caches do not live in.
        let elsewhere =
            ec2_vpc(&router, 90 + u8::try_from(index).unwrap_or(0), &["us-east-1a"]).await;
        let group = format!("pinned-subnets-{index}");
        let replication_group = format!("pinned-rg-{index}");
        create_subnet_group(&router, case, &group, &vpc.subnets).await;

        let members = row.members.to_string();
        let created = elasticache(
            &router,
            "CreateReplicationGroup",
            &[
                ("ReplicationGroupId", replication_group.as_str()),
                ("ReplicationGroupDescription", "a cache pinning its subnets"),
                ("Engine", "valkey"),
                ("CacheNodeType", NODE_TYPE),
                ("NumCacheClusters", members.as_str()),
                ("CacheSubnetGroupName", group.as_str()),
            ],
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the replication group must be created, got {} with {}",
            created.status, created.body
        );

        // WHICH subnets the nodes sit in is EC2's answer, not an assumption of this suite.
        let occupied = occupied_subnets_until(&router, case, &vpc.id, row.members).await;
        let free: Vec<String> = vpc
            .subnets
            .iter()
            .filter(|subnet| !occupied.contains(subnet))
            .cloned()
            .collect();
        let before = stored_subnets(&router, case, &group).await;

        // THE RULE: a membership that drops an occupied subnet is the in-use refusal, naming
        // the subnet that is occupied, and the group keeps the subnets it held. Every
        // membership that leaves one of the occupied subnets out is such a request: the free
        // subnets alone, and the subnets of the other VPC the account holds.
        let mut refused: Vec<(String, Vec<String>)> = Vec::new();
        for (what, naming) in [
            ("the unoccupied subnets alone", free.clone()),
            ("the subnets of another VPC", elsewhere.subnets.clone()),
        ] {
            if naming.is_empty() {
                continue;
            }
            refused.push((what.to_string(), naming));
        }
        // A row whose nodes fill every subnet has no free subnet to name, so it asks for one
        // occupied subnet alone instead — which still drops the other.
        if free.is_empty() {
            refused.push((
                "one occupied subnet alone".to_string(),
                vec![occupied[0].clone()],
            ));
        }
        for (what, naming) in &refused {
            let reply = modify_subnet_group(&router, &group, naming).await;
            let dropped: Vec<&String> = occupied
                .iter()
                .filter(|subnet| !naming.contains(subnet))
                .collect();
            let expected = format!(
                "The subnet ID {} is in use.",
                dropped
                    .first()
                    .expect("a refused membership drops an occupied subnet")
            );
            assert_eq!(
                (reply.status, reply.error_code().as_str()),
                (400, "SubnetInUse"),
                "case {case:?}: naming {what} must be the in-use refusal, got {} with {}",
                reply.status,
                reply.body
            );
            assert_eq!(
                reply.error_message(),
                expected,
                "case {case:?}: naming {what} must be worded {expected:?}, got {:?}",
                reply.error_message()
            );
            let after = stored_subnets(&router, case, &group).await;
            assert_eq!(
                after, before,
                "case {case:?}: the refused modify must leave the group's subnets alone, \
                 expected {before:?}, got {after:?}"
            );
        }

        // THE OTHER HALF: a membership that keeps every occupied subnet is applied, so the
        // refusals above are not a modify that refuses everything.
        let kept: Vec<String> = occupied.clone();
        let applied = modify_subnet_group(&router, &group, &kept).await;
        assert_eq!(
            applied.status, 200,
            "case {case:?}: a membership keeping every occupied subnet must be applied, got {} \
             with {}",
            applied.status, applied.body
        );
        let mut expected = kept.clone();
        expected.sort();
        let after = stored_subnets(&router, case, &group).await;
        assert_eq!(
            after, expected,
            "case {case:?}: the applied modify must store the subnets it named, expected \
             {expected:?}, got {after:?}"
        );
    }
}

#[tokio::test]
async fn a_cache_subnet_group_no_cache_occupies_takes_any_membership() {
    let case = "a group nothing is placed in";
    let router = emulator();
    let vpc = ec2_vpc(&router, 75, &["us-east-1a", "us-east-1b"]).await;
    let elsewhere = ec2_vpc(&router, 76, &["us-east-1c"]).await;
    let group = "unpinned-subnets";
    create_subnet_group(&router, case, group, &vpc.subnets).await;

    // No cache occupies any of them, so every membership below is applied — including one in
    // another VPC of the account, and one that drops a subnet the group held.
    for (what, naming) in [
        ("one subnet of its own VPC", vec![vpc.subnets[1].clone()]),
        ("both subnets of its own VPC", vpc.subnets.clone()),
        ("a subnet of another VPC", elsewhere.subnets.clone()),
    ] {
        let applied = modify_subnet_group(&router, group, &naming).await;
        assert_eq!(
            applied.status, 200,
            "case {case:?}: naming {what} must be applied, got {} with {}",
            applied.status, applied.body
        );
        let mut expected = naming.clone();
        expected.sort();
        let after = stored_subnets(&router, case, group).await;
        assert_eq!(
            after, expected,
            "case {case:?}: naming {what} must store those subnets, expected {expected:?}, got \
             {after:?}"
        );
    }
}
