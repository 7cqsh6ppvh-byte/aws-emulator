// SPDX-License-Identifier: CC0-1.0

//! The published rows of the FPGA accelerated family, read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! The family's accelerators are Xilinx Virtex UltraScale+ (VU47P) devices of 80 GiB each, one
//! per 24 vCPUs of the host, on a 3rd generation AMD EPYC (Milan) processor whose published
//! sustained all-core frequency is this family's own rather than the one the general purpose
//! families on that processor publish. Nothing else about a size of it follows from its size
//! multiplier either, so each figure below is the one AWS states for that one type:
//!
//! * its local store is 940 GB NVMe devices, one per accelerator the size carries;
//! * its EBS allocation is DEDICATED at every size — 1,250 Mbps and 5,000 I/O operations per
//!   second per accelerator, so a size neither bursts above what it sustains nor shares the
//!   pool with another size;
//! * its volumes are attached to EBS hardware of the type's own, so the limit each size
//!   publishes is the volumes' own rather than what the shared Nitro pool leaves;
//! * its network allocation is the dedicated share of the host's 100 Gigabit that the size's
//!   accelerators carry, which is the figure its published "Network performance" column names
//!   and the figure its one network card carries, sustained and reached alike;
//! * each of its interfaces is given the ENA queues the family's adapter hands out — the count
//!   a size that shares the host publishes, and the adapter's full count on the size whose
//!   guest drives the host's own card;
//! * it takes no interface attachment from a secondary network, so no private address at all
//!   is available on one; and
//! * the cores of a size that shares the host are enabled in complexes of three, so the counts
//!   it publishes are every count up to a complex's cores and then the multiples of them,
//!   while the size that holds the whole host takes its cores all at once.
//!
//! The figures come from the family's own instance-type specification page (accelerators,
//! vCPUs, memory, local devices, network performance), the "Amazon EBS optimized instance
//! types" table (the EBS figures) and "Instance volume limits" (how many volumes a size holds
//! attached and whether that limit is the volumes' own).

use super::*;

/// The published hardware facts of the FPGA accelerated family's instance types, one row per
/// type.
pub(super) static FPGA_ACCELERATED_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("f2.6xlarge")
        .memory_gib(256)
        // An eighth of the host: an eighth of its EBS allocation, dedicated, and an eighth of
        // its 100 Gigabit of network.
        .ebs(7_500, 30_000, 7_500, 30_000)
        .dedicated_ebs_attachments(F2_SHARED_HOST_EBS_ATTACHMENTS)
        .instance_store(1, F2_LOCAL_DEVICE_GB)
        .network("12.5 Gigabit")
        .network_bandwidth(12.5, 12.5)
        .interfaces(8)
        .ipv4_per_interface(30)
        .cores_in_complexes_of(F2_CORES_PER_COMPLEX)
        .ena_queues(F2_ENA_QUEUES_PER_INTERFACE)
        .ipv4_per_secondary_interface(0)
        .efa(0)
        .processor("AMD", F2_SUSTAINED_GHZ)
        .encryption_in_transit(true)
        .host_features(false, false)
        .fpgas(1, F2_ACCELERATOR.0, XILINX, F2_ACCELERATOR.1),
    PublishedInstanceTypeFacts::of("f2.12xlarge")
        .memory_gib(512)
        .ebs(15_000, 60_000, 15_000, 60_000)
        .dedicated_ebs_attachments(F2_SHARED_HOST_EBS_ATTACHMENTS)
        .instance_store(2, F2_LOCAL_DEVICE_GB)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .interfaces(8)
        .ipv4_per_interface(30)
        .cores_in_complexes_of(F2_CORES_PER_COMPLEX)
        .ena_queues(F2_ENA_QUEUES_PER_INTERFACE)
        .ipv4_per_secondary_interface(0)
        .efa(0)
        .processor("AMD", F2_SUSTAINED_GHZ)
        .encryption_in_transit(true)
        .host_features(false, false)
        .fpgas(2, F2_ACCELERATOR.0, XILINX, F2_ACCELERATOR.1),
    // The size that holds the WHOLE host: its volumes are carried on that host's own EBS
    // hardware, which publishes four times the attachments a size that shares the host does,
    // and the Elastic Fabric Adapter of the host's network card is its own.
    PublishedInstanceTypeFacts::of("f2.48xlarge")
        .memory_gib(2_048)
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(F2_WHOLE_HOST_EBS_ATTACHMENTS)
        .instance_store(8, F2_LOCAL_DEVICE_GB)
        .network("100 Gigabit")
        .network_bandwidth(100.0, 100.0)
        .interfaces(15)
        .ipv4_per_interface(50)
        // The whole host takes its cores ALL at once, so the one count it can be configured
        // with is its default — the counts the sizes that share the host publish are theirs.
        .cores_all_at_once()
        .ena_queues(F2_WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .ipv4_per_secondary_interface(0)
        .efa(1)
        .processor("AMD", F2_SUSTAINED_GHZ)
        .encryption_in_transit(true)
        .host_features(false, false)
        .fpgas(8, F2_ACCELERATOR.0, XILINX, F2_ACCELERATOR.1),
];

/// The `FpgaDeviceInfo$Name` of the accelerator this family carries, and its published memory
/// in MiB: an 80 GiB device.
const F2_ACCELERATOR: (&str, i32) = ("Virtex UltraScale+ (VU47P)", 81_920);

/// The `FpgaDeviceInfo$Manufacturer` of that accelerator.
const XILINX: &str = "Xilinx";

/// The size, in GB, of ONE of the family's local NVMe devices, as its specification page
/// publishes it: a size carries one such device per accelerator.
const F2_LOCAL_DEVICE_GB: i64 = 940;

/// The sustained all-core frequency, in GHz, of the 3rd generation AMD EPYC processor this
/// family runs on, as its own specification page publishes it.
const F2_SUSTAINED_GHZ: f64 = 3.4;

/// The cores ONE compute complex of that processor carries on this family: the counts it
/// publishes are every count up to a complex's cores and then the multiples of them.
const F2_CORES_PER_COMPLEX: i32 = 3;

/// The ENA queues each interface of the family is given by default
/// (`NetworkCardInfo$DefaultEnaQueueCountPerInterface`): the count the adapter its network card
/// carries hands out to a size that SHARES the host, whatever that size's vCPUs.
const F2_ENA_QUEUES_PER_INTERFACE: i32 = 8;

/// And the count published by the size that holds the whole host, whose guest drives that
/// host's own adapter: the next step of that adapter's published ladder above the count a size
/// sharing the host is handed.
const F2_WHOLE_HOST_ENA_QUEUES_PER_INTERFACE: i32 = 16;

/// The Amazon EBS volumes a size that SHARES the host holds attached, as "Instance volume
/// limits" publishes it for the family: a limit of the volumes' own, the type's EBS devices
/// being attached to EBS hardware of its own.
const F2_SHARED_HOST_EBS_ATTACHMENTS: i32 = 32;

/// And the limit of the size that holds the whole host, which carries that host's whole EBS
/// hardware.
const F2_WHOLE_HOST_EBS_ATTACHMENTS: i32 = 128;
