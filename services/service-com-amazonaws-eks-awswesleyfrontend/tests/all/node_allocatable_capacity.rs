// SPDX-License-Identifier: CC0-1.0

//! What a cluster's NODES report about what they can hold, read over the address
//! the cluster publishes as its `endpoint`.
//!
//! The RULE under test: **every `Node` of a cluster reports `status.capacity` —
//! "the total resources of the node" — and `status.allocatable` — "the resources of
//! a node that are available for scheduling" — with a figure for the node's
//! processors, its memory, its disk and the PODS it can take; each figure comes
//! from the published facts of the Amazon EC2 instance type the node launched as
//! and the volume size its node group was created with, the pod count is the Amazon
//! VPC CNI's max-pods formula over that instance type's elastic network interfaces,
//! and allocatable is capacity less what the node's own software keeps.** A node
//! whose instance type Amazon EC2 publishes no facts for reports neither map rather
//! than figures nothing produced.
//!
//! The rows differ along what the rule generalises over: the instance type (five
//! families and sizes, with different vCPU counts, memory sizes and interface
//! counts, so the pod count, the processor reservation band and the memory
//! reservation all differ between rows), the node group's volume size (its default
//! and two larger ones), and an instance type no catalog publishes.
//!
//! The nodes a node group registered are the instances the Amazon EC2 services
//! launched for it, and no Amazon EC2 service is mounted in this crate's harness —
//! so the rows write them into the same `NodegroupCapacity::nodes` the node-group
//! create fills from those services, through the crate's public `state` module. The
//! call under test is always a real request to the published Kubernetes API address.

use serde_json::{json, Value};

use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_node_capacity::{
    max_pods, reserved_cpu_millicores, reserved_memory_mib, HOST_NETWORK_PODS,
};
use service_com_amazonaws_eks_awswesleyfrontend::state::NodeInstance;

use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, Kubeconfig};
use crate::kubernetes_cluster_resources::{instance, published_cluster, register_nodes};
use crate::nodegroup_lifecycle::create_nodegroup_in;

/// One node of the table: the instance type it launched as, the volume size of the
/// node group that launched it, and the four figures its `Node` must report.
struct Row {
    case: &'static str,
    instance_type: &'static str,
    /// The node group's `diskSize`, in GiB.
    disk_size_gib: i64,
    /// `status.capacity.cpu` and `status.allocatable.cpu`.
    cpu: (&'static str, &'static str),
    /// `status.capacity.memory` and `status.allocatable.memory`.
    memory: (&'static str, &'static str),
    /// `status.capacity.pods`, which `status.allocatable.pods` equals: the max-pods
    /// Amazon EKS publishes for the instance type.
    pods: &'static str,
    /// `status.capacity["ephemeral-storage"]` and
    /// `status.allocatable["ephemeral-storage"]`.
    disk: (&'static str, &'static str),
}

/// The rows. The pod counts are the ones Amazon EKS publishes for these instance
/// types (its `eni-max-pods` table, which is the VPC CNI formula over the
/// interfaces each type holds: `interfaces * (addresses per interface - 1) + 2`);
/// the processors and memory are the figures `DescribeInstanceTypes` publishes for
/// each type (2 vCPU/4 GiB for `t3.medium`, 2 vCPU/2 GiB for `t3.small`, 2 vCPU/8
/// GiB for `m5.large`, 4 vCPU/8 GiB for `c5.xlarge`, 16 vCPU/64 GiB for
/// `m5.4xlarge`), less what an Amazon EKS node keeps — which is why no two rows
/// with the same capacity have the same allocatable.
const ROWS: &[Row] = &[
    Row {
        case: "a burstable node on the node group's default volume",
        instance_type: "t3.medium",
        disk_size_gib: 20,
        cpu: ("2", "1930m"),
        memory: ("4194304Ki", "3639296Ki"),
        pods: "17",
        disk: ("20971520Ki", "18253611008"),
    },
    Row {
        case: "a smaller burstable node, which takes fewer pods",
        instance_type: "t3.small",
        disk_size_gib: 20,
        cpu: ("2", "1930m"),
        memory: ("2097152Ki", "1609728Ki"),
        pods: "11",
        disk: ("20971520Ki", "18253611008"),
    },
    Row {
        case: "a general-purpose node of the same processors and more memory",
        instance_type: "m5.large",
        disk_size_gib: 20,
        cpu: ("2", "1930m"),
        memory: ("8388608Ki", "7698432Ki"),
        pods: "29",
        disk: ("20971520Ki", "18253611008"),
    },
    Row {
        case: "a four-processor node on a larger volume",
        instance_type: "c5.xlarge",
        disk_size_gib: 50,
        cpu: ("4", "3920m"),
        memory: ("8388608Ki", "7371776Ki"),
        pods: "58",
        disk: ("52428800Ki", "47244640256"),
    },
    Row {
        case: "a sixteen-processor node, past every processor reservation band",
        instance_type: "m5.4xlarge",
        disk_size_gib: 100,
        cpu: ("16", "15890m"),
        memory: ("67108864Ki", "64109568Ki"),
        pods: "234",
        disk: ("104857600Ki", "95563022336")
    },
];

