// SPDX-License-Identifier: CC0-1.0

//! The published rows of the sixth generation Intel compute optimized families — the plain one
//! and the one carrying local NVMe devices — read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! Both families sit on the same 128-vCPU 3rd generation Intel Xeon Scalable (Ice Lake) host,
//! which carries 50 Gigabit of network and 40,000 Mbps of EBS bandwidth, so the two share every
//! figure of that host and differ only in the local devices the `d` family carries.
//!
//! What this table holds that no size multiplier yields is the NETWORK CARD of each size: the
//! bandwidth the size sustains and the bandwidth it reaches, which are the two Gbps figures
//! behind the published "Network performance" column — a size below the host's dedicated share
//! sustains its own share and reaches the one ceiling its column names, and a size from that
//! share up sustains exactly what it reaches — and the ENA queue figures of its adapter: the
//! queues one card holds, which are the queues its published interfaces are given together, the
//! most queues one interface of it may be given, and the interfaces the card takes beyond the
//! published ones once those queues are configured, of which this adapter takes none. The bare
//! metal size publishes the per-interface ceiling of the same adapter, its guest driving that
//! adapter directly, and publishes no card total and no additional interfaces: the queues of a
//! card cannot be redistributed with no hypervisor to redistribute them.

use super::*;

/// The bandwidth, in Gbps, a size of these families below its host's dedicated share can
/// REACH: the one ceiling the `Up to` of such a size's published column names, whatever share
/// of the host it sustains under it.
const SIXTH_GENERATION_INTEL_BURST_GBPS: f64 = 12.5;

/// The most ENA queues ONE interface of a size of these families may be given
/// (`NetworkCardInfo$MaximumEnaQueueCountPerInterface`): the ceiling the adapter publishes,
/// which the sizes from the `8xlarge` up reach and the narrower ones do not — an interface is
/// given one queue per vCPU of its instance at most, so a size below the ceiling's own vCPUs
/// publishes those vCPUs as its ceiling.
const SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE: i32 = 32;

