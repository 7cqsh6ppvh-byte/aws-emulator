// SPDX-License-Identifier: CC0-1.0

//! The published rows of the memory optimized family with local NVMe devices on the newest AWS
//! Graviton hardware, read through [`super::published_instance_type_facts`] like every other row
//! of the catalog.
//!
//! The family sits on the same host as the compute optimized family with the same `d`
//! ([`super::newest_generation_graviton_storage_compute_rows`]) — one host of 192 vCPUs carrying
//! three 3,800 GB local NVMe devices — and differs from it only in the memory it is offered per
//! vCPU, which follows from its name and not from its hardware. So every HARDWARE figure of a
//! size is that host's: the four EBS figures, the local devices, the network performance, the
//! interfaces a size takes and the addresses each of those carries.
//!
//! The EBS figures are the host's rows of "Amazon EBS optimized instance types": the host
//! carries 72,000 Mbps and 288,000 IOPS across its 192 vCPUs, so a size sustains 375 Mbps and
//! 1,500 IOPS per vCPU, and the sizes below the one whose share reaches the published ceiling
//! burst up to that ceiling, 12,000 Mbps and 48,000 IOPS, instead. The two narrowest sizes are
//! the rows that do NOT follow from that share: their published IOPS are the 2,500 and 3,600 of
//! the table's floor, and the `xlarge` sustains 1,500 Mbps against 6,080 IOPS. Its EBS volumes
//! are attached to EBS hardware of the type's own, so a virtualized size reports the `dedicated`
//! kind of limit and the volumes its row publishes, while the BARE METAL size holds the
//! attachment pool of a whole host of this generation and reports the `shared` kind.
//!
//! The `d` adds the published store: the share of the host's three devices each size holds,
//! which is a whole device where the share is one and slices of every device where it is not.
//! Local data is what a reboot migration cannot carry over, so no VIRTUALIZED size of the family
//! is offered it, while the PTP hardware clock of this hardware generation is offered on every
//! size. The bare metal size publishes the HOST's own features instead: the move to another host
//! on a user-initiated reboot is the host's to make rather than a hypervisor's it has none of,
//! as is CloudWatch action based recovery, and its Nitro card carries the trusted platform
//! module and the ENA Express transport.
//!
//! What the hardware generation publishes at every size: the bandwidth weightings a launch may
//! ask for, the shorter idle timeout its connection tracking holds an established TCP connection
//! for, no interface attachment from a secondary network — so no private address at all is
//! available on one — and no copying of a session's packets under its guest.

use super::*;

/// The published hardware facts of the newest generation AWS Graviton memory optimized family
/// with local NVMe devices, one row per type.
pub(super) static NEWEST_GENERATION_GRAVITON_STORAGE_MEMORY_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("r9gd.medium")
        .ebs(380, 2_500, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 59)
        .network("Up to 15 Gigabit")
        .interfaces(2)
        .ipv4_per_interface(4)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.large")
        .ebs(760, 3_600, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 118)
        .network("Up to 15 Gigabit")
        .ipv4_per_interface(20)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .nitro_enclaves(true)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.xlarge")
        .ebs(1_500, 6_080, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 237)
        .network("Up to 15 Gigabit")
        .ipv4_per_interface(30)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.2xlarge")
        .ebs(3_000, 12_000, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 474)
        .network("Up to 20 Gigabit")
        .ipv4_per_interface(30)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.4xlarge")
        .ebs(6_000, 24_000, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 950)
        .network("Up to 20 Gigabit")
        .ipv4_per_interface(50)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.8xlarge")
        .ebs(12_000, 48_000, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .instance_store(1, 1_900)
        .network("Up to 25 Gigabit")
        .ipv4_per_interface(50)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.12xlarge")
        .ebs(18_000, 72_000, 18_000, 72_000)
        .dedicated_ebs_attachments(32)
        // A quarter of the host: half of each of its three devices.
        .instance_store(3, 950)
        .network("25 Gigabit")
        .interfaces(12)
        .ipv4_per_interface(50)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.16xlarge")
        .ebs(24_000, 96_000, 24_000, 96_000)
        .dedicated_ebs_attachments(48)
        // A third of the host: one of its three devices, whole.
        .instance_store(1, 3_800)
        .network("33.33 Gigabit")
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        // The size takes its cores ALL at once, so the one count it publishes is its default.
        .cores_all_at_once()
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.24xlarge")
        .ebs(36_000, 144_000, 36_000, 144_000)
        .dedicated_ebs_attachments(64)
        // Half the host: half of each of its three devices.
        .instance_store(3, 1_900)
        .network("50 Gigabit")
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true),
    PublishedInstanceTypeFacts::of("r9gd.48xlarge")
        .ebs(72_000, 288_000, 72_000, 288_000)
        .dedicated_ebs_attachments(128)
        // The whole host: its three devices, whole.
        .instance_store(3, 3_800)
        .cores_all_at_once()
        .network_bandwidth(
            NEWEST_GENERATION_GRAVITON_HOST_GBPS,
            NEWEST_GENERATION_GRAVITON_HOST_GBPS,
        )
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(NEWEST_GENERATION_GRAVITON_ENA_QUEUES)
        .ena_queue_limits(
            WHOLE_HOST_ENA_QUEUES_PER_CARD,
            WHOLE_HOST_ENA_QUEUES_PER_INTERFACE,
        )
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(false, true)
        .efa(1),
    PublishedInstanceTypeFacts::of("r9gd.metal-48xl")
        .ebs(72_000, 288_000, 72_000, 288_000)
        // The attachment pool of a whole host of this generation, shared between the instance's
        // EBS volumes, its interfaces and its local devices.
        .shared_ebs_attachments(79)
        .instance_store(3, 3_800)
        .network_bandwidth(
            NEWEST_GENERATION_GRAVITON_HOST_GBPS,
            NEWEST_GENERATION_GRAVITON_HOST_GBPS,
        )
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(NEWEST_GENERATION_GRAVITON_ENA_QUEUES)
        .ena_queue_limits(
            WHOLE_HOST_ENA_QUEUES_PER_CARD,
            WHOLE_HOST_ENA_QUEUES_PER_INTERFACE,
        )
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .flexible_ena_queues(true)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .efa(1)
        .auto_recovery(true)
        .ena_srd(true)
        .nitro_tpm(true)
        .host_features(true, true),
];
