// SPDX-License-Identifier: CC0-1.0

//! What the compute optimized families of the seventh and eighth hardware generations publish,
//! driven over the wire this service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test: every per-type figure `DescribeInstanceTypes` reports is the one AWS
//! PUBLISHES for that instance type — the bandwidth its network card sustains and the bandwidth
//! it can reach (`NetworkCardInfo$BaselineBandwidthInGbps` / `$PeakBandwidthInGbps`), the text
//! of those two figures (`$NetworkPerformance`), the ENA queues each of its interfaces is given
//! by default (`$DefaultEnaQueueCountPerInterface`), the core counts it can be configured with
//! (`VCpuInfo$ValidCores`), the extra features of its processor
//! (`ProcessorInfo$SupportedFeatures`), its local store, the megabytes its EBS baseline carries
//! (`EbsOptimizedInfo$BaselineThroughputInMBps`) and the host features it is offered
//! (`InstanceTypeInfo$PhcSupport` / `$RebootMigrationSupport` / `$AutoRecoverySupported`) —
//! never a figure computed from the vCPUs its NAME gives.
//!
//! The tables below span what that rule generalises over: seven families on four different
//! hosts (a 4th generation AMD EPYC compute ladder, the AWS Graviton3 one with local NVMe
//! devices, the 200 Gigabit Graviton3E network optimized one, the 4th generation Intel one with
//! its `flex` variant, and the Graviton4 ladder with and without local devices), and, within
//! each, the narrowest size, the sizes that burst above their baseline, the sizes whose figure
//! is dedicated, the widest virtualized size and a bare metal size where the family has one.
//! The later tests hold two families at ONE size against each other, so no single row can be
//! read as the specification.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    MEGABITS_PER_MEGABYTE, described_instance_type, elements, instance_type_member_number, owned,
    reported_instance_type_list, reported_instance_type_member, required,
};

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-east-1";

/// How close two bandwidth figures must be to count as the same published figure.
const BANDWIDTH_TOLERANCE: f64 = 0.0005;

/// The published network card of one instance type.
#[derive(Debug, Clone, Copy)]
struct PublishedCard {
    /// `c7a.12xlarge` and the like.
    instance_type: &'static str,
    /// The bandwidth the card sustains, in Gbps.
    baseline_gbps: f64,
    /// The bandwidth it can reach, in Gbps.
    peak_gbps: f64,
    /// Those two figures as the published table writes the column.
    network_performance: &'static str,
    /// The ENA queues each interface attached to the card is given by default.
    ena_queues: i64,
}

