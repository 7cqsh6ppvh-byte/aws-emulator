// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the NETWORK CARD of an instance type and for the
//! core counts the type can be configured with.
//!
//! The rules under test:
//!
//! 1. Every member of a reported network card — the two Gigabit figures, the words of its
//!    "Network performance" column, the ENA queues one interface is given by default, the
//!    queues the card holds, the most one interface may be given, the interfaces the card takes
//!    beyond the published ones and the interfaces it attaches — is the fact AWS publishes for
//!    THAT instance type, read off the type's own catalog row rather than computed from the size
//!    multiplier in its name. Two sizes of one ladder do not stand in the ratio of their sizes:
//!    an adapter hands every size of one family the same queue count whatever its vCPUs, while
//!    another family's count climbs with the share of the host a size holds and stops at the
//!    whole adapter.
//! 2. The queue LIMITS of a card are reported exactly where the type's row publishes them: a
//!    type whose adapter takes a configurable number of queues reports the card's total, the
//!    per-interface ceiling and the additional interfaces together, and a type whose queue count
//!    is fixed reports none of the three rather than an invented figure.
//! 3. `VCpuInfo$ValidCores` carries the core counts AWS publishes for the type: a size that
//!    takes its cores ALL at once publishes the ONE count it has — its default — while a size
//!    whose cores are enabled one at a time publishes every count up to its own.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness, and the rows of each table differ along what its rule generalises over: the
//! silicon and hardware generation (a second generation AMD EPYC host, the same host with local
//! NVMe devices, an Intel Xeon 6 host twice its width), the place of a size on its ladder (the
//! narrowest size, a burst size below the family's dedicated share, the first dedicated size, a
//! wide share, the size that holds the whole host and the bare metal size of that width),
//! whether the adapter's queue count is configurable, and the core count a size is offered.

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

/// One row of the table: what one instance type's own published row serves for its card.
struct CardRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps`.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkInfo$NetworkPerformance`, the words of the published column, which the single
    /// card of these types reports as its own.
    performance: &'static str,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    queues: &'static str,
    /// `NetworkCardInfo$MaximumEnaQueueCount` and `$MaximumEnaQueueCountPerInterface`, where the
    /// type's row publishes the limits of its configurable adapter, and `None` for a type whose
    /// queue count is fixed — which reports neither, nor the additional interfaces beside them.
    queue_limits: Option<(&'static str, &'static str)>,
    /// `NetworkCardInfo$MaximumNetworkInterfaces`, where the published figure for the type is
    /// its own rather than the one its step of the size ladder carries.
    interfaces: Option<&'static str>,
}

/// Rules 1 and 2: each row's type serves the card facts published for that type, and the queue
/// limits appear exactly where its row publishes them.
///
/// The figures are each family's own published "Network performance" column and the pair of
/// Gbps figures behind it, the ENA queue counts of its adapter and the interfaces each size
/// attaches — read here through the catalog `crate::state::instance_type_info` projects.
#[tokio::test]
async fn a_published_row_serves_the_card_facts_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardRow; 14] = [
        CardRow {
            case: "the narrowest size of a second generation AMD EPYC ladder",
            instance_type: "c5a.large",
            baseline_gbps: 0.75,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "the step above it, whose sustained share doubles under one ceiling",
            instance_type: "c5a.xlarge",
            baseline_gbps: 1.25,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "a size of that ladder whose vCPUs already reach the adapter's queue count",
            instance_type: "c5a.2xlarge",
            baseline_gbps: 2.5,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "the first size of that ladder whose share is dedicated",
            instance_type: "c5a.8xlarge",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
            performance: "10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "the size of that ladder that holds the whole host",
            instance_type: "c5a.24xlarge",
            baseline_gbps: 20.0,
            peak_gbps: 20.0,
            performance: "20 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "the same host with local NVMe devices, at its narrowest size",
            instance_type: "c5ad.large",
            baseline_gbps: 0.75,
            peak_gbps: 10.0,
            performance: "Up to 10 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "that same host's widest size, which publishes the one adapter count too",
            instance_type: "c5ad.24xlarge",
            baseline_gbps: 20.0,
            peak_gbps: 20.0,
            performance: "20 Gigabit",
            queues: "8",
            queue_limits: None,
            interfaces: None,
        },
        CardRow {
            case: "the narrowest size of an Intel Xeon 6 ladder, whose queues are configurable",
            instance_type: "c8id.large",
            baseline_gbps: 0.937,
            peak_gbps: 12.5,
            performance: "Up to 12.5 Gigabit",
            queues: "2",
            queue_limits: Some(("6", "2")),
            interfaces: None,
        },
        CardRow {
            case: "the step above it, given a queue per vCPU under the same ceiling",
            instance_type: "c8id.xlarge",
            baseline_gbps: 1.875,
            peak_gbps: 12.5,
            performance: "Up to 12.5 Gigabit",
            queues: "4",
            queue_limits: Some(("16", "4")),
            interfaces: None,
        },
        CardRow {
            case: "the size whose vCPUs reach where that per-vCPU ladder stops",
            instance_type: "c8id.2xlarge",
            baseline_gbps: 3.75,
            peak_gbps: 15.0,
            performance: "Up to 15 Gigabit",
            queues: "8",
            queue_limits: Some(("32", "8")),
            interfaces: None,
        },
        CardRow {
            case: "the first size of that ladder whose share is dedicated",
            instance_type: "c8id.8xlarge",
            baseline_gbps: 15.0,
            peak_gbps: 15.0,
            performance: "15 Gigabit",
            queues: "8",
            queue_limits: Some(("128", "32")),
            interfaces: Some("10"),
        },
        CardRow {
            case: "the first wide share of that host, given twice the queues per interface",
            instance_type: "c8id.12xlarge",
            baseline_gbps: 22.5,
            peak_gbps: 22.5,
            performance: "22.5 Gigabit",
            queues: "16",
            queue_limits: Some(("192", "64")),
            interfaces: Some("12"),
        },
        CardRow {
            case: "the virtualized size that holds the whole host, given the whole adapter",
            instance_type: "c8id.96xlarge",
            baseline_gbps: 100.0,
            peak_gbps: 100.0,
            performance: "100 Gigabit",
            queues: "32",
            queue_limits: Some(("1536", "128")),
            interfaces: Some("24"),
        },
        CardRow {
            case: "the bare metal size of that width, whose guest drives that adapter itself",
            instance_type: "c8id.metal-96xl",
            baseline_gbps: 100.0,
            peak_gbps: 100.0,
            performance: "100 Gigabit",
            queues: "32",
            queue_limits: Some(("1536", "128")),
            interfaces: Some("24"),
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
        let queues =
            required_instance_type_member(case, &body, &card("defaultEnaQueueCountPerInterface"));
        assert_eq!(
            queues, row.queues,
            "case {case:?}: expected the card of {} to report \
             defaultEnaQueueCountPerInterface {:?}, got {queues:?}",
            row.instance_type, row.queues
        );
        // Rule 2: the three members of a configurable adapter are reported together, and a type
        // with a fixed queue count reports none of them.
        let limits = [
            ("maximumEnaQueueCount", row.queue_limits.map(|pair| pair.0)),
            (
                "maximumEnaQueueCountPerInterface",
                row.queue_limits.map(|pair| pair.1),
            ),
            (
                "additionalFlexibleNetworkInterfaces",
                row.queue_limits.map(|_| "0"),
            ),
        ];
        for (member, expected) in limits {
            let reported = reported_instance_type_member(case, &body, &card(member));
            assert_eq!(
                reported.as_deref(),
                expected,
                "case {case:?}: expected the card of {} to report {member} {expected:?}, got \
                 {reported:?}",
                row.instance_type
            );
        }
        if let Some(expected) = row.interfaces {
            let reported =
                required_instance_type_member(case, &body, &card("maximumNetworkInterfaces"));
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the card of {} to report maximumNetworkInterfaces \
                 {expected:?}, got {reported:?}",
                row.instance_type
            );
        }
    }
}

