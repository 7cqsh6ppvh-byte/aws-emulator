// SPDX-License-Identifier: CC0-1.0

//! The published rows of the eighth generation Intel compute optimized family with NO local
//! instance store, read through [`super::published_instance_type_facts`] like every other row of
//! the catalog.
//!
//! The family is the hardware of its sibling with the `d`
//! ([`super::intel_nvme_compute_rows`]) without that host's local NVMe devices, so it publishes
//! the same four EBS figures, the same network ladder and the same per-size EBS volume limits as
//! that sibling: one host, one set of published figures. The host is TWICE the width of the
//! seventh generation's compute host — 384 vCPUs where that one has 192 — so no step of its size
//! ladder lines up with the earlier families' figures.
//!
//! What having NO local devices changes is what the published prerequisites then allow: a size
//! with nothing stored on the host can be recovered by a CloudWatch action, which a size whose
//! local data would be lost cannot. The bare metal sizes publish their host's own attachment
//! limit and the configurable ENA queue count of the adapter their guest drives directly.
//!
//! The figures come from the family's own instance-type specification page (vCPUs, memory,
//! network performance), the "Amazon EBS optimized instance types" table (the four EBS figures),
//! "Instance volume limits" (how many volumes a type holds attached and whether that limit is
//! the volumes' own), "Connection tracking timeouts" and the "CPU cores and threads per CPU core
//! per instance type" table (the core counts a size publishes).

use super::*;

/// The published hardware facts of the eighth generation Intel compute optimized family's
/// instance types, one row per type.
pub(super) static EIGHTH_GENERATION_INTEL_COMPUTE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("c8i.large")
        .ebs(650, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(20)
        .network("Up to 12.5 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(30)
        .network("Up to 12.5 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.2xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(30)
        .network("Up to 15 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.4xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(50)
        .network("Up to 15 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.8xlarge")
        .ebs(10_000, 40_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(50)
        .network("15 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.12xlarge")
        .ebs(15_000, 60_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .interfaces(12)
        .ipv4_per_interface(50)
        .network("22.5 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.16xlarge")
        .ebs(20_000, 80_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .no_instance_store()
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("30 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.24xlarge")
        .cores_in_steps_of(48)
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(64)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("40 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.32xlarge")
        .cores_in_steps_of(64)
        .ebs(40_000, 160_000, 40_000, 160_000)
        // The step of the published limit ladder between the 64 the size below carries and the
        // 128 the size above does: the limit does not move between the quarter of the host the
        // size below holds and the third of it this size holds.
        .dedicated_ebs_attachments(64)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("50 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.48xlarge")
        .cores_in_steps_of(96)
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(128)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("75 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.96xlarge")
        .cores_in_steps_of(XEON6_WHOLE_HOST_CORES)
        .ebs(80_000, 480_000, 80_000, 480_000)
        .dedicated_ebs_attachments(128)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network(XEON6_WHOLE_HOST_NETWORK_PERFORMANCE)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The bare metal sizes run the caller's software on the host with no hypervisor under it,
    // so what they publish is the HOST's own features: the attachment limit of a whole host of
    // this generation and the one the half of it the smaller size holds carries, CloudWatch
    // action based recovery — the host's to make — the PTP hardware clock its Nitro card
    // carries whether or not a hypervisor sits under the guest, and the configurable ENA queue
    // count of the adapter that guest drives directly. Neither is carried over to another host
    // on a user-initiated reboot, which needs the hypervisor there is none of, and neither is
    // offered the trusted platform module the published list of the types offered NitroTPM
    // leaves every bare metal instance out of. The processor runs no hypervisor inside a guest
    // there is none of, so neither publishes nested virtualization.
    PublishedInstanceTypeFacts::of("c8i.metal-48xl")
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(128)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("75 Gigabit")
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .boot_modes(UEFI_FIRST_BOOT_MODES)
        .auto_recovery(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.metal-96xl")
        .ebs(80_000, 480_000, 80_000, 480_000)
        .dedicated_ebs_attachments(79)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network(XEON6_WHOLE_HOST_NETWORK_PERFORMANCE)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .boot_modes(UEFI_FIRST_BOOT_MODES)
        .auto_recovery(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
];

/// "The network performance" a size that holds the WHOLE host publishes, which is the host's own
/// bandwidth.
const XEON6_WHOLE_HOST_NETWORK_PERFORMANCE: &str = "100 Gigabit";

/// The cores of the WHOLE host, which the size that holds it takes all at once — so the one core
/// count that size publishes is its default.
const XEON6_WHOLE_HOST_CORES: i32 = 192;

/// The boot modes a bare metal size of this generation publishes, in the order AWS lists them:
/// the UEFI mode this hardware boots by default, and the legacy BIOS one it is still offered
/// with.
const UEFI_FIRST_BOOT_MODES: &[&str] = &["uefi", "legacy-bios"];
