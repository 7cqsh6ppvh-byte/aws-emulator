// SPDX-License-Identifier: CC0-1.0

//! The published rows of the block storage optimized COMPUTE family on AWS Graviton4, read
//! through [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! The `b` capability letter is "block storage optimized" (AWS's instance-type naming
//! conventions), and what it buys is EBS hardware of the type's own: the figures are dedicated
//! from the `4xlarge` up — 100,000 Mbps and 480,000 IOPS at the `16xlarge` — while the four
//! sizes below it sustain their share and burst to the `4xlarge`'s figure, and the volumes are
//! attached to that hardware rather than out of the pool shared with the interfaces, so every
//! size reports a limit of its own, of the `dedicated` kind, growing with the share of the host
//! it holds (32 volumes up to the `12xlarge`, then 48, 64 and 128). The size that holds the
//! whole host spreads its volumes over one EBS card per processor socket.
//!
//! Its NETWORK is the family's own published "Network performance" column, and the column is
//! this host's: 2.083 Gigabit for each of the 192 vCPUs a whole host carries, so the size that
//! holds that host publishes its 400 Gigabit on two network cards — one per processor socket,
//! each carrying 200 — and every narrower size the dedicated share of it that its vCPUs come to.
//! The ENA queue figures are that host's adapter's: an interface is given one queue per vCPU up
//! to the [`SHARED_HOST_ENA_QUEUES`] the published ladder stops at, twice that on the sizes from
//! the twelve-`large` one up and the [`WHOLE_HOST_ENA_QUEUES`] of the whole adapter on the size
//! that holds the host; one card holds the queues its published interfaces are given together;
//! one interface may be given up to the published ceiling of its size out of the queues the
//! card's others give up; and no size takes an interface beyond the ones it publishes once those
//! queues are configured.
//!
//! What the family publishes beside those figures: its connection tracking holds an established
//! TCP connection for the 350 s of this hardware generation, ENA Express is offered from the
//! `4xlarge` up and the Elastic Fabric Adapter on the three widest sizes — one adapter on each
//! network card of the size that holds the whole host — an enclave is offered from two vCPUs up,
//! reboot migration is offered while a local PTP hardware clock is not, it takes no interface
//! attachment from a secondary network, so no private address at all is available on one, and
//! the packets of a session cannot be copied under its guest. The size that holds the whole host
//! carries the cores of BOTH of its processor sockets, which run at the lower sustained frequency
//! such a size publishes, and takes them all at once.
//!
//! The figures come from the family's own instance-type specification page (the network column
//! and the ENA queue counts of its adapter), the "Amazon EBS optimized instance types" table,
//! "Instance volume limits" and "Connection tracking timeouts".

use super::*;