/// Rule 3: the core counts a type publishes are the ones it can be configured with — the one
/// count a size that takes its cores all at once has, and every count up to its own where its
/// cores are enabled one at a time.
#[tokio::test]
async fn published_core_counts_are_the_ones_the_type_is_offered() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, &[&str]); 6] = [
        (
            "a burstable size whose two vCPUs are one core",
            "t3.nano",
            &["1"],
        ),
        (
            "a burstable size of two cores, which it takes together",
            "t3.xlarge",
            &["2"],
        ),
        (
            "the widest burstable size, whose four cores come as one count",
            "t3.2xlarge",
            &["4"],
        ),
        (
            "an AMD EPYC size that takes its cores all at once",
            "c5a.4xlarge",
            &["8"],
        ),
        (
            "the EPYC size that holds the whole host",
            "c5a.24xlarge",
            &["48"],
        ),
        (
            "a narrower EPYC size, whose cores are enabled one at a time",
            "c5a.2xlarge",
            &["1", "2", "3", "4"],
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

/// The invariant behind rule 1 for a configurable adapter: along one ladder the queues an
/// interface is given never fall as the size grows, never pass the ceiling the size's own row
/// publishes, and never pass the queues the whole card holds.
#[tokio::test]
async fn a_configurable_adapter_s_queue_counts_hold_along_its_ladder() {
    let (router, _engine) = ec2_query::emulator();
    let ladder = [
        "c8id.large",
        "c8id.xlarge",
        "c8id.2xlarge",
        "c8id.4xlarge",
        "c8id.8xlarge",
        "c8id.12xlarge",
        "c8id.16xlarge",
        "c8id.24xlarge",
        "c8id.32xlarge",
        "c8id.48xlarge",
        "c8id.96xlarge",
    ];
    let mut previous_default = 0.0;
    for instance_type in ladder {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let default =
            instance_type_member_number(case, &body, &card("defaultEnaQueueCountPerInterface"));
        let ceiling =
            instance_type_member_number(case, &body, &card("maximumEnaQueueCountPerInterface"));
        let per_card = instance_type_member_number(case, &body, &card("maximumEnaQueueCount"));
        assert!(
            default >= previous_default,
            "case {case:?}: expected the default queue count not to fall below the \
             {previous_default} of the narrower size, got {default}"
        );
        assert!(
            default <= ceiling,
            "case {case:?}: expected the default queue count to stay at or under the published \
             ceiling {ceiling}, got {default}"
        );
        assert!(
            ceiling <= per_card,
            "case {case:?}: expected the per-interface ceiling to stay at or under the \
             {per_card} queues the card holds, got {ceiling}"
        );
        previous_default = default;
    }
}
