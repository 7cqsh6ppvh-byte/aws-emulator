// SPDX-License-Identifier: CC0-1.0

//! The published rows of the storage optimized family whose local store is the dense NVMe one of
//! its `n`, read through [`super::published_instance_type_facts`] like every other row of the
//! catalog.
//!
//! The family carries the AWS Nitro SSD devices of a 96-vCPU Intel host built for the network:
//! one 2,500 GB device per `xlarge` of width up to the `2xlarge`, and from the `3xlarge` up the
//! 7,500 GB devices the bigger sizes are offered, so the device COUNT and the device SIZE of a
//! size are both published facts rather than one ratio — a `3xlarge` carries one 7,500 GB device
//! where the `2xlarge` below it carries two of 2,500.
//!
//! Its EBS figures are the family's own rows of "Amazon EBS optimized instance types": a
//! baseline of 288.4 Mbps and 1,500 IOPS per vCPU, which the sizes up to the `3xlarge` burst
//! above up to 4,750 Mbps and 20,000 IOPS, and which is dedicated from the `6xlarge` up — where
//! the share passes that ceiling — to the host's own 19,000 Mbps and 80,000 IOPS, which the two
//! sizes that hold a whole host publish and which caps the ladder. Those sustained figures are
//! not whole Mbps: the published MB/s column of a row carries the megabytes of the untruncated
//! figure (144.2 MB/s against a 1,153 Mbps column), which is why the rows below are written in
//! tenths of an Mbps.
//!
//! Its volumes come out of the pool shared with its interfaces and those local devices, so the
//! EBS volume limit follows from the device count the derivation above already counts and no row
//! carries a figure for it. On-Demand hibernation is offered on the sizes whose memory is under
//! the published ceiling for it and on no size above that ceiling;
//! reboot migration is not offered at all, the local data of an instance store being what a
//! move to another host cannot carry over, and the hardware carries no local PTP hardware clock.
//! The "Network performance" column is the family's published one, up to 25 Gigabit on the sizes
//! below a dedicated share and the size's share of the host's 100 from there up — that share to
//! one decimal place, as the published column writes a figure carrying further digits.
//!
//! The ENA queues one interface is given by default are the published ladder of this host's
//! adapter: the count a size of up to four vCPUs is handed, the step above it for a size of
//! eight, and the queues of the whole adapter from the `3xlarge` up.

use super::*;