/// The published hardware facts of the block storage optimized Graviton4 compute family's
/// instance types, one row per type.
pub(super) static BLOCK_STORAGE_OPTIMIZED_GRAVITON_COMPUTE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("c8gb.medium")
        // Half a `large` of size is half that unit's 3,125 Mbps, which is not a whole number of
        // Mbps, so the two bandwidth figures are given in tenths of one — the integer Mbps
        // member reporting the whole Mbps below the published figure while the megabytes it
        // publishes are those of the figure itself.
        .ebs_in_tenth_mbps(15_625, 7_500, 250_000, C8GB_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        // A size below the family's dedicated share reaches the ceiling its published row
        // names above the share it sustains, which climbs with the size up to the share the
        // first dedicated size holds; its card names that same ceiling, to the hundredth of a
        // Gigabit the card's own column is written to.
        .network("Up to 16.66 Gigabit")
        .network_bandwidth(2.083, 16.666)
        .network_card("Up to 16.67 Gigabit")
        .interfaces(2)
        .ipv4_per_interface(4)
        .ena_queues(1)
        .ena_queue_limits(2, 1)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .ena_srd(false)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.large")
        .ebs(3_125, 15_000, C8GB_BURST_MBPS, C8GB_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 20 Gigabit")
        .network_bandwidth(4.166, 20.0)
        .ena_queues(2)
        .ena_queue_limits(6, 2)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .ena_srd(false)
        .nitro_enclaves(true)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.xlarge")
        .ebs(6_250, 30_000, C8GB_BURST_MBPS, C8GB_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network("Up to 26.66 Gigabit")
        .network_bandwidth(8.333, 26.666)
        .network_card("Up to 26.67 Gigabit")
        .ena_queues(4)
        .ena_queue_limits(16, 4)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .ena_srd(false)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.2xlarge")
        .ebs(12_500, 60_000, C8GB_BURST_MBPS, C8GB_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network(C8GB_BURST_PERFORMANCE)
        .network_bandwidth(16.666, C8GB_BURST_GBPS)
        .ena_queues(8)
        .ena_queue_limits(32, 8)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .ena_srd(false)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The first size whose share of the family's EBS allocation reaches the ceiling the
    // narrower sizes burst to, so its sustained figures are the ones it reaches — and the first
    // offered ENA Express.
    PublishedInstanceTypeFacts::of("c8gb.4xlarge")
        .ebs(C8GB_BURST_MBPS, C8GB_BURST_IOPS, C8GB_BURST_MBPS, C8GB_BURST_IOPS)
        .dedicated_ebs_attachments(32)
        .network_bandwidth(33.333, 33.333)
        .ena_queues(SHARED_HOST_ENA_QUEUES)
        .ena_queue_limits(64, 16)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.8xlarge")
        .ebs(50_000, 240_000, 50_000, 240_000)
        .dedicated_ebs_attachments(32)
        .network("66.66 Gigabit")
        .network_bandwidth(66.666, 66.666)
        .network_card("66.67 Gigabit")
        .interfaces(10)
        .ena_queues(SHARED_HOST_ENA_QUEUES)
        .ena_queue_limits(128, 32)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.12xlarge")
        .ebs(75_000, 360_000, 75_000, 360_000)
        .dedicated_ebs_attachments(32)
        .network_bandwidth(100.0, 100.0)
        .interfaces(12)
        .ena_queues(WIDE_SIZE_ENA_QUEUES)
        .ena_queue_limits(192, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(0)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.16xlarge")
        .ebs(100_000, 480_000, 100_000, 480_000)
        .dedicated_ebs_attachments(48)
        .network_bandwidth(133.333, 133.333)
        .interfaces(16)
        .ena_queues(WIDE_SIZE_ENA_QUEUES)
        .ena_queue_limits(256, 64)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8gb.24xlarge")
        .ebs(150_000, 720_000, 150_000, 720_000)
        .dedicated_ebs_attachments(64)
        .network_bandwidth(200.0, 200.0)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ena_queues(WIDE_SIZE_ENA_QUEUES)
        .ena_queue_limits(384, 128)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ)
        .efa(1)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // The whole host: its 400 Gigabit is carried on one network card per processor socket, so
    // the instance's own column names the 400 while each CARD names the 200 it carries, and its
    // cores sit on both of those sockets — which run at the lower sustained frequency such a
    // size publishes — and are taken all at once.
    PublishedInstanceTypeFacts::of("c8gb.48xlarge")
        .cores_in_steps_of(C8GB_WHOLE_HOST_CORES)
        .ebs(300_000, 1_440_000, 300_000, 1_440_000)
        .dedicated_ebs_attachments(128)
        .ebs_cards(C8GB_WHOLE_HOST_EBS_CARDS)
        .network(C8GB_WHOLE_HOST_PERFORMANCE)
        .network_bandwidth(C8GB_PER_CARD_GBPS, C8GB_PER_CARD_GBPS)
        .network_card(C8GB_WHOLE_HOST_CARD_PERFORMANCE)
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ena_queues(WHOLE_HOST_ENA_QUEUES)
        .ena_queue_limits(384, WHOLE_HOST_ENA_QUEUES_PER_INTERFACE)
        .additional_flexible_interfaces(NO_ADDITIONAL_FLEXIBLE_INTERFACES)
        .processor("AWS", GRAVITON4_TWO_SOCKET_SUSTAINED_GHZ)
        .efa(C8GB_WHOLE_HOST_EFA_INTERFACES)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .host_features(true, false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
];

/// The network bandwidth, in Gbps, the size below the family's first dedicated share can REACH:
/// the share that first dedicated size holds, which is the ceiling its row names.
const C8GB_BURST_GBPS: f64 = 33.333;

/// And the "Network performance" column that row publishes, which names that ceiling rather
/// than the share the size sustains.
const C8GB_BURST_PERFORMANCE: &str = "Up to 33.33 Gigabit";

/// The EBS bandwidth, in Mbps, the sizes below the family's dedicated share can REACH, which is
/// the sustained figure of the first size whose share passes it.
const C8GB_BURST_MBPS: i32 = 25_000;

/// And the I/O operations per second they can reach, on the same terms.
const C8GB_BURST_IOPS: i32 = 120_000;

/// The sustained all-core frequency, in GHz, of the AWS Graviton4 processor this family is built
/// on, as published for the sizes whose cores sit on ONE of the host's processor sockets.
const GRAVITON4_BLOCK_STORAGE_SUSTAINED_GHZ: f64 = 2.8;

/// And the frequency published for the size that carries BOTH of them.
const GRAVITON4_TWO_SOCKET_SUSTAINED_GHZ: f64 = 2.7;

/// The ENA queues one interface of a size up to eight vCPUs is given by default: the published
/// ladder of this adapter hands an interface one queue per vCPU up to this many, which is where
/// it stops for every size that shares the host below the twelve-`large` one.
const SHARED_HOST_ENA_QUEUES: i32 = 8;

/// The queues one interface of a WIDE size that still shares the host is given — from the
/// twelve-`large` size up — which is twice the count the narrower shares stop at.
const WIDE_SIZE_ENA_QUEUES: i32 = 16;

/// And the queues one interface of the size that holds the WHOLE host is given, the adapter
/// being the instance's own rather than a share of it.
const WHOLE_HOST_ENA_QUEUES: i32 = 32;

/// The "Network performance" column of the size that holds the whole host: the 400 Gigabit of
/// that host, carried on its two network cards together.
const C8GB_WHOLE_HOST_PERFORMANCE: &str = "400 Gigabit";

/// The column published for ONE of those cards, which carries the half of that figure its own
/// processor socket is given.
const C8GB_WHOLE_HOST_CARD_PERFORMANCE: &str = "200 Gigabit";

/// That same per-card figure in Gbps, which is what each of the two cards reports as the
/// bandwidth it carries.
const C8GB_PER_CARD_GBPS: f64 = 200.0;

/// The EBS cards the whole host's volumes are attached to: one per processor socket.
const C8GB_WHOLE_HOST_EBS_CARDS: i32 = 2;

/// The cores of that whole host, which the size holding it takes all at once — so the one core
/// count it publishes is its default.
const C8GB_WHOLE_HOST_CORES: i32 = 192;

/// The Elastic Fabric Adapters (`EfaInfo$MaximumEfaInterfaces`) that size is offered: one on
/// each of the two network cards its network is carried on.
const C8GB_WHOLE_HOST_EFA_INTERFACES: i32 = 2;
