// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the network card, the EBS-optimized performance and
//! the configurable core counts of a `flex` instance type and of the first AWS Nitro
//! generation's general purpose families.
//!
//! The rules under test:
//!
//! 1. Every member of a reported row is the fact AWS publishes for THAT instance type, read off
//!    the type's own catalog row rather than computed from the size multiplier in its name.
//! 2. A `flex` size is guaranteed HALF of what the full-share sibling of the same width on the
//!    same host is guaranteed — half the network bandwidth it sustains, half the ENA queues one
//!    of its interfaces is given and half the queues its card holds — while the ceiling it
//!    bursts to is that sibling's own figure, so its published column reads `Up to`, and the
//!    interfaces it attaches and the addresses each of them takes are that sibling's.
//! 3. The ENA queues one interface is given by default are the published count of the adapter
//!    the type's card carries, not a function of the size's vCPUs: every size of a ladder whose
//!    host carries one adapter publishes the same count, from the narrowest to the one that
//!    holds the whole host.
//! 4. The queue LIMITS of a card are reported exactly where the type's row publishes them, and a
//!    type whose queue count is fixed reports none of them rather than an invented figure.
//! 5. `VCpuInfo$ValidCores` carries the core counts AWS publishes for the type — every count its
//!    step and floor describe, or the list its processor's compute complexes are offered in.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness. The rows of each table differ along what its rule generalises over: the silicon and
//! hardware generation (an Intel Xeon 6 host, the first Nitro Intel host, a first generation AMD
//! EPYC host), the share of that host a size is guaranteed (`flex` or full), the place of a size
//! on its ladder (the narrowest size, a burst size, the first dedicated size, a wide share and
//! the size that holds the whole host), whether the adapter's queue count is configurable, and
//! the form of the published core-count list.

use super::ec2_query::{
    self, assert_published_ebs, described_instance_type, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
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

/// One row of the card table: what one instance type's own published row serves for its card.
struct CardRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps`.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkInfo$NetworkPerformance`, the words of the published column, which the single
    /// card of every type here reports as its own.
    performance: &'static str,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    queues: &'static str,
    /// `NetworkCardInfo$MaximumEnaQueueCount` and `$MaximumEnaQueueCountPerInterface`, where the
    /// type's row publishes the limits of its configurable adapter, and `None` for a type whose
    /// queue count is fixed — which reports neither, nor the additional interfaces beside them.
    queue_limits: Option<(&'static str, &'static str)>,
    /// `NetworkCardInfo$MaximumNetworkInterfaces`.
    interfaces: &'static str,
    /// `NetworkInfo$Ipv4AddressesPerInterface`.
    ipv4_addresses: &'static str,
}

