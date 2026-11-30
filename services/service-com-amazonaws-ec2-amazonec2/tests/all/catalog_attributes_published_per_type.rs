// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the attribute groups a client chooses an instance
//! type on: the network figures of its card, the ENA queues one of its interfaces is given,
//! its EBS attachments and EBS-optimized mode, its vCPUs, its processor's frequency, its
//! placement group strategies, its boot modes, its virtualization types and the host features
//! it is offered.
//!
//! The rules under test:
//!
//! 1. Every one of those members is the fact AWS publishes for THAT instance type, read off
//!    the type's own catalog row, rather than a figure read off the family letter and the size
//!    multiplier in its name: two sizes of one ladder do not stand in the ratio of their sizes,
//!    and a size whose own figure is below its family's host adapter publishes that figure.
//! 2. A card's two Gigabit figures and the words of its "Network performance" column are one
//!    published fact read twice, so a card whose column names a figure it SUSTAINS carries that
//!    figure sustained and reached alike, and one whose column names a ceiling never reports a
//!    peak above it.
//! 3. A member AWS reports for every instance type is reported for every instance type: the
//!    card's `defaultEnaQueueCountPerInterface` — the count its row publishes, the one queue a
//!    device that predates the adapter presents, or the count the adapter hands an interface by
//!    default — and `processorInfo.sustainedClockSpeedInGhz`, the frequency of the silicon the
//!    type runs on, the Apple silicon Mac hosts included.
//! 4. A list member carries every value AWS publishes for the type rather than one of them:
//!    the virtualization types of a family that runs both paravirtual and HVM AMIs, and the
//!    placement group strategies of a host that is offered two of the three.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness, and the rows of each table differ along what its rule generalises over: the
//! hypervisor (pre-Nitro Xen, Nitro, an EC2 Mac's Nitro controller), the generation (the first
//! burstable family through the newest Graviton one), the place of a size on its ladder (the
//! narrowest size, a middle one, the size that IS the host and the bare metal size) and the
//! silicon (Intel, AMD, AWS Graviton and Apple).

use super::ec2_query::{
    self, described_instance_type, instance_type_member_number, reported_instance_type_list,
    reported_instance_type_member, required_instance_type_member,
};

/// The Region every call here is signed for. The published hardware of an instance type is the
/// same in every Region, so one Region covers the rules.
const REGION: &str = "us-west-2";

/// How close two published figures in Gbps have to be to be the same figure.
const FIGURE_TOLERANCE: f64 = 0.0001;

/// The member path of one figure of the first (and, for every type here, only) network card.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// One row of the catalog table: what the type's own published row serves.
struct CatalogRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps`.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkInfo$NetworkPerformance`, the words of the published column, which the card
    /// reports as its own.
    performance: &'static str,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    queues: &'static str,
    /// `EbsInfo$MaximumEbsAttachments`.
    attachments: f64,
    /// `InstanceTypeInfo$RebootMigrationSupport` and the `trafficMirroringSupport` element of
    /// its network settings.
    reboot_migration: &'static str,
    traffic_mirroring: &'static str,
}

