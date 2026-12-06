// SPDX-License-Identifier: CC0-1.0

//! What ONE node of a cluster HOLDS, as the `status.capacity` and
//! `status.allocatable` of its `Node` object report it.
//!
//! # The rule this module implements
//!
//! `Node$status.capacity` is "the total resources of the node" and
//! `status.allocatable` is "the resources of a node that are available for
//! scheduling", so every node reports both maps, and the second is the first less
//! what the node's own software keeps for itself. Neither is a figure this emulator
//! invents: a node of a managed node group IS an Amazon EC2 instance
//! ([`super::kubernetes_nodes`]), so the processors and the memory it reports are
//! the PUBLISHED facts of that instance type, read from the service that owns them
//! (`::service_com_amazonaws_ec2_amazonec2::state::instance_type_record`, which is
//! what answers `DescribeInstanceTypes`), and the disk it reports is the volume
//! size the node group was created with (`Nodegroup$diskSize`). An instance type
//! that service publishes nothing for, and a node group whose volume size it is a
//! launch template's rather than the node group's, leave the figure they would have
//! come from out of both maps rather than reporting one nothing produced.
//!
//! # How many PODS the node takes
//!
//! On Amazon EKS that is the Amazon VPC CNI's figure, and the CNI gives a pod a
//! SECONDARY private address of one of the instance's own elastic network
//! interfaces ([`super::kubernetes_pod_addressing`]) — so the count is the
//! secondary addresses those interfaces hold (each interface's first address is the
//! node's own, not a pod's), plus the pods that run with the NODE's address instead
//! of one of their own, which are the CNI's own agent and the node's kube-proxy
//! ([`HOST_NETWORK_PODS`]). That is [`max_pods`], the one formula Amazon EKS
//! publishes for a node's max-pods, over the two interface facts the instance type
//! publishes.
//!
//! # What the node KEEPS
//!
//! The kubelet of an Amazon EKS node is started with a reservation for the node's
//! own system and Kubernetes software and with the eviction thresholds below which
//! it reclaims, and allocatable is capacity less both — which is why a node's
//! allocatable processors and memory are always a little under its capacity's. The
//! reservations are the ones the Amazon EKS node bootstrap computes:
//!
//! * processors ([`reserved_cpu_millicores`]): a share of each of the node's first
//!   vCPUs, falling off as the node has more of them;
//! * memory ([`reserved_memory_mib`]): a fixed share plus a share for every pod the
//!   node can take, since each pod costs the kubelet bookkeeping — which is why a
//!   node that takes more pods has less memory left to schedule;
//! * disk ([`RESERVED_EPHEMERAL_STORAGE_BYTES`]) — plus, for memory and disk, the
//!   hard eviction thresholds the kubelet holds back
//!   ([`EVICTION_MEMORY_MIB`], [`EVICTION_EPHEMERAL_STORAGE_PERCENT`]).
//!
//! Every figure here is computed from those two sources and the formulas above, so
//! two reads of a node report the same maps and nothing is stored for them.

use ::std::collections::BTreeMap;

/// The resources a node reports a figure for, as `Node$status` keys them.
pub const RESOURCE_CPU: &str = "cpu";
/// See [`RESOURCE_CPU`].
pub const RESOURCE_MEMORY: &str = "memory";
/// See [`RESOURCE_CPU`].
pub const RESOURCE_PODS: &str = "pods";
/// See [`RESOURCE_CPU`].
pub const RESOURCE_EPHEMERAL_STORAGE: &str = "ephemeral-storage";

/// The huge-page sizes a Linux node reports a page count for: a node whose kernel
/// was given no huge pages holds none of either size, which is a figure as much as a
/// count is, so both are reported at none rather than left out.
pub const HUGE_PAGE_RESOURCES: [&str; 2] = ["hugepages-1Gi", "hugepages-2Mi"];

/// The pods of a node that run with the NODE's own address rather than an address of
/// their own, and so cost the node none of its interfaces' secondary addresses: the
/// Amazon VPC CNI's own agent and the node's kube-proxy, which is what the published
/// max-pods formula adds back.
pub const HOST_NETWORK_PODS: i64 = 2;