/// Every row of the tables below, in one list so each test may walk the whole class.
fn published_cards() -> Vec<PublishedCard> {
    let row = |instance_type, baseline_gbps, peak_gbps, network_performance, ena_queues| {
        PublishedCard {
            instance_type,
            baseline_gbps,
            peak_gbps,
            network_performance,
            ena_queues,
        }
    };
    vec![
        // The 4th generation AMD EPYC compute ladder: the sizes below the family's dedicated
        // share sustain their own figure under one 12.5 Gigabit ceiling and are given a queue
        // per vCPU, the dedicated sizes carry the figure they sustain, and the two widest
        // virtualized sizes and the bare metal size of the same width are given twice the
        // queues the per-vCPU count stops at.
        row("c7a.medium", 0.39, 12.5, "Up to 12.5 Gigabit", 1),
        row("c7a.large", 0.781, 12.5, "Up to 12.5 Gigabit", 2),
        row("c7a.xlarge", 1.562, 12.5, "Up to 12.5 Gigabit", 4),
        row("c7a.4xlarge", 6.25, 12.5, "Up to 12.5 Gigabit", 8),
        row("c7a.8xlarge", 12.5, 12.5, "12.5 Gigabit", 8),
        row("c7a.24xlarge", 37.5, 37.5, "37.5 Gigabit", 8),
        row("c7a.32xlarge", 50.0, 50.0, "50 Gigabit", 16),
        row("c7a.metal-48xl", 50.0, 50.0, "50 Gigabit", 16),
        // The AWS Graviton3 compute ladder with local NVMe devices, on a 30 Gigabit host: two
        // burst ceilings rather than one, and a narrowest size that sustains MORE than its
        // vCPUs' share of the host.
        row("c7gd.medium", 0.52, 12.5, "Up to 12.5 Gigabit", 1),
        row("c7gd.large", 0.937, 12.5, "Up to 12.5 Gigabit", 2),
        row("c7gd.2xlarge", 3.75, 15.0, "Up to 15 Gigabit", 8),
        row("c7gd.4xlarge", 7.5, 15.0, "Up to 15 Gigabit", 8),
        row("c7gd.8xlarge", 15.0, 15.0, "15 Gigabit", 8),
        row("c7gd.metal", 30.0, 30.0, "30 Gigabit", 8),
        // The Graviton3E network optimized family, on a 200 Gigabit host: a burst ceiling of
        // its own at every narrow size, and an adapter that hands an interface far more queues
        // than the compute ladder's does.
        row("c7gn.medium", 3.125, 25.0, "Up to 25 Gigabit", 1),
        row("c7gn.xlarge", 12.5, 40.0, "Up to 40 Gigabit", 4),
        row("c7gn.4xlarge", 50.0, 50.0, "50 Gigabit", 16),
        row("c7gn.8xlarge", 100.0, 100.0, "100 Gigabit", 32),
        row("c7gn.metal", 200.0, 200.0, "200 Gigabit", 32),
        // The 4th generation Intel compute ladder, on the same 192-vCPU host the AMD one is
        // carved out of but with its own figures, and its `flex` variant, which is guaranteed
        // HALF of what the full-share sibling of the same size is — bandwidth and queues alike.
        row("c7i.large", 0.781, 12.5, "Up to 12.5 Gigabit", 2),
        row("c7i.xlarge", 1.562, 12.5, "Up to 12.5 Gigabit", 4),
        row("c7i.12xlarge", 18.75, 18.75, "18.75 Gigabit", 8),
        row("c7i.48xlarge", 50.0, 50.0, "50 Gigabit", 16),
        row("c7i-flex.large", 0.39, 12.5, "Up to 12.5 Gigabit", 1),
        row("c7i-flex.xlarge", 0.781, 12.5, "Up to 12.5 Gigabit", 2),
        row("c7i-flex.8xlarge", 6.25, 12.5, "Up to 12.5 Gigabit", 4),
        row("c7i-flex.12xlarge", 9.375, 18.75, "Up to 18.75 Gigabit", 4),
        row("c7i-flex.16xlarge", 12.5, 25.0, "Up to 25 Gigabit", 4),
        // The Graviton4 ladder, with and without local devices: the same cards on both, a
        // dedicated share that stops growing with the vCPUs above the `16xlarge`, and a bare
        // metal size whose interfaces are given the queues its card holds rather than a
        // per-vCPU share — twice what the widest VIRTUALIZED size of the same host publishes.
        row("c8g.medium", 0.52, 12.5, "Up to 12.5 Gigabit", 1),
        row("c8g.xlarge", 1.875, 12.5, "Up to 12.5 Gigabit", 4),
        row("c8g.4xlarge", 7.5, 15.0, "Up to 15 Gigabit", 8),
        row("c8g.24xlarge", 40.0, 40.0, "40 Gigabit", 8),
        row("c8g.48xlarge", 50.0, 50.0, "50 Gigabit", 16),
        row("c8g.metal-24xl", 40.0, 40.0, "40 Gigabit", 32),
        row("c8gd.medium", 0.52, 12.5, "Up to 12.5 Gigabit", 1),
        row("c8gd.xlarge", 1.875, 12.5, "Up to 12.5 Gigabit", 4),
        row("c8gd.24xlarge", 40.0, 40.0, "40 Gigabit", 8),
        row("c8gd.metal-48xl", 50.0, 50.0, "50 Gigabit", 32),
    ]
}

