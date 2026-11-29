// SPDX-License-Identifier: CC0-1.0

//! That the endpoint a cache publishes is one a client of THIS MACHINE opens an ordinary socket
//! to — dialled exactly as it was published, host and port — and is answered RESP on.
//!
//! RULE: the endpoint a service publishes for a resource's data plane is an address a connection
//! to that resource is ACCEPTED at, dialled exactly as published, with nothing resolving,
//! rewriting or re-spelling it on the way (`Endpoint`, "represents the information required for
//! client programs to connect to a cache node", `Endpoint$Address` "the DNS hostname of the cache
//! node", `Endpoint$Port` "the port number that the cache engine is listening on"). So the
//! address and the port a cache publishes are the address and the port one of this emulator's own
//! sockets really answers at, whichever port the create asked the cache ENGINE to accept
//! connections on (`CreateCacheCluster$Port`) and wherever the cache was placed — and a client
//! that opens a plain TCP connection there is served that cache's own engine, out of that cache's
//! own keyspace. WHO is served there is the cache's security groups' to say
//! ([`crate::cache_endpoint_security_group_gate`]); whether the address answers at all is not.
//!
//! The rows span what the rule generalises over: whether the cache was PLACED in a VPC of the
//! account (a cache subnet group over the account's own subnets, guarded by a security group
//! Amazon EC2 minted) or in no VPC at all, which ENGINE it runs, whether the create named a PORT
//! and whether that port is the engine's own default or one of the client's choosing, and which
//! kind of record published the endpoint (a cache cluster's node endpoint, a replication group
//! member's node endpoint and the group's own primary endpoint). The recorded case — a
//! single-node Redis cluster in the account's VPC created with `Port=6379` and no in-transit
//! encryption, whose published node endpoint answers `PING` — is one row of it.
//!
//! The second test is the invariant a client relies on at such an endpoint: `INCR` on one key
//! over many connections at once loses no increment, so the replies are exactly the counter's
//! successive values.
//!
//! Every assertion here goes over a socket of this machine dialled at the published endpoint;
//! nothing reaches into the service's state, and nothing waits a fixed time for a status.

use std::collections::BTreeSet;
use std::time::Duration;

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_group_params};
use crate::cache_data_plane::{command, endpoint_of, node_endpoint, open, Resp, Session};
use crate::harness::{
    every_pending_change_due_in, params, poll_until, Emulator, Reply, REGION, TEST_NODE_TYPE,
};

/// The cache subnet group the placed rows of this suite sit in.
const SUBNET_GROUP: &str = "host-socket-subnets";

/// Whether a row creates a replication group or a standalone cache cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Cluster,
    Group,
}

/// One row: the cache to stand up, and what it has to publish.
struct Row {
    case: &'static str,
    kind: Kind,
    /// The `CacheClusterId` / `ReplicationGroupId` it is created with.
    id: &'static str,
    /// The engine it runs, which decides the port its clients reach it on when the create names
    /// none.
    engine: &'static str,
    /// The `Port` the create names — the port the cache's ENGINE accepts connections on — or
    /// `None` for a create that names none and takes the engine's own.
    port: Option<i32>,
    /// What the create sends beside the identity, the node type, the engine and the placement.
    extra: &'static [(&'static str, &'static str)],
    /// Whether the cache is placed in [`SUBNET_GROUP`], which puts it in the account's VPC.
    placed: bool,
    /// How many member nodes the cache runs.
    nodes: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "a single-node redis cluster in the account's VPC on the engine's own port",
        kind: Kind::Cluster,
        id: "host-socket-cluster",
        engine: "redis",
        port: Some(6379),
        extra: &[("NumCacheNodes", "1"), ("TransitEncryptionEnabled", "false")],
        placed: true,
        nodes: 1,
    },
    Row {
        case: "a redis cluster in the account's VPC on a port the client chose",
        kind: Kind::Cluster,
        id: "host-socket-own-port",
        engine: "redis",
        port: Some(6380),
        extra: &[("NumCacheNodes", "1")],
        placed: true,
        nodes: 1,
    },
    Row {
        case: "a valkey cluster in the account's VPC naming no port",
        kind: Kind::Cluster,
        id: "host-socket-valkey",
        engine: "valkey",
        port: None,
        extra: &[("NumCacheNodes", "1")],
        placed: true,
        nodes: 1,
    },
    Row {
        case: "a redis cluster in no VPC of the account",
        kind: Kind::Cluster,
        id: "host-socket-vpc-less",
        engine: "redis",
        port: Some(6379),
        extra: &[("NumCacheNodes", "1")],
        placed: false,
        nodes: 1,
    },
    Row {
        case: "a replication group with a replica, in the account's VPC",
        kind: Kind::Group,
        id: "host-socket-group",
        engine: "redis",
        port: None,
        extra: &[("NumCacheClusters", "2")],
        placed: true,
        nodes: 2,
    },
];

