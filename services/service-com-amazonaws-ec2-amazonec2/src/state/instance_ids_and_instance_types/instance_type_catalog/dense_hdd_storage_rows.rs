// SPDX-License-Identifier: CC0-1.0

//! The published rows of the dense HDD storage optimized families, read through
//! [`super::published_instance_type_facts`] like every other row of the catalog.
//!
//! A dense storage instance's local devices are the whole point of the family, and their
//! geometry is a fact AWS publishes per type: how many magnetic disks the type carries and how
//! big each one is. No function of the size multiplier yields it — the families here carry
//! disks of DIFFERENT sizes, two or three of them at their smallest size and twenty-four at their
//! largest — and the EBS volume limit follows from that device count, the devices and the
//! volumes sharing one attachment total. The same holds for the four EBS figures, the network
//! performance words and, on the older family, whether it is the latest generation of its
//! family at all and whether it has an EBS-optimized mode.
//!
//! The figures come from each family's own specification ("Storage optimized instances": the
//! instance store devices, the network performance and the processor), the
//! "Amazon EBS optimized instance types" table (the EBS figures), "Instance volume limits"
//! (the attachment total of the pre-Nitro family, the Nitro one's following from its devices),
//! the "Previous generation instances" page and the published list of the types offered
//! enhanced networking with ENA, which names neither family.
//!
//! The NETWORK figures are published per type too: the bandwidth each size sustains and the
//! ceiling it reaches, the column its network CARD publishes — the card being the host's own
//! hardware, whose ceiling it names whatever share of it the size is given, which is why it is
//! not the words the instance's own column reads — and the ENA queues one interface is given by
//! default, which is a count of that card's adapter: the pre-Nitro family's one figure, and on
//! the Nitro hosts of this generation a published ladder that climbs with the size up to the
//! queues of the whole adapter. The Nitro families' interfaces and the addresses they carry are
//! their own as well: a dense storage host spends its attachment slots on local devices, so the
//! size that holds a whole host publishes FEWER interfaces than its narrow ones. Their cores sit
//! on the two processor sockets of that host and are taken one per socket, so the core counts
//! they publish are multiples of two.

use super::*;

/// The `EbsOptimizedSupport` of a type that is EBS-optimized whenever it is launched, which is
/// what the "EBS optimized" column of a dense storage family's row publishes: the mode is on
/// by default rather than being an option of the launch.
const EBS_OPTIMIZED_BY_DEFAULT: &str = "default";

/// The published "Network performance" column of ONE network card of a D2 instance: the
/// family's host carries a 10 Gigabit card, which is the ceiling every size's card reaches
/// whatever share of it that size is given — and what a card publishes, the instance's own
/// column naming the words (`Moderate`, `High`) the published table writes for the narrower
/// sizes rather than a figure.
const DENSE_HDD_PREVIOUS_GENERATION_CARD_PERFORMANCE: &str = "Up to 10 Gigabit";

/// The same for a D3 instance, whose host carries a 25 Gigabit card.
const DENSE_HDD_CARD_PERFORMANCE: &str = "Up to 25 Gigabit";

/// The ENA queues each interface of a dense HDD storage instance is given by default
/// (`NetworkCardInfo$DefaultEnaQueueCountPerInterface`): the published count of the adapter
/// these families' hosts carry, which every size of them publishes whatever its vCPUs — and
/// which the older family publishes as much as the newer one, the count being the card's and not
/// the guest driver's.
const DENSE_HDD_ENA_QUEUES_PER_INTERFACE: i32 = 8;

/// The queues one interface of a NARROW size on the Nitro hosts of this hardware generation is
/// given by default: the count the published queue ladder of that adapter carries for a size of
/// up to four vCPUs.
const CASCADE_LAKE_NARROW_ENA_QUEUES: i32 = 8;

/// The count it carries for a size of eight vCPUs, one step up that ladder.
const CASCADE_LAKE_MIDDLE_ENA_QUEUES: i32 = 16;

/// And the count every size of sixteen vCPUs and above is given, which is where the ladder
/// stops: the queues of the whole adapter, handed out whatever the vCPUs beyond that.
const CASCADE_LAKE_WIDE_ENA_QUEUES: i32 = 32;

/// The step the published core counts of a dense HDD storage type on the Nitro System go up in:
/// its cores sit on the TWO processor sockets of its host and are taken one per socket, so the
/// counts it publishes are multiples of two rather than every count up to its default.
const DENSE_HDD_CORE_SOCKETS: i32 = 2;

