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
        // The share of the host this size SUSTAINS under that ceiling: its vCPUs at the rate the
        // family's first dedicated size publishes — 15 Gigabit across the 32 vCPUs of the
        // `8xlarge` — truncated to the three decimals the published column carries, which the
        // `Up to` of its own column does not name.
        .network_bandwidth(0.937, 12.5)
        // Three interfaces of two queues each, and the two vCPUs of the size as the most one
        // interface may be given.
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(30)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(1.875, 12.5)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.2xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(30)
        .network("Up to 15 Gigabit")
        .network_bandwidth(3.75, 15.0)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.4xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .ipv4_per_interface(50)
        .network("Up to 15 Gigabit")
        .network_bandwidth(7.5, 15.0)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(false)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.8xlarge")
        .ebs(10_000, 40_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .no_instance_store()
        .interfaces(10)
        .ipv4_per_interface(50)
        .network("15 Gigabit")
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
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
        .ena_queues(XEON6_WIDE_ENA_QUEUES)
        .ena_queue_limits(192, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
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
        .ena_queues(XEON6_WIDE_ENA_QUEUES)
        .ena_queue_limits(256, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.24xlarge")
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(64)
        .no_instance_store()
        .interfaces(20)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("40 Gigabit")
        .ena_queues(XEON6_WIDE_ENA_QUEUES)
        .ena_queue_limits(384, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.32xlarge")
        .ebs(40_000, 160_000, 40_000, 160_000)
        // The step of the published limit ladder between the 64 the size below carries and the
        // 128 the size above does.
        .dedicated_ebs_attachments(88)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("50 Gigabit")
        .ena_queues(XEON6_WIDE_ENA_QUEUES)
        .ena_queue_limits(512, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.48xlarge")
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(128)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("75 Gigabit")
        .ena_queues(XEON6_WHOLE_HOST_ENA_QUEUES)
        .ena_queue_limits(768, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8i.96xlarge")
        .ebs(80_000, 480_000, 80_000, 480_000)
        .dedicated_ebs_attachments(128)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network(XEON6_WHOLE_HOST_NETWORK_PERFORMANCE)
        .ena_queues(XEON6_WHOLE_HOST_ENA_QUEUES)
        .ena_queue_limits(1_536, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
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
        .dedicated_ebs_attachments(79)
        .no_instance_store()
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .network("75 Gigabit")
        .ena_queues(XEON6_WHOLE_HOST_ENA_QUEUES)
        .ena_queue_limits(768, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .boot_modes(LEGACY_BIOS_ONLY_BOOT_MODES)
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
        .ena_queues(XEON6_WHOLE_HOST_ENA_QUEUES)
        .ena_queue_limits(1_536, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .ena_srd(true)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .boot_modes(LEGACY_BIOS_ONLY_BOOT_MODES)
        .auto_recovery(true)
        .host_features(false, true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
];

/// "The network performance" a size that holds the WHOLE host publishes, which is the host's own
/// bandwidth.
const XEON6_WHOLE_HOST_NETWORK_PERFORMANCE: &str = "100 Gigabit";

/// The boot modes a bare metal size of this generation publishes: the legacy BIOS mode alone,
/// the published list for a size whose guest boots the host's own firmware naming no UEFI one.
const LEGACY_BIOS_ONLY_BOOT_MODES: &[&str] = &["legacy-bios"];

/// The ENA queues one interface of a size from the `12xlarge` up is given by default: the step
/// of this adapter's published ladder above the eight a narrower size is handed.
const XEON6_WIDE_ENA_QUEUES: i32 = 16;

/// And the count a size that holds HALF the host or more is given: the queues of the whole
/// adapter, which a bare metal guest drives directly.
const XEON6_WHOLE_HOST_ENA_QUEUES: i32 = 32;
