// SPDX-License-Identifier: CC0-1.0

//! The published rows of the storage optimized family on the newest AWS Graviton hardware,
//! read through [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! The AWS Graviton4 host the compute, general purpose and memory optimized families of the
//! same generation are carved out of — the same 192 vCPUs at a sustained 2.8 GHz, which this
//! family publishes at every size, and the same EBS hardware and adapter — carrying the 3,750
//! GB local NVMe devices this family is built around: twelve of them on a whole host, so the
//! share a size holds is one device of a fraction of that size up to the `2xlarge`, one whole
//! device at the `4xlarge` and whole devices from there up.
//!
//! What the family publishes that no function of the size yields:
//!
//! * its EBS figures: 312.5 Mbps and 1,250 IOPS per vCPU, which the sizes below the `8xlarge`
//!   publish as a baseline they burst above up to 10,000 Mbps and 40,000 IOPS, and which is
//!   dedicated from that size up — the whole host's own 60,000 Mbps and 240,000 IOPS on the
//!   sizes that hold it.
//! * how many EBS volumes a size holds attached, and whether that limit is the volumes' own: a
//!   virtualized size's volumes are attached to EBS hardware of the type's own, so it reports
//!   the `dedicated` kind — 32 volumes up to the `12xlarge`, then 48, 64 and 128 as the size
//!   grows — and so does the bare metal size that holds HALF a host, with the 39 attachments of
//!   that half, while the bare metal size that holds the whole host shares its one pool of 79
//!   between every device it has.
//! * its network bandwidth: 0.586 Gigabit per vCPU, which every size publishes as an `Up to`
//!   — up to 10 Gigabit at the two narrowest sizes and 12 at the `2xlarge`, the 25 its adapter
//!   reaches at the `4xlarge` and the `8xlarge`, then the size's own share of the host at
//!   28.12, 37.5 and 56.25 Gigabit, and the adapter's own 100 on the sizes that hold the whole
//!   host, which is below the 112.5 that share would give them.
//! * the host features each size is offered: On-Demand hibernation up to the memory the
//!   hibernation prerequisites bound an instance at, so the sizes above it are not offered it;
//!   an enclave from two vCPUs up on this architecture rather than from the four an x86 type
//!   needs, so the `large` size carries one; no reboot migration at any size, the local data of
//!   an instance store being what such a migration could not carry over, while the PTP hardware
//!   clock of this hardware generation is offered on every size; ENA Express from the `8xlarge`
//!   up — the first size whose share of the host is dedicated — and on both bare metal sizes;
//!   the Elastic Fabric Adapter on the two sizes that hold a whole host; no interface attachment
//!   from a secondary network, so no private address at all is available on one; no change to
//!   the number of ENA queues on its adapter; and no copying of a session's packets under its
//!   guest. The widest virtualized size takes its cores ALL at once, so the one count it
//!   publishes is its default.
//!
//! The figures come from the family's own instance-type specification page (vCPUs, memory, the
//! local devices, the network performance), the "Amazon EBS optimized instance types" table
//! (the four EBS figures per size), "Instance volume limits" (how many volumes a size holds
//! attached and whether that limit is the volumes' own) and the "CPU cores and threads per CPU
//! core per instance type" table (the core counts a size publishes).

use super::*;

/// The size, in GB, of ONE local NVMe device of this family: the device a whole host carries
/// twelve of.
const GRAVITON4_LOCAL_DEVICE_GB: i64 = 3_750;

/// The size, in GB, of the device a size whose share of the host's storage is BELOW a whole one
/// holds instead: an eighth, a quarter and a half of a device, which the three narrowest sizes
/// hold one of.
const GRAVITON4_EIGHTH_DEVICE_GB: i64 = 468;

/// A quarter of one of those devices.
const GRAVITON4_QUARTER_DEVICE_GB: i64 = 937;

/// And a half of one.
const GRAVITON4_HALF_DEVICE_GB: i64 = 1_875;

/// "The network performance" of the whole host this family is carved out of, as the published
/// column writes it: the figure the sizes that hold one publish, which is the ceiling their
/// share of it — 112.5 Gigabit — cannot pass, so they publish it as an `Up to` like every
/// other size of the family.
const WHOLE_HOST_NETWORK_PERFORMANCE: &str = "Up to 100 Gigabit";

/// And the ceiling the sizes whose share of the host is below it burst to: the bandwidth the
/// adapter reaches, which the `4xlarge` and the `8xlarge` publish.
const BURST_NETWORK_PERFORMANCE: &str = "Up to 25 Gigabit";

/// The published hardware facts of the newest generation AWS Graviton storage optimized
/// family's instance types, one row per type.
pub(super) static EIGHTH_GENERATION_GRAVITON_STORAGE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // I8g — storage optimized on AWS Graviton4, carrying the local NVMe devices the family is
    // built around.
    PublishedInstanceTypeFacts::of("i8g.large")
        .ebs(625, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, GRAVITON4_EIGHTH_DEVICE_GB)
        .network("Up to 10 Gigabit")
        .ena_srd(false)
        .nitro_enclaves(true)
        .hibernation(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.xlarge")
        .ebs(1_250, 5_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, GRAVITON4_QUARTER_DEVICE_GB)
        .network("Up to 10 Gigabit")
        .ena_srd(false)
        .hibernation(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.2xlarge")
        .ebs(2_500, 10_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, GRAVITON4_HALF_DEVICE_GB)
        .network("Up to 12 Gigabit")
        .ena_srd(false)
        .hibernation(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.4xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, GRAVITON4_LOCAL_DEVICE_GB)
        .network(BURST_NETWORK_PERFORMANCE)
        .ena_srd(false)
        .hibernation(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.8xlarge")
        .ebs(10_000, 40_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .instance_store(2, GRAVITON4_LOCAL_DEVICE_GB)
        .network(BURST_NETWORK_PERFORMANCE)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.12xlarge")
        .ebs(15_000, 60_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .instance_store(3, GRAVITON4_LOCAL_DEVICE_GB)
        .network("Up to 28.12 Gigabit")
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.16xlarge")
        .ebs(20_000, 80_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .instance_store(4, GRAVITON4_LOCAL_DEVICE_GB)
        .network("Up to 37.5 Gigabit")
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.24xlarge")
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(64)
        .instance_store(6, GRAVITON4_LOCAL_DEVICE_GB)
        .network("Up to 56.25 Gigabit")
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.48xlarge")
        .cores_all_at_once()
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(128)
        .instance_store(12, GRAVITON4_LOCAL_DEVICE_GB)
        .network(WHOLE_HOST_NETWORK_PERFORMANCE)
        .efa(1)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.metal-24xl")
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(39)
        .instance_store(6, GRAVITON4_LOCAL_DEVICE_GB)
        .network("Up to 56.25 Gigabit")
        .ena_srd(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("i8g.metal-48xl")
        .ebs(60_000, 240_000, 60_000, 240_000)
        .shared_ebs_attachments(79)
        .instance_store(12, GRAVITON4_LOCAL_DEVICE_GB)
        .network(WHOLE_HOST_NETWORK_PERFORMANCE)
        .efa(1)
        .ena_srd(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .flexible_ena_queues(false)
        .traffic_mirroring(false),
];