/// The port the cache of `row` accepts its clients' connections on: the `Port` the create named,
/// or the engine's own default where it named none — the service's own figure, so the rule a
/// client writes on the security group guarding the cache names the port the cache really
/// answers on.
fn engine_port(row: &Row) -> i32 {
    row.port.unwrap_or_else(|| state::default_port(row.engine))
}

/// Open a RESP session at the endpoint the control plane published, over an ordinary socket of
/// this machine — the client every caller of this emulator that is not code this emulator itself
/// runs has.
///
/// This crate's own socket client ([`crate::cache_data_plane::open`]) is what dials it, so a
/// published endpoint is held to exactly what that client requires: an address that IS the
/// interface the core binds its listeners on, and a port a connection to is accepted at. An
/// endpoint carrying anything else fails there, naming the address and the port it published —
/// the one thing a published endpoint must never be. `what` says WHICH endpoint was dialled, so
/// such a failure names it.
async fn dial(case: &str, what: &str, address: &str, port: &str) -> Session {
    open(&format!("{case:?}: {what}"), address, port).await
}

/// Create the cache of `row`, make the transition the clock owes it due, and read it back until
/// it reports itself `available` — which is the moment a client takes its endpoint and dials it.
async fn available_cache(emulator: &Emulator, row: &Row, security_group: &str) -> Reply {
    let (create, read, request, status_path) = match row.kind {
        Kind::Cluster => (
            "CreateCacheCluster",
            "DescribeCacheClusters",
            params(&[("CacheClusterId", row.id), ("ShowCacheNodeInfo", "true")]),
            "CacheCluster/CacheClusterStatus",
        ),
        Kind::Group => (
            "CreateReplicationGroup",
            "DescribeReplicationGroups",
            params(&[("ReplicationGroupId", row.id)]),
            "ReplicationGroup/Status",
        ),
    };
    let mut pairs = match row.kind {
        Kind::Cluster => params(&[("CacheClusterId", row.id)]),
        Kind::Group => params(&[
            ("ReplicationGroupId", row.id),
            ("ReplicationGroupDescription", "a cache of this suite"),
        ]),
    };
    pairs.extend(params(&[
        ("CacheNodeType", TEST_NODE_TYPE),
        ("Engine", row.engine),
    ]));
    if let Some(port) = row.port {
        pairs.extend(params(&[("Port", &port.to_string())]));
    }
    pairs.extend(params(row.extra));
    if row.placed {
        pairs.extend(params(&[
            ("CacheSubnetGroupName", SUBNET_GROUP),
            ("SecurityGroupIds.SecurityGroupId.1", security_group),
        ]));
    }
    let created = emulator.call(create, &pairs).await;
    assert_eq!(
        created.status, 200,
        "case {:?}: {create} must answer 200, got {} {}",
        row.case, created.status, created.body
    );
    // The create reports the transient status, and the clock owes the cache the settled one; a
    // suite drives that clock rather than waiting for it to pass.
    every_pending_change_due_in(emulator, Duration::ZERO);
    poll_until(
        emulator,
        REGION,
        row.case,
        "the cache reaching available",
        read,
        &request,
        |reply| reply.text(status_path) == Some("available"),
    )
    .await
}

/// The member cache clusters of `row`'s cache, in the order the control plane reports them.
fn members_of(row: &Row, reply: &Reply) -> Vec<String> {
    match row.kind {
        Kind::Group => reply
            .all("NodeGroupMember/CacheClusterId")
            .into_iter()
            .map(str::to_string)
            .collect(),
        Kind::Cluster => vec![row.id.to_string()],
    }
}