/// The published hardware facts of the dense NVMe storage optimized family's instance types, one
/// row per type.
pub(super) static DENSE_NVME_STORAGE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("i3en.large")
        .ebs_in_tenth_mbps(5_768, 3_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, 1_250)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .network_bandwidth(2.1, I3EN_BURST_GBPS)
        .ena_queues(I3EN_NARROW_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.xlarge")
        .ebs_in_tenth_mbps(11_536, 6_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, I3EN_SMALL_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .network_bandwidth(4.2, I3EN_BURST_GBPS)
        .ena_queues(I3EN_NARROW_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.2xlarge")
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .ebs_in_tenth_mbps(23_072, 12_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(2, I3EN_SMALL_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .network_bandwidth(8.3, I3EN_BURST_GBPS)
        .ena_queues(I3EN_MIDDLE_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.3xlarge")
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .ebs(3_800, 15_000, I3EN_BURST_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .network_bandwidth(12.5, I3EN_BURST_GBPS)
        .ena_queues(I3EN_WIDE_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    // The first size whose share of the host's EBS allocation passes the ceiling above, so its
    // sustained figures ARE the ones it can reach — and the first whose memory passes the
    // published ceiling for On-Demand hibernation, which no size from here up is offered.
    PublishedInstanceTypeFacts::of("i3en.6xlarge")
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .ebs(7_600, 30_000, 7_600, 30_000)
        .instance_store(2, I3EN_LARGE_DEVICE_GB)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .ena_queues(I3EN_WIDE_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(false)
        .host_features(false, false),
    // From this size up the cores of a size sit on the host's two processor sockets and are
    // taken one per socket, so each publishes the EVEN core counts alone, and the Elastic
    // Fabric Adapter is offered.
    PublishedInstanceTypeFacts::of("i3en.12xlarge")
        .ebs(15_200, 60_000, 15_200, 60_000)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .efa(1)
        .instance_store(4, I3EN_LARGE_DEVICE_GB)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .ena_queues(I3EN_WIDE_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.24xlarge")
        .ebs(I3EN_HOST_MBPS, I3EN_HOST_IOPS, I3EN_HOST_MBPS, I3EN_HOST_IOPS)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .instance_store(8, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_HOST_NETWORK_PERFORMANCE)
        .network_bandwidth(100.0, 100.0)
        .ena_queues(I3EN_WIDE_ENA_QUEUES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.metal")
        .ebs(I3EN_HOST_MBPS, I3EN_HOST_IOPS, I3EN_HOST_MBPS, I3EN_HOST_IOPS)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .instance_store(8, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_HOST_NETWORK_PERFORMANCE)
        .network_bandwidth(100.0, 100.0)
        .ena_queues(I3EN_WIDE_ENA_QUEUES)
        .boot_modes(I3EN_METAL_BOOT_MODES)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(false)
        .host_features(false, false),
];

/// The bandwidth, in tenths of an Mbps, a size below the family's dedicated share can REACH: the
/// one ceiling the published rows of those sizes name, whatever the share each sustains under it.
const I3EN_BURST_TENTH_MBPS: i32 = 47_500;

/// The same ceiling in whole Mbps, for the rows whose sustained figure carries no fraction.
const I3EN_BURST_MBPS: i32 = 4_750;

/// And the I/O operations per second they can reach, on the same terms.
const I3EN_BURST_IOPS: i32 = 20_000;

/// The sustained EBS bandwidth, in Mbps, of a WHOLE host of this family, which caps the ladder
/// rather than letting a size's share scale on past the hardware.
const I3EN_HOST_MBPS: i32 = 19_000;

/// And the I/O operations per second of that host.
const I3EN_HOST_IOPS: i32 = 80_000;

/// "The network performance" the sizes below a dedicated share of the host's network publish:
/// the ceiling their published column reads as `Up to`.
const I3EN_BURST_NETWORK_PERFORMANCE: &str = "Up to 25 Gigabit";

/// And the figure the sizes that hold a whole host publish, which is the host's own bandwidth.
const I3EN_HOST_NETWORK_PERFORMANCE: &str = "100 Gigabit";

/// The size, in GB, of ONE local NVMe device of the sizes up to the `2xlarge`.
const I3EN_SMALL_DEVICE_GB: i64 = 2_500;

/// And of one device of the sizes from the `3xlarge` up, which are offered the bigger device
/// this hardware carries.
const I3EN_LARGE_DEVICE_GB: i64 = 7_500;

/// The sustained all-core frequency, in GHz, of the Intel Xeon Platinum (Skylake) processor the
/// family is built on, as the EC2 User Guide's "Instance types" chapter publishes it.
const I3EN_SUSTAINED_GHZ: f64 = 3.1;

/// The processor sockets of that host, which the cores of a size wide enough to sit on both are
/// taken one per: such a size publishes the multiples of them as its core counts.
const I3EN_PROCESSOR_SOCKETS: i32 = 2;

/// The network bandwidth, in Gbps, a size below a dedicated share of the host's network can
/// REACH: the ceiling its published column reads as `Up to`.
const I3EN_BURST_GBPS: f64 = 25.0;

/// The ENA queues one interface of a size of up to four vCPUs is given by default: the first
/// step of this adapter's published ladder.
const I3EN_NARROW_ENA_QUEUES: i32 = 8;

/// The step above it, which a size of eight vCPUs is given.
const I3EN_MIDDLE_ENA_QUEUES: i32 = 16;

/// And the queues of the whole adapter, which every size from the `3xlarge` up is given.
const I3EN_WIDE_ENA_QUEUES: i32 = 32;

/// The boot modes the bare metal size publishes: the legacy BIOS mode alone, this hardware
/// generation's bare metal row naming no UEFI one.
const I3EN_METAL_BOOT_MODES: &[&str] = &["legacy-bios"];
