// SPDX-License-Identifier: CC0-1.0

//! The per-type hardware facts `DescribeInstanceTypes` serves for the families whose rows this
//! change records, driven over the wire the service speaks through the shared
//! `super::ec2_query` harness.
//!
//! The rule under test: EVERY MEMBER OF `InstanceTypeInfo` THAT IS NOT A FUNCTION OF THE
//! TYPE'S NAME COMES FROM THE PUBLISHED ROW OF THAT TYPE. The size ladder a name carries gives
//! a type its vCPUs, its cores and its memory and nothing else: the ENA queue counts and
//! interface ceilings of its network cards, the network figure one card carries, the four
//! EBS-optimized figures, the core counts it can be configured with, its accelerators and its
//! capability flags are facts published per type. So a figure that is a smooth function of the
//! size is wrong wherever AWS publishes a constant, a modelled member AWS populates is never
//! absent, and a capability flag is the type's own answer rather than its generation's.
//!
//! Each table spans what the rule generalises over — the family, the place of a size on its
//! ladder, the number of network cards, the accelerator, the bare metal size against the
//! virtualized one that holds the same host — so no row is the specification.

use super::ec2_query::{
    self, assert_published_ebs, described_instance_type, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
};

/// The Region the catalog is read for; every row below is published the same in each.
const REGION: &str = "us-west-2";

/// The member path of one member of the type's FIRST network card.
fn card(member: &str) -> Vec<String> {
    vec![
        "networkInfo".to_string(),
        "networkCards".to_string(),
        "item".to_string(),
        member.to_string(),
    ]
}

/// That path as the harness takes it.
fn path_of(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// One member of one type's network card, as the catalog publishes it.
struct CardMember {
    case: &'static str,
    instance_type: &'static str,
    member: &'static str,
    /// The text the member carries, or `None` where the type publishes no such figure.
    expected: Option<&'static str>,
}

/// Rule: the ENA queue figures and the flexible-interface count of a card are published per
/// instance type, so neither follows from the size multiplier in its name.
///
/// The rows differ along the family (a network optimized Ice Lake one, two eighth generation
/// ones — Graviton and Intel — and the newest Graviton generation), along the place of the size
/// on its ladder (a size that shares its host, one that holds a dedicated share, the widest
/// virtualized size and a bare metal one) and along the member: the queues one interface is
/// given by default, the queues the whole card holds, the ceiling one interface may be given
/// and the interfaces the card takes beyond the ones the type publishes. The pair of
/// `c6in` rows is the point of the rule: the figure is NOT monotonic in the size.
#[tokio::test]
async fn card_queue_and_interface_figures_are_published_per_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardMember; 16] = [
        CardMember {
            case: "a network optimized Ice Lake size that takes two interfaces beyond its own",
            instance_type: "c6in.8xlarge",
            member: "additionalFlexibleNetworkInterfaces",
            expected: Some("2"),
        },
        CardMember {
            case: "a wider size of that family, which takes nine — not fewer",
            instance_type: "c6in.24xlarge",
            member: "additionalFlexibleNetworkInterfaces",
            expected: Some("9"),
        },
        CardMember {
            case: "an eighth generation Graviton network size's queue total",
            instance_type: "c8gn.2xlarge",
            member: "maximumEnaQueueCount",
            expected: Some("32"),
        },
        CardMember {
            case: "and the ceiling one of its interfaces may be given",
            instance_type: "c8gn.2xlarge",
            member: "maximumEnaQueueCountPerInterface",
            expected: Some("8"),
        },
        CardMember {
            case: "a size of that family given the next step of the queue ladder",
            instance_type: "c8gn.12xlarge",
            member: "defaultEnaQueueCountPerInterface",
            expected: Some("16"),
        },
        CardMember {
            case: "whose card holds the queues its twelve interfaces are given together",
            instance_type: "c8gn.12xlarge",
            member: "maximumEnaQueueCount",
            expected: Some("192"),
        },
        CardMember {
            case: "and gives one interface up to the power of two its vCPUs reach",
            instance_type: "c8gn.12xlarge",
            member: "maximumEnaQueueCountPerInterface",
            expected: Some("64"),
        },
        CardMember {
            case: "a size of that family that publishes no interface beyond its own",
            instance_type: "c8gn.12xlarge",
            member: "additionalFlexibleNetworkInterfaces",
            expected: Some("0"),
        },
        CardMember {
            case: "the eighth generation Intel size that holds a third of its host",
            instance_type: "c8i.32xlarge",
            member: "maximumEnaQueueCount",
            expected: Some("512"),
        },
        CardMember {
            case: "its bare metal size, whose guest drives the whole adapter",
            instance_type: "c8i.metal-96xl",
            member: "defaultEnaQueueCountPerInterface",
            expected: Some("32"),
        },
        CardMember {
            case: "the queues that bare metal card holds",
            instance_type: "c8i.metal-96xl",
            member: "maximumEnaQueueCount",
            expected: Some("1536"),
        },
        CardMember {
            case: "and the ceiling one of its interfaces reaches",
            instance_type: "c8i.metal-96xl",
            member: "maximumEnaQueueCountPerInterface",
            expected: Some("128"),
        },
        CardMember {
            case: "a newest-generation Graviton size shares the host's eight queues",
            instance_type: "c9g.4xlarge",
            member: "defaultEnaQueueCountPerInterface",
            expected: Some("8"),
        },
        CardMember {
            case: "whose card holds four queues for each of its vCPUs",
            instance_type: "c9g.4xlarge",
            member: "maximumEnaQueueCount",
            expected: Some("64"),
        },
        CardMember {
            case: "a dense HDD storage size on the Nitro System, whose row publishes no ceiling",
            instance_type: "d3.8xlarge",
            member: "maximumEnaQueueCount",
            expected: None,
        },
        CardMember {
            case: "whose interfaces are still given the published queues of its adapter",
            instance_type: "d3.8xlarge",
            member: "defaultEnaQueueCountPerInterface",
            expected: Some("32"),
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let path = card(row.member);
        let actual = reported_instance_type_member(case, &body, &path_of(&path));
        assert_eq!(
            actual.as_deref(),
            row.expected,
            "case {case:?}: expected the card of {} to report {} {:?}, got {actual:?}",
            row.instance_type,
            row.member,
            row.expected
        );
    }
}