/// Rules 1 and 4: each row's type serves the card facts published for that type, and the queue
/// limits appear exactly where its row publishes them.
///
/// The figures are each family's own published "Network performance" column and the pair of Gbps
/// figures behind it, the ENA queue counts of its adapter, and the "IP addresses per network
/// interface per instance type" limits of each size.
#[tokio::test]
async fn a_published_row_serves_the_card_facts_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardRow; 16] = [
        CardRow {
            case: "the narrowest flexible size of an Intel Xeon 6 compute ladder",
            instance_type: "c8i-flex.large",
            baseline_gbps: 0.468,
            peak_gbps: 12.5,
            performance: "Up to 12.5 Gigabit",
            queues: "1",
            queue_limits: Some(("3", "1")),
            interfaces: "3",
            ipv4_addresses: "20",
        },
        CardRow {
            case: "the step above it, guaranteed twice as much under the same ceiling",
            instance_type: "c8i-flex.xlarge",
            baseline_gbps: 0.937,
            peak_gbps: 12.5,
            performance: "Up to 12.5 Gigabit",
            queues: "2",
            queue_limits: Some(("8", "2")),
            interfaces: "4",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the flexible size whose ceiling rises with its width",
            instance_type: "c8i-flex.2xlarge",
            baseline_gbps: 1.875,
            peak_gbps: 15.0,
            performance: "Up to 15 Gigabit",
            queues: "4",
            queue_limits: Some(("16", "4")),
            interfaces: "4",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the flexible size whose vCPUs pass the queues its adapter hands an interface",
            instance_type: "c8i-flex.4xlarge",
            baseline_gbps: 3.75,
            peak_gbps: 15.0,
            performance: "Up to 15 Gigabit",
            queues: "4",
            queue_limits: Some(("32", "8")),
            interfaces: "8",
            ipv4_addresses: "50",
        },
        CardRow {
            case: "the flexible size whose sibling's share is already dedicated",
            instance_type: "c8i-flex.8xlarge",
            baseline_gbps: 7.5,
            peak_gbps: 15.0,
            performance: "Up to 15 Gigabit",
            queues: "4",
            queue_limits: Some(("64", "16")),
            interfaces: "10",
            ipv4_addresses: "50",
        },
        CardRow {
            case: "a wide flexible share of that host, given twice the queues per interface",
            instance_type: "c8i-flex.12xlarge",
            baseline_gbps: 11.25,
            peak_gbps: 22.5,
            performance: "Up to 22.5 Gigabit",
            queues: "8",
            queue_limits: Some(("96", "32")),
            interfaces: "12",
            ipv4_addresses: "50",
        },
        CardRow {
            case: "the widest size of that flexible ladder",
            instance_type: "c8i-flex.16xlarge",
            baseline_gbps: 15.0,
            peak_gbps: 30.0,
            performance: "Up to 30 Gigabit",
            queues: "8",
            queue_limits: Some(("128", "32")),
            interfaces: "16",
            ipv4_addresses: "64",
        },
        CardRow {
            case: "the narrowest size of the first Nitro Intel general purpose ladder",
            instance_type: "m5.large",
            baseline_gbps: 0.75,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "3",
            ipv4_addresses: "10",
        },
        CardRow {
            case: "the first size of that ladder whose share is dedicated",
            instance_type: "m5.8xlarge",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
            performance: "10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "8",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the size of that ladder whose published figure is not a round number",
            instance_type: "m5.12xlarge",
            baseline_gbps: 12.0,
            peak_gbps: 12.0,
            performance: "12 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "8",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the virtualized size of that ladder that holds the whole host",
            instance_type: "m5.24xlarge",
            baseline_gbps: 25.0,
            peak_gbps: 25.0,
            performance: "25 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "15",
            ipv4_addresses: "50",
        },
        CardRow {
            case: "the bare metal size of that host, whose guest drives its adapter itself",
            instance_type: "m5.metal",
            baseline_gbps: 25.0,
            peak_gbps: 25.0,
            performance: "25 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "15",
            ipv4_addresses: "50",
        },
        CardRow {
            case: "the narrowest size of a first generation AMD EPYC general purpose ladder",
            instance_type: "m5a.large",
            baseline_gbps: 0.75,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "3",
            ipv4_addresses: "10",
        },
        CardRow {
            case: "a middle size of that EPYC ladder, still under one ceiling",
            instance_type: "m5a.4xlarge",
            baseline_gbps: 5.0,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "8",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the widest EPYC size that still bursts above its guaranteed share",
            instance_type: "m5a.8xlarge",
            baseline_gbps: 7.5,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "8",
            ipv4_addresses: "30",
        },
        CardRow {
            case: "the EPYC size that holds the whole host",
            instance_type: "m5a.24xlarge",
            baseline_gbps: 20.0,
            peak_gbps: 20.0,
            performance: "20 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: "15",
            ipv4_addresses: "50",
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
        // The card's words and the instance's own are one published column read twice.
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
        for (path, expected) in [
            (card("defaultEnaQueueCountPerInterface").to_vec(), row.queues),
            (card("maximumNetworkInterfaces").to_vec(), row.interfaces),
            (
                vec!["networkInfo", "ipv4AddressesPerInterface"],
                row.ipv4_addresses,
            ),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {} to report {path:?} {expected:?}, got {reported:?}",
                row.instance_type
            );
        }
        // Rule 4: the three members of a configurable adapter are reported together, and a type
        // with a fixed queue count reports none of them.
        for (member, expected) in [
            ("maximumEnaQueueCount", row.queue_limits.map(|pair| pair.0)),
            (
                "maximumEnaQueueCountPerInterface",
                row.queue_limits.map(|pair| pair.1),
            ),
            (
                "additionalFlexibleNetworkInterfaces",
                row.queue_limits.map(|_| "0"),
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

/// Rule 2: along a whole `flex` ladder, every figure the size is GUARANTEED is half its
/// full-share sibling's, while the ceiling it reaches and the interfaces and addresses it
/// attaches are that sibling's own.
///
/// The relation is asserted size by size rather than against written figures, so it holds
/// wherever the two ladders are published — the narrowest size, every burst step, and the sizes
/// whose sibling's share is already dedicated.
#[tokio::test]
async fn a_flex_size_is_guaranteed_half_of_its_full_share_sibling() {
    let (router, _engine) = ec2_query::emulator();
    for size in [
        "large", "xlarge", "2xlarge", "4xlarge", "8xlarge", "12xlarge", "16xlarge",
    ] {
        let case = size;
        let flexible = described_instance_type(
            case,
            &router,
            REGION,
            &format!("c8i-flex.{size}"),
        )
        .await;
        let full_share =
            described_instance_type(case, &router, REGION, &format!("c8i.{size}")).await;
        for member in [
            "defaultEnaQueueCountPerInterface",
            "maximumEnaQueueCount",
            "maximumEnaQueueCountPerInterface",
        ] {
            let guaranteed = instance_type_member_number(case, &flexible, &card(member));
            let sibling = instance_type_member_number(case, &full_share, &card(member));
            assert!(
                (guaranteed * 2.0 - sibling).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected the flexible size's {member} to be half the {sibling} \
                 its full-share sibling publishes, got {guaranteed}"
            );
        }
        let ceiling = instance_type_member_number(case, &flexible, &card("peakBandwidthInGbps"));
        let sibling_ceiling =
            instance_type_member_number(case, &full_share, &card("peakBandwidthInGbps"));
        assert!(
            (ceiling - sibling_ceiling).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected the flexible size to burst to the {sibling_ceiling} Gbps its \
             full-share sibling reaches, got {ceiling}"
        );
        let guaranteed =
            instance_type_member_number(case, &flexible, &card("baselineBandwidthInGbps"));
        assert!(
            guaranteed < ceiling,
            "case {case:?}: expected a flexible size to sustain less than the {ceiling} Gbps it \
             bursts to, got {guaranteed}"
        );
        for path in [
            card("maximumNetworkInterfaces").to_vec(),
            vec!["networkInfo", "ipv4AddressesPerInterface"],
            vec!["networkInfo", "ipv6AddressesPerInterface"],
        ] {
            let guaranteed = required_instance_type_member(case, &flexible, &path);
            let sibling = required_instance_type_member(case, &full_share, &path);
            assert_eq!(
                guaranteed, sibling,
                "case {case:?}: expected the flexible size to attach the same {path:?} as its \
                 full-share sibling, {sibling:?}, got {guaranteed:?}"
            );
        }
    }
}

/// Rule 3: the queues one interface is given are the adapter's published count, so a ladder whose
/// host carries one adapter publishes one count from its narrowest size to the bare metal size —
/// where a per-vCPU figure would climb with the size and stop at the adapter's own ceiling.
#[tokio::test]
async fn one_adapter_s_queue_count_holds_along_its_whole_ladder() {
    let (router, _engine) = ec2_query::emulator();
    // The published count of the adapter the first Nitro generation's network card carries.
    let published = "8";
    for instance_type in [
        "m5.large",
        "m5.xlarge",
        "m5.2xlarge",
        "m5.4xlarge",
        "m5.8xlarge",
        "m5.12xlarge",
        "m5.16xlarge",
        "m5.24xlarge",
        "m5.metal",
        "m5a.large",
        "m5a.xlarge",
        "m5a.2xlarge",
        "m5a.4xlarge",
        "m5a.8xlarge",
        "m5a.12xlarge",
        "m5a.16xlarge",
        "m5a.24xlarge",
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported =
            required_instance_type_member(case, &body, &card("defaultEnaQueueCountPerInterface"));
        assert_eq!(
            reported, published,
            "case {case:?}: expected the card of {instance_type} to report \
             defaultEnaQueueCountPerInterface {published:?} whatever the size's vCPUs, got \
             {reported:?}"
        );
    }
}

/// The four EBS figures AWS publishes for one instance type: the bandwidth and IOPS it
/// sustains, then the bandwidth and IOPS it can reach.
type PublishedEbsFigures = (f64, f64, f64, f64);

/// Rule 1 for the EBS-optimized performance: the four published figures of each row, over two
/// `flex` rows whose published baseline is the table's own row rather than half its full-share
/// sibling's, the rows that ARE half it, and two earlier generations' ladders.
///
/// The figures are each family's rows of the published "Amazon EBS optimized instance types"
/// table.
#[tokio::test]
async fn a_published_row_serves_the_ebs_performance_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, PublishedEbsFigures); 7] = [
        (
            "the narrowest flexible size, whose published row is its own",
            "c8i-flex.large",
            (315.0, 2_500.0, 10_000.0, 40_000.0),
        ),
        (
            "the flexible xlarge, whose published row is its own as well",
            "c8i-flex.xlarge",
            (630.0, 3_600.0, 10_000.0, 40_000.0),
        ),
        (
            "the flexible size whose sibling's bandwidth is dedicated",
            "c8i-flex.8xlarge",
            (5_000.0, 20_000.0, 10_000.0, 40_000.0),
        ),
        (
            "the widest flexible size, whose ceiling rises with it",
            "c8i-flex.16xlarge",
            (10_000.0, 40_000.0, 20_000.0, 80_000.0),
        ),
        (
            "the narrowest size of the first Nitro Intel ladder",
            "m5.large",
            (650.0, 3_600.0, 4_750.0, 18_750.0),
        ),
        (
            "an EPYC size whose IOPS column is not a round number",
            "m5a.2xlarge",
            (1_580.0, 8_333.0, 2_880.0, 16_000.0),
        ),
        (
            "the EPYC size that holds the whole host",
            "m5a.24xlarge",
            (13_750.0, 60_000.0, 13_750.0, 60_000.0),
        ),
    ];

    for (case, instance_type, ebs) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        assert_published_ebs(case, &body, ebs);
    }
}

