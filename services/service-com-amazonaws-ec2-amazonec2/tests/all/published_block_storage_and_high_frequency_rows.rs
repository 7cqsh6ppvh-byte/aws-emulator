// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the families whose published rows this suite covers:
//! the block storage optimized AWS Graviton4 compute family, the two dense HDD storage families
//! on the Nitro System and the high frequency memory optimized family.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness.
//!
//! The rules under test:
//!
//! 1. The network figures a type reports — the instance's own "Network performance" column, the
//!    column of ONE of its cards and that card's baseline and peak bandwidth in Gbps — are the
//!    figures published for THAT instance type: the share of its family's host it holds and the
//!    ceiling its row names above that share, rather than a share of one bandwidth every family
//!    is read through.
//! 2. A card reports the ENA queue figures of the adapter it carries: the queues one interface
//!    is given by default, and — where the type's row publishes them — the queues the whole card
//!    holds, the most one interface may be given and the interfaces it takes beyond the ones the
//!    type publishes.
//! 3. A card of a type offered an Elastic Fabric Adapter lists BOTH forms of it beside the
//!    ordinary interface, and a card of a type offered none lists the ordinary one alone.
//! 4. The vCPU, memory, processor and EBS figures of these types are published per type too: the
//!    core counts a dense HDD storage type offers climb in twos, the high frequency family
//!    carries its own memory ratio and clock speed, and the four EBS figures of a row are the
//!    ones AWS publishes for it, in both of the units they are reported in.
//! 5. As an invariant over every row: no type sustains more bandwidth than it reaches, no
//!    interface is given more queues by default than its published ceiling, and two families at
//!    ONE size disagree about every one of these figures — so none of them can be a function of
//!    the size multiplier in the name.

use super::ec2_query::{
    self, assert_published_ebs, described_instance_type, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
};

/// The Region the catalog is read for.
const REGION: &str = "us-west-2";