/// Rules 1 and 2: each row's type serves the network, queue, attachment and host-feature facts
/// published for that type.
///
/// The figures are each family's own published "Network performance" column and the figures
/// behind it, the ENA queue count of its adapter, and the attachment total and host features
/// published for the type — read here through the catalog `crate::state::instance_type_info`
/// projects.
#[tokio::test]
async fn a_published_row_serves_the_attributes_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CatalogRow; 16] = [
        CatalogRow {
            case: "the narrowest size of a burstable Nitro ladder",
            instance_type: "t3.nano",
            baseline_gbps: 0.032,
            peak_gbps: 5.0,
            performance: "Up to 5 Gigabit",
            queues: "2",
            attachments: 27.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the next step up that ladder, whose baseline doubles",
            instance_type: "t3.micro",
            baseline_gbps: 0.064,
            peak_gbps: 5.0,
            performance: "Up to 5 Gigabit",
            queues: "2",
            attachments: 27.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the widest size of that ladder, still below its adapter's figure",
            instance_type: "t3.2xlarge",
            baseline_gbps: 2.048,
            peak_gbps: 5.0,
            performance: "Up to 5 Gigabit",
            queues: "8",
            attachments: 27.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the AMD family of the same burstable hardware",
            instance_type: "t3a.micro",
            baseline_gbps: 0.064,
            peak_gbps: 5.0,
            performance: "Up to 5 Gigabit",
            queues: "2",
            attachments: 27.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "a one-vCPU size whose adapter still gives an interface every queue",
            instance_type: "a1.medium",
            baseline_gbps: 0.5,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            attachments: 27.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the bare metal size of that family, whose row publishes its host features",
            instance_type: "a1.metal",
            baseline_gbps: 5.0,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            attachments: 31.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "a quarter-host size of the oldest compute family, on a 1.2 Gigabit device",
            instance_type: "c1.medium",
            baseline_gbps: 0.3,
            peak_gbps: 1.2,
            performance: "Moderate",
            queues: "1",
            attachments: 39.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "the size that IS that host, whose interfaces are given four queues",
            instance_type: "c1.xlarge",
            baseline_gbps: 1.0,
            peak_gbps: 10.0,
            performance: "High",
            queues: "4",
            attachments: 39.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "the narrowest size of a previous generation Xen ladder",
            instance_type: "c3.large",
            baseline_gbps: 0.5,
            peak_gbps: 1.2,
            performance: "Moderate",
            queues: "8",
            attachments: 39.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "a middle size of that ladder, which does not scale by its multiplier",
            instance_type: "c3.4xlarge",
            baseline_gbps: 2.0,
            peak_gbps: 10.0,
            performance: "High",
            queues: "8",
            attachments: 39.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "a fourth generation Xen size whose published ceiling is its own",
            instance_type: "c4.large",
            baseline_gbps: 0.625,
            peak_gbps: 1.2,
            performance: "Moderate",
            queues: "8",
            attachments: 40.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the size above it, whose own ceiling is higher but not the host's",
            instance_type: "c4.xlarge",
            baseline_gbps: 1.25,
            peak_gbps: 2.8,
            performance: "High",
            queues: "8",
            attachments: 40.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the size above that, which reaches the host adapter's whole figure",
            instance_type: "c4.2xlarge",
            baseline_gbps: 2.5,
            peak_gbps: 10.0,
            performance: "High",
            queues: "8",
            attachments: 40.0,
            reboot_migration: "supported",
            traffic_mirroring: "supported",
        },
        CatalogRow {
            case: "the first burstable family's one size, migrated although it predates Nitro",
            instance_type: "t1.micro",
            baseline_gbps: 0.07,
            peak_gbps: 0.28,
            performance: "Very Low",
            queues: "1",
            attachments: 39.0,
            reboot_migration: "supported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "an Apple silicon Mac host, whose network is the Mac's own",
            instance_type: "mac2.metal",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
            performance: "10 Gigabit",
            queues: "32",
            attachments: 27.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
        CatalogRow {
            case: "the newest Mac host, whose adapter publishes a count of its own",
            instance_type: "mac-m4max.metal",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
            performance: "10 Gigabit",
            queues: "8",
            attachments: 10.0,
            reboot_migration: "unsupported",
            traffic_mirroring: "unsupported",
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        for (member, expected) in [
            ("baselineBandwidthInGbps", row.baseline_gbps),
            ("peakBandwidthInGbps", row.peak_gbps),
        ] {
            let actual = instance_type_member_number(case, &body, &card(member));
            assert!(
                (actual - expected).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected the card of {} to report {member} {expected}, got \
                 {actual}",
                row.instance_type
            );
        }
        // Rule 2: the card's words and the type's own are one published column.
        for path in [
            vec!["networkInfo", "networkPerformance"],
            card("networkPerformance").to_vec(),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, row.performance,
                "case {case:?}: expected {} to report {path:?} {:?}, got {reported:?}",
                row.instance_type, row.performance
            );
        }
        let queues = required_instance_type_member(case, &body, &card(
            "defaultEnaQueueCountPerInterface",
        ));
        assert_eq!(
            queues, row.queues,
            "case {case:?}: expected the card of {} to report \
             defaultEnaQueueCountPerInterface {:?}, got {queues:?}",
            row.instance_type, row.queues
        );
        let attachments =
            instance_type_member_number(case, &body, &["ebsInfo", "maximumEbsAttachments"]);
        assert!(
            (attachments - row.attachments).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected {} to report maximumEbsAttachments {}, got {attachments}",
            row.instance_type,
            row.attachments
        );
        for (path, expected) in [
            (vec!["rebootMigrationSupport"], row.reboot_migration),
            (
                vec!["networkInfo", "trafficMirroringSupport"],
                row.traffic_mirroring,
            ),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {} to report {path:?} {expected:?}, got {reported:?}",
                row.instance_type
            );
        }
    }
}

