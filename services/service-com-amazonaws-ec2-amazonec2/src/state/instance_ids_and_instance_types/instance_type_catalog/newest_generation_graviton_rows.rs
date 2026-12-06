// SPDX-License-Identifier: CC0-1.0

//! The published rows of the compute optimized family on the newest AWS Graviton hardware,
//! read through [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! What this hardware generation publishes that no size multiplier yields: its network and EBS
//! bandwidth is CONFIGURABLE, so every size publishes the weightings a launch may ask for
//! (the families whose split is fixed publish none at all); its EBS volumes are attached to
//! EBS hardware of the type's own rather than out of the pool shared with its interfaces, so a
//! virtualized size reports the `dedicated` kind of limit while the bare metal size shares its
//! host's pool; its connection tracking holds an established TCP connection for the shorter
//! idle timeout the newest hardware publishes; it takes no interface attachment from a
//! secondary network, so no private address at all is available on one; and the packets of a
//! session cannot be copied under its guest. The Elastic Fabric Adapter is offered on the two
//! sizes that hold a whole host.
//!
//! The bare metal size runs the caller's software on the host with no hypervisor under it, and
//! what it publishes is the HOST's own features rather than a hypervisor's: CloudWatch action
//! based recovery is the host's to make, the PTP hardware clock and the ENA Express transport
//! sit on its Nitro card whether or not a hypervisor sits under the guest, and the move to
//! another host on a user-initiated reboot and the virtual trusted platform module — both of
//! which the hypervisor provides — are not offered on it.
//!
//! The EBS figures come from the family's own instance-type specification page and the "Amazon
//! EBS optimized instance types" table — whose recorded `large` row is the one this family's
//! ladder is read from: the sustained 760 Mbps and 3,040 IOPS of that row per `large` of width,
//! the 12,000 Mbps and 48,000 IOPS every size below the dedicated one bursts to, and the 72,000
//! Mbps and 288,000 IOPS this hardware generation's whole host carries, which caps the ladder
//! rather than letting it scale on past the host.
//!
//! The family is the HARDWARE of its sibling with local NVMe devices
//! ([`super::newest_generation_graviton_storage_compute_rows`]) without those devices, so the
//! figures of that host it publishes are the same at every size: the EBS volumes each size
//! holds, the interfaces it takes and the addresses each of them carries from the published "IP
//! addresses per network interface per instance type" table, and the network ladder — a
//! "Network performance" column that reads `Up to` its ceiling below the host's dedicated share
//! and the figure the size sustains from that share up, which is its own share of the host's
//! [`NEWEST_GENERATION_GRAVITON_HOST_GBPS`] Gigabit.
//!
//! The ENA queue figures are that host's adapter's: an interface is given its own vCPUs' worth
//! of queues by default up to the sixteen the adapter hands a size that SHARES the host, and the
//! [`NEWEST_GENERATION_GRAVITON_ENA_QUEUES`] of the whole adapter on the sizes that hold the
//! host; one card holds the queues its published interfaces are given together; and one
//! interface may be given up to the published ceiling of the size — the power of two its vCPUs
//! reach, up to the [`WHOLE_HOST_ENA_QUEUES_PER_INTERFACE`] of a whole host — out of the queues
//! the card's other interfaces give up.
//!
//! The NETWORK figure a size publishes is its share of that host's
//! [`NEWEST_GENERATION_GRAVITON_HOST_GBPS`] Gigabit as the published column writes it: the share
//! itself to one decimal place, a sub-Gigabit share to two, which is why a size whose exact
//! share carries further digits publishes the rounded figure rather than the quotient.

use super::*;

/// The published hardware facts of the newest generation AWS Graviton compute optimized
/// family's instance types, one row per type.
pub(super) static NEWEST_GENERATION_GRAVITON_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // C9g — compute optimized on the newest AWS Graviton hardware, with no local instance
    // store. The sizes below the `8xlarge` sustain their share of the family's EBS bandwidth
    // and burst to its published ceiling; from that size up the share passes the ceiling and
    // the bandwidth is dedicated, up to the whole host's own figure, which the two widest sizes
    // reach and cannot pass.
    PublishedInstanceTypeFacts::of("c9g.medium")
        .ebs(380, 1_520, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 15 Gigabit")
        .network_bandwidth(0.52, 15.0)
        .interfaces(2)
        .ipv4_per_interface(4)
        // Two interfaces of the ONE queue a one-vCPU guest's adapter hands each of them.
        .ena_queue_limits(2, 1)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.large")
        .ebs(760, 3_600, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 15 Gigabit")
        .network_bandwidth(1.0, 15.0)
        .ipv4_per_interface(20)
        .ena_queues(2)
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .nitro_enclaves(true)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.xlarge")
        .ebs(1_520, 6_080, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 15 Gigabit")
        .network_bandwidth(2.1, 15.0)
        .ipv4_per_interface(30)
        .ena_queues(4)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.2xlarge")
        .ebs(3_040, 12_160, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 20 Gigabit")
        .network_bandwidth(4.2, 20.0)
        .ipv4_per_interface(30)
        .ena_queues(8)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.4xlarge")
        .ebs(6_080, 24_320, 12_000, 48_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 20 Gigabit")
        .network_bandwidth(8.3, 20.0)
        .ipv4_per_interface(50)
        .ena_queues(8)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .ena_srd(false)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.8xlarge")
        .ebs(12_160, 48_640, 12_160, 48_640)
        .dedicated_ebs_attachments(32)
        .network("Up to 25 Gigabit")
        .network_bandwidth(16.7, 25.0)
        .ipv4_per_interface(50)
        .ena_queues(8)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.12xlarge")
        .ebs(18_240, 72_960, 18_240, 72_960)
        .dedicated_ebs_attachments(32)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .interfaces(12)
        .ipv4_per_interface(50)
        .ena_queues(16)
        .ena_queue_limits(192, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.16xlarge")
        .ebs(24_320, 97_280, 24_320, 97_280)
        .dedicated_ebs_attachments(48)
        .network("33.33 Gigabit")
        .network_bandwidth(33.3, 33.3)
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(16)
        .ena_queue_limits(256, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.24xlarge")
        .ebs(36_000, 144_000, 36_000, 144_000)
        .dedicated_ebs_attachments(64)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(16)
        .ena_queue_limits(384, 128)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", NEWEST_GENERATION_GRAVITON_SUSTAINED_GHZ)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .host_features(true, true),
    PublishedInstanceTypeFacts::of("c9g.48xlarge")
        .ebs(72_000, 288_000, 72_000, 288_000)
        .dedicated_ebs_attachments(128)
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
        .efa(NEWEST_GENERATION_EFA_INTERFACES),
    PublishedInstanceTypeFacts::of("c9g.metal-48xl")
        .ebs(72_000, 288_000, 72_000, 288_000)
        // The attachment pool of a whole host of this generation, shared between the instance's
        // EBS volumes and its interfaces: the published figure of a bare metal size of this
        // hardware ("Instance store volumes and attached network interfaces count toward this
        // limit").
        .shared_ebs_attachments(79)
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
        // ONE Elastic Fabric Adapter: the published figure of a bare metal size of this
        // hardware, whose guest drives the one adapter its card carries.
        .efa(1)
        .auto_recovery(true)
        .ena_srd(true)
        // The trusted platform module the published list of the types offered NitroTPM leaves
        // every bare metal instance out of, and the move to another host on a user-initiated
        // reboot, which needs the hypervisor a bare metal size has none of.
        .nitro_tpm(false)
        .host_features(false, true),
];