/// The one card `instance_type` reports, as (baseline Gbps, peak Gbps, text, ENA queues).
async fn reported_card(
    router: &MultiServiceRouter,
    instance_type: &str,
) -> (f64, f64, String, Option<i64>) {
    let case = instance_type;
    let body = described_instance_type(case, router, REGION, instance_type).await;
    let number = |member: &str| -> f64 {
        instance_type_member_number(case, &body, &["networkInfo", "networkCards", "item", member])
    };
    let path = ["networkInfo", "networkCards", "item", "networkPerformance"];
    let performance = reported_instance_type_member(case, &body, &path).unwrap_or_else(|| {
        panic!("case {case:?}: the one network card reports its networkPerformance, got {body}")
    });
    let path = [
        "networkInfo",
        "networkCards",
        "item",
        "defaultEnaQueueCountPerInterface",
    ];
    let queues = reported_instance_type_member(case, &body, &path).map(|queues| {
        queues
            .parse::<i64>()
            .unwrap_or_else(|_| panic!("case {case:?}: a queue count, got {queues:?}"))
    });
    (
        number("baselineBandwidthInGbps"),
        number("peakBandwidthInGbps"),
        performance,
        queues,
    )
}

/// The vCPUs `instance_type` reports, which is what makes two rows the same SIZE.
async fn reported_vcpus(router: &MultiServiceRouter, instance_type: &str) -> i64 {
    let case = instance_type;
    let body = described_instance_type(case, router, REGION, instance_type).await;
    let vcpu_info = required(case, &body, "vCpuInfo");
    let reported = required(case, &vcpu_info, "defaultVCpus");
    reported
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: a vCPU count, got {reported:?}"))
}

/// Rule: each of the four card members is the figure published for that instance type.
#[tokio::test]
async fn card_rows_are_published_per_instance_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in published_cards() {
        let case = row.instance_type;
        let (baseline, peak, performance, queues) = reported_card(&router, case).await;
        assert!(
            (baseline - row.baseline_gbps).abs() < BANDWIDTH_TOLERANCE,
            "case {case:?}: expected baselineBandwidthInGbps {}, got {baseline}",
            row.baseline_gbps
        );
        assert!(
            (peak - row.peak_gbps).abs() < BANDWIDTH_TOLERANCE,
            "case {case:?}: expected peakBandwidthInGbps {}, got {peak}",
            row.peak_gbps
        );
        assert_eq!(
            performance, row.network_performance,
            "case {case:?}: expected the card's networkPerformance {:?}, got {performance:?}",
            row.network_performance
        );
        assert_eq!(
            queues,
            Some(row.ena_queues),
            "case {case:?}: expected defaultEnaQueueCountPerInterface {:?}, got {queues:?}",
            row.ena_queues
        );
    }
}

/// Rule, the invariants every row of the class must hold: a card's text is the text OF its own
/// two figures, a size that bursts reports a peak above the baseline while a size with a
/// dedicated share reports the two equal, and a card that takes an Elastic Fabric Adapter takes
/// BOTH forms of it beside an ordinary interface.
#[tokio::test]
async fn a_card_cannot_disagree_with_its_own_figures() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in published_cards() {
        let case = row.instance_type;
        let (baseline, peak, performance, _) = reported_card(&router, case).await;
        let bursts = performance.starts_with("Up to ");
        assert_eq!(
            bursts,
            peak - baseline > BANDWIDTH_TOLERANCE,
            "case {case:?}: {performance:?} must say \"Up to\" exactly when the peak {peak} is \
             above the baseline {baseline}"
        );
        let figure = if bursts { peak } else { baseline };
        let written = performance
            .trim_start_matches("Up to ")
            .trim_end_matches(" Gigabit");
        let written: f64 = written
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: a Gigabit figure, got {performance:?}"));
        assert!(
            (written - figure).abs() < 0.01,
            "case {case:?}: {performance:?} must write the figure {figure}, got {written}"
        );

        let body = described_instance_type(case, &router, REGION, case).await;
        let network_info = required(case, &body, "networkInfo");
        let efa = required(case, &network_info, "efaSupported") == "true";
        let path = ["networkInfo", "networkCards", "item", "interfaceTypeSet"];
        let interface_types = reported_instance_type_list(case, &body, &path);
        let expected = if efa {
            owned(&["interface", "efa", "efa-only"])
        } else {
            owned(&["interface"])
        };
        assert_eq!(
            interface_types, expected,
            "case {case:?}: expected interfaceTypeSet {expected:?}, got {interface_types:?}"
        );
    }
}