/// What one network card of a type carries, as its row publishes it.
struct CardNetwork {
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkInfo$NetworkPerformance` — the whole instance's column.
    instance_performance: &'static str,
    /// `NetworkCardInfo$NetworkPerformance` — the column of ONE of its cards.
    card_performance: &'static str,
    baseline_gbps: f64,
    peak_gbps: f64,
}

/// Rule: the figure a card carries is the published one of its type, and the column that card
/// publishes is the column of what IT carries — the whole instance's where its one card carries
/// the instance's network, and the card's own share where the instance's network is spread over
/// more than one card.
///
/// The rows differ along the number of cards (one, and the two a whole host's bandwidth is
/// carried on), along the place of the size on its ladder (a size that bursts above what it
/// sustains, one whose share is dedicated, the whole host) and along the family, including the
/// pre-adapter family whose published column is words rather than a figure.
#[tokio::test]
async fn a_card_publishes_the_column_of_what_it_carries() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardNetwork; 8] = [
        CardNetwork {
            case: "a Graviton network size that sustains a quarter of what it reaches",
            instance_type: "c8gn.2xlarge",
            instance_performance: "Up to 50 Gigabit",
            card_performance: "Up to 50 Gigabit",
            baseline_gbps: 25.0,
            peak_gbps: 50.0,
        },
        CardNetwork {
            case: "the size of that family that holds a whole host on two cards",
            instance_type: "c8gn.48xlarge",
            instance_performance: "600 Gigabit",
            card_performance: "300 Gigabit",
            baseline_gbps: 300.0,
            peak_gbps: 300.0,
        },
        CardNetwork {
            case: "a dense NVMe storage size, whose share carries further digits",
            instance_type: "i3en.xlarge",
            instance_performance: "Up to 25 Gigabit",
            card_performance: "Up to 25 Gigabit",
            baseline_gbps: 4.2,
            peak_gbps: 25.0,
        },
        CardNetwork {
            case: "the narrowest size of that family",
            instance_type: "i3en.large",
            instance_performance: "Up to 25 Gigabit",
            card_performance: "Up to 25 Gigabit",
            baseline_gbps: 2.1,
            peak_gbps: 25.0,
        },
        CardNetwork {
            case: "a pre-adapter dense HDD size, whose column is words",
            instance_type: "d2.xlarge",
            instance_performance: "Moderate",
            card_performance: "Moderate",
            baseline_gbps: 1.25,
            peak_gbps: 2.8,
        },
        CardNetwork {
            case: "the next size of that family, whose words are its own",
            instance_type: "d2.2xlarge",
            instance_performance: "High",
            card_performance: "High",
            baseline_gbps: 2.5,
            peak_gbps: 10.0,
        },
        CardNetwork {
            case: "the size of that family that holds its whole host",
            instance_type: "d2.8xlarge",
            instance_performance: "10 Gigabit",
            card_performance: "10 Gigabit",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
        },
        CardNetwork {
            case: "a newest-generation Graviton size whose share carries further digits",
            instance_type: "c9g.8xlarge",
            instance_performance: "Up to 25 Gigabit",
            card_performance: "Up to 25 Gigabit",
            baseline_gbps: 16.7,
            peak_gbps: 25.0,
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let instance = required_instance_type_member(
            case,
            &body,
            &["networkInfo", "networkPerformance"],
        );
        assert_eq!(
            instance, row.instance_performance,
            "case {case:?}: expected {} to publish networkPerformance {:?}, got {instance:?}",
            row.instance_type, row.instance_performance
        );
        let path = card("networkPerformance");
        let reported = required_instance_type_member(case, &body, &path_of(&path));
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
            let path = card(member);
            let actual = instance_type_member_number(case, &body, &path_of(&path));
            assert!(
                (actual - expected).abs() < 0.0005,
                "case {case:?}: expected the card of {} to report {member} {expected}, got \
                 {actual}",
                row.instance_type
            );
        }
    }
}

/// Rule: the core counts a type can be configured with (`VCpuInfo$ValidCores`) are the ones
/// published for it — the counts its hardware enables, in the step they are taken in, ending at
/// the type's own cores — not every count from one up to them.
///
/// The rows differ along the step (the pairs a type whose cores sit on two processor sockets is
/// taken in, and the single cores of a type that takes them one at a time), along the family
/// and along the size, including the fractional size whose published list is three counts long.
#[tokio::test]
async fn valid_cores_are_the_counts_published_for_the_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, Vec<&str>); 5] = [
        (
            "a dense HDD storage size whose cores are taken two at a time",
            "d3.8xlarge",
            vec!["2", "4", "6", "8", "10", "12", "14", "16"],
        ),
        (
            "the narrower size of that family, on the same step",
            "d3.2xlarge",
            vec!["2", "4"],
        ),
        (
            "a fractional dense NVMe size, whose list is three counts long",
            "i3en.3xlarge",
            vec!["2", "4", "6"],
        ),
        (
            "the next size of that family up",
            "i3en.6xlarge",
            vec!["2", "4", "6", "8", "10", "12"],
        ),
        (
            "an eighth generation Graviton size, whose cores are taken one at a time",
            "c8gn.4xlarge",
            vec!["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
                 "16"],
        ),
    ];

    for (case, instance_type, expected) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let cores = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"]);
        assert_eq!(
            cores, expected,
            "case {case:?}: expected {instance_type} to publish validCores {expected:?}, got \
             {cores:?}"
        );
    }
}

/// Rule: a capability flag, an attachment limit and the four EBS figures are the type's own
/// published answers, so two sizes of one family disagree where AWS publishes them differently
/// and the bare metal size of a host does not answer as the virtualized size of that same host.
#[tokio::test]
async fn capability_and_limit_answers_are_the_types_own() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, Vec<&str>, &str); 12] = [
        (
            "c9g.large",
            vec!["rebootMigrationSupport"],
            "supported",
        ),
        (
            "c9g.24xlarge",
            vec!["rebootMigrationSupport"],
            "supported",
        ),
        // The bare metal size of that same host: a move to another host on a user-initiated
        // reboot and the virtual trusted platform module are the hypervisor's to provide.
        (
            "c9g.metal-48xl",
            vec!["rebootMigrationSupport"],
            "unsupported",
        ),
        ("c9g.metal-48xl", vec!["nitroTpmSupport"], "unsupported"),
        (
            "c9g.metal-48xl",
            vec!["networkInfo", "efaInfo", "maximumEfaInterfaces"],
            "1",
        ),
        (
            "c9g.metal-48xl",
            vec!["ebsInfo", "maximumEbsAttachments"],
            "79",
        ),
        (
            "c8i.32xlarge",
            vec!["ebsInfo", "maximumEbsAttachments"],
            "88",
        ),
        (
            "c8i.metal-48xl",
            vec!["ebsInfo", "maximumEbsAttachments"],
            "79",
        ),
        // The dense NVMe family is offered On-Demand hibernation up to the published memory
        // ceiling for it and on no size above that ceiling.
        ("i3en.3xlarge", vec!["hibernationSupported"], "true"),
        ("i3en.6xlarge", vec!["hibernationSupported"], "false"),
        (
            "i3en.12xlarge",
            vec!["networkInfo", "efaInfo", "maximumEfaInterfaces"],
            "1",
        ),
        (
            "c8gn.8xlarge",
            vec!["networkInfo", "maximumNetworkInterfaces"],
            "10",
        ),
    ];

    for (instance_type, path, expected) in rows {
        let case = format!("{instance_type} {}", path.join("/"));
        let body = described_instance_type(&case, &router, REGION, instance_type).await;
        let members: Vec<&str> = path.clone();
        let got = required_instance_type_member(&case, &body, &members);
        assert_eq!(
            got,
            expected,
            "case {case:?}: expected {} {expected:?}, got {got:?}",
            path.join("/")
        );
    }
}

/// Rule: the processor features and boot modes a type publishes are its own list, so a
/// virtualized size and the bare metal size of the same host do not publish one list.
#[tokio::test]
async fn published_lists_are_the_types_own() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, Vec<&str>, Vec<&str>); 4] = [
        (
            "a virtualized eighth generation Intel size",
            "c8i.32xlarge",
            vec!["processorInfo", "supportedFeatures"],
            vec!["nested-virtualization", "metal-compatibility"],
        ),
        (
            "the narrowest size of that family, which publishes the same list",
            "c8i.large",
            vec!["processorInfo", "supportedFeatures"],
            vec!["nested-virtualization", "metal-compatibility"],
        ),
        (
            "the bare metal size of that host, whose boot modes are its own",
            "c8i.metal-96xl",
            vec!["supportedBootModes"],
            vec!["legacy-bios"],
        ),
        (
            "the narrower bare metal size of the same host",
            "c8i.metal-48xl",
            vec!["supportedBootModes"],
            vec!["legacy-bios"],
        ),
    ];

    for (case, instance_type, path, expected) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let members: Vec<&str> = path.clone();
        let got = reported_instance_type_list(case, &body, &members);
        let expected: Vec<String> = expected.iter().map(|value| value.to_string()).collect();
        assert_eq!(
            got,
            expected,
            "case {case:?}: expected {instance_type} to publish {} {expected:?}, got {got:?}",
            path.join("/")
        );
    }
}

/// Rule: the four EBS-optimized figures of a type are its published row, so a size's figures
/// are not its neighbour's scaled by the ratio of their vCPUs.
#[tokio::test]
async fn ebs_optimized_figures_are_the_published_row_of_the_type() {
    /// One row: the case, its instance type and the four figures AWS publishes for it
    /// (sustained Mbps, sustained IOPS, the Mbps it reaches, the IOPS it reaches).
    struct EbsRow {
        case: &'static str,
        instance_type: &'static str,
        ebs: (f64, f64, f64, f64),
    }

    let (router, _engine) = ec2_query::emulator();
    let rows: [EbsRow; 5] = [
        EbsRow {
            case: "a fractional dense NVMe size, whose figures are its own",
            instance_type: "i3en.3xlarge",
            ebs: (3_800.0, 15_000.0, 4_750.0, 20_000.0),
        },
        EbsRow {
            case: "the size of that family twice its width",
            instance_type: "i3en.6xlarge",
            ebs: (7_600.0, 30_000.0, 7_600.0, 30_000.0),
        },
        EbsRow {
            case: "the size whose share reaches its host's own figures",
            instance_type: "i3en.24xlarge",
            ebs: (19_000.0, 80_000.0, 19_000.0, 80_000.0),
        },
        EbsRow {
            case: "the narrowest newest-generation Graviton compute size's I/O figure",
            instance_type: "c9g.large",
            ebs: (760.0, 3_600.0, 12_000.0, 48_000.0),
        },
        EbsRow {
            case: "the size of that family that holds a quarter of its host",
            instance_type: "c9g.24xlarge",
            ebs: (36_000.0, 144_000.0, 36_000.0, 144_000.0),
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        assert_published_ebs(case, &body, row.ebs);
    }
}

/// Rule: an accelerated type reports the accelerators it carries — a modelled member AWS
/// populates is never absent — together with the host facts published for it.
///
/// The rows are the two sizes of one accelerated host and the size of the generation beside it:
/// the accelerator, its memory and the instance's total accelerator memory are the type's own,
/// and so are the local devices, the attachment limit and whether the type is offered on a
/// Dedicated Host.
#[tokio::test]
async fn an_accelerated_type_reports_its_accelerators_and_host_facts() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, &str, &str, &str); 2] = [
        (
            "the Hopper generation's `e` size, which carries the wider device",
            "p5e.48xlarge",
            "H200",
            "144384",
            "1155072",
        ),
        (
            "the size of the generation beside it on the same host",
            "p5.48xlarge",
            "H100",
            "81920",
            "655360",
        ),
    ];

    for (case, instance_type, name, memory_mib, total_memory_mib) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        for (path, expected) in [
            (vec!["gpuInfo", "gpus", "item", "name"], name),
            (vec!["gpuInfo", "gpus", "item", "count"], "8"),
            (
                vec!["gpuInfo", "gpus", "item", "manufacturer"],
                "NVIDIA",
            ),
            (
                vec!["gpuInfo", "gpus", "item", "memoryInfo", "sizeInMiB"],
                memory_mib,
            ),
            (vec!["gpuInfo", "totalGpuMemoryInMiB"], total_memory_mib),
            (vec!["dedicatedHostsSupported"], "false"),
            (vec!["ebsInfo", "attachmentLimitType"], "dedicated"),
            (vec!["ebsInfo", "maximumEbsAttachments"], "64"),
            (vec!["instanceStorageInfo", "totalSizeInGB"], "30400"),
        ] {
            let got = required_instance_type_member(case, &body, &path);
            assert_eq!(
                got,
                expected,
                "case {case:?}: expected {instance_type} to report {} {expected:?}, got {got:?}",
                path.join("/")
            );
        }
        assert_published_ebs(case, &body, (80_000.0, 260_000.0, 80_000.0, 260_000.0));
    }
}

/// Reading a type twice reports it identically: an instance type is a published fact, so
/// neither call changes what the other sees.
#[tokio::test]
async fn describing_a_type_twice_reports_the_same_facts() {
    let (router, _engine) = ec2_query::emulator();
    let case = "the same type read twice";
    for instance_type in ["c8gn.48xlarge", "p5e.48xlarge", "i3en.3xlarge"] {
        let first = described_instance_type(case, &router, REGION, instance_type).await;
        let second = described_instance_type(case, &router, REGION, instance_type).await;
        for member in [
            "baselineBandwidthInGbps",
            "peakBandwidthInGbps",
            "defaultEnaQueueCountPerInterface",
            "maximumEnaQueueCount",
            "maximumEnaQueueCountPerInterface",
            "additionalFlexibleNetworkInterfaces",
        ] {
            let path = card(member);
            let before = reported_instance_type_member(case, &first, &path_of(&path));
            let after = reported_instance_type_member(case, &second, &path_of(&path));
            assert_eq!(
                before, after,
                "case {case:?}: {instance_type} reported {member} {before:?} and then {after:?}"
            );
        }
        let before = reported_instance_type_list(case, &first, &["vCpuInfo", "validCores"]);
        let after = reported_instance_type_list(case, &second, &["vCpuInfo", "validCores"]);
        assert_eq!(
            before, after,
            "case {case:?}: {instance_type} reported validCores {before:?} and then {after:?}"
        );
    }
}
