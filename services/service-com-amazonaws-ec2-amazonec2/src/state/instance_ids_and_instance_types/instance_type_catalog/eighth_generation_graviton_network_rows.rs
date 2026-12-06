// SPDX-License-Identifier: CC0-1.0

//! The published rows of the eighth generation AWS Graviton family built for the NETWORK, read
//! through [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! The `n` capability letter is "network and EBS optimized" (AWS's instance-type naming
//! conventions), so this family is the eighth generation Graviton compute host
//! ([`super::PUBLISHED_INSTANCE_TYPE_FACTS`]'s `c8g` rows) with twice the EBS allocation of that
//! host and an adapter built for the network: every rung of its SUSTAINED EBS ladder — the
//! share a size holds and the host's own figure — is twice the plain family's, which is how the
//! published "Amazon EBS optimized instance types" table relates a Graviton `n` family to its
//! plain sibling, while the ceiling a size below a dedicated share bursts into is the one the
//! plain family's rows name. So a size sustains 625 Mbps and 2,500 IOPS per vCPU all the way up
//! to the host's own 120,000 Mbps and 480,000 IOPS, and the sizes below the `4xlarge` burst up
//! to 10,000 Mbps and 40,000 IOPS instead.
//! The size that holds
//! the whole host carries its volumes on EBS hardware of its own, one card per processor
//! socket, and its 600 Gigabit on two network cards.
//!
//! The network figures are the family's own published "Network performance" column, 3.125
//! Gigabit per vCPU of a size that holds a dedicated share of its host's 600 and the ceiling
//! each narrower size's row names above it — the figure a size SUSTAINS being published beside
//! that ceiling, which is what one network card of the type carries.
//!
//! What this hardware generation publishes beside those figures: its network and EBS bandwidth
//! is CONFIGURABLE, so every size publishes the weightings a launch may ask for; its EBS volumes
//! are attached to EBS hardware of the type's own rather than out of the pool shared with its
//! interfaces, so every size reports the `dedicated` kind of limit and the volumes its row
//! publishes; its connection tracking holds an established TCP connection for the shorter idle
//! timeout the newest hardware publishes; its adapter takes a configurable number of ENA
//! queues; no size of it carries a local PTP hardware clock; it takes no interface attachment
//! from a secondary network, so no private address at
//! all is available on one; and the packets of a session cannot be copied under its guest. ENA
//! Express is offered from the first size that holds a dedicated share of the host's network up,
//! the sizes under it carrying less of that network than its transport needs.
//!
//! The ENA queue figures are that adapter's: an interface is given its own vCPUs' worth of
//! queues by default up to the eight a size that shares the host is handed, sixteen from the
//! `12xlarge` up and the adapter's whole thirty-two on the size that holds the host; one card
//! holds four queues per vCPU of the size, which its published interfaces are given together;
//! one interface may be given up to the power of two its vCPUs reach, capped at the 128 of a
//! whole host; and no size takes an interface beyond the ones it publishes.
//!
//! The figures come from the family's own instance-type specification page (vCPUs, memory,
//! network performance), the "Amazon EBS optimized instance types" table, "Instance volume
//! limits" and "Connection tracking timeouts".

use super::*;

