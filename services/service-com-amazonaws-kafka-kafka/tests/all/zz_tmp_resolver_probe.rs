// SPDX-License-Identifier: CC0-1.0

//! What the DNS of a cluster's CLIENT VPC answers for the broker names that cluster publishes —
//! the reading whatever carries a query asked inside that VPC is answered out of
//! (`service_common::vpc_resource_names`), asked here directly of this service's own store.
//!
//! RULE under test: inside the VPC a cluster's client subnets were resolved in, the cluster's own
//! DNS name answers EVERY broker node of it — one address per node, the address Amazon EC2
//! assigned the interface created for that node — a node's own `b-<index>` name answers exactly
//! that node's address, and a label under the cluster's name that names no node it holds (a
//! broker index the cluster does not have) is a name established NOT to exist. A name under no
//! cluster's own DNS name, and the same name asked in another VPC, are names this service answers
//! nothing for at all: there is nothing of it on that network.
//!
//! The rows span what the rule generalises over: the names of a cluster (the shared one and each
//! node's own), the spellings a query carries a name in (fully qualified with the root dot, and in
//! another case — "a name is compared without regard to case", RFC 4343), an index the cluster
//! does not have, another naming and a deeper name under the cluster's zone — both of which the
//! zone establishes do not exist — a name of another zone, the same names asked in another VPC,
//! and a node whose interface this service could not place, whose name answers no address rather
//! than one nothing on the network holds.
//!
//! The cross-service half of the same rule — that the interfaces really exist in Amazon EC2, that
//! their addresses sit inside the client subnets' blocks, and that the resolver of the VPC answers
//! the names on the wire — is driven end to end in
//! `core/router/tests/all/kafka_broker_names_resolve_in_the_client_vpc.rs`.

use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_kafka_kafka::state::{service_state, Cluster, InterfacePlacement};
use service_common::vpc_resource_names::InVpcNameAnswer;

use crate::kafka_harness::REGION;

/// The VPC the cluster below is placed in, and one that holds nothing of it.
const CLIENT_VPC: &str = "vpc-0a1b2c3d4e5f60718";
const ANOTHER_VPC: &str = "vpc-123456789abcdef01";

/// The addresses Amazon EC2 assigned the two nodes' interfaces, as a create records them off
/// EC2's own answer: one per node, out of the client subnets' own blocks.
const FIRST_ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 90, 1, 37);
const SECOND_ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 90, 2, 12);

/// RULE: see the module docs.
#[test]
fn the_client_vpc_answers_every_broker_name_the_cluster_publishes() {
    use service_com_amazonaws_kafka_kafka::ops::types::{BrokerNodeGroupInfo, CreateClusterInput};

    // The shared store a handler reaches through `self.engine`; never constructed inside a
    // handler, which is what `state_roundtrip.rs` pins.
    let engine = engine::InMemoryEngine::new();
    let store = service_state(&engine).expect("the kafka service state is reachable");
    let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut cluster = Cluster::provisioned(
        REGION,
        0,
        ::service_common::data_plane_addressing::LOOPBACK_ZONE,
        created,
        CreateClusterInput {
            cluster_name: "in-vpc-names".to_string(),
            kafka_version: "3.9.x".to_string(),
            number_of_broker_nodes: 3,
            broker_node_group_info: BrokerNodeGroupInfo {
                instance_type: "kafka.t3.small".to_string(),
                client_subnets: vec!["subnet-a".to_string(), "subnet-b".to_string()],
                ..BrokerNodeGroupInfo::default()
            },
            ..CreateClusterInput::default()
        },
    );
    // What a create records off Amazon EC2's own answers: the VPC it reported the client subnets
    // in, and the interface it created for each node. The THIRD node is one this service could
    // not place — the position every node is in before the hop is made — so it holds no address
    // of the account's network.
    cluster.client_vpc_id = Some(CLIENT_VPC.to_string());
    for (index, address) in [FIRST_ADDRESS, SECOND_ADDRESS].into_iter().enumerate() {
        let broker = &mut cluster.brokers[index];
        broker.client_vpc_ip_address = address.to_string();
        broker.interface_placement = InterfacePlacement::InClientVpc;
    }
    cluster.brokers[2].interface_placement = InterfacePlacement::Unavailable;
    let shared = cluster.cluster_dns_name.clone();
    let hosts: Vec<String> = cluster
        .brokers
        .iter()
        .map(|broker| broker.endpoint_host.clone())
        .collect();
    store
        .lock()
        .register_cluster(cluster)
        .expect("the registry takes the cluster");

    // (case, the VPC the query is asked in, the name, what the VPC answers for it)
    let rows: Vec<(&str, &str, String, Option<InVpcNameAnswer>)> = vec![
        (
            "the one name the cluster's nodes share",
            CLIENT_VPC,
            shared.clone(),
            Some(InVpcNameAnswer::Addresses(vec![
                FIRST_ADDRESS,
                SECOND_ADDRESS,
            ])),
        ),
        (
            "the same name fully qualified and in another case",
            CLIENT_VPC,
            format!("{}.", shared.to_ascii_uppercase()),
            Some(InVpcNameAnswer::Addresses(vec![
                FIRST_ADDRESS,
                SECOND_ADDRESS,
            ])),
        ),
        (
            "the first node's own name",
            CLIENT_VPC,
            hosts[0].clone(),
            Some(InVpcNameAnswer::Addresses(vec![FIRST_ADDRESS])),
        ),
        (
            "the second node's own name",
            CLIENT_VPC,
            hosts[1].clone(),
            Some(InVpcNameAnswer::Addresses(vec![SECOND_ADDRESS])),
        ),
        (
            // A node of the cluster whose interface this service could not place: the name
            // exists — the cluster holds that node — and answers no address.
            "a node holding no interface of the account's network",
            CLIENT_VPC,
            hosts[2].clone(),
            Some(InVpcNameAnswer::Addresses(Vec::new())),
        ),
        (
            "a broker index the cluster does not have",
            CLIENT_VPC,
            format!("b-9.{shared}"),
            Some(InVpcNameAnswer::Nonexistent),
        ),
        (
            "another naming under the cluster's own zone",
            CLIENT_VPC,
            format!("z-1.{shared}"),
            Some(InVpcNameAnswer::Nonexistent),
        ),
        (
            "a name deeper under the cluster's zone",
            CLIENT_VPC,
            format!("probe.b-1.{shared}"),
            Some(InVpcNameAnswer::Nonexistent),
        ),
        (
            "a name of another zone altogether",
            CLIENT_VPC,
            "broker.example.com".to_string(),
            None,
        ),
        (
            "the cluster's own name asked in another VPC",
            ANOTHER_VPC,
            shared.clone(),
            None,
        ),
        (
            "a node's own name asked in another VPC",
            ANOTHER_VPC,
            hosts[0].clone(),
            None,
        ),
        ("no name at all", CLIENT_VPC, String::new(), None),
    ];
    for (case, vpc_id, name, expected) in rows {
        let answered = store.lock().broker_name_answer(vpc_id, &name);
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {name:?} in {vpc_id} to answer {expected:?}, got \
             {answered:?}"
        );
    }
}