/// The instance type no catalog publishes facts for, which a node reports no
/// figures of.
const UNPUBLISHED_INSTANCE_TYPE: &str = "zz.unpublished";

/// The node group each volume size gets, since the volume size is the node group's.
fn nodegroup_of(disk_size_gib: i64) -> String {
    format!("workers-{disk_size_gib}gib")
}

/// Create a node group of `cluster` whose volume is `disk_size_gib`, and wait for it
/// to report `ACTIVE` — which is when its nodes have joined the cluster.
async fn active_nodegroup_with_disk(
    router: &smithy_server_runtime::MultiServiceRouter,
    cluster: &str,
    disk_size_gib: i64,
) {
    let name = nodegroup_of(disk_size_gib);
    let created = create_nodegroup_in(
        router,
        REGION,
        cluster,
        &json!({
            "nodegroupName": name,
            "subnets": ["subnet-aaaa1111", "subnet-bbbb2222"],
            "nodeRole": "arn:aws:iam::000000000000:role/eksNodeRole",
            "diskSize": disk_size_gib,
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "node group {name:?}: expected 200 from CreateNodegroup, got {created:?}"
    );
    // The node group registers its nodes with the cluster once it is ACTIVE, which
    // the clock owes it; the wait is for that CONDITION. Generous: nothing here
    // measures elapsed time.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let described = crate::wire::call(
            router,
            REGION,
            "GET",
            &format!(
                "/clusters/{}/node-groups/{}",
                crate::wire::encode_label(cluster),
                crate::wire::encode_label(&name)
            ),
            "",
        )
        .await;
        if described.body["nodegroup"]["status"] == json!("ACTIVE") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "node group {name:?}: never reported ACTIVE; the last answer was {described:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// The node `name` as a client reads it.
async fn read_node(config: &Kubeconfig, case: &str, name: &str) -> Value {
    let read = dial(config, case, "GET", &format!("/api/v1/nodes/{name}"), None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the node {name:?} must be readable, got {read:?}"
    );
    read.body
}

/// RULE: every node reports both maps, with the four figures the instance type and
/// the node group's volume size decide.
#[tokio::test]
async fn a_node_reports_the_capacity_and_the_allocatable_of_what_it_launched_as() {
    let cluster = "node-capacity-cluster";
    let (router, engine, config) = published_cluster(cluster).await;

    // One node group per volume size, each holding the nodes of the rows that name
    // that size — a node group launches whatever instance types it was created for.
    let mut sizes: Vec<i64> = ROWS.iter().map(|row| row.disk_size_gib).collect();
    sizes.sort_unstable();
    sizes.dedup();
    for disk_size_gib in &sizes {
        active_nodegroup_with_disk(&router, cluster, *disk_size_gib).await;
    }
    for disk_size_gib in &sizes {
        let nodes: Vec<NodeInstance> = ROWS
            .iter()
            .filter(|row| row.disk_size_gib == *disk_size_gib)
            .enumerate()
            .map(|(index, row)| {
                instance(
                    &format!("i-{:016x}", (*disk_size_gib as u64) * 100 + index as u64),
                    "us-west-2a",
                    row.instance_type,
                    &format!("10.{}.{}.4", disk_size_gib, index + 1),
                )
            })
            .collect();
        register_nodes(&engine, cluster, &nodegroup_of(*disk_size_gib), &nodes);
    }

    for (index, row) in ROWS.iter().enumerate() {
        let Row {
            case,
            instance_type,
            disk_size_gib,
            cpu,
            memory,
            pods,
            disk,
        } = row;
        // The name the node registered under is the private DNS name its address
        // gives it, which is how the rows above were written into the node group.
        let position = ROWS
            .iter()
            .take(index)
            .filter(|earlier| earlier.disk_size_gib == *disk_size_gib)
            .count();
        let address = format!("10.{}.{}.4", disk_size_gib, position + 1);
        let name = format!("ip-{}.{REGION}.compute.internal", address.replace('.', "-"));
        let node = read_node(&config, case, &name).await;

        let expected = json!({
            "cpu": cpu.0,
            "memory": memory.0,
            "pods": pods,
            "ephemeral-storage": disk.0,
            "hugepages-1Gi": "0",
            "hugepages-2Mi": "0",
        });
        assert_eq!(
            node["status"]["capacity"], expected,
            "case {case:?}: expected the capacity of a {instance_type} on a \
             {disk_size_gib} GiB volume to be {expected}, got {}",
            node["status"]["capacity"]
        );
        let expected = json!({
            "cpu": cpu.1,
            "memory": memory.1,
            "pods": pods,
            "ephemeral-storage": disk.1,
            "hugepages-1Gi": "0",
            "hugepages-2Mi": "0",
        });
        assert_eq!(
            node["status"]["allocatable"], expected,
            "case {case:?}: expected the allocatable of a {instance_type} on a \
             {disk_size_gib} GiB volume to be {expected}, got {}",
            node["status"]["allocatable"]
        );
        // The pod count is the CNI's figure, and nothing of the node is kept back
        // from it: what the node can take is what it can schedule.
        assert_eq!(
            node["status"]["capacity"]["pods"], node["status"]["allocatable"]["pods"],
            "case {case:?}: the pods a node can take are the pods it can schedule, got {}",
            node["status"]
        );
    }
}

/// RULE: a node whose instance type no catalog publishes facts for reports neither
/// map, rather than figures nothing produced.
#[tokio::test]
async fn a_node_of_an_unpublished_instance_type_reports_no_figures() {
    let cluster = "node-capacity-unpublished";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup_with_disk(&router, cluster, 20).await;
    let node = instance(
        "i-00000000000000ff",
        "us-west-2a",
        UNPUBLISHED_INSTANCE_TYPE,
        "10.9.9.9",
    );
    register_nodes(
        &engine,
        cluster,
        &nodegroup_of(20),
        std::slice::from_ref(&node),
    );
    let name = node.node_name().to_string();
    let read = read_node(&config, UNPUBLISHED_INSTANCE_TYPE, &name).await;
    assert_eq!(
        read["status"]["capacity"], Value::Null,
        "an instance type nothing publishes facts for reports no capacity, got {}",
        read["status"]
    );
    assert_eq!(
        read["status"]["allocatable"], Value::Null,
        "an instance type nothing publishes facts for reports no allocatable, got {}",
        read["status"]
    );
    assert_eq!(
        max_pods(UNPUBLISHED_INSTANCE_TYPE), None,
        "an instance type nothing publishes interfaces for has no max-pods, got {:?}",
        max_pods(UNPUBLISHED_INSTANCE_TYPE)
    );
}

/// RULE: the pod count is the published formula over the instance type's
/// interfaces, and the reservations are the shares an Amazon EKS node keeps — each
/// asserted on the figures the rows above pin, so the formula and the table agree.
#[test]
fn the_published_formulas_answer_what_the_nodes_report() {
    for row in ROWS {
        let Row {
            case,
            instance_type,
            pods,
            ..
        } = row;
        let published: i64 = pods.parse().expect("the table's pod counts are numbers");
        assert_eq!(
            max_pods(instance_type), Some(published),
            "case {case:?}: expected max-pods {published} for {instance_type}, got {:?}",
            max_pods(instance_type)
        );
        // The formula's own shape: the count is above the pods that run with the
        // node's own address, since an instance holds at least one interface with
        // one address to hand out.
        assert!(
            published > HOST_NETWORK_PODS,
            "case {case:?}: {instance_type} hands out addresses of its own, got {published}"
        );
    }
    // The reservation bands, at the vCPU counts the rows cover and at the two
    // boundaries between bands: six per cent of the first vCPU, one of the second,
    // half of each of the next two and a quarter of every one after them.
    for (vcpus, reserved) in [(1, 60), (2, 70), (3, 75), (4, 80), (5, 82), (8, 90), (16, 110)] {
        assert_eq!(
            reserved_cpu_millicores(vcpus), reserved,
            "a node of {vcpus} vCPU keeps {reserved}m of them, got {}",
            reserved_cpu_millicores(vcpus)
        );
    }
    // The memory reservation grows with the pods the node can take, which is why
    // two nodes of the same memory and different instance types do not report the
    // same allocatable memory.
    for (pods, reserved) in [(0, 255), (11, 376), (17, 442), (234, 2829)] {
        assert_eq!(
            reserved_memory_mib(pods), reserved,
            "a node that takes {pods} pods keeps {reserved} MiB, got {}",
            reserved_memory_mib(pods)
        );
    }
}