/// The published hardware facts of the sixth generation Intel compute optimized families'
/// instance types, one row per type.
pub(super) static SIXTH_GENERATION_INTEL_COMPUTE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // C6i — compute optimized, 3rd generation Intel Xeon Scalable (Ice Lake) at a sustained
    // 3.5 GHz, with no local instance store. The family sits on the same 128-vCPU host as its
    // general purpose sibling, so its EBS figures are that host's rows of "Amazon EBS
    // optimized instance types": the sizes below the `8xlarge` publish a baseline they burst
    // above, up to 10,000 Mbps and 40,000 IOPS, and the bandwidth is dedicated from that size
    // up, reaching the host's 40,000 Mbps and 160,000 IOPS on the sizes that hold the whole
    // host. The network figures are the family's published ones — up to 12.5 Gigabit below the
    // `8xlarge`, then 12.5, 18.75, 25, 37.5 and the host's 50, each row carrying the pair of
    // Gbps figures behind its column — the adapter takes a configurable number of ENA queues on
    // every virtualized size, ENA Express is offered from the size that carries the family's
    // whole dedicated share up, and the Elastic Fabric Adapter only on the two sizes that hold
    // the whole host. The published core counts go up in twos from the `2xlarge`, whose cores
    // sit on both of the host's processor sockets, while the bare metal size publishes every
    // count. That bare metal size is offered the legacy BIOS boot mode alone, supports
    // CloudWatch action based recovery and reboot migration — the move to another host being the
    // HOST's to make and not the hypervisor's it has none of — and takes the 31 EBS volumes
    // "Instance volume limits" publishes for a bare metal instance, its local devices being the
    // host's own hardware rather than attachments.
    PublishedInstanceTypeFacts::of("c6i.large")
        .ebs(650, 3_600, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.781, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        // Three interfaces of the two queues this size's adapter hands each of them, and the
        // two vCPUs of the size as the most one interface may be given.
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(1.562, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        // Four interfaces of four queues each, and four vCPUs to give them to.
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.2xlarge")
        .cores_in_steps_of(2)
        .ebs(2_500, 12_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(3.125, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        // Four interfaces of the eight queues the adapter hands an interface in full, which is
        // also the eight vCPUs of the size.
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.4xlarge")
        .cores_in_steps_of(2)
        .ebs(5_000, 20_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(6.25, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        // Eight interfaces of eight queues each, which is the card's whole queue count from
        // this size up to the one that takes fifteen interfaces; one interface may be given the
        // sixteen vCPUs of the size.
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.8xlarge")
        .cores_in_steps_of(2)
        .ebs(10_000, 40_000, 10_000, 40_000)
        .network("12.5 Gigabit")
        .network_bandwidth(12.5, 12.5)
        .flexible_ena_queues(true)
        .ena_queue_limits(64, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.12xlarge")
        .cores_in_steps_of(2)
        .ebs(15_000, 60_000, 15_000, 60_000)
        .network("18.75 Gigabit")
        .network_bandwidth(18.75, 18.75)
        .flexible_ena_queues(true)
        .ena_queue_limits(64, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.16xlarge")
        .cores_in_steps_of(2)
        .ebs(20_000, 80_000, 20_000, 80_000)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .flexible_ena_queues(true)
        // Fifteen interfaces of eight queues each.
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.24xlarge")
        .cores_in_steps_of(2)
        .ebs(30_000, 120_000, 30_000, 120_000)
        .network("37.5 Gigabit")
        .network_bandwidth(37.5, 37.5)
        .flexible_ena_queues(true)
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.32xlarge")
        .cores_in_steps_of(2)
        .ebs(40_000, 160_000, 40_000, 160_000)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .flexible_ena_queues(true)
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(1)
        .processor("Intel", 3.5),
    PublishedInstanceTypeFacts::of("c6i.metal")
        .ebs(40_000, 160_000, 40_000, 160_000)
        .ebs_attachments(31)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .ena_queue_limit_per_interface(SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .efa(1)
        .ena_srd(true)
        .processor("Intel", 3.5)
        .auto_recovery(true)
        .host_features(true, false)
        .boot_modes(&["legacy-bios"]),
    // C6id — compute optimized with local NVMe, on the same 128-vCPU 3rd generation Intel
    // Xeon Scalable (Ice Lake) host as `c6i` and at the same sustained 3.5 GHz, so its four
    // EBS figures and its whole network ladder — the two Gbps figures of each size's card and
    // the ENA queue figures of its adapter alike — are that host's published ones. Its
    // local store is the family's published NVMe ladder — one device per two vCPUs up to the
    // `8xlarge`, then two and four devices of the published sizes — which is NOT a smooth
    // function of the size: the `2xlarge` carries 474 GB and the `12xlarge` and `24xlarge`
    // carry 1,425 GB devices rather than the quarters and halves of a 1,900 GB device the
    // ladder would otherwise give. ENA Express
    // is offered from the size that carries the family's whole dedicated share up and on the
    // bare metal size, and the Elastic Fabric Adapter only on the size that holds the whole
    // host and the bare metal one. Those local devices are what a reboot migration cannot
    // carry over, so the family is not offered it, and it carries no local PTP hardware clock,
    // which its hardware generation has none of either. The published core
    // counts go up in twos from the `2xlarge` while the bare metal size publishes every
    // count; that size is offered the legacy BIOS boot mode alone and takes the 31 EBS
    // volumes "Instance volume limits" publishes for a bare metal instance, its local devices
    // being the host's own hardware rather than attachments.
    PublishedInstanceTypeFacts::of("c6id.large")
        .ebs(650, 3_600, 10_000, 40_000)
        .instance_store(1, 118)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.781, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .instance_store(1, 237)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(1.562, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.2xlarge")
        .cores_in_steps_of(2)
        .ebs(2_500, 12_000, 10_000, 40_000)
        .instance_store(1, 474)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(3.125, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.4xlarge")
        .cores_in_steps_of(2)
        .ebs(5_000, 20_000, 10_000, 40_000)
        .instance_store(1, 950)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(6.25, SIXTH_GENERATION_INTEL_BURST_GBPS)
        .flexible_ena_queues(true)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .ena_srd(false)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.8xlarge")
        .cores_in_steps_of(2)
        .ebs(10_000, 40_000, 10_000, 40_000)
        .instance_store(1, 1_900)
        .network("12.5 Gigabit")
        .network_bandwidth(12.5, 12.5)
        .flexible_ena_queues(true)
        .ena_queue_limits(64, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.12xlarge")
        .cores_in_steps_of(2)
        .ebs(15_000, 60_000, 15_000, 60_000)
        .instance_store(2, 1_425)
        .network("18.75 Gigabit")
        .network_bandwidth(18.75, 18.75)
        .flexible_ena_queues(true)
        .ena_queue_limits(64, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.16xlarge")
        .cores_in_steps_of(2)
        .ebs(20_000, 80_000, 20_000, 80_000)
        .instance_store(2, 1_900)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .flexible_ena_queues(true)
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.24xlarge")
        .cores_in_steps_of(2)
        .ebs(30_000, 120_000, 30_000, 120_000)
        .instance_store(4, 1_425)
        .network("37.5 Gigabit")
        .network_bandwidth(37.5, 37.5)
        .flexible_ena_queues(true)
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(0)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.32xlarge")
        .cores_in_steps_of(2)
        .ebs(40_000, 160_000, 40_000, 160_000)
        .instance_store(4, 1_900)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .flexible_ena_queues(true)
        .ena_queue_limits(120, SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .efa(1)
        .processor("Intel", 3.5)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6id.metal")
        .ebs(40_000, 160_000, 40_000, 160_000)
        .ebs_attachments(31)
        .instance_store(4, 1_900)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .ena_queue_limit_per_interface(SIXTH_GENERATION_INTEL_ENA_QUEUE_CEILING_PER_INTERFACE)
        .efa(1)
        .ena_srd(true)
        .processor("Intel", 3.5)
        .boot_modes(&["legacy-bios"]),
];