/// The published hardware facts of the eighth generation AWS Graviton network optimized
/// family's instance types, one row per type.
pub(super) static EIGHTH_GENERATION_GRAVITON_NETWORK_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("c8gn.medium")
        .ebs(625, 2_500, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 25 Gigabit")
        .network_bandwidth(3.125, 25.0)
        .interfaces(2)
        .ipv4_per_interface(4)
        // Two interfaces of the ONE queue a one-vCPU guest's adapter hands each of them.
        .ena_queue_limits(2, 1)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.large")
        .ebs(1_250, 5_000, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 30 Gigabit")
        .network_bandwidth(6.25, 30.0)
        // Three interfaces of two queues each, and the two vCPUs of the size as the most one
        // interface may be given.
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .ena_srd(false)
        .nitro_enclaves(true)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.xlarge")
        .ebs(2_500, 10_000, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 40 Gigabit")
        .network_bandwidth(12.5, 40.0)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.2xlarge")
        .ebs(5_000, 20_000, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 50 Gigabit")
        .network_bandwidth(25.0, 50.0)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The first size with a dedicated share of the host's network, which is where ENA Express
    // is offered from — and the first whose share of the host's EBS allocation reaches the
    // ceiling the narrower sizes burst to, so its sustained figures are the ones it reaches.
    PublishedInstanceTypeFacts::of("c8gn.4xlarge")
        .ebs(10_000, 40_000, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // And the size whose share of that allocation reaches the ceiling twice over.
    PublishedInstanceTypeFacts::of("c8gn.8xlarge")
        .ebs(20_000, 80_000, 20_000, 80_000)
        .dedicated_ebs_attachments(32)
        .interfaces(10)
        .network("100 Gigabit")
        .network_bandwidth(100.0, 100.0)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.12xlarge")
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(32)
        .interfaces(12)
        .network("150 Gigabit")
        .network_bandwidth(150.0, 150.0)
        .ena_queues(C8GN_WIDE_ENA_QUEUES)
        .ena_queue_limits(192, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.16xlarge")
        .ebs(40_000, 160_000, 40_000, 160_000)
        .dedicated_ebs_attachments(48)
        .interfaces(16)
        .network("200 Gigabit")
        .network_bandwidth(200.0, 200.0)
        .ena_queues(C8GN_WIDE_ENA_QUEUES)
        .ena_queue_limits(256, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gn.24xlarge")
        .ebs(60_000, 240_000, 60_000, 240_000)
        .dedicated_ebs_attachments(64)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .network("300 Gigabit")
        .network_bandwidth(300.0, 300.0)
        .ena_queues(C8GN_WIDE_ENA_QUEUES)
        .ena_queue_limits(384, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The whole host: its cores sit on BOTH of the host's processor sockets, which run at the
    // lower sustained frequency the plain family's widest size publishes. Its sustained
    // bandwidth is the host's own ceiling, which the size's share of the ladder passes, while
    // the IOPS keep growing with the size — and the 600 Gigabit of that ceiling is carried on
    // TWO network cards, so the published column of ONE of them names the half it carries.
    PublishedInstanceTypeFacts::of("c8gn.48xlarge")
        .ebs(C8GN_HOST_MBPS, 480_000, C8GN_HOST_MBPS, 480_000)
        .dedicated_ebs_attachments(128)
        .ebs_cards(C8GN_WHOLE_HOST_EBS_CARDS)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .network("600 Gigabit")
        .network_bandwidth(C8GN_WHOLE_HOST_CARD_GBPS, C8GN_WHOLE_HOST_CARD_GBPS)
        .network_card(C8GN_WHOLE_HOST_CARD_PERFORMANCE)
        .ena_queues(C8GN_WHOLE_HOST_ENA_QUEUES)
        // Each card holds the queues the twelve interfaces IT takes are given together, the
        // instance's twenty-four being spread over its two cards.
        .ena_queue_limits(384, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_TWO_SOCKET_SUSTAINED_GHZ)
        .efa(C8GN_WHOLE_HOST_EFA_INTERFACES)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
];

/// The bandwidth, in Mbps, the sizes below the family's dedicated share can REACH: the ceiling
/// the rows of those sizes name, which is the plain Graviton4 compute family's own — the ladder
/// this family doubles is the SUSTAINED column, not the one a narrow size bursts into.
const C8GN_BURST_MBPS: i32 = 10_000;

/// And the I/O operations per second they can reach, on the same terms.
const C8GN_BURST_IOPS: i32 = 40_000;

/// The sustained EBS bandwidth, in Mbps, of a WHOLE host of this family: 625 Mbps for each of
/// its 192 vCPUs, the share the ladder carries all the way up rather than stopping at a ceiling
/// below it.
const C8GN_HOST_MBPS: i32 = 120_000;

/// The EBS cards that host's volumes are attached to: hardware of the instance's own, one card
/// per processor socket, which together carry its published figures.
const C8GN_WHOLE_HOST_EBS_CARDS: i32 = 2;

/// The sustained all-core frequency, in GHz, of the AWS Graviton4 processor this generation is
/// built on, as the EC2 User Guide's "Instance types" chapter publishes it for the sizes whose
/// cores sit on ONE of the host's processor sockets.
const GRAVITON4_SUSTAINED_GHZ: f64 = 2.8;

/// And the frequency published for the size that carries BOTH sockets.
const GRAVITON4_TWO_SOCKET_SUSTAINED_GHZ: f64 = 2.7;

/// The Elastic Fabric Adapters (`EfaInfo$MaximumEfaInterfaces`) the size that holds the whole
/// host is offered: one on each of the two network cards that host's 600 Gigabit is carried on.
const C8GN_WHOLE_HOST_EFA_INTERFACES: i32 = 2;

/// The bandwidth, in Gbps, ONE of those two network cards carries: half the host's published
/// 600 Gigabit, the cards of one instance being identical.
const C8GN_WHOLE_HOST_CARD_GBPS: f64 = 300.0;

/// And the published "Network performance" column of one of them, which names what that CARD
/// carries rather than the whole instance's 600 Gigabit.
const C8GN_WHOLE_HOST_CARD_PERFORMANCE: &str = "300 Gigabit";

/// The ENA queues one interface of a size from the `12xlarge` up is given by default: the next
/// step of this adapter's published ladder above the eight a size that shares the host is
/// handed.
const C8GN_WIDE_ENA_QUEUES: i32 = 16;

/// And the count the size that holds the WHOLE host is given: the queues of the whole adapter.
const C8GN_WHOLE_HOST_ENA_QUEUES: i32 = 32;