/// The memory, in MiB, the kubelet holds back for its hard eviction threshold on the
/// node's memory: the threshold the Amazon EKS node bootstrap starts it with, which
/// is memory the node has and will not schedule.
pub const EVICTION_MEMORY_MIB: i64 = 100;

/// The share of the node's disk the kubelet holds back for its hard eviction
/// threshold on that disk, as a percentage — the threshold the same bootstrap sets.
pub const EVICTION_EPHEMERAL_STORAGE_PERCENT: i64 = 10;

/// The disk the same bootstrap reserves for the node's own software, in bytes
/// (1 GiB).
pub const RESERVED_EPHEMERAL_STORAGE_BYTES: i64 = 1024 * 1024 * 1024;

/// A quantity's milli-unit, which is the smallest unit a Kubernetes quantity is
/// written in and the unit the processor figures here are held in.
const MILLI: i64 = 1000;

/// The bytes one KiB holds, which is the unit the memory and disk capacities are
/// reported in.
const BYTES_PER_KIB: i64 = 1024;

/// The KiB one MiB and one GiB hold.
const KIB_PER_MIB: i64 = 1024;
/// See [`KIB_PER_MIB`].
const KIB_PER_GIB: i64 = 1024 * 1024;

/// What ONE node holds and what of it can be scheduled: the two maps a `Node`
/// reports, each keyed by the resource name and holding the quantity as a client
/// reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeResources {
    /// `status.capacity`: "the total resources of the node".
    pub capacity: BTreeMap<String, String>,
    /// `status.allocatable`: "the resources of a node that are available for
    /// scheduling" — capacity less what the node's own software keeps.
    pub allocatable: BTreeMap<String, String>,
}

/// How many pods a node of `instance_type` takes, and `None` for an instance type
/// the Amazon EC2 service publishes no interface facts for.
///
/// The published Amazon EKS formula over those facts: the interfaces the instance
/// type can have attached, times the addresses each of them holds beside its own
/// first one — which is what the Amazon VPC CNI hands out, one per pod — plus the
/// pods that run with the node's own address ([`HOST_NETWORK_PODS`]).
#[must_use]
pub fn max_pods(instance_type: &str) -> Option<i64> {
    let facts = ::service_com_amazonaws_ec2_amazonec2::state::instance_type_record(instance_type)?;
    let interfaces = i64::from(facts.maximum_network_interfaces);
    let addresses = i64::from(facts.ipv4_addresses_per_interface);
    if interfaces <= 0 || addresses <= 1 {
        return None;
    }
    Some(
        interfaces
            .saturating_mul(addresses.saturating_sub(1))
            .saturating_add(HOST_NETWORK_PODS),
    )
}

/// The processors the node's own software keeps, in milli-units of a vCPU, for a
/// node with `vcpus` of them.
///
/// The share the Amazon EKS node bootstrap reserves: six per cent of the first
/// vCPU, one per cent of the second, half a per cent of each of the next two and a
/// quarter of a per cent of every one after them. Held in QUARTER milli-units while
/// it is summed, so the half and quarter shares stay whole numbers.
#[must_use]
pub fn reserved_cpu_millicores(vcpus: i64) -> i64 {
    let band = |from: i64, upto: i64, quarter_millicores: i64| -> i64 {
        vcpus
            .min(upto)
            .saturating_sub(from)
            .saturating_add(1)
            .max(0)
            .saturating_mul(quarter_millicores)
    };
    let quarters = band(1, 1, 240)
        .saturating_add(band(2, 2, 40))
        .saturating_add(band(3, 4, 20))
        .saturating_add(band(5, i64::MAX, 10));
    quarters / 4
}

/// The memory the node's own software keeps, in MiB, on a node that takes
/// `max_pods` pods: the fixed share the Amazon EKS node bootstrap reserves plus the
/// share it reserves for each pod the node can take.
#[must_use]
pub fn reserved_memory_mib(max_pods: i64) -> i64 {
    RESERVED_MEMORY_FLOOR_MIB.saturating_add(RESERVED_MEMORY_PER_POD_MIB.saturating_mul(max_pods.max(0)))
}

/// The memory that reservation keeps whatever the node takes, and the memory it
/// keeps for each pod the node can take, both in MiB.
const RESERVED_MEMORY_FLOOR_MIB: i64 = 255;
/// See [`RESERVED_MEMORY_FLOOR_MIB`].
const RESERVED_MEMORY_PER_POD_MIB: i64 = 11;

