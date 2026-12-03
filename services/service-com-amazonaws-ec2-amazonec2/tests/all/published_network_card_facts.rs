// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the NETWORK CARD of an instance type, and for the
//! hardware figures of the families whose rows the catalog now carries.
//!
//! The rule under test: every member of a card — the bandwidth the type sustains and the
//! bandwidth it reaches, the ENA queues one of its interfaces is given by default, the queues the
//! whole card holds, the most queues one interface may be given and the interfaces the card takes
//! beyond the published ones — and every per-type figure beside it (EBS performance and
//! attachment limit, local store, interfaces and the addresses each takes, the processor's
//! sustained frequency) is the fact AWS publishes for THAT instance type, read off the type's own
//! catalog row, rather than a quantity computed from the size multiplier in its name. A member
//! the catalog publishes no fact for stays absent rather than being invented.
//!
//! The rows of each table differ along what the rule generalises over: the family (two sixth
//! generation Intel compute families, one of them carrying local NVMe devices, and the newest
//! AWS Graviton storage compute one), the place of the size on its ladder (the narrowest size, a
//! middle one, the widest virtualized one and the bare metal size), and the figure itself
//! (fractions of a Gbps through a whole host's 100, queue counts from two to 768). Every call
//! goes over the wire the service speaks, through the shared `super::ec2_query` harness.

use super::ec2_query::{
    self, assert_published_ebs, described_instance_type, element, instance_type_member_number,
    reported_instance_type_member, required_instance_type_member,
};

/// The Region every call here is signed for: the published hardware of an instance type is the
/// same in every Region, so one Region covers the rules.
const REGION: &str = "us-west-2";

/// How close two published figures have to be to be the same figure.
const FIGURE_TOLERANCE: f64 = 0.0001;

