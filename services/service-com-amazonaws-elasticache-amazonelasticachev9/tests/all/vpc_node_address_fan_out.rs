// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINT each node of a cache placed in the account's VPC is published at: one of its
//! OWN, so a cache of N nodes is N backends rather than one backend wearing N names.
//!
//! RULE: a cache placed in a cache subnet group runs in the account's VPC, where each of its
//! nodes is reached at an endpoint of its own, so the endpoint the control plane publishes for a
//! node (`Endpoint$Address`, "the DNS hostname of the cache node", with `Endpoint$Port`) is one
//! a connection to THAT node is accepted at and no two nodes of the account publish one
//! endpoint: the session opened at a node's endpoint is served by that node itself and by no
//! other. The ADDRESS it carries is the node's own as well wherever an address of its own
//! accepts a connection at all — where the core's bind takes every local address of the
//! interface, which is the axis the reading's own table covers
//! (`state::cache_data_plane`'s unit test) — and otherwise the address the node's own socket
//! answers on, which a client of this machine dials, with the node's own port telling it apart
//! from its siblings. A cache in no VPC of the account sits behind no interface of it and keeps
//! the address its own socket answers on.
//!
//! WHICH node answers at an endpoint is asked of the engine itself — `CLUSTER MYID`, "the node
//! id", which a session reports for the node it is on — so the fan-out is measured by what the
//! data plane says it is and not by the record the control plane published. For a partitioned
//! cache the same endpoints are then read back off the engine's own `CLUSTER SLOTS` map, which
//! is what a cluster-aware client bootstraps its topology from: the per-shard ranges partition
//! the keyspace and name those same per-node endpoints.
//!
//! This is the other half of [`crate::vpc_node_addresses_and_interface_release`]'s rule 1, over
//! the SAME set of caches: that suite asserts each node's endpoint is its own and that the node
//! holds an interface of its own in the account's network, and this one that the endpoint it
//! published reaches that node's own backend. The table, the create-and-poll helper and the
//! membership reading are therefore that suite's, read from there rather than copied.
//!
//! Every assertion goes over a wire: the control-plane reads are `awsQuery` requests through the
//! production router, and every RESP session is opened at the endpoint the control plane
//! published — through the register of the data planes this emulator serves for a cache of the
//! VPC, which is how a client inside that VPC reaches one, and over a socket of this machine for
//! a cache that is in no VPC. Nothing here sleeps and nothing reaches into the service's state.
//!
//! [`crate::cluster_mode_slot_routing`] owns the keyspace half of the partition: a `-MOVED` to
//! the owning node, and a `-CROSSSLOT` refusal for a command whose keys straddle the shards.

use std::collections::BTreeMap;

use service_com_amazonaws_elasticache_amazonelasticachev9::state;

use crate::cache_cluster_lifecycle::{account_subnet_ids, subnet_group_params};
use crate::cache_data_plane::{command, node_endpoint, open, open_in_vpc, Resp, Session};
use crate::harness::Emulator;
use crate::vpc_node_addresses_and_interface_release::{
    available_cache, members_of, Row, ROWS, SUBNET_GROUP,
};

/// How many hash slots a Valkey / Redis OSS keyspace is divided into, read off the service's own
/// figure so this suite cannot drift from the keyspace the handlers partition.
const KEYSPACE_SLOTS: u32 = state::KEYSPACE_SLOTS as u32;

/// Open a RESP session at the endpoint `member` published, the way a client of THAT cache
/// reaches it: through the register of the planes this emulator serves for a cache of the
/// account's VPC, and over a socket of this machine for a cache in no VPC of it.
async fn session_at(emulator: &Emulator, row: &Row, address: &str, port: &str) -> Session {
    match row.placed {
        true => open_in_vpc(emulator, row.case, address, port).await,
        false => open(row.case, address, port).await,
    }
}

/// One entry of a `CLUSTER SLOTS` reply: the slots the shard serves, and the `host:port` of each
/// of its nodes.
fn slot_entry(case: &str, entry: &Resp) -> ((u32, u32), Vec<(String, u32)>) {
    let Resp::Array(parts) = entry else {
        panic!("case {case:?}: every CLUSTER SLOTS entry must be an array, got {entry:?}");
    };
    let slot = |at: usize| match parts.get(at) {
        Some(Resp::Integer(value)) => u32::try_from(*value).unwrap_or(u32::MAX),
        other => panic!(
            "case {case:?}: a CLUSTER SLOTS entry must open with its first and last slot, got \
             {other:?} in {entry:?}"
        ),
    };
    let nodes = parts
        .iter()
        .skip(2)
        .map(|node| {
            let Resp::Array(fields) = node else {
                panic!(
                    "case {case:?}: every node of a CLUSTER SLOTS entry is an array, got {node:?}"
                );
            };
            let host = match fields.first() {
                Some(Resp::Bulk(host)) => host.clone(),
                other => panic!(
                    "case {case:?}: a CLUSTER SLOTS node must carry its address, got {other:?}"
                ),
            };
            let port = match fields.get(1) {
                Some(Resp::Integer(port)) => u32::try_from(*port).unwrap_or(u32::MAX),
                other => {
                    panic!("case {case:?}: a CLUSTER SLOTS node must carry its port, got {other:?}")
                }
            };
            (host, port)
        })
        .collect();
    ((slot(0), slot(1)), nodes)
}