/// Rule, the sharp edge: the published card is NOT a function of the vCPUs the name gives.
/// Four pairs of families meet at one size and disagree — on the figures, on whether the size
/// bursts at all, and on the queues one interface is given.
#[tokio::test]
async fn two_families_at_one_size_publish_different_cards() {
    let (router, _engine) = super::ec2_query::emulator();

    for (left, right) in [
        // One vCPU each: 0.39 Gigabit of a 50 Gigabit host beside 0.52 of a 30 Gigabit one.
        ("c7a.medium", "c7gd.medium"),
        // 16 vCPUs each: one sustains 6.25 under a 12.5 ceiling, the other 7.5 under 15.
        ("c7a.4xlarge", "c7gd.4xlarge"),
        // 4 vCPUs each: one sustains 1.562 under a 12.5 ceiling, the other 12.5 under 40.
        ("c7i.xlarge", "c7gn.xlarge"),
        // 48 vCPUs each: one carries a dedicated 18.75, the `flex` variant half of it and
        // bursts to that same figure, with fewer queues per interface.
        ("c7i.12xlarge", "c7i-flex.12xlarge"),
    ] {
        let case = format!("{left} beside {right}");
        let (left_baseline, left_peak, left_text, left_queues) = reported_card(&router, left).await;
        let (right_baseline, right_peak, right_text, right_queues) =
            reported_card(&router, right).await;
        let left_vcpus = reported_vcpus(&router, left).await;
        let right_vcpus = reported_vcpus(&router, right).await;
        assert_eq!(
            left_vcpus, right_vcpus,
            "case {case:?}: both rows must be the same size, got {left_vcpus} and {right_vcpus} \
             vCPUs"
        );
        assert_ne!(
            (
                format!("{left_baseline}"),
                format!("{left_peak}"),
                left_text.clone(),
                left_queues
            ),
            (
                format!("{right_baseline}"),
                format!("{right_peak}"),
                right_text.clone(),
                right_queues
            ),
            "case {case:?}: two families of one size publish different cards"
        );
    }
}

/// Rule: the core counts a type can be configured with are the list published for THAT type —
/// a ladder of two cores per socket upward on a size whose cores sit on two processor sockets,
/// every count up to its default on a size that holds one socket, and the single count a size
/// that takes its cores all at once publishes.
#[tokio::test]
async fn the_published_core_ladder_is_the_types_own() {
    let (router, _engine) = super::ec2_query::emulator();

    let two_socket_ladder = |cores: i64| (2..=cores / 2).map(|step| step * 2).collect::<Vec<_>>();
    for (instance_type, expected) in [
        ("c7i.48xlarge", two_socket_ladder(96)),
        ("c8g.48xlarge", two_socket_ladder(192)),
        ("c8gd.48xlarge", two_socket_ladder(192)),
        ("c7i.24xlarge", (1..=48).collect()),
        ("c8g.12xlarge", (1..=48).collect()),
        ("c7a.48xlarge", vec![192]),
        ("c7gd.medium", vec![1]),
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported: Vec<i64> = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"])
            .iter()
            .map(|count| {
                count
                    .parse()
                    .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected validCores {expected:?}, got {reported:?}"
        );
    }
}

/// Rule: the extra processor features a type publishes are the ones published for it — a
/// virtualized size of the 4th generation Intel families publishes both of them, and a bare
/// metal size of the same host, which runs the caller's software with no hypervisor under it,
/// publishes none.
#[tokio::test]
async fn a_virtualized_intel_size_publishes_both_processor_features() {
    let (router, _engine) = super::ec2_query::emulator();

    for instance_type in [
        "c7i.large",
        "c7i.8xlarge",
        "c7i.48xlarge",
        "c7i-flex.large",
        "c7i-flex.16xlarge",
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported =
            reported_instance_type_list(case, &body, &["processorInfo", "supportedFeatures"]);
        let expected = owned(&["nested-virtualization", "metal-compatibility"]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected supportedFeatures {expected:?}, got {reported:?}"
        );
    }

    for instance_type in ["c7i.metal-24xl", "c7i.metal-48xl"] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported =
            reported_instance_type_list(case, &body, &["processorInfo", "supportedFeatures"]);
        assert!(
            reported.is_empty(),
            "case {case:?}: expected no supportedFeatures, got {reported:?}"
        );
    }
}

