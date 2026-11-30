// SPDX-License-Identifier: CC0-1.0

//! The published rows of the sixth generation AWS Graviton compute optimized families that
//! carry hardware of their own beside the plain one — the variant with local NVMe devices and
//! the network optimized variant — read through [`super::published_instance_type_facts`] like
//! every other row of the catalog.
//!
//! Both families are carved out of a 64-vCPU Graviton2 host at a sustained 2.5 GHz, and what
//! neither the size multiplier in the name nor the plain family's ratios yield is exactly what
//! these rows carry: the local devices one size holds and how big they are, the four EBS
//! figures of the size's own row of the published table, the network column of a host whose
//! bandwidth is the family's rather than the general purpose 25 Gigabit, and the ENA queues the
//! family's adapter gives one interface.
//!
//! The figures come from each family's own instance-type specification page (vCPUs, memory,
//! local devices, network performance, the processor's sustained frequency), the "Amazon EBS
//! optimized instance types" table (the four EBS figures per size), the "IP addresses per
//! network interface per instance type" table (the smallest size's interfaces and addresses,
//! which its step of the size ladder does not give), "Instance volume limits" (the volumes a
//! bare metal instance holds attached) and the published lists of the types offered ENA
//! Express, Nitro Enclaves, reboot migration, a local PTP hardware clock and Traffic
//! Mirroring.

use super::*;

