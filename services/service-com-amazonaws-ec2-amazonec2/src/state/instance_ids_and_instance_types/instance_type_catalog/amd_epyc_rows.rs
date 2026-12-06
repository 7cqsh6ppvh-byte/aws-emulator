// SPDX-License-Identifier: CC0-1.0

//! The published rows of the AMD EPYC families, read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! An AMD family differs from the Intel and Graviton families beside it in more than its
//! processor: its EBS figures are its own at every size, the cores of an EPYC are configured
//! TWO at a time (`VCpuInfo$ValidCores` publishes the even counts alone) or all at once on a
//! size above the published ladder's step, and its newer generations ship with simultaneous
//! multithreading disabled, so each of their vCPUs is a core of its own and the only thread
//! count such a type can be configured with is one. None of that
//! follows from a size multiplier, which is why these rows exist.
//!
//! Each family's comment says where its figures come from: the family's own instance-type
//! specification page (vCPUs, memory, network performance), the "Amazon EBS optimized
//! instance types" table (the four EBS figures), "Instance volume limits" (how many volumes a
//! type holds attached and whether that limit is the volumes' own) and the "IP addresses per
//! network interface per instance type" table (the interface and address limits).

use super::*;

/// The published hardware facts of the AMD EPYC families' instance types, one row per type.
pub(super) static AMD_EPYC_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // C8a — compute optimized on a 5th generation AMD EPYC at a sustained 4.5 GHz, with no
    // local instance store. The family ships with simultaneous multithreading DISABLED, so
    // every vCPU of a size is a core of its own and the only thread count it publishes is one.
    // Its network and EBS bandwidth is CONFIGURABLE, so
    // every size publishes the bandwidth weightings a launch may ask for, and its connection
    // tracking applies the shorter established-TCP idle timeout the newest hardware publishes.
    // Its EBS figures are the ladder's rows of "Amazon EBS optimized instance types": the
    // sizes below the `8xlarge` publish a baseline they burst above, up to 10,000 Mbps and
    // 40,000 IOPS, and the bandwidth is dedicated from that size up, reaching 40,000 Mbps and
    // 240,000 IOPS on the size that holds the whole host. Those volumes are attached to EBS
    // hardware of the type's own rather than out of the pool shared with its interfaces, so
    // the limit every virtualized size reports is the EBS devices' own and is of the
    // `dedicated` kind — 32 volumes up to the `12xlarge`, then 48, 64 and 128 as the size
    // grows — while the half-host bare metal size reports its own 39 and the whole-host one
    // the 79 its host shares between every device. ENA Express is offered from the `16xlarge`
    // up, the sizes under it carrying less dedicated network bandwidth than its transport
    // needs;
    // it takes no interface attachment from a secondary network (so no private address at all
    // is available on one), the packets of a session cannot be copied under its guest, and the
    // Elastic Fabric Adapter is offered on the size that holds the whole host and on the bare
    // metal size of the same width. A bare metal size of an x86 family boots in the legacy
    // BIOS mode alone.
    //
    // Its "Network performance" column is the family's own: up to 12.5 Gigabit on the three
    // narrowest sizes and up to 15 on the two above them, then the size's dedicated share of
    // its host — 15, 22.5, 30 and 40 Gigabit — and the 75 Gigabit of the whole host on the
    // `48xlarge` and on the bare metal size of that width, each half-host size publishing the
    // 40 it shares with its own bare metal size.
    //
    // The interfaces each size attaches and the addresses each of those takes are this
    // hardware generation's rows of "IP addresses per network interface per instance type",
    // which carry far more addresses than the generations before it: two interfaces of four
    // private addresses on the narrowest size, then three and four interfaces of 20 addresses,
    // four and eight of 40, ten of 40, twelve of 64 and sixteen of 64 — a count the half-host
    // sizes and the bare metal size of that width publish unchanged — up to the
    // [`WHOLE_HOST_NETWORK_INTERFACES`] interfaces of [`WHOLE_HOST_IPV4_PER_INTERFACE`]
    // addresses the size that holds a whole host of this generation takes, which its bare metal
    // size takes as well. Every size carries both columns, the four whose published counts the
    // size ladder happens to reach included, so a row answers for its own type whatever the
    // ladder derives.
    //
    // Its published core counts ("Optimize CPU options") are every count up to the type's own
    // on the sizes up to the `8xlarge`; each wider virtualized size takes its cores ALL at
    // once, so the one count it publishes is its default, while a bare metal size — which IS
    // its host rather than a share of one — takes any count.
    //
    // The one row whose two bandwidth columns name different figures once the share is
    // dedicated is the whole-host `48xlarge`: its sustained column names 60,000 Mbps and its
    // maximum column the 40,000 Mbps its EBS card reaches, while the bare metal size of the same
    // width names 40,000 in both. The two columns of a row are two published figures rather than
    // one derived from the other, so each is held and reported as published; clamping either to
    // the other would report a figure AWS does not.
    PublishedInstanceTypeFacts::of("c8a.medium")
        .threads_per_core(1)
        .ebs(315, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .interfaces(2)
        .ipv4_per_interface(4)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.large")
        .threads_per_core(1)
        .ebs(630, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .interfaces(3)
        .ipv4_per_interface(20)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.xlarge")
        .threads_per_core(1)
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 12.5 Gigabit")
        .interfaces(4)
        .ipv4_per_interface(20)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.2xlarge")
        .threads_per_core(1)
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .interfaces(4)
        .ipv4_per_interface(40)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.4xlarge")
        .threads_per_core(1)
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("Up to 15 Gigabit")
        .interfaces(8)
        .ipv4_per_interface(40)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.8xlarge")
        .threads_per_core(1)
        .ebs(10_000, 40_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("15 Gigabit")
        .interfaces(10)
        .ipv4_per_interface(40)
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.12xlarge")
        .threads_per_core(1)
        .ebs(15_000, 60_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("22.5 Gigabit")
        .interfaces(12)
        .ipv4_per_interface(64)
        .cores_all_at_once()
        .processor("AMD", 4.5)
        .ena_srd(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.16xlarge")
        .threads_per_core(1)
        .ebs(20_000, 80_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("30 Gigabit")
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .cores_all_at_once()
        .processor("AMD", 4.5)
        .ena_srd(true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.24xlarge")
        .threads_per_core(1)
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(64)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("40 Gigabit")
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .cores_all_at_once()
        .processor("AMD", 4.5)
        .ena_srd(true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.48xlarge")
        .threads_per_core(1)
        .ebs(60_000, 240_000, 40_000, 240_000)
        .dedicated_ebs_attachments(128)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("75 Gigabit")
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .cores_all_at_once()
        .efa(1)
        .processor("AMD", 4.5)
        .ena_srd(true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.metal-24xl")
        .threads_per_core(1)
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(39)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("40 Gigabit")
        .interfaces(16)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .processor("AMD", 4.5)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        .ena_srd(true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    PublishedInstanceTypeFacts::of("c8a.metal-48xl")
        .threads_per_core(1)
        .ebs(40_000, 240_000, 40_000, 240_000)
        .ebs_attachments(79)
        .bandwidth_weightings(CONFIGURABLE_BANDWIDTH_WEIGHTINGS)
        .tcp_established_timeout(SHORT_TCP_ESTABLISHED_TIMEOUT)
        .network("75 Gigabit")
        .interfaces(WHOLE_HOST_NETWORK_INTERFACES)
        .ipv4_per_interface(WHOLE_HOST_IPV4_PER_INTERFACE)
        .efa(1)
        .processor("AMD", 4.5)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        .ena_srd(true)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0)
        .traffic_mirroring(false),
    // C7a — compute optimized on a 4th generation AMD EPYC (9R14, Genoa) at a sustained
    // 3.7 GHz, with no local instance store. The family ships with simultaneous
    // multithreading DISABLED, so every vCPU of a size is a core of its own and the only
    // thread count it publishes is one. It is carved out of the same 192-vCPU host as the
    // seventh generation Intel compute optimized family, so its EBS figures are that host's
    // rows of "Amazon EBS optimized instance types" — the sizes below the `8xlarge` publish a
    // baseline they burst above, up to 10,000 Mbps and 40,000 IOPS, and the bandwidth is
    // dedicated from that size up, reaching 40,000 Mbps and 240,000 IOPS on the sizes that
    // hold the whole host — and its network figures are that host's published ones: up to
    // 12.5 Gigabit below the `8xlarge`, then the size's share of the host's 50. Its EBS
    // volumes are attached to EBS hardware of the type's own rather than out of the pool
    // shared with its interfaces, so every size reports the `dedicated` kind of limit, in the
    // steps "Instance volume limits" publishes for the family rather than with its size: 32
    // volumes up to the `12xlarge`, then 48, 64 and 88, and 128 on the size that holds the
    // whole host, while the bare metal size of the same width reports the 79 its host shares
    // between every device. Its published core counts are every count up to its own on a size
    // of eight cores or fewer, and its default ALONE on each wider size, which takes its cores
    // all at once — while the bare metal size, which IS the whole host, takes any count. The
    // number of ENA queues cannot be changed on its adapter and it takes no interface
    // attachment from a secondary network, so no private address at all is available on one;
    // ENA Express is offered from the `12xlarge` up and on the bare metal size, the sizes
    // under it carrying less than the family's dedicated network share, and the Elastic Fabric
    // Adapter on the `48xlarge` and on the bare metal size of the same width. The smallest
    // size takes two interfaces of four private addresses each rather than the count its step
    // of the size ladder publishes. The bare metal size is offered CloudWatch action based
    // recovery, reboot migration and a local PTP hardware clock, and boots the legacy BIOS
    // alone: UEFI reaches every x86 size built on the Nitro System EXCEPT a bare metal one,
    // which has no hypervisor to present it.
    PublishedInstanceTypeFacts::of("c7a.medium")
        .threads_per_core(1)
        .ebs(325, 2_500, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 12.5 Gigabit")
        // The share of the host's dedicated 50 Gigabit this size's vCPUs carry, which the `Up
        // to` of its column does not name: the host carries that figure across the 128 vCPUs of
        // the size that holds its whole share, so a size sustains 0.390625 Gigabit per vCPU and
        // the published column truncates it to three decimals.
        .network_bandwidth(0.39, GENOA_COMPUTE_BURST_GBPS)
        .interfaces(2)
        .ipv4_per_interface(4)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.large")
        .threads_per_core(1)
        .ebs(650, 3_600, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.781, GENOA_COMPUTE_BURST_GBPS)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.xlarge")
        .threads_per_core(1)
        .ebs(1_250, 6_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(1.562, GENOA_COMPUTE_BURST_GBPS)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.2xlarge")
        .threads_per_core(1)
        .ebs(2_500, 12_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(3.125, GENOA_COMPUTE_BURST_GBPS)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.4xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(5_000, 20_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(6.25, GENOA_COMPUTE_BURST_GBPS)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.8xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(10_000, 40_000, 10_000, 40_000)
        .dedicated_ebs_attachments(32)
        .network("12.5 Gigabit")
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(false)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.12xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(15_000, 60_000, 15_000, 60_000)
        .dedicated_ebs_attachments(32)
        .network("18.75 Gigabit")
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.16xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(20_000, 80_000, 20_000, 80_000)
        .dedicated_ebs_attachments(48)
        .network("25 Gigabit")
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.24xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(30_000, 120_000, 30_000, 120_000)
        .dedicated_ebs_attachments(64)
        .network("37.5 Gigabit")
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.32xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(40_000, 160_000, 40_000, 160_000)
        .dedicated_ebs_attachments(88)
        .network("50 Gigabit")
        .ena_queues(WIDEST_VIRTUALIZED_ENA_QUEUES)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.48xlarge")
        .threads_per_core(1)
        .cores_all_at_once()
        .ebs(40_000, 240_000, 40_000, 240_000)
        .dedicated_ebs_attachments(128)
        .network("50 Gigabit")
        .ena_queues(WIDEST_VIRTUALIZED_ENA_QUEUES)
        .efa(1)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    PublishedInstanceTypeFacts::of("c7a.metal-48xl")
        .threads_per_core(1)
        .ebs(40_000, 240_000, 40_000, 240_000)
        .dedicated_ebs_attachments(79)
        .network("50 Gigabit")
        .ena_queues(WIDEST_VIRTUALIZED_ENA_QUEUES)
        .efa(1)
        .processor("AMD", GENOA_SUSTAINED_GHZ)
        .ena_srd(true)
        .auto_recovery(true)
        .boot_modes(LEGACY_BIOS_BOOT_MODE)
        .host_features(true, true)
        .flexible_ena_queues(false)
        .secondary_network(false)
        .ipv4_per_secondary_interface(0),
    // R5a — memory optimized on a 1st generation AMD EPYC (7571) at a sustained 2.2 GHz, with
    // no local instance store. The family's EBS figures are its OWN rather than the R5
    // ladder's: the three sizes below the `4xlarge` publish a baseline they burst above, up to
    // that size's dedicated 2,880 Mbps and 16,000 IOPS, and from it the bandwidth is dedicated
    // per size up to 13,570 Mbps and 60,000 IOPS on the size that holds the whole host — well
    // under the figures the Intel ladder of the same generation reaches. Its EBS volumes come
    // out of the pool shared with its interfaces and publish 27 attachments at every size. The
    // family is NOT offered on a Dedicated Host, its hardware generation carries no local PTP
    // clock and does not migrate an instance on a user-initiated reboot, and the cores of an
    // EPYC are configured two at a time, so each size publishes the even core counts alone. Its
    // network figures are its own published ones rather than a share of the Intel host of the
    // same generation: the four narrowest sizes sustain the ladder's baseline and burst to
    // 10 Gigabit, the `8xlarge` sustains the figure published for it and bursts to that same
    // ceiling, and from the `12xlarge` up the figure is DEDICATED, so each of those sizes
    // reports it as the bandwidth it sustains and the bandwidth it reaches alike.
    // Each of its interfaces is given the eight ENA queues its adapter carries, whatever the
    // size.
    PublishedInstanceTypeFacts::of("r5a.large")
        .cores_in_steps_of(2)
        .ebs(650, 3_600, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(0.75, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.xlarge")
        .cores_in_steps_of(2)
        .ebs(1_085, 6_000, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(1.25, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.2xlarge")
        .cores_in_steps_of(2)
        .ebs(1_580, 8_333, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(2.5, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.4xlarge")
        .cores_in_steps_of(2)
        .ebs(2_880, 16_000, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(5.0, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.8xlarge")
        .cores_in_steps_of(2)
        .ebs(4_750, 20_000, 4_750, 20_000)
        .ebs_attachments(27)
        .network_bandwidth(7.5, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.12xlarge")
        .cores_in_steps_of(2)
        .ebs(6_780, 30_000, 6_780, 30_000)
        .ebs_attachments(27)
        .network_bandwidth(10.0, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.16xlarge")
        .cores_in_steps_of(2)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .ebs_attachments(27)
        .network_bandwidth(12.0, 12.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5a.24xlarge")
        .cores_in_steps_of(2)
        .ebs(13_570, 60_000, 13_570, 60_000)
        .ebs_attachments(27)
        .network_bandwidth(20.0, 20.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    // T3a — burstable performance on the same 1st generation AMD EPYC (7571) at a sustained
    // 2.2 GHz. Its EBS baseline doubles with the credits each size earns up to the `large` and
    // then stops, so the three largest sizes share one row, and every size bursts above that
    // baseline to the family's ceiling — 2,085 Mbps and 11,800 IOPS below the `large`, then
    // 2,780 Mbps and 15,700 IOPS. Its EBS volumes come out of the pool shared with its
    // interfaces and publish 27 attachments at every size, and its hardware carries no local
    // PTP clock. Its whole ladder shares one host's adapter, so every size publishes the same
    // network column and the same ceiling ([`T3A_ADAPTER_PEAK_GBPS`]) over its own step of the
    // published baseline ladder, which doubles from 32 Megabit at the `nano`. The cores of an
    // EPYC are configured two at a time. The `large` size takes 12 private addresses per
    // interface rather than the 10 its step of the size ladder publishes.
    PublishedInstanceTypeFacts::of("t3a.nano")
        .cores_in_steps_of(2)
        .ebs(43, 250, 2_085, 11_800)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(0.032, T3A_ADAPTER_PEAK_GBPS)
        .interfaces(2)
        .ipv4_per_interface(2)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.micro")
        .cores_in_steps_of(2)
        .ebs(87, 500, 2_085, 11_800)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(0.064, T3A_ADAPTER_PEAK_GBPS)
        .interfaces(2)
        .ipv4_per_interface(2)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.small")
        .cores_in_steps_of(2)
        .ebs(175, 1_000, 2_085, 11_800)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(0.128, T3A_ADAPTER_PEAK_GBPS)
        .ipv4_per_interface(4)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.medium")
        .cores_in_steps_of(2)
        .ebs(350, 2_000, 2_085, 11_800)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(0.256, T3A_ADAPTER_PEAK_GBPS)
        .ipv4_per_interface(6)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.large")
        .cores_in_steps_of(2)
        .ebs(695, 4_000, 2_780, 15_700)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(0.512, T3A_ADAPTER_PEAK_GBPS)
        .ipv4_per_interface(12)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.xlarge")
        .cores_in_steps_of(2)
        .ebs(695, 4_000, 2_780, 15_700)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(1.024, T3A_ADAPTER_PEAK_GBPS)
        .interfaces(4)
        .ipv4_per_interface(15)
        .processor("AMD", 2.2),
    PublishedInstanceTypeFacts::of("t3a.2xlarge")
        .cores_in_steps_of(2)
        .ebs(695, 4_000, 2_780, 15_700)
        .ebs_attachments(27)
        .network(T3A_NETWORK_PERFORMANCE)
        .network_bandwidth(2.048, T3A_ADAPTER_PEAK_GBPS)
        .interfaces(4)
        .ipv4_per_interface(15)
        .processor("AMD", 2.2),
    // R5ad — memory optimized on the same 1st generation AMD EPYC (7571) at a sustained
    // 2.2 GHz, with local NVMe devices. Its EBS figures are the R5a ladder's, the two families
    // sharing one hardware generation: the three sizes below the `4xlarge` publish a baseline
    // they burst above, up to that size's dedicated 2,880 Mbps and 16,000 IOPS, and from it the
    // bandwidth is dedicated per size up to 13,570 Mbps and 60,000 IOPS on the size that holds
    // the whole host. What the `d` adds is the local store, published per type as a count and a
    // size that follow no ratio — one device up to the `2xlarge`, two from the `4xlarge` and
    // four from the `16xlarge` — and it is counted against the attachment pool its EBS volumes
    // come out of, so the volume limit each size reports is what those devices leave. The
    // family is NOT offered on a Dedicated Host, its hardware generation carries no local PTP
    // clock and does not migrate an instance on a user-initiated reboot, and the cores of an
    // EPYC are configured two at a time.
    PublishedInstanceTypeFacts::of("r5ad.large")
        .cores_in_steps_of(2)
        .ebs(650, 3_600, 2_880, 16_000)
        .instance_store(1, 75)
        .network("Up to 10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.xlarge")
        .cores_in_steps_of(2)
        .ebs(1_085, 6_000, 2_880, 16_000)
        .instance_store(1, 150)
        .network("Up to 10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.2xlarge")
        .cores_in_steps_of(2)
        .ebs(1_580, 8_333, 2_880, 16_000)
        .instance_store(1, 300)
        .network("Up to 10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.4xlarge")
        .cores_in_steps_of(2)
        .ebs(2_880, 16_000, 2_880, 16_000)
        .instance_store(2, 300)
        .network("Up to 10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.8xlarge")
        .cores_in_steps_of(2)
        .ebs(4_750, 20_000, 4_750, 20_000)
        .instance_store(2, 600)
        .network("Up to 10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.12xlarge")
        .cores_in_steps_of(2)
        .ebs(6_780, 30_000, 6_780, 30_000)
        .instance_store(2, 900)
        .network("10 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.16xlarge")
        .cores_in_steps_of(2)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .instance_store(4, 600)
        .network("12 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("r5ad.24xlarge")
        .cores_in_steps_of(2)
        .ebs(13_570, 60_000, 13_570, 60_000)
        .instance_store(4, 900)
        .network("20 Gigabit")
        .processor("AMD", 2.2)
        .dedicated_hosts(false)
        .host_features(false, false),
    // M5a — general purpose on the same 1st generation AMD EPYC (7571) at a sustained 2.5 GHz,
    // with no local instance store. Its EBS figures are the family's own rows of "Amazon EBS
    // optimized instance types": the three sizes below the `4xlarge` publish a baseline they
    // burst above, up to that size's dedicated 2,880 Mbps and 16,000 IOPS, and from it the
    // bandwidth is dedicated per size up to 13,750 Mbps and 60,000 IOPS on the size that holds
    // the whole host — well under the figures the Intel ladder of the same generation reaches,
    // and with the baseline and the maximum EQUAL from the `4xlarge` up. Its EBS volumes come
    // out of the pool shared with its interfaces and publish 27 attachments at every size, and
    // its published network figures are the family's own: the five sizes below the `12xlarge`
    // sustain the ladder's baseline and burst to 10 Gigabit, and from the `12xlarge` up the
    // figure is DEDICATED, so each of those sizes reports it as the bandwidth it sustains and
    // the bandwidth it reaches alike. Each of its interfaces is given the eight ENA queues its
    // adapter carries, whatever the size. The family is NOT offered on a Dedicated Host.
    // The cores of an EPYC are configured two at a time, so the published core counts of a size
    // are the even ones — from two up to the `4xlarge`, then from the quarter of its cores each
    // wider size publishes as its smallest configuration (four at the `8xlarge`, eight at the
    // `16xlarge`) — except the `12xlarge`, which publishes the multiples of that quarter alone,
    // and the size that holds the whole host, which publishes the counts its four compute
    // complexes are offered in. The `xlarge`, with two cores, publishes the one count two.
    PublishedInstanceTypeFacts::of("m5a.large")
        .cores_in_steps_of(2)
        .ebs(650, 3_600, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(0.75, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.xlarge")
        .cores_in_steps_of(2)
        .ebs(1_085, 6_000, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(1.25, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.2xlarge")
        .cores_in_steps_of(2)
        .ebs(1_580, 8_333, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(2.5, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.4xlarge")
        .cores_in_steps_of(2)
        .ebs(2_880, 16_000, 2_880, 16_000)
        .ebs_attachments(27)
        .network_bandwidth(5.0, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.8xlarge")
        .cores_in_steps_of(2)
        .cores_from(4)
        .ebs(4_750, 20_000, 4_750, 20_000)
        .ebs_attachments(27)
        .network_bandwidth(7.5, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.12xlarge")
        .cores_in_steps_of(6)
        .ebs(6_780, 30_000, 6_780, 30_000)
        .ebs_attachments(27)
        .network_bandwidth(10.0, 10.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.16xlarge")
        .cores_in_steps_of(2)
        .cores_from(8)
        .ebs(9_500, 40_000, 9_500, 40_000)
        .ebs_attachments(27)
        .network_bandwidth(12.0, 12.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    PublishedInstanceTypeFacts::of("m5a.24xlarge")
        // The size that holds the whole host publishes the core counts its four compute
        // complexes are offered in rather than every even count: one complex's cores, the
        // halfway configuration above it, two complexes, three and all four.
        .valid_cores(&[12, 18, 24, 36, 48])
        .ebs(13_750, 60_000, 13_750, 60_000)
        .ebs_attachments(27)
        .network_bandwidth(20.0, 20.0)
        .ena_queues(FIRST_EPYC_ENA_QUEUES_PER_INTERFACE)
        .processor("AMD", 2.5)
        .dedicated_hosts(false),
    // M6a — general purpose on a 3rd generation AMD EPYC (7R13, Milan) at a sustained 3.6 GHz,
    // with no local instance store, on the same host as the compute optimized family of the
    // same generation: a 50 Gigabit, 192 vCPU host whose EBS rows the two families share. Those
    // rows are the family's own of "Amazon EBS optimized instance types": the four sizes below
    // the `8xlarge` publish a baseline they burst above, up to 10,000 Mbps and 40,000 IOPS, and
    // the bandwidth is dedicated from that size up, reaching 40,000 Mbps on the `32xlarge` —
    // where the host's EBS hardware is already at its figure, so the wider sizes publish it
    // too — while the IOPS keep growing to the 240,000 of the sizes that hold the whole host.
    // The network column is the published one: a quarter of the host bursting to 12.5 Gigabit
    // below the `8xlarge`, then the size's own share of the 50. Its volumes come out of the
    // pool shared with its interfaces, so every virtualized size leaves the limit the
    // derivation above counts, while the bare metal size carries the 31 EBS volumes "Instance
    // volume limits" publishes for a bare metal instance. ENA Express is offered from the
    // `12xlarge` up — the sizes under it carry less dedicated network bandwidth than its
    // transport needs — and on the bare metal size; the Elastic Fabric Adapter only on the
    // largest virtualized size and that bare metal one, which hold the whole host's network
    // share. The published core counts of a size up to the `4xlarge` are every one up to its
    // own, the `8xlarge` publishes the even ones from four, and each size from the `12xlarge`
    // up takes its cores ALL at once — so the one count it publishes is its default — while the
    // size that holds the whole host takes any count.
    // That bare metal size boots the legacy BIOS alone — UEFI reaches every x86 size built on
    // the Nitro System except a bare metal one, which has no hypervisor to present it — is
    // offered CloudWatch action based recovery, which the hypervisor-backed rule would deny it,
    // and is migrated to another host on a user-initiated reboot, the move being the HOST's to
    // make rather than the hypervisor's it has none of.
    PublishedInstanceTypeFacts::of("m6a.large")
        .ebs(650, 3_600, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("m6a.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("m6a.2xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("m6a.4xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("m6a.8xlarge")
        .cores_in_steps_of(2)
        .cores_from(4)
        .ebs(10_000, 40_000, 10_000, 40_000)
        .network("12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("m6a.12xlarge")
        .cores_all_at_once()
        .ebs(15_000, 60_000, 15_000, 60_000)
        .network("18.75 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("m6a.16xlarge")
        .cores_all_at_once()
        .ebs(20_000, 80_000, 20_000, 80_000)
        .network("25 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("m6a.24xlarge")
        .cores_all_at_once()
        .ebs(30_000, 120_000, 30_000, 120_000)
        .network("37.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("m6a.32xlarge")
        .cores_all_at_once()
        .ebs(40_000, 160_000, 40_000, 160_000)
        .network("50 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("m6a.48xlarge")
        .cores_all_at_once()
        .ebs(40_000, 240_000, 40_000, 240_000)
        .network("50 Gigabit")
        .efa(1)
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("m6a.metal")
        .ebs(40_000, 240_000, 40_000, 240_000)
        .ebs_attachments(31)
        .network("50 Gigabit")
        .efa(1)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(true)
        .auto_recovery(true)
        .host_features(true, false)
        .boot_modes(LEGACY_BIOS_BOOT_MODE),
    // C6a — compute optimized on the same 3rd generation AMD EPYC (7R13, Milan) host as the
    // general purpose family above, at the same sustained 3.6 GHz and with no local instance
    // store. Its EBS figures are its own rows of "Amazon EBS optimized instance types": the four
    // sizes below the `8xlarge` publish a baseline they burst above, up to 10,000 Mbps and
    // 40,000 IOPS, and the bandwidth is dedicated from that size up, reaching 40,000 Mbps on the
    // `32xlarge` and 240,000 IOPS on the sizes that hold the whole host.
    //
    // The network figures are the family's published ladder, carried as the pair each row
    // SUSTAINS and can reach: a size below the host's dedicated share sustains its own published
    // figure — a share of the 50 Gigabit host counted off its vCPUs rather than off the widest
    // size — and bursts to the one ceiling its column names, while a size whose column names a
    // sustained figure carries that figure both ways, which the column alone already fixes. Its
    // volumes come out of the attachment pool shared with its interfaces, so the virtualized
    // sizes leave the limit the derivation counts; the bare metal size takes the 31 EBS volumes
    // "Instance volume limits" publishes for a bare metal instance and IS offered CloudWatch
    // action based recovery, which the hypervisor-backed rule would deny it. The Elastic Fabric
    // Adapter is offered on the largest virtualized size and the bare metal one alone, and ENA
    // Express from the `12xlarge` up and on the bare metal size — the sizes under it carry less
    // dedicated network bandwidth than the Scalable Reliable Datagram transport needs.
    //
    // Hibernation is the published prerequisites' own answer at every size: the family is one
    // they name, so each virtualized size whose memory is under their ceiling is offered it and
    // each size above that ceiling is not, which is what the derivation already counts. The bare
    // metal size is offered reboot migration, the move being the HOST's to make, and boots the
    // legacy BIOS alone: UEFI reaches every x86 size built on the Nitro System EXCEPT a bare
    // metal one, which has no hypervisor to present it.
    //
    // The core counts a size can be configured with are published per size rather than along one
    // ladder: the `8xlarge` publishes the even counts from four up to its own sixteen, as the
    // general purpose family's size of that width does; the `16xlarge` and the `32xlarge`
    // publish a list no step describes — a quarter of ONE of their two processors' cores up to
    // all of them, in eighths of that processor's own count, and then every core of both — so
    // each of those rows carries its list whole; and the `12xlarge`, the `24xlarge` and the
    // `48xlarge` take their cores ALL at once, so the one count each of them publishes is its
    // default, which is what the general purpose family publishes from that width up too. The
    // four narrowest sizes and the bare metal one take any count, which the derivation gives.
    PublishedInstanceTypeFacts::of("c6a.large")
        .ebs(650, 3_600, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(0.781, MILAN_COMPUTE_BURST_GBPS)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("c6a.xlarge")
        .ebs(1_250, 6_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(1.562, MILAN_COMPUTE_BURST_GBPS)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("c6a.2xlarge")
        .ebs(2_500, 12_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(3.125, MILAN_COMPUTE_BURST_GBPS)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("c6a.4xlarge")
        .ebs(5_000, 20_000, 10_000, 40_000)
        .network("Up to 12.5 Gigabit")
        .network_bandwidth(6.25, MILAN_COMPUTE_BURST_GBPS)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("c6a.8xlarge")
        .cores_in_steps_of(2)
        .cores_from(4)
        .ebs(10_000, 40_000, 10_000, 40_000)
        .network("12.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(false),
    PublishedInstanceTypeFacts::of("c6a.12xlarge")
        .cores_all_at_once()
        .ebs(15_000, 60_000, 15_000, 60_000)
        .network("18.75 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6a.16xlarge")
        .valid_cores(&[4, 6, 8, 10, 12, 14, 16, 32])
        .ebs(20_000, 80_000, 20_000, 80_000)
        .network("25 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6a.24xlarge")
        .cores_all_at_once()
        .ebs(30_000, 120_000, 30_000, 120_000)
        .network("37.5 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6a.32xlarge")
        .valid_cores(&[8, 12, 16, 20, 24, 28, 32, 64])
        .ebs(40_000, 160_000, 40_000, 160_000)
        .network("50 Gigabit")
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6a.48xlarge")
        .cores_all_at_once()
        .ebs(40_000, 240_000, 40_000, 240_000)
        .network("50 Gigabit")
        .efa(1)
        .processor("AMD", MILAN_SUSTAINED_GHZ),
    PublishedInstanceTypeFacts::of("c6a.metal")
        .ebs(40_000, 240_000, 40_000, 240_000)
        .ebs_attachments(31)
        .network("50 Gigabit")
        .efa(1)
        .processor("AMD", MILAN_SUSTAINED_GHZ)
        .ena_srd(true)
        .auto_recovery(true)
        .host_features(true, false)
        .boot_modes(LEGACY_BIOS_BOOT_MODE),
];

/// The Gigabit a size of the 3rd generation AMD EPYC compute optimized family below its host's
/// dedicated share can REACH: the one ceiling the `Up to` of every such size's published
/// column names, whatever share of the host that size sustains under it.
const MILAN_COMPUTE_BURST_GBPS: f64 = 12.5;

/// The ENA queues each interface of an instance on the 1st generation AMD EPYC host is given
/// by default (`NetworkCardInfo$DefaultEnaQueueCountPerInterface`): the queue count of the
/// adapter that host's network card carries, which every size built on it publishes whatever
/// its vCPUs.
const FIRST_EPYC_ENA_QUEUES_PER_INTERFACE: i32 = 8;

/// The Gigabit a size of the 4th generation AMD EPYC compute optimized family below its host's
/// dedicated share can REACH, on the same terms as [`MILAN_COMPUTE_BURST_GBPS`]: the one
/// ceiling the `Up to` of every such size's published column names.
const GENOA_COMPUTE_BURST_GBPS: f64 = 12.5;

/// "The network performance" every size of the AMD burstable family publishes: the sizes share
/// one host's adapter, so the column reads the same at every step of the ladder.
const T3A_NETWORK_PERFORMANCE: &str = "Up to 5 Gigabit";

/// The Gigabit that adapter carries, which is the figure every size of that family can reach:
/// the one ceiling behind the `Up to` of the column above.
const T3A_ADAPTER_PEAK_GBPS: f64 = 5.0;

/// The sustained frequency, in GHz, of the 3rd generation AMD EPYC host: the all-core turbo
/// its specification page publishes, which is what `ProcessorInfo$SustainedClockSpeedInGhz`
/// reports for every size built on it.
const MILAN_SUSTAINED_GHZ: f64 = 3.6;

/// The sustained frequency, in GHz, of the 4th generation AMD EPYC host, on the same terms as
/// [`MILAN_SUSTAINED_GHZ`]: the all-core turbo its specification page publishes.
const GENOA_SUSTAINED_GHZ: f64 = 3.7;
