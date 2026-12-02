// SPDX-License-Identifier: CC0-1.0

//! The published rows of the memory optimized families with local NVMe devices, read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! What such a family publishes that no size multiplier yields: how many local devices each
//! size carries and how big they are — the count grows in steps of its own while the size of
//! one device changes with it, so two sizes with the same total have different hardware — the
//! four EBS figures of its own row, the network bandwidth it sustains beside the ceiling it
//! bursts to, the core counts a caller may configure (its cores are taken two at a time from
//! the `xlarge` up), and the boot mode and host features of the size that holds the whole
//! host.
//!
//! The figures come from the family's own specification page (vCPUs, memory, instance store
//! devices, network bandwidth), the "Amazon EBS optimized instance types" table (the four EBS
//! figures) and "Instance volume limits" (the shared attachment total, which the derivation
//! above already counts off the published devices), plus the published hibernation
//! prerequisites and the published list of the types offered an Elastic Fabric Adapter for the
//! `n` variant below, whose network hardware is its own while its EBS and local devices are the
//! host's.

use super::*;

/// The published hardware facts of the memory optimized NVMe families' instance types, one row
/// per type.
pub(super) static MEMORY_OPTIMIZED_NVME_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // R5d — memory optimized on the AWS Nitro System with local NVMe devices: the four EBS
    // figures are the family's own rows, a baseline the four smallest sizes burst above up to
    // 4,750 Mbps and 18,750 IOPS and a dedicated figure from the `4xlarge` up, with the
    // `8xlarge` and the `12xlarge` each publishing their own. The local devices are the published
    // ones: one device up to the `2xlarge`, two from the `4xlarge` and four from the
    // `16xlarge`, each of a size of its own. The network figure is the share of the host's
    // bandwidth the size sustains beside the 10 Gigabit it bursts to, dedicated from the
    // `8xlarge` up. Its cores are taken two at a time from the `xlarge` to the largest
    // virtualized size, while the size that holds the whole host publishes every count and is
    // offered the legacy BIOS boot mode alone. No size of the family is migrated to another
    // host on a user-initiated reboot, and none carries a local clock.
    PublishedInstanceTypeFacts::of("r5d.large")
        .ebs(650, 3_600, 4_750, 18_750)
        .instance_store(1, 75)
        .network_bandwidth(0.75, 10.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.xlarge")
        .cores_in_steps_of(2)
        .ebs(1_150, 6_000, 4_750, 18_750)
        .instance_store(1, 150)
        .network_bandwidth(1.25, 10.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.2xlarge")
        .cores_in_steps_of(2)
        .ebs(2_300, 12_000, 4_750, 18_750)
        .instance_store(1, 300)
        .network_bandwidth(2.5, 10.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.4xlarge")
        .cores_in_steps_of(2)
        .ebs(4_750, 18_750, 4_750, 18_750)
        .instance_store(2, 300)
        .network_bandwidth(5.0, 10.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.8xlarge")
        .cores_in_steps_of(2)
        .ebs(6_800, 30_000, 6_800, 30_000)
        .instance_store(2, 600)
        .network_bandwidth(10.0, 10.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.12xlarge")
        .cores_in_steps_of(2)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .instance_store(2, 900)
        .network_bandwidth(12.0, 12.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.16xlarge")
        .cores_in_steps_of(2)
        .ebs(13_600, 60_000, 13_600, 60_000)
        .instance_store(4, 600)
        .network_bandwidth(20.0, 20.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.24xlarge")
        // The largest virtualized size takes its cores ALL at once, so the one count it can
        // be configured with is its default, where every size below it takes them two at a
        // time.
        .cores_all_at_once()
        .ebs(19_000, 80_000, 19_000, 80_000)
        .instance_store(4, 900)
        .network_bandwidth(25.0, 25.0)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5d.metal")
        .ebs(19_000, 80_000, 19_000, 80_000)
        // A bare metal instance's local devices are the guest's own hardware, so they draw
        // nothing from the attachment pool its volumes come out of, and the pool itself is the
        // larger one the whole host carries.
        .ebs_attachments(31)
        .instance_store(4, 900)
        .network_bandwidth(25.0, 25.0)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        // The packets of a session are copied by the host's own card, which a bare metal
        // instance still has.
        .traffic_mirroring(true)
        .host_features(false, false),
    // R5dn — the same memory optimized host as the R5d family above, with the `n` capability
    // letter's "network and EBS optimized" hardware on it: the four EBS figures and the local
    // NVMe devices of each size are the R5d rows of the same size, the host's EBS hardware
    // being the same, while the NETWORK is the family's own — a 100 Gigabit host whose sizes up
    // to the `4xlarge` sustain their published share and burst to 25 Gigabit, and whose wider
    // sizes hold a dedicated share of it: 25, 50, 75 and the whole 100 Gigabit. That published
    // share is what the one network card of each size carries.
    // The published hibernation prerequisites name the memory optimized families WITHOUT this
    // capability letter, so no size of this family is offered On-Demand hibernation, whatever
    // its memory; its cores are taken two at a time from the `2xlarge` to the `16xlarge`, the
    // largest virtualized size takes them all at once and the bare metal size publishes every
    // count; the Elastic Fabric Adapter is offered on the two sizes that hold the whole host and
    // not on the `16xlarge` below them; the packets of a session cannot be copied under the
    // guest of its bare metal size; and no size is migrated to another host on a user-initiated
    // reboot or carries a local clock.
    PublishedInstanceTypeFacts::of("r5dn.large")
        .ebs(650, 3_600, 4_750, 18_750)
        .instance_store(1, 75)
        .network_bandwidth(2.1, 25.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.xlarge")
        .ebs(1_150, 6_000, 4_750, 18_750)
        .instance_store(1, 150)
        .network_bandwidth(4.1, 25.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.2xlarge")
        .cores_in_steps_of(2)
        .ebs(2_300, 12_000, 4_750, 18_750)
        .instance_store(1, 300)
        .network_bandwidth(8.125, 25.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.4xlarge")
        .cores_in_steps_of(2)
        .ebs(4_750, 18_750, 4_750, 18_750)
        .instance_store(2, 300)
        .network_bandwidth(16.25, 25.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.8xlarge")
        .cores_in_steps_of(2)
        .ebs(6_800, 30_000, 6_800, 30_000)
        .instance_store(2, 600)
        .network_bandwidth(25.0, 25.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.12xlarge")
        .cores_in_steps_of(2)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .instance_store(2, 900)
        .network_bandwidth(50.0, 50.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.16xlarge")
        .cores_in_steps_of(2)
        .ebs(13_600, 60_000, 13_600, 60_000)
        .instance_store(4, 600)
        .network_bandwidth(75.0, 75.0)
        // The published list of the types offered an Elastic Fabric Adapter names the two sizes
        // that hold the whole host and leaves this one out, so it is offered none at all.
        .efa(0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.24xlarge")
        // The largest virtualized size takes its cores ALL at once, where every size below it
        // takes them two at a time.
        .cores_all_at_once()
        .ebs(19_000, 80_000, 19_000, 80_000)
        .instance_store(4, 900)
        .network_bandwidth(100.0, 100.0)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5dn.metal")
        .ebs(19_000, 80_000, 19_000, 80_000)
        // The whole host's attachment pool, which this size's local devices are the guest's own
        // hardware in rather than attachments out of.
        .ebs_attachments(31)
        .instance_store(4, 900)
        .network_bandwidth(100.0, 100.0)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        .host_features(false, false),
    // X2iedn — memory optimized for in-memory databases, 3rd generation Intel Xeon Scalable
    // (Ice Lake) at a sustained 3.5 GHz, 32 GiB of memory per vCPU, and ONE local NVMe device
    // up to the 16xlarge size and two above it, each size's devices being the share of the
    // host's two 1,900 GB devices it holds. The family's EBS bandwidth is dedicated from the
    // 8xlarge up, the three sizes below that one bursting to its figure, and its IOPS figure
    // is 3.25 per Mbps at every size.
    //
    // Its network figures are the family's published ladder, each row carrying the pair it
    // SUSTAINS and the figure it can reach: the three narrow sizes sustain their own published
    // share of the 100 Gigabit host and burst to the one 25 Gigabit ceiling their column names,
    // and the sizes from the 8xlarge up carry the figure their column names both ways. The
    // queues one interface is given by default are the adapter's published count per size, which
    // GROWS with the size up to the sixteen a virtualized size of the family is given, while the
    // bare metal size — whose interfaces are the host's own rather than a hypervisor's share of
    // them — publishes the adapter's full thirty-two.
    //
    // CloudWatch action based recovery is offered at every
    // size, the bare metal one included, and the Elastic Fabric Adapter only on the two sizes
    // that hold the whole host. ENA Express is offered from the 8xlarge up, the sizes below
    // it carrying less than the family's full network share, and neither reboot migration nor
    // a PTP hardware clock is offered at all. The cores are configured one per socket from the
    // 2xlarge up, the two sizes AWS publishes every count for being the smallest one and the
    // bare metal one. The bare metal size is offered the legacy BIOS boot mode alone, and
    // holds 31 EBS volumes — more than the shared pool leaves, those volumes being attached
    // beside the pool rather than out of it, while the limit is still of the `shared` kind.
    PublishedInstanceTypeFacts::of("x2iedn.xlarge")
        .memory_gib(128)
        .ebs(2_500, 8_125, 20_000, 65_000)
        .instance_store(1, 118)
        .network("Up to 25 Gigabit")
        .network_bandwidth(1.875, X2IEDN_BURST_GBPS)
        .ena_queues(4)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.2xlarge")
        .memory_gib(256)
        .cores_in_steps_of(2)
        .ebs(5_000, 16_250, 20_000, 65_000)
        .instance_store(1, 237)
        .network("Up to 25 Gigabit")
        .network_bandwidth(5.0, X2IEDN_BURST_GBPS)
        .ena_queues(8)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.4xlarge")
        .memory_gib(512)
        .cores_in_steps_of(2)
        .ebs(10_000, 32_500, 20_000, 65_000)
        .instance_store(1, 475)
        .network("Up to 25 Gigabit")
        .network_bandwidth(12.5, X2IEDN_BURST_GBPS)
        .ena_queues(8)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.8xlarge")
        .memory_gib(1_024)
        .cores_in_steps_of(2)
        .ebs(20_000, 65_000, 20_000, 65_000)
        .instance_store(1, 950)
        .network("25 Gigabit")
        .ena_queues(16)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.16xlarge")
        .memory_gib(2_048)
        .cores_in_steps_of(2)
        .ebs(40_000, 130_000, 40_000, 130_000)
        .instance_store(1, 1_900)
        .network("50 Gigabit")
        .ena_queues(16)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.24xlarge")
        .memory_gib(3_072)
        .cores_in_steps_of(2)
        .ebs(60_000, 195_000, 60_000, 195_000)
        .instance_store(2, 1_425)
        .network("75 Gigabit")
        .ena_queues(16)
        .efa(0)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.32xlarge")
        .memory_gib(4_096)
        .cores_in_steps_of(2)
        .ebs(80_000, 260_000, 80_000, 260_000)
        .instance_store(2, 1_900)
        .network("100 Gigabit")
        .ena_queues(16)
        .efa(1)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("x2iedn.metal")
        .memory_gib(4_096)
        .ebs(80_000, 260_000, 80_000, 260_000)
        .ebs_attachments(31)
        .instance_store(2, 1_900)
        .network("100 Gigabit")
        .ena_queues(X2IEDN_FULL_ENA_QUEUES_PER_INTERFACE)
        .efa(1)
        .processor("Intel", X2IEDN_SUSTAINED_GHZ)
        .auto_recovery(true)
        .ena_srd(true)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        .host_features(false, false),
];

/// The bandwidth, in Gbps, a size of the in-memory database family below its host's dedicated
/// share can REACH: the one ceiling the `Up to` of each such size's published column names,
/// whatever share of the host it sustains under it.
const X2IEDN_BURST_GBPS: f64 = 25.0;

/// The ENA queues one interface of the BARE METAL size of the in-memory database family is
/// given by default (`NetworkCardInfo$DefaultEnaQueueCountPerInterface`): the full queue count
/// of its adapter, which that size's interfaces are the host's own rather than a hypervisor's
/// share of — the virtualized sizes publish a smaller count that grows with the size.
const X2IEDN_FULL_ENA_QUEUES_PER_INTERFACE: i32 = 32;

/// The sustained all-core frequency, in GHz, of the 3rd generation Intel Xeon Scalable
/// processor that family is built on, as its specification page publishes it.
const X2IEDN_SUSTAINED_GHZ: f64 = 3.5;