/// The member path of one member of the type's first network card.
fn card_path(member: &'static str) -> Vec<&'static str> {
    vec!["networkInfo", "networkCards", "item", member]
}

/// What one published row says about the network of its instance type.
struct NetworkRow {
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkInfo$NetworkPerformance` — the column published for the INSTANCE.
    performance: &'static str,
    /// `NetworkCardInfo$NetworkPerformance` — the column published for one of its CARDS.
    card_performance: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps` of that card.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    default_queues: &'static str,
    /// `NetworkCardInfo$MaximumEnaQueueCount` and `$MaximumEnaQueueCountPerInterface`, absent
    /// for a card whose row publishes no queue ceilings of its own.
    queues_held: Option<&'static str>,
    queues_per_interface: Option<&'static str>,
    /// `NetworkCardInfo$AdditionalFlexibleNetworkInterfaces`, absent on the same terms.
    additional_interfaces: Option<&'static str>,
    /// The interfaces ONE card of the type takes, as that card reports them.
    interfaces_per_card: &'static str,
    /// Whether the type is offered an Elastic Fabric Adapter, which is what decides the
    /// interface types its cards take.
    efa: bool,
}

/// The rows every network assertion below reads.
///
/// They differ along what the rules generalise over: the family (a block storage optimized
/// Graviton4 compute one whose host carries 400 Gigabit, the two dense HDD storage families of
/// one Cascade Lake generation — one of them built for the network — and a high frequency memory
/// optimized family), the place of the size on its ladder (the narrowest size, one that bursts
/// above what it sustains, the first size with a dedicated share, one whose published column is
/// above that share, the size that holds a whole host and a size that holds one on TWO network
/// cards), whether the type is offered an adapter, and whether its row publishes queue ceilings
/// at all.
const NETWORK_ROWS: [NetworkRow; 14] = [
    NetworkRow {
        case: "the narrowest size of the block storage optimized Graviton4 family",
        instance_type: "c8gb.medium",
        performance: "Up to 16.66 Gigabit",
        card_performance: "Up to 16.67 Gigabit",
        baseline_gbps: 2.083,
        peak_gbps: 16.666,
        default_queues: "1",
        queues_held: Some("2"),
        queues_per_interface: Some("1"),
        additional_interfaces: Some("0"),
        interfaces_per_card: "2",
        efa: false,
    },
    NetworkRow {
        case: "a size of that family a step up its burst ladder",
        instance_type: "c8gb.2xlarge",
        performance: "Up to 33.33 Gigabit",
        card_performance: "Up to 33.33 Gigabit",
        baseline_gbps: 16.666,
        peak_gbps: 33.333,
        default_queues: "8",
        queues_held: Some("32"),
        queues_per_interface: Some("8"),
        additional_interfaces: Some("0"),
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "the first size of that family with a dedicated share",
        instance_type: "c8gb.4xlarge",
        performance: "33.33 Gigabit",
        card_performance: "33.33 Gigabit",
        baseline_gbps: 33.333,
        peak_gbps: 33.333,
        default_queues: "8",
        queues_held: Some("64"),
        queues_per_interface: Some("16"),
        additional_interfaces: Some("0"),
        interfaces_per_card: "8",
        efa: false,
    },
    NetworkRow {
        case: "the size of that family whose published row the corpus records",
        instance_type: "c8gb.16xlarge",
        performance: "133.33 Gigabit",
        card_performance: "133.33 Gigabit",
        baseline_gbps: 133.333,
        peak_gbps: 133.333,
        default_queues: "16",
        queues_held: Some("256"),
        queues_per_interface: Some("64"),
        additional_interfaces: Some("0"),
        interfaces_per_card: "16",
        efa: true,
    },
    NetworkRow {
        case: "the size of that family that holds a whole host on two network cards",
        instance_type: "c8gb.48xlarge",
        performance: "400 Gigabit",
        card_performance: "200 Gigabit",
        baseline_gbps: 200.0,
        peak_gbps: 200.0,
        default_queues: "32",
        queues_held: Some("384"),
        queues_per_interface: Some("128"),
        additional_interfaces: Some("0"),
        interfaces_per_card: "12",
        efa: true,
    },
    NetworkRow {
        case: "the narrowest dense HDD storage size on the Nitro System",
        instance_type: "d3.xlarge",
        performance: "Up to 15 Gigabit",
        card_performance: "Up to 25 Gigabit",
        baseline_gbps: 3.125,
        peak_gbps: 15.0,
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "a middle dense HDD storage size, whose EBS share is dedicated",
        instance_type: "d3.4xlarge",
        performance: "Up to 15 Gigabit",
        card_performance: "Up to 25 Gigabit",
        baseline_gbps: 12.5,
        peak_gbps: 25.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "the dense HDD storage size that holds a whole Nitro host",
        instance_type: "d3.8xlarge",
        performance: "25 Gigabit",
        card_performance: "Up to 25 Gigabit",
        baseline_gbps: 25.0,
        peak_gbps: 25.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "3",
        efa: false,
    },
    NetworkRow {
        case: "a narrow size of the dense HDD family built for the network",
        instance_type: "d3en.2xlarge",
        performance: "Up to 25 Gigabit",
        card_performance: "Up to 25 Gigabit",
        baseline_gbps: 12.5,
        peak_gbps: 25.0,
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "a size of that family whose published column is above its share",
        instance_type: "d3en.6xlarge",
        performance: "40 Gigabit",
        card_performance: "40 Gigabit",
        baseline_gbps: 40.0,
        peak_gbps: 40.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "the size of that family that holds a whole host",
        instance_type: "d3en.12xlarge",
        performance: "75 Gigabit",
        card_performance: "75 Gigabit",
        baseline_gbps: 75.0,
        peak_gbps: 75.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "3",
        efa: false,
    },
    NetworkRow {
        case: "the narrowest size of the high frequency memory family, which bursts",
        instance_type: "x2iezn.2xlarge",
        performance: "Up to 25 Gigabit",
        card_performance: "Up to 25 Gigabit",
        baseline_gbps: 4.166,
        peak_gbps: 25.0,
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "4",
        efa: false,
    },
    NetworkRow {
        case: "the size of that family whose published column is above its share",
        instance_type: "x2iezn.8xlarge",
        performance: "75 Gigabit",
        card_performance: "75 Gigabit",
        baseline_gbps: 75.0,
        peak_gbps: 75.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "8",
        efa: false,
    },
    NetworkRow {
        case: "the bare metal size of that whole host, which is offered an adapter",
        instance_type: "x2iezn.metal",
        performance: "100 Gigabit",
        card_performance: "100 Gigabit",
        baseline_gbps: 100.0,
        peak_gbps: 100.0,
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        additional_interfaces: None,
        interfaces_per_card: "15",
        efa: true,
    },
];

/// Rule 1: the two columns and the two Gbps figures of a type are the ones published for it.
#[tokio::test]
async fn published_network_figures_are_the_facts_of_the_type() {
    let (router, _engine) = ec2_query::emulator();

    for row in NETWORK_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let performance =
            required_instance_type_member(case, &body, &["networkInfo", "networkPerformance"]);
        assert_eq!(
            performance, row.performance,
            "case {case:?}: expected {} to publish networkPerformance {:?}, got {performance:?}",
            row.instance_type, row.performance
        );
        let reported = required_instance_type_member(case, &body, &card_path("networkPerformance"));
        assert_eq!(
            reported, row.card_performance,
            "case {case:?}: expected the card of {} to publish networkPerformance {:?}, got \
             {reported:?}",
            row.instance_type, row.card_performance
        );
        for (member, expected) in [
            ("baselineBandwidthInGbps", row.baseline_gbps),
            ("peakBandwidthInGbps", row.peak_gbps),
        ] {
            let actual = instance_type_member_number(case, &body, &card_path(member));
            assert!(
                (actual - expected).abs() < 0.0005,
                "case {case:?}: expected the card of {} to report {member} {expected}, got \
                 {actual}",
                row.instance_type
            );
        }
    }
}

