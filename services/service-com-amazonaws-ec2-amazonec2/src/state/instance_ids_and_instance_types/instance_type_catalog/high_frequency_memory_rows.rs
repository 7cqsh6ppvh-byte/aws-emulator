// SPDX-License-Identifier: CC0-1.0

//! The published rows of the HIGH FREQUENCY memory optimized family on 2nd generation Intel
//! Xeon Scalable hardware, read through [`super::published_instance_type_facts`] like every
//! other row of the catalog.
//!
//! The family's name carries three capability letters and each one is a published fact of it
//! that no size multiplier yields (AWS's instance-type naming conventions): `e` is the extra
//! memory of the host — 32 GiB for each of its vCPUs, twice the ratio the memory optimized
//! ladder gives — `z` is the high frequency of its processor, which runs at a sustained
//! [`HIGH_FREQUENCY_SUSTAINED_GHZ`] rather than the frequency this Xeon generation is published
//! at elsewhere, and `n` is the network and EBS optimized adapter, whose host carries 100
//! Gigabit.
//!
//! So the EBS figures are the host's own ladder: [`HIGH_FREQUENCY_HOST_MBPS`] and
//! [`HIGH_FREQUENCY_HOST_IOPS`] shared out by the vCPUs a size holds, DEDICATED at every size —
//! the family publishes no ceiling a narrow size bursts to — and the network column is the one
//! published for each size of the host: the share of its 100 Gigabit a size that holds half of
//! it or more is given, and the 25 Gigabit the narrower sizes burst to above the share they
//! sustain. The ENA queues one interface is given by default are the published counts of that
//! adapter, which climb with the size up to the queues of the whole adapter, and the two sizes
//! that hold a WHOLE host — the widest virtualized one and the bare metal one — carry the
//! interfaces of that host, the addresses its rows publish for them, and an Elastic Fabric
//! Adapter, which is what lets each of their cards take the EFA forms of an interface beside
//! the ordinary one.
//!
//! The bare metal size runs the caller's software on the host with no hypervisor under it, so
//! an instance of it is not migrated to another host on a user-initiated reboot.
//!
//! The figures come from the family's own instance-type specification page (vCPUs, memory, the
//! processor and its frequency, the network column), the "Amazon EBS optimized instance types"
//! table, the "IP addresses per network interface per instance type" table and the published
//! list of the types offered an Elastic Fabric Adapter.

use super::*;

/// The published hardware facts of the high frequency memory optimized family's instance types,
/// one row per type.
pub(super) static HIGH_FREQUENCY_MEMORY_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    PublishedInstanceTypeFacts::of("x2iezn.2xlarge")
        .memory_gib(256)
        .ebs(3_170, 13_333, 3_170, 13_333)
        .network("Up to 25 Gigabit")
        .network_bandwidth(4.166, 25.0)
        .ena_queues(HIGH_FREQUENCY_NARROW_ENA_QUEUES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("x2iezn.4xlarge")
        .memory_gib(512)
        .ebs(6_340, 26_667, 6_340, 26_667)
        .network("Up to 25 Gigabit")
        .network_bandwidth(8.333, 25.0)
        .ena_queues(HIGH_FREQUENCY_WIDE_ENA_QUEUES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("x2iezn.6xlarge")
        .memory_gib(768)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .ena_queues(HIGH_FREQUENCY_WIDE_ENA_QUEUES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("x2iezn.8xlarge")
        .memory_gib(1_024)
        .ebs(12_670, 53_333, 12_670, 53_333)
        .network("75 Gigabit")
        .network_bandwidth(75.0, 75.0)
        .ena_queues(HIGH_FREQUENCY_WIDE_ENA_QUEUES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ),
    // The widest virtualized size holds the whole host: its interfaces, the addresses they
    // carry and an Elastic Fabric Adapter are that host's own.
    PublishedInstanceTypeFacts::of("x2iezn.12xlarge")
        .memory_gib(1_536)
        .ebs(
            HIGH_FREQUENCY_HOST_MBPS,
            HIGH_FREQUENCY_HOST_IOPS,
            HIGH_FREQUENCY_HOST_MBPS,
            HIGH_FREQUENCY_HOST_IOPS,
        )
        .network("100 Gigabit")
        .network_bandwidth(HIGH_FREQUENCY_HOST_GBPS, HIGH_FREQUENCY_HOST_GBPS)
        .interfaces(HIGH_FREQUENCY_WHOLE_HOST_INTERFACES)
        .ipv4_per_interface(HIGH_FREQUENCY_WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(HIGH_FREQUENCY_WIDE_ENA_QUEUES)
        .efa(HIGH_FREQUENCY_WHOLE_HOST_EFA_INTERFACES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("x2iezn.metal")
        .memory_gib(1_536)
        .ebs(
            HIGH_FREQUENCY_HOST_MBPS,
            HIGH_FREQUENCY_HOST_IOPS,
            HIGH_FREQUENCY_HOST_MBPS,
            HIGH_FREQUENCY_HOST_IOPS,
        )
        .network("100 Gigabit")
        .network_bandwidth(HIGH_FREQUENCY_HOST_GBPS, HIGH_FREQUENCY_HOST_GBPS)
        .interfaces(HIGH_FREQUENCY_WHOLE_HOST_INTERFACES)
        .ipv4_per_interface(HIGH_FREQUENCY_WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(HIGH_FREQUENCY_WIDE_ENA_QUEUES)
        .efa(HIGH_FREQUENCY_WHOLE_HOST_EFA_INTERFACES)
        .processor("Intel", HIGH_FREQUENCY_SUSTAINED_GHZ)
        .host_features(false, false),
];

/// The sustained all-core frequency, in GHz, of the processor this family is built on: the high
/// frequency its `z` names, which is the fastest frequency published for any Xeon the catalog
/// holds a family on.
const HIGH_FREQUENCY_SUSTAINED_GHZ: f64 = 4.5;

/// The sustained EBS bandwidth, in Mbps, of a WHOLE host of this family, which the two sizes
/// that hold one publish and every narrower size holds the share of its vCPUs come to.
const HIGH_FREQUENCY_HOST_MBPS: i32 = 19_000;

/// And the I/O operations per second of that host, shared out on the same terms.
const HIGH_FREQUENCY_HOST_IOPS: i32 = 80_000;

/// The network bandwidth, in Gbps, of that host: the figure its `n` buys, which the sizes
/// holding a whole host publish as the one they sustain and reach alike.
const HIGH_FREQUENCY_HOST_GBPS: f64 = 100.0;

/// The ENA queues one interface of the family's narrowest size is given by default, as the
/// published queue ladder of this adapter carries it.
const HIGH_FREQUENCY_NARROW_ENA_QUEUES: i32 = 8;

/// And the queues every size of sixteen vCPUs and above is given, which is where that ladder
/// stops: the queues of the whole adapter.
const HIGH_FREQUENCY_WIDE_ENA_QUEUES: i32 = 32;

/// The network interfaces a size that holds a whole host of this family can have attached.
const HIGH_FREQUENCY_WHOLE_HOST_INTERFACES: i32 = 15;

/// The private IPv4 addresses each of those interfaces takes.
const HIGH_FREQUENCY_WHOLE_HOST_IPV4_PER_INTERFACE: i32 = 50;

/// The Elastic Fabric Adapters such a size is offered: the one its network card carries.
const HIGH_FREQUENCY_WHOLE_HOST_EFA_INTERFACES: i32 = 1;