/// The member path of one figure of the first (and, for every type here, only) network card.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// One row of the network-card table: what the type's own published row serves on its card.
struct CardRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps`.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    default_queues: &'static str,
    /// `NetworkCardInfo$MaximumEnaQueueCount`, absent where the row publishes no card total.
    maximum_queues: Option<&'static str>,
    /// `NetworkCardInfo$MaximumEnaQueueCountPerInterface`.
    maximum_queues_per_interface: &'static str,
    /// `NetworkCardInfo$AdditionalFlexibleNetworkInterfaces`, absent where the row publishes
    /// none.
    additional_interfaces: Option<&'static str>,
}

/// The rule over the card members: each one is the published fact of the type whose card it is.
#[tokio::test]
async fn a_card_serves_the_published_queue_and_bandwidth_facts_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardRow; 9] = [
        CardRow {
            case: "the narrowest size of a sixth generation Intel compute ladder",
            instance_type: "c6i.large",
            baseline_gbps: 0.781,
            peak_gbps: 12.5,
            default_queues: "2",
            // Three interfaces of two queues each, and the two vCPUs of the size as the most one
            // interface may be given.
            maximum_queues: Some("6"),
            maximum_queues_per_interface: "2",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "a middle size of that ladder, still bursting above its share",
            instance_type: "c6i.4xlarge",
            baseline_gbps: 6.25,
            peak_gbps: 12.5,
            default_queues: "8",
            maximum_queues: Some("64"),
            maximum_queues_per_interface: "16",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "the size whose share of the host is dedicated",
            instance_type: "c6i.8xlarge",
            baseline_gbps: 12.5,
            peak_gbps: 12.5,
            default_queues: "8",
            maximum_queues: Some("64"),
            maximum_queues_per_interface: "32",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "the size that takes fifteen interfaces of the card's queues",
            instance_type: "c6i.16xlarge",
            baseline_gbps: 25.0,
            peak_gbps: 25.0,
            default_queues: "8",
            maximum_queues: Some("120"),
            maximum_queues_per_interface: "32",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "the widest virtualized size, which holds the whole host",
            instance_type: "c6i.32xlarge",
            baseline_gbps: 50.0,
            peak_gbps: 50.0,
            default_queues: "8",
            maximum_queues: Some("120"),
            maximum_queues_per_interface: "32",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "the bare metal size, whose card publishes the ceiling of one interface alone",
            instance_type: "c6i.metal",
            baseline_gbps: 50.0,
            peak_gbps: 50.0,
            default_queues: "8",
            maximum_queues: None,
            maximum_queues_per_interface: "32",
            additional_interfaces: None,
        },
        CardRow {
            case: "the local-NVMe sibling family at a size that bursts",
            instance_type: "c6id.2xlarge",
            baseline_gbps: 3.125,
            peak_gbps: 12.5,
            default_queues: "8",
            maximum_queues: Some("32"),
            maximum_queues_per_interface: "8",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "that family's first size with a dedicated share",
            instance_type: "c6id.8xlarge",
            baseline_gbps: 12.5,
            peak_gbps: 12.5,
            default_queues: "8",
            maximum_queues: Some("64"),
            maximum_queues_per_interface: "32",
            additional_interfaces: Some("0"),
        },
        CardRow {
            case: "a whole host of the newest AWS Graviton storage compute hardware",
            instance_type: "c9gd.metal-48xl",
            baseline_gbps: 100.0,
            peak_gbps: 100.0,
            default_queues: "32",
            maximum_queues: Some("768"),
            maximum_queues_per_interface: "128",
            additional_interfaces: Some("0"),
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
        for (member, expected) in [
            ("defaultEnaQueueCountPerInterface", row.default_queues),
            (
                "maximumEnaQueueCountPerInterface",
                row.maximum_queues_per_interface,
            ),
        ] {
            let reported = required_instance_type_member(case, &body, &card(member));
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the card of {} to report {member} {expected:?}, got \
                 {reported:?}",
                row.instance_type
            );
        }
        for (member, expected) in [
            ("maximumEnaQueueCount", row.maximum_queues),
            (
                "additionalFlexibleNetworkInterfaces",
                row.additional_interfaces,
            ),
        ] {
            let reported = reported_instance_type_member(case, &body, &card(member));
            assert_eq!(
                reported.as_deref(),
                expected,
                "case {case:?}: expected the card of {} to report {member} {expected:?}, got \
                 {reported:?}",
                row.instance_type
            );
        }
    }
}

/// The invariant behind the rows: a published figure is a FACT of the type, so two sizes of one
/// ladder do not stand in the ratio of their sizes.
///
/// Each pair is two sizes of ONE family whose published figures do not scale with their vCPUs:
/// the queues a card holds stop growing once its interfaces do, the ceiling a bursting size
/// reaches is the same figure at every size below the dedicated share, and the local devices of a
/// wider size can be fewer and bigger than those of a narrower one.
#[tokio::test]
async fn one_family_s_published_figures_do_not_scale_by_the_size_multiplier() {
    let (router, _engine) = ec2_query::emulator();
    // (the case, the narrower size, the wider one, how many times its vCPUs, the member path)
    let pairs: [(&str, &str, &str, f64, [&str; 4]); 3] = [
        (
            "the queues one card holds, where both sizes take eight interfaces",
            "c6i.8xlarge",
            "c6i.12xlarge",
            1.5,
            card("maximumEnaQueueCount"),
        ),
        (
            "the ceiling a bursting size reaches",
            "c6i.large",
            "c6i.4xlarge",
            8.0,
            card("peakBandwidthInGbps"),
        ),
        (
            "the local devices of a size of the newest Graviton storage family",
            "c9gd.12xlarge",
            "c9gd.16xlarge",
            4.0 / 3.0,
            ["instanceStorageInfo", "disks", "item", "count"],
        ),
    ];

    for (case, narrow, wide, multiplier, path) in pairs {
        let narrow_body = described_instance_type(case, &router, REGION, narrow).await;
        let wide_body = described_instance_type(case, &router, REGION, wide).await;
        let narrow_figure = instance_type_member_number(case, &narrow_body, &path);
        let wide_figure = instance_type_member_number(case, &wide_body, &path);
        let scaled = narrow_figure * multiplier;
        assert!(
            (wide_figure - scaled).abs() > FIGURE_TOLERANCE,
            "case {case:?}: {wide} reports {path:?} {wide_figure}, which is {multiplier} times \
             the {narrow_figure} of {narrow} — a figure read off the size multiplier rather than \
             the published row"
        );
    }
}

/// One row of the per-type hardware table of the newest AWS Graviton storage compute family.
struct HardwareRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `EbsInfo$EbsOptimizedInfo` as (sustained Mbps, sustained IOPS, Mbps reached, IOPS
    /// reached).
    ebs: (f64, f64, f64, f64),
    /// `EbsInfo$MaximumEbsAttachments` and `$AttachmentLimitType`.
    attachments: f64,
    attachment_limit: &'static str,
    /// `InstanceStorageInfo$Disks` as (devices, GB each).
    store: (f64, f64),
    /// `NetworkInfo$MaximumNetworkInterfaces` and `$Ipv4AddressesPerInterface`.
    interfaces: f64,
    addresses_per_interface: f64,
    /// `InstanceTypeInfo$RebootMigrationSupport`.
    reboot_migration: &'static str,
}

/// The same rule over the figures BESIDE the card: EBS, attachments, local store, interfaces and
/// the addresses each of them takes are the published facts of the type.
///
/// The rows run from the narrowest size of the ladder to the bare metal one, whose EBS volumes
/// share a whole host's attachment pool where a virtualized size's are attached to EBS hardware
/// of its own.
#[tokio::test]
async fn a_published_row_serves_the_hardware_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [HardwareRow; 5] = [
        HardwareRow {
            case: "the narrowest size, whose published IOPS are the table's floor",
            instance_type: "c9gd.medium",
            ebs: (380.0, 2_500.0, 12_000.0, 48_000.0),
            attachments: 32.0,
            attachment_limit: "dedicated",
            store: (1.0, 59.0),
            interfaces: 2.0,
            addresses_per_interface: 4.0,
            reboot_migration: "unsupported",
        },
        HardwareRow {
            case: "the next step up, whose IOPS floor is 3,600 against a share of 3,000",
            instance_type: "c9gd.large",
            ebs: (760.0, 3_600.0, 12_000.0, 48_000.0),
            attachments: 32.0,
            attachment_limit: "dedicated",
            store: (1.0, 118.0),
            interfaces: 3.0,
            addresses_per_interface: 20.0,
            reboot_migration: "unsupported",
        },
        HardwareRow {
            case: "a quarter of the host, carrying three sliced devices",
            instance_type: "c9gd.12xlarge",
            ebs: (18_000.0, 72_000.0, 18_000.0, 72_000.0),
            attachments: 32.0,
            attachment_limit: "dedicated",
            store: (3.0, 950.0),
            interfaces: 12.0,
            addresses_per_interface: 50.0,
            reboot_migration: "unsupported",
        },
        HardwareRow {
            case: "the widest virtualized size, which holds the whole host",
            instance_type: "c9gd.48xlarge",
            ebs: (72_000.0, 288_000.0, 72_000.0, 288_000.0),
            attachments: 128.0,
            attachment_limit: "dedicated",
            store: (3.0, 3_800.0),
            interfaces: 24.0,
            addresses_per_interface: 64.0,
            reboot_migration: "unsupported",
        },
        HardwareRow {
            case: "the bare metal size, which shares its host's attachment pool",
            instance_type: "c9gd.metal-48xl",
            ebs: (72_000.0, 288_000.0, 72_000.0, 288_000.0),
            attachments: 79.0,
            attachment_limit: "shared",
            store: (3.0, 3_800.0),
            interfaces: 24.0,
            addresses_per_interface: 64.0,
            reboot_migration: "supported",
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        assert_published_ebs(case, &body, row.ebs);
        for (path, expected) in [
            (vec!["ebsInfo", "maximumEbsAttachments"], row.attachments),
            (
                vec!["instanceStorageInfo", "disks", "item", "count"],
                row.store.0,
            ),
            (
                vec!["instanceStorageInfo", "disks", "item", "sizeInGB"],
                row.store.1,
            ),
            (
                vec!["instanceStorageInfo", "totalSizeInGB"],
                row.store.0 * row.store.1,
            ),
            (
                vec!["networkInfo", "maximumNetworkInterfaces"],
                row.interfaces,
            ),
            (
                vec!["networkInfo", "ipv4AddressesPerInterface"],
                row.addresses_per_interface,
            ),
            // An interface of a type that supports IPv6 takes as many of those addresses as it
            // takes private IPv4 ones, so the one published figure answers both members.
            (
                vec!["networkInfo", "ipv6AddressesPerInterface"],
                row.addresses_per_interface,
            ),
            (
                vec!["processorInfo", "sustainedClockSpeedInGhz"],
                NEWEST_GRAVITON_SUSTAINED_GHZ,
            ),
        ] {
            let actual = instance_type_member_number(case, &body, &path);
            assert!(
                (actual - expected).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected {} to report {path:?} {expected}, got {actual}",
                row.instance_type
            );
        }
        for (path, expected) in [
            (
                vec!["ebsInfo", "attachmentLimitType"],
                row.attachment_limit,
            ),
            (vec!["rebootMigrationSupport"], row.reboot_migration),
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

/// The sustained all-core frequency the newest AWS Graviton families publish, which every size of
/// them reports — the figure the rows above are held to.
const NEWEST_GRAVITON_SUSTAINED_GHZ: f64 = 3.3;

/// Describing an instance type twice reports the same published row: the catalog is a fact, not
/// state a read may move.
///
/// The rows compared are the described types themselves, the envelope's request id aside, which
/// is a value of the CALL rather than of the type.
#[tokio::test]
async fn describing_a_type_twice_reports_the_same_published_row() {
    let (router, _engine) = ec2_query::emulator();
    for instance_type in ["c6i.large", "c6id.metal", "c9gd.16xlarge"] {
        let case = instance_type;
        let first = described_instance_type(case, &router, REGION, instance_type).await;
        let second = described_instance_type(case, &router, REGION, instance_type).await;
        let reported = |body: &str| {
            element(body, "instanceTypeSet").unwrap_or_else(|| {
                panic!("case {case:?}: no <instanceTypeSet> reported, got {body}")
            })
        };
        let (first_row, second_row) = (reported(&first), reported(&second));
        assert_eq!(
            first_row, second_row,
            "case {case:?}: two describes of {instance_type} must report the same row"
        );
    }
}