/// Drive the counter surface a client of a cache uses on the session just opened, under a key of
/// this endpoint's own, and assert each reply.
///
/// What the engine answers is what makes the dial worth making: the address accepted the
/// connection AND what is behind it is this cache's own engine over its own keyspace, which a
/// counter read back through a SECOND connection to the same endpoint is the proof of.
async fn counter_round_trip(case: &str, session: &mut Session, key: &str) {
    for expected in 1..=2 {
        let answered = command(case, session, &["INCR", key]).await;
        assert_eq!(
            answered,
            Resp::Integer(expected),
            "case {case:?}: INCR {key} must answer the counter's next value {expected}, got \
             {answered:?}"
        );
    }
    for (sent, expected) in [
        (vec!["GET", key], Resp::Bulk("2".to_string())),
        (vec!["STRLEN", key], Resp::Integer(1)),
        (vec!["INCRBY", key, "100"], Resp::Integer(102)),
        (
            vec!["OBJECT", "ENCODING", key],
            Resp::Bulk("int".to_string()),
        ),
    ] {
        let answered = command(case, session, &sent).await;
        assert_eq!(
            answered, expected,
            "case {case:?}: {sent:?} must answer {expected:?}, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn every_published_cache_endpoint_answers_a_socket_of_this_machine() {
    let emulator = Emulator::new();
    let subnets = account_subnet_ids(&emulator).await;
    let created = emulator
        .call(
            "CreateCacheSubnetGroup",
            &subnet_group_params(
                SUBNET_GROUP,
                "the subnets the caches of this suite sit in",
                &subnets[..2],
            ),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the cache subnet group must be created, got {} {}",
        created.status, created.body
    );
    let security_group = emulator.security_group_named("host-socket-cache").await;
    // The rules a client writes so the clients of the caches this group guards may open a
    // connection to them at all: one per PORT the engines of this suite accept connections on.
    let ports: BTreeSet<i32> = ROWS.iter().map(engine_port).collect();
    for port in &ports {
        emulator
            .authorize_tcp_ingress_from_anywhere(&security_group, *port)
            .await;
    }

    // Every endpoint the caches of this suite published, so no two of them are reached at one
    // endpoint while they are all reachable.
    let mut endpoints: BTreeSet<String> = BTreeSet::new();
    for row in ROWS {
        let described = available_cache(&emulator, row, &security_group).await;
        let members = members_of(row, &described);
        assert_eq!(
            members.len(),
            row.nodes,
            "case {:?}: the cache must report {} member node(s), got {members:?}",
            row.case,
            row.nodes
        );

        // Each MEMBER's own node endpoint, dialled exactly as the control plane published it.
        let mut node_endpoints: Vec<(String, String, String)> = Vec::new();
        for member in &members {
            let (address, port) = node_endpoint(&emulator, row.case, member).await;
            let what = format!("the node endpoint of {member}");
            let mut session = dial(row.case, &what, &address, &port).await;
            let answered = command(row.case, &mut session, &["PING"]).await;
            assert_eq!(
                answered,
                Resp::Status("PONG".to_string()),
                "case {:?}: {what}, {address}:{port}, must answer PING, got {answered:?}",
                row.case
            );
            assert!(
                endpoints.insert(format!("{address}:{port}")),
                "case {:?}: {what} is {address}:{port}, which another node of this account \
                 already publishes",
                row.case
            );
            node_endpoints.push((member.clone(), address, port));
        }

        // The endpoint a client of this cache WRITES through: a standalone cluster's own node
        // endpoint, and the primary endpoint of a replication group's shard — which is the other
        // endpoint such a group publishes, and the one its writers use, because a replica answers
        // a read and refuses a write.
        let (what, address, port) = match row.kind {
            Kind::Cluster => {
                let (member, address, port) = node_endpoints
                    .first()
                    .cloned()
                    .expect("the cluster reported its node");
                (format!("the node endpoint of {member}"), address, port)
            }
            Kind::Group => {
                let (address, port) = endpoint_of(
                    &described,
                    "NodeGroup/PrimaryEndpoint/Address",
                    "NodeGroup/PrimaryEndpoint/Port",
                    row.id,
                );
                (format!("the primary endpoint of {}", row.id), address, port)
            }
        };
        let key = format!("{}:hits", row.id);
        let mut writer = dial(row.case, &what, &address, &port).await;
        let answered = command(row.case, &mut writer, &["PING"]).await;
        assert_eq!(
            answered,
            Resp::Status("PONG".to_string()),
            "case {:?}: {what}, {address}:{port}, must answer PING, got {answered:?}",
            row.case
        );
        counter_round_trip(row.case, &mut writer, &key).await;

        // And a SECOND connection to EVERY node endpoint this cache published reads what that
        // write left: each of them is served out of THIS cache's own keyspace, not a fresh one
        // per connection.
        for (member, address, port) in &node_endpoints {
            let what = format!("the node endpoint of {member}");
            let mut again = dial(row.case, &what, address, port).await;
            let read = command(row.case, &mut again, &["GET", &key]).await;
            assert_eq!(
                read,
                Resp::Bulk("102".to_string()),
                "case {:?}: a session at {what}, {address}:{port}, must read what was written to \
                 {key} through {what}, got {read:?}",
                row.case
            );
        }
    }
}

/// How many connections the concurrency case opens to the one published endpoint, and how many
/// `INCR`s each of them sends.
const CONCURRENT_SESSIONS: i64 = 8;
/// See [`CONCURRENT_SESSIONS`].
const INCREMENTS_PER_SESSION: i64 = 50;

#[tokio::test]
async fn concurrent_increments_at_a_published_endpoint_lose_none() {
    let emulator = Emulator::new();
    let subnets = account_subnet_ids(&emulator).await;
    let created = emulator
        .call(
            "CreateCacheSubnetGroup",
            &subnet_group_params(
                SUBNET_GROUP,
                "the subnets the caches of this suite sit in",
                &subnets[..2],
            ),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "setup: the cache subnet group must be created, got {} {}",
        created.status, created.body
    );
    let security_group = emulator.security_group_named("host-socket-counter").await;
    let row = &Row {
        case: "many connections incrementing one key of a cluster in the account's VPC",
        kind: Kind::Cluster,
        id: "host-socket-counter",
        engine: "redis",
        port: Some(6379),
        extra: &[("NumCacheNodes", "1"), ("TransitEncryptionEnabled", "false")],
        placed: true,
        nodes: 1,
    };
    emulator
        .authorize_tcp_ingress_from_anywhere(&security_group, engine_port(row))
        .await;
    available_cache(&emulator, row, &security_group).await;
    let (address, port) = node_endpoint(&emulator, row.case, row.id).await;

    // Every connection increments the SAME key, all of them at once, and each reply is the value
    // the counter took: the engine applies one increment per command, so no increment is lost and
    // no value is handed out twice.
    let key = "one-key".to_string();
    let mut sessions = Vec::new();
    for index in 0..CONCURRENT_SESSIONS {
        let case = row.case;
        let what = format!("the node endpoint of {} to session {index}", row.id);
        let address = address.clone();
        let port = port.clone();
        let key = key.clone();
        sessions.push(::tokio::spawn(async move {
            let mut session = dial(case, &what, &address, &port).await;
            let mut answered = Vec::with_capacity(INCREMENTS_PER_SESSION as usize);
            for _ in 0..INCREMENTS_PER_SESSION {
                answered.push(command(case, &mut session, &["INCR", &key]).await);
            }
            answered
        }));
    }
    let mut counted: Vec<i64> = Vec::new();
    for session in sessions {
        let answered = session.await.expect("a session of this case must finish");
        for reply in answered {
            match reply {
                Resp::Integer(value) => counted.push(value),
                other => panic!(
                    "case {:?}: INCR {key} must answer an integer reply, got {other:?}",
                    row.case
                ),
            }
        }
    }
    counted.sort_unstable();
    let expected: Vec<i64> = (1..=CONCURRENT_SESSIONS * INCREMENTS_PER_SESSION).collect();
    assert_eq!(
        counted, expected,
        "case {:?}: {CONCURRENT_SESSIONS} connections sending {INCREMENTS_PER_SESSION} INCRs each \
         must be answered the counter's every successive value exactly once, got {counted:?}",
        row.case
    );

    // And the counter the control plane's endpoint serves holds that same total afterwards.
    let mut session = dial(row.case, "the node endpoint", &address, &port).await;
    let read = command(row.case, &mut session, &["GET", &key]).await;
    assert_eq!(
        read,
        Resp::Bulk((CONCURRENT_SESSIONS * INCREMENTS_PER_SESSION).to_string()),
        "case {:?}: GET {key} must answer the total of every increment, got {read:?}",
        row.case
    );
}