/// Rule 1, the invariant behind the rows: a published figure is a FACT of the type, so the
/// bandwidth of two sizes of one family does not stand in the ratio of their sizes.
///
/// Eight times the vCPUs does not buy eight times the bandwidth on a ladder whose published
/// figures were recorded size by size, and the figure a size SUSTAINS never rises above the
/// ceiling its own column names.
#[tokio::test]
async fn one_family_s_sizes_do_not_scale_by_their_multiplier() {
    let (router, _engine) = ec2_query::emulator();
    let baseline = |case: &str, body: &str| {
        instance_type_member_number(case, body, &card("baselineBandwidthInGbps"))
    };
    let peak =
        |case: &str, body: &str| instance_type_member_number(case, body, &card("peakBandwidthInGbps"));

    for (case, narrow, wide, multiple) in [(
        "the two ends of a previous generation Xen ladder",
        "c3.large",
        "c3.4xlarge",
        8.0,
    )] {
        let narrow_body = described_instance_type(case, &router, REGION, narrow).await;
        let wide_body = described_instance_type(case, &router, REGION, wide).await;
        let (narrow_gbps, wide_gbps) = (baseline(case, &narrow_body), baseline(case, &wide_body));
        assert!(
            wide_gbps > narrow_gbps,
            "case {case:?}: {wide} must sustain more than {narrow}, got {wide_gbps} against \
             {narrow_gbps}"
        );
        assert!(
            (wide_gbps - narrow_gbps * multiple).abs() > FIGURE_TOLERANCE,
            "case {case:?}: {wide} sustains {wide_gbps} Gbps, which is {multiple} times the \
             {narrow_gbps} Gbps of {narrow} — a figure read off the size multiplier rather than \
             the published one"
        );
    }

    for instance_type in ["c3.large", "c4.large", "c1.medium", "t3.micro", "a1.medium"] {
        let case = "a size sustains no more than it reaches";
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let (sustained, reached) = (baseline(case, &body), peak(case, &body));
        assert!(
            sustained <= reached + FIGURE_TOLERANCE,
            "case {case:?}: {instance_type} sustains {sustained} Gbps and reaches \
             {reached} Gbps"
        );
    }
}

/// Rule 2 over the two forms the published column takes: a column that names the figure the
/// type SUSTAINS gives the card that one figure both ways, and a column that names a ceiling
/// gives the card a peak of exactly that ceiling.
///
/// The rows differ along what the rule generalises over: the hardware (AMD, AWS Graviton,
/// Intel, Apple silicon), the place of the size on its ladder (a whole host, a bare metal size,
/// a size that bursts) and the figure itself (5, 10, 40 and 50 Gigabit). A row whose published
/// pair is the type's own and differs from the round words of its column is there too: the pair
/// is the fact, and the column is how the published table writes it.
#[tokio::test]
async fn a_card_reports_the_figure_its_published_column_names() {
    let (router, _engine) = ec2_query::emulator();
    // (the type, its published column, the Gigabit its card sustains and reaches)
    let rows: [(&str, &str, f64, f64); 8] = [
        ("m6a.32xlarge", "50 Gigabit", 50.0, 50.0),
        ("r8g.metal-24xl", "40 Gigabit", 40.0, 40.0),
        ("mac2-m2pro.metal", "10 Gigabit", 10.0, 10.0),
        ("c3.8xlarge", "10 Gigabit", 5.0, 10.0),
        ("a1.4xlarge", "Up to 10 Gigabit", 5.0, 10.0),
        ("t3.large", "Up to 5 Gigabit", 0.512, 5.0),
        ("t4g.2xlarge", "Up to 5 Gigabit", 2.048, 5.0),
        // The published pair of this size is 12 Gbps, sustained and reached alike, where the
        // words of its column are the round 10 Gigabit the table writes for it.
        ("r4.8xlarge", "10 Gigabit", 12.0, 12.0),
    ];

    for (instance_type, column, sustained, reached) in rows {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported = required_instance_type_member(case, &body, &card("networkPerformance"));
        assert_eq!(
            reported, column,
            "case {case:?}: expected the card to report networkPerformance {column:?}, got \
             {reported:?}"
        );
        for (member, expected) in [
            ("baselineBandwidthInGbps", sustained),
            ("peakBandwidthInGbps", reached),
        ] {
            let actual = instance_type_member_number(case, &body, &card(member));
            assert!(
                (actual - expected).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected the card to report {member} {expected}, got {actual}"
            );
        }
    }
}