/// Rule: a family whose local store cannot be carried over to another host publishes the host
/// features that carrying it over would need as unsupported, and the clock of its hardware
/// generation as supported — while the store it publishes is the one its specification carries
/// for the size rather than a multiple of it.
#[tokio::test]
async fn the_local_store_family_publishes_its_own_host_features() {
    let (router, _engine) = super::ec2_query::emulator();

    for instance_type in [
        "c7gd.medium",
        "c7gd.2xlarge",
        "c7gd.16xlarge",
        "c7gd.metal",
        "c8gd.large",
        "c8gd.metal-48xl",
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        for (member, expected) in [
            ("phcSupport", "supported"),
            ("rebootMigrationSupport", "unsupported"),
            ("autoRecoverySupported", "false"),
        ] {
            let reported = required(case, &body, member);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {member} {expected:?}, got {reported:?}"
            );
        }
    }

    for (instance_type, devices, gb_each) in [
        ("c7gd.medium", 1, 59.0),
        ("c7gd.2xlarge", 1, 474.0),
        ("c7gd.12xlarge", 2, 1_425.0),
        ("c8gd.2xlarge", 1, 474.0),
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let storage = required(case, &body, "instanceStorageInfo");
        let total = instance_type_member_number(case, &body, &["instanceStorageInfo", "totalSizeInGB"]);
        assert!(
            (total - gb_each * f64::from(devices)).abs() < f64::EPSILON,
            "case {case:?}: expected totalSizeInGB {}, got {total}",
            gb_each * f64::from(devices)
        );
        let disks = elements(&required(case, &storage, "disks"), "item");
        assert_eq!(
            disks.len(),
            1,
            "case {case:?}: expected one kind of local device, got {disks:?}"
        );
        let reported = required(case, &disks[0], "count");
        assert_eq!(
            reported,
            devices.to_string(),
            "case {case:?}: expected {devices} local devices, got {reported:?}"
        );
        let size = required(case, &disks[0], "sizeInGB");
        assert_eq!(
            size,
            format!("{gb_each:.0}"),
            "case {case:?}: expected a device of {gb_each:.0} GB, got {size:?}"
        );
    }
}

/// Rule: the two readings of one published EBS baseline are the SAME figure in two units,
/// except where the published figure carries a fraction of an Mbps — the integer Mbps member
/// reports the whole Mbps below it, so the megabytes the other member publishes are those of
/// the whole figure and are above the ones the truncated Mbps would give.
#[tokio::test]
async fn the_published_ebs_baseline_reads_the_same_in_both_units() {
    let (router, _engine) = super::ec2_query::emulator();

    for (instance_type, fractional) in [
        ("c7gd.medium", false),
        ("c7gd.xlarge", true),
        ("c7gd.2xlarge", false),
        ("c7i.xlarge", false),
        ("c8g.4xlarge", false),
    ] {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let path = ["ebsInfo", "ebsOptimizedInfo", "baselineBandwidthInMbps"];
        let mbps = instance_type_member_number(case, &body, &path);
        let path = ["ebsInfo", "ebsOptimizedInfo", "baselineThroughputInMBps"];
        let megabytes = instance_type_member_number(case, &body, &path);
        let from_mbps = mbps / MEGABITS_PER_MEGABYTE;
        if fractional {
            assert!(
                megabytes > from_mbps,
                "case {case:?}: expected baselineThroughputInMBps above the {from_mbps} the \
                 truncated {mbps} Mbps gives, got {megabytes}"
            );
            assert!(
                megabytes - from_mbps < 1.0,
                "case {case:?}: expected baselineThroughputInMBps within a megabyte of \
                 {from_mbps}, got {megabytes}"
            );
        } else {
            assert!(
                (megabytes - from_mbps).abs() < f64::EPSILON,
                "case {case:?}: expected baselineThroughputInMBps {from_mbps}, got {megabytes}"
            );
        }
    }
}