/// The published hardware facts of those two families' instance types, one row per type.
pub(super) static SIXTH_GENERATION_GRAVITON_COMPUTE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // C6gd — compute optimized on AWS Graviton2 with local NVMe devices, 2 GiB of memory per
    // vCPU and ONE device up to the `8xlarge` and two from the `12xlarge`, each of the
    // published size of its own row rather than of one ratio: the host's two 1,900 GB devices
    // are carved with it, so a size holds the share of them its vCPUs carry. Its EBS figures
    // are the Graviton2 compute ladder's rows of "Amazon EBS optimized instance types" — the
    // sizes below the `4xlarge` publish a baseline they burst above, up to 4,750 Mbps and
    // 20,000 IOPS, and the bandwidth is dedicated from that size up to the host's 19,000 Mbps
    // and 80,000 IOPS — and its network column is that host's: the sizes below a dedicated
    // share burst to 10 Gigabit, then 12, 20 and the host's 25.
    //
    // The volumes come out of the pool the type shares with its interfaces and those local
    // devices, so each virtualized size leaves the limit that pool's own arithmetic counts,
    // while the bare metal size's volumes come out of the larger pool the whole host carries.
    // ENA Express is not offered on this hardware generation; an enclave is offered from two
    // vCPUs up on this architecture rather than from the four an x86 type needs, so the `large`
    // size carries one. A reboot migration cannot carry the data of the local devices over to
    // another host, so no size of the family is migrated on a user-initiated reboot, and the
    // hardware generation carries no local PTP hardware clock; the packets of a session are
    // copied under the bare metal size by the host's own card. Each interface is given the
    // eight ENA queues the family's adapter carries, whatever the size.
    PublishedInstanceTypeFacts::of("c6gd.medium")
        .ebs(315, 2_500, 4_750, 20_000)
        .instance_store(1, 59)
        .network_bandwidth(0.39, GRAVITON2_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .interfaces(2)
        .ipv4_per_interface(4)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.large")
        .ebs(630, 3_600, 4_750, 20_000)
        .instance_store(1, 118)
        .network_bandwidth(0.78, GRAVITON2_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .nitro_enclaves(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.xlarge")
        .ebs(1_188, 6_000, 4_750, 20_000)
        .instance_store(1, 237)
        .network_bandwidth(1.56, GRAVITON2_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.2xlarge")
        .ebs(2_375, 12_000, 4_750, 20_000)
        .instance_store(1, 474)
        .network_bandwidth(3.12, GRAVITON2_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.4xlarge")
        .ebs(4_750, 20_000, 4_750, 20_000)
        .instance_store(1, 950)
        .network_bandwidth(6.25, GRAVITON2_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.8xlarge")
        .ebs(9_500, 40_000, 9_500, 40_000)
        .instance_store(1, 1_900)
        .network_bandwidth(12.0, 12.0)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.12xlarge")
        .ebs(14_250, 50_000, 14_250, 50_000)
        .instance_store(2, 1_425)
        .network_bandwidth(20.0, 20.0)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.16xlarge")
        .ebs(19_000, 80_000, 19_000, 80_000)
        .instance_store(2, 1_900)
        .network_bandwidth(GRAVITON2_HOST_GBPS, GRAVITON2_HOST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("c6gd.metal")
        .ebs(19_000, 80_000, 19_000, 80_000)
        // A bare metal instance's volumes come out of the larger attachment pool the whole host
        // carries — the same 31 the family without local devices publishes, the local devices
        // of this one being attached to the host itself rather than out of that pool.
        .ebs_attachments(31)
        .instance_store(2, 1_900)
        .network_bandwidth(GRAVITON2_HOST_GBPS, GRAVITON2_HOST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ)
        .ena_srd(false)
        .traffic_mirroring(true)
        .host_features(false, false),
    // C6gn — compute optimized on the same Graviton2 host built for the NETWORK, with no local
    // instance store: the host carries 100 Gigabit of network bandwidth rather than the 25 its
    // general purpose sibling has, so each size takes its published share of that — the sizes
    // below a dedicated share bursting to 25 Gigabit, then the dedicated 25, 50, 75 and the
    // host's 100. The recorded catalog reports the family as NOT the latest generation of its
    // line while still reporting IPv6 addresses per interface and offering it on a Dedicated
    // Host, so those three facts are stated apart here.
    //
    // Its EBS figures are the network optimized ladder's rows of "Amazon EBS optimized instance
    // types", twice the bandwidth of the plain family at each rung: the sizes below the
    // `4xlarge` publish a baseline they burst above, up to 9,500 Mbps and 40,000 IOPS, and the
    // bandwidth is dedicated from that size up to 38,000 Mbps and 160,000 IOPS on the whole
    // host. The volumes come out of the pool shared with the interfaces, which — the family
    // carrying no local devices — leaves the limit that pool's own arithmetic counts. The
    // smallest size takes two interfaces of four private addresses each rather than the count
    // its step of the size ladder publishes, and each interface of any size is given the eight
    // ENA queues the family's adapter carries. ENA Express is offered from the size that first
    // holds a dedicated share of the host's network up, the sizes below it carrying too little
    // of that network for it.
    PublishedInstanceTypeFacts::of("c6gn.medium")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(760, 2_500, 9_500, 40_000)
        .network_bandwidth(1.5625, GRAVITON2_SMALLEST_NETWORK_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(false)
        .interfaces(2)
        .ipv4_per_interface(4)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.large")
        .previous_generation()
        .dedicated_hosts(true)
        // Two vCPUs at the family's rate of 593.75 Mbps each, which the published table writes
        // rounded to the whole Mbps the way the compute sibling's row of the same bandwidth is
        // written.
        .ebs(1_188, 5_000, 9_500, 40_000)
        .network_bandwidth(3.125, GRAVITON2_NETWORK_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(false)
        .nitro_enclaves(true)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(2_375, 10_000, 9_500, 40_000)
        .network_bandwidth(6.25, GRAVITON2_NETWORK_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(false)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.2xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(4_750, 20_000, 9_500, 40_000)
        .network_bandwidth(12.5, GRAVITON2_NETWORK_BURST_GBPS)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(false)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.4xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .network_bandwidth(
            GRAVITON2_NETWORK_BURST_GBPS,
            GRAVITON2_NETWORK_BURST_GBPS,
        )
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(true)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.8xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(19_000, 80_000, 19_000, 80_000)
        .network_bandwidth(50.0, 50.0)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(true)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.12xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(28_500, 120_000, 28_500, 120_000)
        .network_bandwidth(75.0, 75.0)
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(true)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6gn.16xlarge")
        .previous_generation()
        .dedicated_hosts(true)
        .ebs(38_000, 160_000, 38_000, 160_000)
        .network_bandwidth(
            GRAVITON2_NETWORK_HOST_GBPS,
            GRAVITON2_NETWORK_HOST_GBPS,
        )
        .ena_queues(GRAVITON2_ENA_QUEUES_PER_INTERFACE)
        .ena_srd(true)
        .processor("AWS", GRAVITON2_SUSTAINED_GHZ),
];

/// The ENA queues each interface of one of these instances is given by default
/// (`NetworkCardInfo$DefaultEnaQueueCountPerInterface`): the queue count of the adapter the
/// families' network card carries, which every size of them publishes whatever its vCPUs.
const GRAVITON2_ENA_QUEUES_PER_INTERFACE: i32 = 8;

/// The network bandwidth, in Gbps, of the whole Graviton2 host a general purpose or compute
/// optimized family's largest virtualized size has — the "Network performance" column of that
/// size's row.
const GRAVITON2_HOST_GBPS: f64 = 25.0;

/// The bandwidth, in Gbps, a size of that host below its full share bursts to: the ceiling the
/// published table reports those sizes as "Up to".
const GRAVITON2_BURST_GBPS: f64 = 10.0;

/// The same two figures for the host built for the network: four times the bandwidth, and a
/// burst ceiling the published table writes as "Up to 25 Gigabit" — which is also the figure
/// the size that first holds a dedicated share sustains.
const GRAVITON2_NETWORK_HOST_GBPS: f64 = 100.0;

/// The ceiling the network optimized family's smaller sizes burst to.
const GRAVITON2_NETWORK_BURST_GBPS: f64 = 25.0;

/// The ceiling the SMALLEST size of that family bursts to, which is below the one every size
/// above it reaches: a size of one vCPU is not given the whole ceiling the rest of the ladder
/// shares.
const GRAVITON2_SMALLEST_NETWORK_BURST_GBPS: f64 = 16.0;