/// Rule 3: the members AWS reports for every instance type are reported for every one of the
/// types below.
///
/// The types span the catalog along what the rule generalises over: both hypervisors, the
/// oldest and the newest generations, every silicon vendor — the Apple ones, whose frequency no
/// generation number yields, included — a one-vCPU size and a bare metal one, and a type whose
/// interfaces are not ENA ones at all.
#[tokio::test]
async fn every_type_reports_the_members_aws_always_emits() {
    let (router, _engine) = ec2_query::emulator();
    let types = [
        "t1.micro",
        "c1.medium",
        "c3.8xlarge",
        "c4.large",
        "m4.xlarge",
        "t2.small",
        "t3.micro",
        "t3a.large",
        "a1.medium",
        "a1.metal",
        "m5.large",
        "c5.metal",
        "m6a.32xlarge",
        "mac1.metal",
        "mac2.metal",
        "mac-m3ultra.metal",
        "mac-m4.metal",
        "mac-m4max.metal",
        "r8g.metal-48xl",
    ];

    for instance_type in types {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let queues = reported_instance_type_member(case, &body, &card(
            "defaultEnaQueueCountPerInterface",
        ));
        let queues: i64 = queues
            .as_deref()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: every type reports the queues one interface is given, got \
                     no defaultEnaQueueCountPerInterface"
                )
            })
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: a queue count, got {queues:?}"));
        assert!(
            queues >= 1,
            "case {case:?}: an interface is given at least one queue, got {queues}"
        );
        let clock =
            reported_instance_type_member(case, &body, &["processorInfo", "sustainedClockSpeedInGhz"]);
        let clock: f64 = clock
            .as_deref()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: every type reports its processor's frequency, got no \
                     sustainedClockSpeedInGhz"
                )
            })
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: a frequency, got {clock:?}"));
        assert!(
            clock > 0.0,
            "case {case:?}: a processor runs above zero GHz, got {clock}"
        );
    }
}

/// Rule 4: a list member carries every value AWS publishes for the type.
///
/// The rows differ along what the rule generalises over: the two kinds of list (the AMI
/// virtualization types and the placement group strategies), a family that runs both
/// paravirtual and HVM AMIs beside one that runs HVM alone, and hosts offered two of the three
/// placement strategies beside ones offered all three — a cluster group reaching a current
/// generation type and the previous generation family whose row publishes it.
#[tokio::test]
async fn a_list_member_carries_every_published_value() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, Vec<&str>, Vec<&str>); 5] = [
        (
            "c1.medium",
            vec!["hvm", "paravirtual"],
            vec!["partition", "spread"],
        ),
        (
            "t1.micro",
            vec!["hvm", "paravirtual"],
            vec!["partition", "spread"],
        ),
        (
            "c3.large",
            vec!["hvm", "paravirtual"],
            vec!["cluster", "partition", "spread"],
        ),
        ("m5.large", vec!["hvm"], vec!["cluster", "partition", "spread"]),
        // An EC2 Mac runs on a Dedicated Host, which cannot be in a cluster group, so it
        // publishes the other two strategies rather than none at all.
        ("mac2.metal", vec!["hvm"], vec!["partition", "spread"]),
    ];

    for (instance_type, virtualization, strategies) in rows {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported =
            reported_instance_type_list(case, &body, &["supportedVirtualizationTypes"]);
        assert_eq!(
            reported, virtualization,
            "case {case:?}: expected supportedVirtualizationTypes {virtualization:?}, got \
             {reported:?}"
        );
        let reported =
            reported_instance_type_list(case, &body, &["placementGroupInfo", "supportedStrategies"]);
        assert_eq!(
            reported, strategies,
            "case {case:?}: expected supportedStrategies {strategies:?}, got {reported:?}"
        );
    }
}