/// Rule 5: the core counts a type publishes are the ones its hardware is offered with — every
/// count its step and its floor describe, or the list its processor's compute complexes are
/// offered in, which no step describes at all.
///
/// The counts are each family's rows of the published "CPU cores and threads per CPU core per
/// instance type" table.
#[tokio::test]
async fn published_core_counts_are_the_ones_the_type_is_offered() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, Vec<String>); 5] = [
        (
            "a size of one core, which is the one count it publishes",
            "m5.large",
            owned(&["1"]),
        ),
        (
            "a size whose cores are configured two at a time",
            "m5.8xlarge",
            even_counts(2, 16),
        ),
        (
            "the widest virtualized size, whose counts start at a quarter of its own",
            "m5.24xlarge",
            even_counts(4, 48),
        ),
        (
            "an EPYC size whose counts are the multiples of a compute complex's cores",
            "m5a.12xlarge",
            owned(&["6", "12", "18", "24"]),
        ),
        (
            "the EPYC size that holds the whole host, whose list no step describes",
            "m5a.24xlarge",
            owned(&["12", "18", "24", "36", "48"]),
        ),
    ];

    for (case, instance_type, expected) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {instance_type} to publish validCores {expected:?}, got \
             {reported:?}"
        );
    }
}

/// The counts of a size whose cores are configured two at a time, from `first` to `last`.
fn even_counts(first: i32, last: i32) -> Vec<String> {
    (first..=last)
        .step_by(2)
        .map(|cores| cores.to_string())
        .collect()
}

/// A written list of counts, as the reader of the reported list returns them.
fn owned(counts: &[&str]) -> Vec<String> {
    counts.iter().map(|count| (*count).to_string()).collect()
}