/// What a node of `instance_type` whose volume is `disk_size_gib` holds, as the two
/// maps its `Node` object reports — and `None` for an instance type the Amazon EC2
/// service publishes no facts for, which is a node this emulator can report no
/// figures of.
///
/// `disk_size_gib` is `None` for a node group whose volume size is a launch
/// template's rather than its own, and the disk is then left out of both maps: this
/// emulator holds no launch templates, so there is no volume size to report.
#[must_use]
pub fn node_resources(instance_type: &str, disk_size_gib: Option<i64>) -> Option<NodeResources> {
    let facts = ::service_com_amazonaws_ec2_amazonec2::state::instance_type_record(instance_type)?;
    let pods = max_pods(instance_type)?;
    let vcpus = i64::from(facts.default_vcpus).max(0);
    let memory_mib = facts.memory_mib.max(0);

    let mut capacity: BTreeMap<String, String> = BTreeMap::new();
    let mut allocatable: BTreeMap<String, String> = BTreeMap::new();

    let processors = vcpus.saturating_mul(MILLI);
    capacity.insert(RESOURCE_CPU.to_string(), cpu_quantity(processors));
    allocatable.insert(
        RESOURCE_CPU.to_string(),
        cpu_quantity(
            processors
                .saturating_sub(reserved_cpu_millicores(vcpus))
                .max(0),
        ),
    );

    capacity.insert(
        RESOURCE_MEMORY.to_string(),
        kibibytes(memory_mib.saturating_mul(KIB_PER_MIB)),
    );
    let schedulable_memory_mib = memory_mib
        .saturating_sub(reserved_memory_mib(pods))
        .saturating_sub(EVICTION_MEMORY_MIB)
        .max(0);
    allocatable.insert(
        RESOURCE_MEMORY.to_string(),
        kibibytes(schedulable_memory_mib.saturating_mul(KIB_PER_MIB)),
    );

    // The pods are the CNI's figure, and nothing of the node is kept back from
    // them: the count a node can take is the count it can schedule.
    capacity.insert(RESOURCE_PODS.to_string(), pods.to_string());
    allocatable.insert(RESOURCE_PODS.to_string(), pods.to_string());

    if let Some(disk_size_gib) = disk_size_gib.filter(|size| *size > 0) {
        capacity.insert(
            RESOURCE_EPHEMERAL_STORAGE.to_string(),
            kibibytes(disk_size_gib.saturating_mul(KIB_PER_GIB)),
        );
        // Reported in bytes, which is the unit a kubelet computes an allocatable
        // disk in once it has taken a percentage of it: the number it arrives at is
        // no whole number of KiB.
        let disk_bytes = disk_size_gib
            .saturating_mul(KIB_PER_GIB)
            .saturating_mul(BYTES_PER_KIB);
        let schedulable_disk_bytes = disk_bytes
            .saturating_sub(
                disk_bytes.saturating_mul(EVICTION_EPHEMERAL_STORAGE_PERCENT) / 100,
            )
            .saturating_sub(RESERVED_EPHEMERAL_STORAGE_BYTES)
            .max(0);
        allocatable.insert(
            RESOURCE_EPHEMERAL_STORAGE.to_string(),
            schedulable_disk_bytes.to_string(),
        );
    }

    for resource in HUGE_PAGE_RESOURCES {
        capacity.insert(resource.to_string(), "0".to_string());
        allocatable.insert(resource.to_string(), "0".to_string());
    }

    Some(NodeResources {
        capacity,
        allocatable,
    })
}

/// `millicores` as a client reads a processor quantity: the whole number of vCPUs
/// where the figure is one, and the milli-unit form where it is not — the two forms
/// a Kubernetes quantity of CPU is written in.
#[must_use]
fn cpu_quantity(millicores: i64) -> String {
    if millicores % MILLI == 0 {
        return (millicores / MILLI).to_string();
    }
    format!("{millicores}m")
}

/// `kib` as a client reads a memory or disk quantity: the binary suffix of the unit
/// the figure is held in.
#[must_use]
fn kibibytes(kib: i64) -> String {
    format!("{kib}Ki")
}