/// Assert that the slot map the engine serves at one node of `row`'s cache partitions the
/// keyspace into its `shards` shards and names exactly the endpoints the control plane published.
fn assert_slot_map(
    row: &Row,
    shards: usize,
    reply: &Resp,
    published: &BTreeMap<String, (String, String)>,
) {
    let Resp::Array(entries) = reply else {
        panic!(
            "case {:?}: CLUSTER SLOTS must answer an array of shards, got {reply:?}",
            row.case
        );
    };
    assert_eq!(
        entries.len(),
        shards,
        "case {:?}: CLUSTER SLOTS must report the cache's {shards} shard(s), got {entries:?}",
        row.case
    );
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    let mut advertised: Vec<(String, u32)> = Vec::new();
    for entry in entries {
        let (range, nodes) = slot_entry(row.case, entry);
        ranges.push(range);
        advertised.extend(nodes);
    }
    // The ranges partition the whole keyspace: sorted, they start at slot 0, each one picks up
    // where the one before it left off, and the last covers the final slot.
    ranges.sort_unstable();
    let mut expected_start = 0;
    for (start, end) in &ranges {
        assert_eq!(
            *start, expected_start,
            "case {:?}: the shard ranges must partition the keyspace without a gap or an \
             overlap, got {ranges:?}",
            row.case
        );
        assert!(
            end >= start,
            "case {:?}: a shard's range must not run backwards, got {ranges:?}",
            row.case
        );
        expected_start = end + 1;
    }
    assert_eq!(
        expected_start, KEYSPACE_SLOTS,
        "case {:?}: the shard ranges must cover all {KEYSPACE_SLOTS} slots, got {ranges:?}",
        row.case
    );
    // And every node of the map is reached at the endpoint the control plane published for it:
    // the topology a cluster-aware client bootstraps is the one the control plane reports.
    advertised.sort_unstable();
    let mut expected: Vec<(String, u32)> = published
        .values()
        .map(|(address, port)| {
            (
                address.clone(),
                port.parse::<u32>().unwrap_or_else(|_| {
                    panic!(
                        "case {:?}: a published port must be a port, got {port:?}",
                        row.case
                    )
                }),
            )
        })
        .collect();
    expected.sort_unstable();
    assert_eq!(
        advertised, expected,
        "case {:?}: CLUSTER SLOTS must name the per-node endpoints the control plane published, \
         got {advertised:?} for {published:?}",
        row.case
    );
}

#[tokio::test]
async fn each_node_of_a_cache_in_the_accounts_vpc_publishes_an_endpoint_of_its_own() {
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

    // Every endpoint a PLACED node of the account published, so no two nodes of any cache of
    // the account are reached at one endpoint.
    let mut across: BTreeMap<String, String> = BTreeMap::new();
    for row in ROWS {
        let described = available_cache(&emulator, row).await;
        let members = members_of(row, &described);
        assert_eq!(
            members.len(),
            row.nodes,
            "case {:?}: the cache must report {} member node(s), got {members:?}",
            row.case,
            row.nodes
        );
        // How many shards the keyspace is partitioned into, read off the control plane's own
        // answer rather than written down a second time: a cache whose keyspace is not
        // partitioned reports one node group, and a standalone cluster none.
        let shards = described.all("NodeGroup/NodeGroupId").len();

        // The endpoint each member published, and WHICH node answers there.
        let mut published: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut by_endpoint: BTreeMap<String, String> = BTreeMap::new();
        for member in &members {
            let (address, port) = node_endpoint(&emulator, row.case, member).await;
            let parsed: ::std::net::IpAddr = address.parse().unwrap_or_else(|error| {
                panic!(
                    "case {:?}: {member} must publish an address, got {address:?}: {error}",
                    row.case
                )
            });
            assert!(
                parsed.is_loopback(),
                "case {:?}: {member} must be published on an address of the interface this \
                 emulator's listeners are bound on, got {address:?}",
                row.case
            );

            // The identity of what answers THERE, asked of the engine on that very endpoint: a
            // node of this cache is reached at an endpoint of its own, so the session opened at
            // it is served by that node and by no other.
            let mut session = session_at(&emulator, row, &address, &port).await;
            let answered = command(row.case, &mut session, &["CLUSTER", "MYID"]).await;
            assert_eq!(
                answered,
                Resp::Bulk(state::slot_routing::node_name(member)),
                "case {:?}: the session opened at {address}:{port}, which the control plane \
                 published for {member}, must be served by {member} itself, got {answered:?}",
                row.case
            );

            if row.placed {
                // The node's own ENDPOINT, which is always its own: the address a connection to
                // it is accepted at, carrying the port of this node's own socket.
                let endpoint = format!("{address}:{port}");
                let held = by_endpoint.insert(endpoint.clone(), member.clone());
                assert_eq!(
                    held, None,
                    "case {:?}: {member} is published at {endpoint}, which {held:?} of the same \
                     cache already publishes — distinct nodes sharing one endpoint is a single \
                     backend wearing every node's name",
                    row.case
                );
                let elsewhere = across.insert(endpoint.clone(), format!("{member} of {}", row.id));
                assert_eq!(
                    elsewhere, None,
                    "case {:?}: {member} is published at {endpoint}, which {elsewhere:?} already \
                     publishes",
                    row.case
                );
            }
            published.insert(member.clone(), (address, port));
        }
        if row.placed {
            assert_eq!(
                by_endpoint.len(),
                row.nodes,
                "case {:?}: the cache's {} nodes must publish {} DISTINCT endpoints, got \
                 {by_endpoint:?}",
                row.case,
                row.nodes,
                row.nodes
            );
        }

        // A PARTITIONED cache also publishes those same addresses on the engine's own slot map,
        // which is what a cluster-aware client bootstraps from.
        if shards > 1 {
            let (address, port) = published
                .values()
                .next()
                .cloned()
                .expect("the cache reported a member");
            let mut session = session_at(&emulator, row, &address, &port).await;
            let map = command(row.case, &mut session, &["CLUSTER", "SLOTS"]).await;
            assert_slot_map(row, shards, &map, &published);
        }
    }
}
