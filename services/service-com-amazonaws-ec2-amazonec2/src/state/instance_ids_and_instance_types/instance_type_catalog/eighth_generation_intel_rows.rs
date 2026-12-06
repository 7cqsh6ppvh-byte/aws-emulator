// SPDX-License-Identifier: CC0-1.0

//! The published rows of the eighth generation Intel families, read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! Families of ONE hardware generation that publish different EBS hardware: the flexible
//! (`flex`) families — compute optimized, general purpose and memory optimized, whose ladder
//! stops at the `16xlarge` and whose volumes are attached to EBS hardware of their own with a
//! limit of their own — and the block storage optimized (`b`) family,
//! whose figures are an order of magnitude above it at the same size and whose limit grows with
//! the size. Neither follows from the size multiplier in the name: at the `8xlarge` the two
//! differ by a factor of five, and the `flex` sizes burst to a ceiling the other family's
//! baseline passes four sizes below its own.
//!
//! What a `flex` size is GUARANTEED is half what its full-share sibling of the same width holds:
//! the network bandwidth one of its cards sustains, the ENA queues an interface of that card is
//! given by default, the queues the whole card holds and the ceiling one interface may be given
//! are each half the figure the sibling publishes, while the ceiling the size BURSTS to is that
//! sibling's own published figure — which is why every network column of these families reads
//! "Up to". A full-share size of this host sustains 0.469 Gigabit for each of its vCPUs — the
//! rate the 15 Gigabit of its first dedicated size carries across that size's 32 vCPUs — so a
//! `flex` size of the same width sustains half of that figure, truncated to the three decimals
//! the published column carries.
//!
//! The figures come from each family's own specification, the "Amazon EBS optimized instance
//! types" table (the four EBS figures per size, the recorded `8xlarge` and `48xlarge` rows
//! being the ones the two ladders here are read from), "Instance volume limits" (the dedicated
//! attachment limit per size), the published queue counts of this host's adapter and
//! "Connection tracking timeouts" (the established-TCP idle timeout of this hardware
//! generation).

use super::*;

