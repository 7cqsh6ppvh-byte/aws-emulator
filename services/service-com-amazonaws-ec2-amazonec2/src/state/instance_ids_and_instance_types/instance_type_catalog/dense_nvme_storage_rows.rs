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
//! carries a figure for it. On-Demand hibernation IS offered on the family, which the published
//! prerequisites name; reboot migration is not, the local data of an instance store being what a
//! move to another host cannot carry over, and the hardware carries no local PTP hardware clock.
//! The "Network performance" column is the family's published one, up to 25 Gigabit on the sizes
//! below a dedicated share and the size's share of the host's 100 from there up.

use super::*;

/// The published hardware facts of the dense NVMe storage optimized family's instance types, one
/// row per type.
pub(super) static DENSE_NVME_STORAGE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("i3en.large")
        .ebs_in_tenth_mbps(5_768, 3_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, 1_250)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.xlarge")
        .ebs_in_tenth_mbps(11_536, 6_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, I3EN_SMALL_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.2xlarge")
        .ebs_in_tenth_mbps(23_072, 12_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(2, I3EN_SMALL_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.3xlarge")
        .ebs_in_tenth_mbps(34_608, 18_000, I3EN_BURST_TENTH_MBPS, I3EN_BURST_IOPS)
        .instance_store(1, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_BURST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    // The first size whose share of the host's EBS allocation passes the ceiling above, so its
    // sustained figures ARE the ones it can reach.
    PublishedInstanceTypeFacts::of("i3en.6xlarge")
        .ebs_in_tenth_mbps(69_216, 36_000, 69_216, 36_000)
        .instance_store(2, I3EN_LARGE_DEVICE_GB)
        .network("25 Gigabit")
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    // From this size up the share of the host's allocation reaches the whole host's own
    // figures, which the two widest sizes and the bare metal size publish alike. The cores of
    // these sizes sit on the host's two processor sockets and are taken one per socket, so each
    // publishes the EVEN core counts alone, and the Elastic Fabric Adapter is offered only on
    // the sizes that hold a whole host.
    PublishedInstanceTypeFacts::of("i3en.12xlarge")
        .ebs(I3EN_HOST_MBPS, I3EN_HOST_IOPS, I3EN_HOST_MBPS, I3EN_HOST_IOPS)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .efa(0)
        .instance_store(4, I3EN_LARGE_DEVICE_GB)
        .network("50 Gigabit")
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.24xlarge")
        .ebs(I3EN_HOST_MBPS, I3EN_HOST_IOPS, I3EN_HOST_MBPS, I3EN_HOST_IOPS)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .instance_store(8, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_HOST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("i3en.metal")
        .ebs(I3EN_HOST_MBPS, I3EN_HOST_IOPS, I3EN_HOST_MBPS, I3EN_HOST_IOPS)
        .cores_in_steps_of(I3EN_PROCESSOR_SOCKETS)
        .instance_store(8, I3EN_LARGE_DEVICE_GB)
        .network(I3EN_HOST_NETWORK_PERFORMANCE)
        .processor("Intel", I3EN_SUSTAINED_GHZ)
        .hibernation(true)
        .host_features(false, false),
];

/// The bandwidth, in tenths of an Mbps, a size below the family's dedicated share can REACH: the
/// one ceiling the published rows of those sizes name, whatever the share each sustains under it.
const I3EN_BURST_TENTH_MBPS: i32 = 47_500;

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
