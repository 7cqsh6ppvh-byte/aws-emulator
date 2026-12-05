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
//! to 10,000 Mbps and 40,000 IOPS instead — the `medium` row carrying the `large`'s own 1,250
//! Mbps rather than half of it, the way the narrowest row of a published ladder often does. The
//! size that holds
//! the whole host carries its volumes on EBS hardware of its own, one card per processor
//! socket, and its 600 Gigabit on two network cards.
//!
//! The network figures are the family's own published "Network performance" column, 3.125
//! Gigabit per vCPU of a size that holds a dedicated share of its host's 600 and the ceiling
//! each narrower size's row names above it.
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
//! The figures come from the family's own instance-type specification page (vCPUs, memory,
//! network performance), the "Amazon EBS optimized instance types" table, "Instance volume
//! limits" and "Connection tracking timeouts".

use super::*;

/// The published hardware facts of the eighth generation AWS Graviton network optimized
/// family's instance types, one row per type.
pub(super) static EIGHTH_GENERATION_GRAVITON_NETWORK_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("c8gn.medium")
        .ebs(1_250, 2_500, C8GN_BURST_MBPS, C8GN_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 25 Gigabit")
        .interfaces(2)
        .ipv4_per_interface(4)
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
        .interfaces(8)
        .network("100 Gigabit")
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
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .processor("AWS", GRAVITON4_SUSTAINED_GHZ)
        .flexible_ena_queues(true)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The whole host: its cores sit on BOTH of the host's processor sockets, which run at the
    // lower sustained frequency the plain family's widest size publishes, and the size takes
    // them all at once. Its sustained bandwidth is the host's own ceiling, which the size's
    // share of the ladder passes, while the IOPS keep growing with the size.
    PublishedInstanceTypeFacts::of("c8gn.48xlarge")
        .cores_in_steps_of(C8GN_WHOLE_HOST_CORES)
        .ebs(C8GN_HOST_MBPS, 480_000, C8GN_HOST_MBPS, 480_000)
        .dedicated_ebs_attachments(128)
        .ebs_cards(C8GN_WHOLE_HOST_EBS_CARDS)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .network("600 Gigabit")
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

/// The cores of the WHOLE host, which the size that holds it takes all at once — so the one
/// core count that size publishes is its default.
const C8GN_WHOLE_HOST_CORES: i32 = 192;

/// The Elastic Fabric Adapters (`EfaInfo$MaximumEfaInterfaces`) the size that holds the whole
/// host is offered: one on each of the two network cards that host's 600 Gigabit is carried on.
const C8GN_WHOLE_HOST_EFA_INTERFACES: i32 = 2;