/// The published hardware facts of the eighth generation Intel families' instance types, one
/// row per type: the three flexible families, and the block storage optimized one.
pub(super) static EIGHTH_GENERATION_INTEL_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // C8i-flex — compute optimized, flexible: the sizes of this family carry the Intel
    // ladder's EBS figures of HALF their width — the `8xlarge`'s 5,000 Mbps and 20,000 IOPS
    // are the figures that ladder's `4xlarge` row publishes — and each size can burst to twice
    // its own sustained figure, never below the 10,000 Mbps and 40,000 IOPS every size of the
    // ladder reaches. Its two smallest sizes publish the 315 and 630 Mbps rows of the table
    // rather than the 312.5 and 625 that line would give them, and the IOPS beside each of those
    // baselines is the figure the published table carries at THAT bandwidth whatever size holds
    // it: 2,500 and 3,600. Its volumes are attached to EBS hardware of the type's own — a limit
    // of 32 volumes of the `dedicated` kind at every size, rather than one shared with its
    // interfaces and devices. Its network and EBS bandwidth can be weighted towards either
    // side, so every size publishes the weightings a launch may ask for; its connection
    // tracking holds an established TCP connection for the 350 s of this hardware generation;
    // and the family is NOT offered on a Dedicated Host.
    //
    // What the `flex` changes is what the size is GUARANTEED: the interfaces it attaches and the
    // addresses each of them takes are its full-share sibling's on the same host, while the
    // bandwidth it sustains, the ENA queues one of its interfaces is given and the queues its
    // card holds are HALF that sibling's — the ceiling it bursts to being that sibling's own
    // figure, so every row reads "Up to". Because the share is not a fixed allocation, the
    // family is offered neither a Dedicated Host nor a cluster placement group, and neither ENA
    // Express — whose transport needs dedicated network bandwidth — nor Nitro Enclaves nor an
    // interface attachment from a secondary network, of which no private address at all is
    // available; the packets of a session cannot be copied under its guest.
    PublishedInstanceTypeFacts::of("c8i-flex.large")
        .ebs(315, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(0.468, 12.5)
        .ipv4_per_interface(20)
        .ena_queues(FLEX_NARROWEST_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(3, 1)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.xlarge")
        .ebs(630, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(0.937, 12.5)
        .ipv4_per_interface(30)
        .ena_queues(FLEX_SECOND_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(8, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.2xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(1.875, 15.0)
        .ipv4_per_interface(30)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.4xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(3.75, 15.0)
        .ipv4_per_interface(50)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.8xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(7.5, 15.0)
        .interfaces(10)
        .ipv4_per_interface(50)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.12xlarge")
        .ebs(7_500, 30_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(11.25, 22.5)
        .interfaces(12)
        .ipv4_per_interface(50)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(96, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8i-flex.16xlarge")
        .ebs(10_000, 40_000, 20_000, 80_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network_bandwidth(15.0, 30.0)
        .interfaces(16)
        .ipv4_per_interface(64)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    // M8i-flex — general purpose, flexible, on the same Intel Xeon 6 hardware as the compute
    // optimized flexible family above. Its published EBS baseline is 625 Mbps per `xlarge` of
    // width from the `2xlarge` up — 1,250, 2,500, 5,000, 7,500 and 10,000 Mbps — while its two
    // smallest sizes publish the 315 and 630 Mbps rows of the table rather than the 312.5 and
    // 625 that line would give them, and each size bursts to the ceiling of its own row, never
    // below the 10,000 Mbps and 40,000 IOPS every size of the ladder reaches. The IOPS column
    // is its own ladder: 2,500 and 3,600 at those two sizes, then 6,000, 12,000, 20,000, 30,000
    // and 40,000. Its volumes are attached to EBS hardware of the type's own under the
    // `dedicated` kind of limit this generation publishes: 32 volumes up to the `12xlarge`,
    // then 48. The interfaces it attaches and the addresses each takes are this generation's
    // own, well above the earlier ladder's — 20, 30, 30, 50, 50, 50 and 64 addresses, and 10,
    // 12 and 16 interfaces on the three widest sizes — and so is the shorter established-TCP
    // idle timeout its connection tracking applies. What the `flex` changes is what the size is
    // GUARANTEED: its network is a burst ceiling rather than a dedicated share at every size,
    // so each row reads "Up to", and because the share is not a fixed allocation the family is
    // offered neither a Dedicated Host nor a cluster placement group, and neither ENA Express —
    // whose transport needs dedicated network bandwidth — nor Nitro Enclaves nor an interface
    // attachment from a secondary network, of which no private address at all is available. The
    // packets of a session cannot be copied under its guest, and its processor publishes both
    // the features the generation's other Intel families do. The figures of its ONE network card
    // are half its full-share sibling's at the same width: the bandwidth that card sustains
    // under the ceiling of its column — 0.468, 0.937, 1.875, 3.75, 7.5, 11.25 and 15 Gbps — the
    // queues an interface is given by default, the queues the whole card holds (two for each of
    // the size's vCPUs, the narrowest size's three interfaces of one queue aside) and the
    // ceiling one interface may be given, while no size takes an interface beyond the ones it
    // publishes.
    PublishedInstanceTypeFacts::of("m8i-flex.large")
        .ebs(315, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.468, 12.5)
        .ena_queues(FLEX_NARROWEST_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(3, FLEX_NARROWEST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(20)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.xlarge")
        .ebs(630, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.937, 12.5)
        .ena_queues(FLEX_SECOND_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(8, FLEX_SECOND_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(30)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.2xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(1.875, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(16, FLEX_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(30)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.4xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(3.75, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.8xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(7.5, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(10)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.12xlarge")
        .ebs(7_500, 30_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 22.5 Gigabit")
        .network_bandwidth(11.25, 22.5)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(96, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(12)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("m8i-flex.16xlarge")
        .ebs(10_000, 40_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 30 Gigabit")
        .network_bandwidth(15.0, 30.0)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(16)
        .ipv4_per_interface(64)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    // R8i-flex — memory optimized, flexible, on the same Intel Xeon 6 host as the two flexible
    // families above, so the share of that host each size holds is the one those families
    // publish at the same width: the EBS rows of the general purpose flexible ladder (315 and
    // 630 Mbps at the two narrowest sizes, then 625 Mbps per `xlarge` of width, each bursting to
    // the ceiling of its own row and never below the 10,000 Mbps and 40,000 IOPS every size
    // reaches), the `dedicated` kind of attachment limit this generation publishes (32 volumes
    // up to the `12xlarge`, then 48), this generation's interfaces and addresses (20, 30, 30,
    // 50, 50, 50 and 64 addresses, and 10, 12 and 16 interfaces on the three widest sizes) and
    // the shorter established-TCP idle timeout of its connection tracking. What the `flex`
    // changes is what the size is GUARANTEED: the network column of every size is a burst
    // ceiling rather than a dedicated share, so each row reads "Up to" the figure its full-share
    // sibling of the same width holds, and the card under it sustains HALF that sibling's
    // figure — 0.468, 0.937, 1.875, 3.75, 7.5, 11.25 and 15 Gbps — with half its default ENA
    // queues per interface, half the queues its card holds and half the ceiling one interface
    // may be given. Because that share is not a fixed allocation the family is offered neither a
    // Dedicated Host nor a cluster placement group, and neither ENA Express — whose transport
    // needs dedicated network bandwidth — nor Nitro Enclaves nor an interface attachment from a
    // secondary network, of which no private address at all is available; the packets of a
    // session cannot be copied under its guest; and its processor publishes the two features
    // every virtualized size of this generation's Intel families publishes. What differs from
    // the general purpose flexible family is the memory of each size, which this family's own
    // ratio gives.
    PublishedInstanceTypeFacts::of("r8i-flex.large")
        .ebs(315, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.468, 12.5)
        .ena_queues(FLEX_NARROWEST_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(3, FLEX_NARROWEST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(20)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.xlarge")
        .ebs(630, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.937, 12.5)
        .ena_queues(FLEX_SECOND_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(8, FLEX_SECOND_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(30)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.2xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(1.875, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(16, FLEX_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(30)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.4xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(3.75, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.8xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .network_bandwidth(7.5, 15.0)
        .ena_queues(FLEX_ENA_QUEUES_PER_INTERFACE)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(10)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.12xlarge")
        .ebs(7_500, 30_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 22.5 Gigabit")
        .network_bandwidth(11.25, 22.5)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(96, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(12)
        .ipv4_per_interface(50)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("r8i-flex.16xlarge")
        .ebs(10_000, 40_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 30 Gigabit")
        .network_bandwidth(15.0, 30.0)
        .ena_queues(EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .interfaces(16)
        .ipv4_per_interface(64)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .processor_features(NESTED_VIRTUALIZATION_AND_METAL_COMPATIBILITY)
        .dedicated_hosts(false)
        .placement_strategies(PARTITION_AND_SPREAD_STRATEGIES)
        .nitro_enclaves(false)
        .ena_srd(false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    // C8ib — compute optimized, block storage optimized: the `b` capability letter is "block
    // storage optimized" (the naming conventions), and what it buys is EBS hardware of the
    // type's own carrying 3,125 Mbps and 15,000 IOPS per `xlarge` of size — the `48xlarge`'s
    // 150,000 Mbps and 720,000 IOPS, and twice that on the size that holds the whole host. The
    // sizes below the `8xlarge` publish a baseline they burst above, up to that size's 25,000
    // Mbps and 120,000 IOPS, and from it the bandwidth is dedicated. The volumes are attached
    // to that hardware rather than out of the shared pool, so the limit is the type's own and
    // of the `dedicated` kind: 32 volumes up to the `12xlarge`, then 48, 64 and 128 as the size
    // grows. Its processor is the Intel Xeon 6 the eighth generation is built on, at a
    // sustained 3.9 GHz; its connection tracking holds an established TCP connection for the
    // 350 s of this hardware generation; it takes no interface attachment from a secondary
    // network — so no private address at all is available on one; the packets of a session
    // cannot be copied under its guest and it carries no local PTP hardware clock, while an
    // instance IS migrated on a user-initiated reboot; an Elastic Fabric Adapter is offered on
    // the two largest sizes; and the size that holds the whole host carries the cores of two
    // processor sockets, taken one per socket. ENA Express is offered from the `4xlarge` up,
    // the sizes under it carrying less dedicated network bandwidth than its transport needs.
    PublishedInstanceTypeFacts::of("c8ib.large")
        .ebs_in_tenth_mbps(15_625, 7_500, 250_000, 120_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.xlarge")
        .ebs(3_125, 15_000, 25_000, 120_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.2xlarge")
        .ebs(6_250, 30_000, 25_000, 120_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .ena_srd(false)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.4xlarge")
        .ebs(12_500, 60_000, 25_000, 120_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.8xlarge")
        .ebs(25_000, 120_000, 25_000, 120_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.12xlarge")
        .ebs(37_500, 180_000, 37_500, 180_000)
        .dedicated_ebs_attachments(32)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.16xlarge")
        .ebs(50_000, 240_000, 50_000, 240_000)
        .dedicated_ebs_attachments(48)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.24xlarge")
        .ebs(75_000, 360_000, 75_000, 360_000)
        .dedicated_ebs_attachments(64)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.32xlarge")
        .ebs(100_000, 480_000, 100_000, 480_000)
        .dedicated_ebs_attachments(64)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c8ib.48xlarge")
        .ebs(150_000, 720_000, 150_000, 720_000)
        .dedicated_ebs_attachments(128)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .efa(1),
    PublishedInstanceTypeFacts::of("c8ib.96xlarge")
        .cores_in_steps_of(2)
        .ebs(300_000, 1_440_000, 300_000, 1_440_000)
        .dedicated_ebs_attachments(128)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("Intel", XEON6_SUSTAINED_GHZ)
        .host_features(true, false)
        .traffic_mirroring(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .efa(1),
];

/// The ENA queues each interface of a `flex` size of this hardware generation is given by
/// default once its full-share sibling of the same width passes the per-vCPU ceiling of eight:
/// half the sixteen that sibling publishes, the way every other figure a `flex` size is
/// guaranteed is half its sibling's.
const EIGHTH_GENERATION_FLEX_WIDE_ENA_QUEUES: i32 = 8;