/// The per-type facts the oldest compute family publishes beyond its network: its vCPUs and
/// their cores, its EBS encryption, and the EBS-optimized mode of the size offered one with the
/// four figures behind it.
///
/// One size of the family is offered the mode and the other is not, which is what makes the
/// mode a published fact rather than a reading of the family's generation number.
#[tokio::test]
async fn the_oldest_compute_family_serves_its_published_specification() {
    let (router, _engine) = ec2_query::emulator();
    let case = "the quarter-host size, two single-threaded cores and no EBS-optimized mode";
    let body = described_instance_type(case, &router, REGION, "c1.medium").await;
    for (member, expected) in [
        ("defaultVCpus", 2.0),
        ("defaultCores", 2.0),
        ("defaultThreadsPerCore", 1.0),
    ] {
        let actual = instance_type_member_number(case, &body, &["vCpuInfo", member]);
        assert!(
            (actual - expected).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected vCpuInfo {member} {expected}, got {actual}"
        );
    }    for (member, expected) in [
        ("encryptionSupport", "supported"),
        ("ebsOptimizedSupport", "unsupported"),
    ] {
        let reported = required_instance_type_member(case, &body, &["ebsInfo", member]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected ebsInfo {member} {expected:?}, got {reported:?}"
        );
    }
    let absent = reported_instance_type_member(
        case,
        &body,
        &["ebsInfo", "ebsOptimizedInfo", "baselineBandwidthInMbps"],
    );
    assert_eq!(
        absent, None,
        "case {case:?}: a type with no EBS-optimized mode has no such performance to report, \
         got {absent:?}"
    );

    let case = "the size that IS the host, which is offered the mode and publishes its figures";
    let body = described_instance_type(case, &router, REGION, "c1.xlarge").await;
    // The whole host runs its eight vCPUs on eight single-threaded cores, the same hardware
    // the quarter-host size above runs two of.
    for (member, expected) in [
        ("defaultVCpus", 8.0),
        ("defaultCores", 8.0),
        ("defaultThreadsPerCore", 1.0),
    ] {
        let actual = instance_type_member_number(case, &body, &["vCpuInfo", member]);
        assert!(
            (actual - expected).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected vCpuInfo {member} {expected}, got {actual}"
        );
    }
    for (member, expected) in [
        ("encryptionSupport", "supported"),
        ("ebsOptimizedSupport", "supported"),
    ] {
        let reported = required_instance_type_member(case, &body, &["ebsInfo", member]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected ebsInfo {member} {expected:?}, got {reported:?}"
        );
    }
    ec2_query::assert_published_ebs(case, &body, (1_000.0, 8_000.0, 1_000.0, 8_000.0));
}

/// The IPv6 facts of the fourth generation compute family: AWS offers IPv6 on it, so every
/// size reports that it is supported and reports as many IPv6 addresses per interface as it
/// reports private IPv4 ones.
///
/// One row per size of the ladder, so the claim covers the whole family rather than the one
/// size a report cited.
#[tokio::test]
async fn the_fourth_generation_compute_family_is_offered_ipv6() {
    let (router, _engine) = ec2_query::emulator();
    for instance_type in [
        "c4.large",
        "c4.xlarge",
        "c4.2xlarge",
        "c4.4xlarge",
        "c4.8xlarge",
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let supported = required_instance_type_member(case, &body, &["networkInfo", "ipv6Supported"]);
        assert_eq!(
            supported, "true",
            "case {case:?}: expected ipv6Supported \"true\", got {supported:?}"
        );
        let ipv4 =
            instance_type_member_number(case, &body, &["networkInfo", "ipv4AddressesPerInterface"]);
        let ipv6 =
            instance_type_member_number(case, &body, &["networkInfo", "ipv6AddressesPerInterface"]);
        assert!(
            (ipv4 - ipv6).abs() < FIGURE_TOLERANCE,
            "case {case:?}: an interface takes as many IPv6 addresses as private IPv4 ones, \
             got {ipv6} against {ipv4}"
        );
        assert!(
            ipv6 > 0.0,
            "case {case:?}: a type offered IPv6 takes at least one address per interface, got \
             {ipv6}"
        );
    }
}

/// Reading a type twice reports it identically: an instance type is a published fact, so
/// neither call changes what the other sees.
#[tokio::test]
async fn describing_a_type_twice_serves_the_same_attributes() {
    let (router, _engine) = ec2_query::emulator();
    let case = "the same type read twice";
    for instance_type in ["c1.medium", "a1.metal", "mac2.metal", "t3.micro"] {
        let first = described_instance_type(case, &router, REGION, instance_type).await;
        let second = described_instance_type(case, &router, REGION, instance_type).await;
        for path in [
            card("baselineBandwidthInGbps").to_vec(),
            card("peakBandwidthInGbps").to_vec(),
            card("defaultEnaQueueCountPerInterface").to_vec(),
            vec!["ebsInfo", "maximumEbsAttachments"],
            vec!["processorInfo", "sustainedClockSpeedInGhz"],
            vec!["rebootMigrationSupport"],
            vec!["phcSupport"],
            vec!["networkInfo", "trafficMirroringSupport"],
        ] {
            let before = reported_instance_type_member(case, &first, &path);
            let after = reported_instance_type_member(case, &second, &path);
            assert_eq!(
                before, after,
                "case {case:?}: {instance_type} reported {path:?} {before:?} and then {after:?}"
            );
        }
    }
}