/// Rule 2: a card serves the ENA queue figures of its type's adapter, and the interfaces that
/// card takes.
#[tokio::test]
async fn published_ena_queue_figures_are_the_facts_of_the_type() {
    let (router, _engine) = ec2_query::emulator();

    for row in NETWORK_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        for (member, expected) in [
            ("defaultEnaQueueCountPerInterface", Some(row.default_queues)),
            ("maximumEnaQueueCount", row.queues_held),
            ("maximumEnaQueueCountPerInterface", row.queues_per_interface),
            (
                "additionalFlexibleNetworkInterfaces",
                row.additional_interfaces,
            ),
            ("maximumNetworkInterfaces", Some(row.interfaces_per_card)),
        ] {
            let actual = reported_instance_type_member(case, &body, &card_path(member));
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected the card of {} to report {member} {expected:?}, got \
                 {actual:?}",
                row.instance_type
            );
        }
    }
}

/// Rule 3: an EFA-capable card lists both forms of the adapter beside the ordinary interface.
#[tokio::test]
async fn a_card_lists_the_interface_types_its_type_is_offered() {
    let (router, _engine) = ec2_query::emulator();

    for row in NETWORK_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let reported = reported_instance_type_list(
            case,
            &body,
            &["networkInfo", "networkCards", "item", "interfaceTypeSet"],
        );
        let expected: Vec<String> = if row.efa {
            ["interface", "efa", "efa-only"]
                .iter()
                .map(|value| (*value).to_string())
                .collect()
        } else {
            vec!["interface".to_string()]
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the card of {} to take {expected:?}, got {reported:?}",
            row.instance_type
        );
    }
}

/// What one published row says about the vCPUs, memory, processor and EBS of its type.
struct HardwareRow {
    case: &'static str,
    instance_type: &'static str,
    /// `VCpuInfo$ValidCores`, as the type publishes them.
    valid_cores: &'static [&'static str],
    /// `MemoryInfo$SizeInMiB`.
    memory_mib: f64,
    /// `ProcessorInfo$SustainedClockSpeedInGhz`.
    sustained_ghz: f64,
    /// (sustained Mbps, sustained IOPS, the Mbps it reaches, the IOPS it reaches).
    ebs: (f64, f64, f64, f64),
}

/// The rows the hardware assertions read: the dense HDD storage families, whose cores are taken
/// one per processor socket, at a narrow size, at a size whose EBS share is dedicated and at the
/// size that holds a whole host; and three sizes of the high frequency memory family, whose
/// memory ratio, clock speed and EBS rows are its own.
const HARDWARE_ROWS: [HardwareRow; 6] = [
    HardwareRow {
        case: "a narrow dense HDD storage size",
        instance_type: "d3.2xlarge",
        valid_cores: &["2", "4"],
        memory_mib: 65_536.0,
        sustained_ghz: 3.1,
        ebs: (1_700.0, 10_000.0, 2_800.0, 15_000.0),
    },
    HardwareRow {
        case: "the dense HDD storage size that holds a whole host",
        instance_type: "d3.8xlarge",
        valid_cores: &["2", "4", "6", "8", "10", "12", "14", "16"],
        memory_mib: 262_144.0,
        sustained_ghz: 3.1,
        ebs: (5_000.0, 30_000.0, 5_000.0, 30_000.0),
    },
    HardwareRow {
        case: "a size of the dense HDD family built for the network",
        instance_type: "d3en.6xlarge",
        valid_cores: &["2", "4", "6", "8", "10", "12"],
        memory_mib: 98_304.0,
        sustained_ghz: 3.1,
        ebs: (4_000.0, 25_000.0, 4_000.0, 25_000.0),
    },
    HardwareRow {
        case: "the narrowest high frequency memory size",
        instance_type: "x2iezn.2xlarge",
        valid_cores: &["1", "2", "3", "4"],
        memory_mib: 262_144.0,
        sustained_ghz: 4.5,
        ebs: (3_170.0, 13_333.0, 3_170.0, 13_333.0),
    },
    HardwareRow {
        case: "the high frequency memory size whose published row the corpus records",
        instance_type: "x2iezn.6xlarge",
        valid_cores: &["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12"],
        memory_mib: 786_432.0,
        sustained_ghz: 4.5,
        ebs: (9_500.0, 40_000.0, 9_500.0, 40_000.0),
    },
    HardwareRow {
        case: "the high frequency memory size that holds a whole host",
        instance_type: "x2iezn.12xlarge",
        valid_cores: &[
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
            "16", "17", "18", "19", "20", "21", "22", "23", "24",
        ],
        memory_mib: 1_572_864.0,
        sustained_ghz: 4.5,
        ebs: (19_000.0, 80_000.0, 19_000.0, 80_000.0),
    },
];