/// The private IPv4 addresses one interface of a dense HDD storage instance on the Nitro System
/// takes (`NetworkInfo$Ipv4AddressesPerInterface`): the published "IP addresses per network
/// interface per instance type" table carries a figure per ROW of these families, climbing with
/// the share of the host the size holds — and the two families' rows differ at the same size, the
/// network optimized one spending more of its host's attachment slots on local devices.
///
/// The narrowest row of both families.
const DENSE_HDD_NARROWEST_IPV4_PER_INTERFACE: i32 = 3;

/// The two-`large` rows of both families.
const DENSE_HDD_NARROW_IPV4_PER_INTERFACE: i32 = 5;

/// The four-`large` rows of both families.
const DENSE_HDD_MIDDLE_IPV4_PER_INTERFACE: i32 = 10;

/// The six-`large` row of the network optimized family.
const DENSE_HDD_NETWORK_OPTIMIZED_WIDE_IPV4_PER_INTERFACE: i32 = 15;

/// Its eight-`large` row, one step further up that family's ladder.
const DENSE_HDD_NETWORK_OPTIMIZED_WIDER_IPV4_PER_INTERFACE: i32 = 20;

/// The row of the plain family's size that holds its whole host.
const DENSE_HDD_WHOLE_HOST_IPV4_PER_INTERFACE: i32 = 20;

/// And the row of the network optimized family's size that holds its own.
const DENSE_HDD_NETWORK_OPTIMIZED_WHOLE_HOST_IPV4_PER_INTERFACE: i32 = 30;

/// The network interfaces the WIDE sizes of the D3 family can have attached: a dense storage
/// host spends its attachment slots on local devices, so its widest sizes publish FEWER
/// interfaces than the narrower ones rather than more.
const DENSE_HDD_WIDE_NETWORK_INTERFACES: i32 = 3;

/// The interfaces its four-`large` row publishes, one above that: the devices of that size have
/// not yet taken the slot the widest one spends on them.
const DENSE_HDD_MIDDLE_NETWORK_INTERFACES: i32 = 4;