/// Rule 4: the core counts, the memory, the clock speed and the EBS figures are published per
/// type, in both of the units the EBS figures are reported in.
#[tokio::test]
async fn published_hardware_figures_are_the_facts_of_the_type() {
    let (router, _engine) = ec2_query::emulator();

    for row in HARDWARE_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"]);
        let expected: Vec<String> = row
            .valid_cores
            .iter()
            .map(|count| (*count).to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {} to publish validCores {expected:?}, got {reported:?}",
            row.instance_type
        );
        let reported = instance_type_member_number(case, &body, &["memoryInfo", "sizeInMiB"]);
        assert!(
            (reported - row.memory_mib).abs() < 0.5,
            "case {case:?}: expected {} to publish sizeInMiB {}, got {reported}",
            row.instance_type,
            row.memory_mib
        );
        let reported =
            instance_type_member_number(case, &body, &["processorInfo", "sustainedClockSpeedInGhz"]);
        assert!(
            (reported - row.sustained_ghz).abs() < 0.0005,
            "case {case:?}: expected {} to publish sustainedClockSpeedInGhz {}, got {reported}",
            row.instance_type,
            row.sustained_ghz
        );
        assert_published_ebs(case, &body, row.ebs);
    }
}

/// Rule 5, the invariants behind the rows: nothing sustains more than it reaches, no interface
/// is given more queues by default than its ceiling, and two families at one size agree about
/// none of these figures.
#[tokio::test]
async fn the_published_figures_are_bounded_and_not_a_function_of_the_size() {
    let (router, _engine) = ec2_query::emulator();

    for row in NETWORK_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let baseline =
            instance_type_member_number(case, &body, &card_path("baselineBandwidthInGbps"));
        let peak = instance_type_member_number(case, &body, &card_path("peakBandwidthInGbps"));
        assert!(
            baseline <= peak,
            "case {case:?}: {} sustains {baseline} Gbps and reaches {peak}, which is less",
            row.instance_type
        );
        let default_queues = instance_type_member_number(
            case,
            &body,
            &card_path("defaultEnaQueueCountPerInterface"),
        );
        if let Some(ceiling) = row.queues_per_interface {
            let ceiling: f64 = ceiling
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: {ceiling:?} must be a number"));
            assert!(
                default_queues <= ceiling,
                "case {case:?}: {} gives an interface {default_queues} queues by default and \
                 {ceiling} at most",
                row.instance_type
            );
        }
    }

    // One size, three families: the block storage optimized Graviton4 one, the dense HDD one
    // built for the network and the high frequency memory one. Every figure of the three
    // differs, so the size multiplier cannot be what produced any of them.
    let mut figures = Vec::new();
    for instance_type in ["c8gb.8xlarge", "d3en.8xlarge", "x2iezn.8xlarge"] {
        let body = described_instance_type(instance_type, &router, REGION, instance_type).await;
        figures.push((
            instance_type,
            required_instance_type_member(
                instance_type,
                &body,
                &["networkInfo", "networkPerformance"],
            ),
            instance_type_member_number(instance_type, &body, &["memoryInfo", "sizeInMiB"]),
            instance_type_member_number(
                instance_type,
                &body,
                &["ebsInfo", "ebsOptimizedInfo", "baselineBandwidthInMbps"],
            ),
        ));
    }
    for (left, right) in [(0, 1), (1, 2), (0, 2)] {
        let (left, right) = (&figures[left], &figures[right]);
        assert_ne!(
            left.1, right.1,
            "{} and {} must publish different network performance, got {figures:?}",
            left.0, right.0
        );
        assert_ne!(
            left.2, right.2,
            "{} and {} must publish different memory, got {figures:?}",
            left.0, right.0
        );
        assert_ne!(
            left.3, right.3,
            "{} and {} must publish different EBS bandwidth, got {figures:?}",
            left.0, right.0
        );
    }
}