/// The published hardware facts of the dense HDD storage families' instance types, one row per
/// type.
pub(super) static DENSE_HDD_STORAGE_INSTANCE_TYPE_FACTS: &[PublishedInstanceTypeFacts] = &[
    // D2 — dense HDD storage of a PREVIOUS generation, Intel Xeon E5-2676 v3 (Haswell) at a
    // sustained 2.4 GHz on the Xen hypervisor, EBS-optimized by DEFAULT with one fixed
    // bandwidth and one fixed IOPS figure per size (a pre-Nitro type has no baseline it bursts
    // above). Its magnetic disks are 2,048 GB each — three at the `xlarge` and twice as many
    // at each step of the ladder — and its EBS volumes share 40 attachments with those disks
    // and its interfaces. Its AMIs may be backed by the local store as well as by an EBS
    // volume, the family predates the Elastic Network Adapter, its memory is the published
    // 30.5 GiB per four vCPUs (not a whole number of GiB at any size), Amazon EBS encryption
    // IS offered on it, Dedicated Hosts are, and it carries no local PTP hardware clock. An
    // instance of it is NOT migrated to another host on a user-initiated reboot: reboot
    // migration is published per instance type and this hypervisor generation is not offered
    // it. The largest size carries 36 vCPUs
    // rather than the 32 its step of the ladder would give, on two processor sockets, so its
    // cores are configured two at a time.
    PublishedInstanceTypeFacts::of("d2.xlarge")
        .previous_generation()
        .memory_mib(31_232)
        .ebs_optimized(EBS_OPTIMIZED_BY_DEFAULT)
        .ebs(750, 6_000, 750, 6_000)
        .shared_ebs_attachments(40)
        .instance_store(3, 2_048)
        .network("Moderate")
        .network_bandwidth(1.25, 2.8)
        .network_card(DENSE_HDD_PREVIOUS_GENERATION_CARD_PERFORMANCE)
        .ena_queues(DENSE_HDD_ENA_QUEUES_PER_INTERFACE)
        .ena(ENA_UNSUPPORTED)
        .ebs_encryption(true)
        .root_devices(EBS_AND_INSTANCE_STORE_ROOT_DEVICES)
        .processor("Intel", 2.4)
        .dedicated_hosts(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d2.2xlarge")
        .previous_generation()
        .memory_mib(62_464)
        .ebs_optimized(EBS_OPTIMIZED_BY_DEFAULT)
        .ebs(1_000, 8_000, 1_000, 8_000)
        .shared_ebs_attachments(40)
        .instance_store(6, 2_048)
        .network("High")
        .network_bandwidth(2.5, 10.0)
        .network_card(DENSE_HDD_PREVIOUS_GENERATION_CARD_PERFORMANCE)
        .ena_queues(DENSE_HDD_ENA_QUEUES_PER_INTERFACE)
        .ena(ENA_UNSUPPORTED)
        .ebs_encryption(true)
        .root_devices(EBS_AND_INSTANCE_STORE_ROOT_DEVICES)
        .processor("Intel", 2.4)
        .dedicated_hosts(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d2.4xlarge")
        .previous_generation()
        .memory_mib(124_928)
        .ebs_optimized(EBS_OPTIMIZED_BY_DEFAULT)
        .ebs(2_000, 16_000, 2_000, 16_000)
        .shared_ebs_attachments(40)
        .instance_store(12, 2_048)
        .network("High")
        .network_bandwidth(5.0, 10.0)
        .network_card(DENSE_HDD_PREVIOUS_GENERATION_CARD_PERFORMANCE)
        .ena_queues(DENSE_HDD_ENA_QUEUES_PER_INTERFACE)
        .ena(ENA_UNSUPPORTED)
        .ebs_encryption(true)
        .root_devices(EBS_AND_INSTANCE_STORE_ROOT_DEVICES)
        .processor("Intel", 2.4)
        .dedicated_hosts(true)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d2.8xlarge")
        .previous_generation()
        .memory_mib(249_856)
        .vcpus(36)
        .cores_in_steps_of(2)
        .ebs_optimized(EBS_OPTIMIZED_BY_DEFAULT)
        .ebs(4_000, 32_000, 4_000, 32_000)
        .shared_ebs_attachments(40)
        .instance_store(24, 2_048)
        .network("10 Gigabit")
        .network_bandwidth(10.0, 10.0)
        .network_card(DENSE_HDD_PREVIOUS_GENERATION_CARD_PERFORMANCE)
        .ena_queues(DENSE_HDD_ENA_QUEUES_PER_INTERFACE)
        .ena(ENA_UNSUPPORTED)
        .ebs_encryption(true)
        .root_devices(EBS_AND_INSTANCE_STORE_ROOT_DEVICES)
        .processor("Intel", 2.4)
        .dedicated_hosts(true)
        .host_features(false, false),
    // D3 — dense HDD storage on the Nitro System, Intel Xeon Platinum 8259CL (Cascade Lake) at
    // a sustained 3.1 GHz. Its magnetic disks are 1,980 GB each, three at the `xlarge` and
    // doubling with each step of the ladder, and its EBS volumes come out of the shared
    // attachment pool those disks are counted against — which is why the largest size, with
    // twenty-four of them, publishes only a handful of volumes. The EBS figures are the
    // family's own: a baseline per size that bursts up to the figure the size holding the whole
    // host carries. The family is NOT offered on a Dedicated Host.
    PublishedInstanceTypeFacts::of("d3.xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(850, 5_000, DENSE_HDD_BURST_MBPS, DENSE_HDD_BURST_IOPS)
        .instance_store(3, 1_980)
        .network("Up to 15 Gigabit")
        .network_bandwidth(3.125, 15.0)
        .network_card(DENSE_HDD_CARD_PERFORMANCE)
        .ena_queues(CASCADE_LAKE_NARROW_ENA_QUEUES)
        .ipv4_per_interface(DENSE_HDD_NARROWEST_IPV4_PER_INTERFACE)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3.2xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(1_700, 10_000, DENSE_HDD_BURST_MBPS, DENSE_HDD_BURST_IOPS)
        .instance_store(6, 1_980)
        .network("Up to 15 Gigabit")
        .network_bandwidth(6.25, 15.0)
        .network_card(DENSE_HDD_CARD_PERFORMANCE)
        .ena_queues(CASCADE_LAKE_MIDDLE_ENA_QUEUES)
        .ipv4_per_interface(DENSE_HDD_NARROW_IPV4_PER_INTERFACE)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3.4xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(
            DENSE_HDD_BURST_MBPS,
            DENSE_HDD_BURST_IOPS,
            DENSE_HDD_BURST_MBPS,
            DENSE_HDD_BURST_IOPS,
        )
        .instance_store(12, 1_980)
        .network("Up to 15 Gigabit")
        .network_bandwidth(12.5, 25.0)
        .network_card(DENSE_HDD_CARD_PERFORMANCE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .interfaces(DENSE_HDD_MIDDLE_NETWORK_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_MIDDLE_IPV4_PER_INTERFACE)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3.8xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(5_000, 30_000, 5_000, 30_000)
        .instance_store(24, 1_980)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .network_card(DENSE_HDD_CARD_PERFORMANCE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .interfaces(DENSE_HDD_WIDE_NETWORK_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_WHOLE_HOST_IPV4_PER_INTERFACE)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    // D3en — the dense HDD storage family of the same hardware generation built for the NETWORK:
    // the `n` capability letter is "network and EBS optimized" (the naming conventions), so its
    // host carries 75 Gigabit rather than 25, and each size holds the dedicated share of it its
    // vCPUs come to from the `4xlarge` up while the two narrower sizes burst to the 25 Gigabit
    // their rows name. Its magnetic devices are 14 TB each (13,980 GB as the catalog counts
    // them), twice as many at each step of the ladder, and they take most of the shared
    // attachment pool, which is why the EBS volume limit falls with the size: the derivation
    // already counts that pool, so these rows leave it unset. The size that holds the whole host
    // spends those slots on twenty-four devices, so it publishes the same handful of interfaces
    // the other family's widest size does, where every narrower size publishes four. Dedicated
    // Hosts are not offered on the family, and neither reboot migration nor a PTP hardware clock
    // is.
    PublishedInstanceTypeFacts::of("d3en.xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(850, 5_000, DENSE_HDD_BURST_MBPS, DENSE_HDD_BURST_IOPS)
        .instance_store(2, 13_980)
        .network("Up to 25 Gigabit")
        .network_bandwidth(6.25, 25.0)
        .interfaces(DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_NARROWEST_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_NARROW_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3en.2xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(1_700, 10_000, DENSE_HDD_BURST_MBPS, DENSE_HDD_BURST_IOPS)
        .instance_store(4, 13_980)
        .network("Up to 25 Gigabit")
        .network_bandwidth(12.5, 25.0)
        .interfaces(DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_NARROW_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_NARROW_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3en.4xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(
            DENSE_HDD_BURST_MBPS,
            DENSE_HDD_BURST_IOPS,
            DENSE_HDD_BURST_MBPS,
            DENSE_HDD_BURST_IOPS,
        )
        .instance_store(8, 13_980)
        .network("25 Gigabit")
        .network_bandwidth(25.0, 25.0)
        .interfaces(DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_MIDDLE_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3en.6xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(4_000, 25_000, 4_000, 25_000)
        .instance_store(12, 13_980)
        .network("40 Gigabit")
        .network_bandwidth(40.0, 40.0)
        .interfaces(DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_NETWORK_OPTIMIZED_WIDE_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3en.8xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(5_000, 30_000, 5_000, 30_000)
        .instance_store(16, 13_980)
        .network("50 Gigabit")
        .network_bandwidth(50.0, 50.0)
        .interfaces(DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_NETWORK_OPTIMIZED_WIDER_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
    PublishedInstanceTypeFacts::of("d3en.12xlarge")
        .cores_in_steps_of(DENSE_HDD_CORE_SOCKETS)
        .ebs(7_000, 40_000, 7_000, 40_000)
        .instance_store(24, 13_980)
        .network("75 Gigabit")
        .network_bandwidth(75.0, 75.0)
        .interfaces(DENSE_HDD_WIDE_NETWORK_INTERFACES)
        .ipv4_per_interface(DENSE_HDD_NETWORK_OPTIMIZED_WHOLE_HOST_IPV4_PER_INTERFACE)
        .ena_queues(CASCADE_LAKE_WIDE_ENA_QUEUES)
        .processor("Intel", 3.1)
        .dedicated_hosts(false)
        .host_features(false, false),
];

/// The EBS bandwidth, in Mbps, a dense HDD storage size below its family's dedicated share can
/// REACH: the sustained figure of the first size whose share passes it, which both families of
/// this hardware generation publish as the ceiling of their narrower rows.
const DENSE_HDD_BURST_MBPS: i32 = 2_800;

/// And the I/O operations per second those sizes can reach, on the same terms.
const DENSE_HDD_BURST_IOPS: i32 = 15_000;

/// The network interfaces a size of the network optimized dense HDD family can have attached,
/// where its local devices have not yet taken the slots the widest size spends on them.
const DENSE_HDD_NETWORK_OPTIMIZED_INTERFACES: i32 = 4;
