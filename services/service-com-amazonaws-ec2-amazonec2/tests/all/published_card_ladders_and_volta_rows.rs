// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` reports about a type's network card, its configurable core
//! counts and its accelerators, driven over the wire this service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test: every per-type figure of a row — the bandwidth its card sustains and
//! the bandwidth that card can reach, the ENA queues each of its interfaces is given, the
//! interface types the card takes, the core counts the type can be configured with, its
//! accelerators, its memory, its local devices and its EBS performance — is the figure AWS
//! publishes for that INSTANCE TYPE. None of them is a function of the size multiplier in the
//! name: two sizes of one family do not scale by it, and two families at one size disagree
//! about every one of them.
//!
//! The tables below span what that rule generalises over: four families on four different
//! hosts (a 50 Gigabit AMD compute ladder, a 25 Gigabit AWS Graviton2 one, a 30 Gigabit
//! Graviton3 one and a 100 Gigabit Intel in-memory-database one) and, within each, the
//! narrowest size, the sizes that burst above their baseline, the sizes whose figure is
//! dedicated, the widest virtualized size and the bare metal size where the family has one —
//! including sizes no report of this defect named (`c6a.4xlarge`, `c6g.4xlarge`,
//! `c7g.2xlarge`, `x2iedn.24xlarge`). The closing tests hold the accelerated row of a
//! network optimized GPU type against every dimension of its published hardware, and check
//! each row's text against the figures of that same row, so no single row can be read as the
//! specification.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    assert_published_ebs, described_instance_type, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member,
    required_instance_type_member,
};

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-east-1";

/// How close two reported figures have to be to count as the same published one: both are
/// written with at most three decimals, so anything below that is the same value.
const TOLERANCE: f64 = 0.001;

/// The published network card of one instance type: one row of the table under test.
#[derive(Debug, Clone, Copy)]
struct PublishedCard {
    /// `c6a.4xlarge` and the like.
    instance_type: &'static str,
    /// The bandwidth the card sustains, in Gbps.
    baseline_gbps: f64,
    /// The bandwidth it can reach, in Gbps.
    peak_gbps: f64,
    /// Those two figures as the published "Network performance" column writes them.
    network_performance: &'static str,
    /// The ENA queues each interface attached to the card is given by default.
    ena_queues: i64,
}

/// Every row of the tables, in one list so each test may walk the whole class.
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
        // The 3rd generation AMD EPYC compute ladder, on a 50 Gigabit host: four sizes that
        // sustain their own share and burst to one 12.5 Gigabit ceiling, then the size that
        // carries that ceiling as its dedicated figure and the sizes that carry the host's own.
        // The queues one interface is given grow with the size up to the eight the adapter
        // hands out.
        row("c6a.large", 0.781, 12.5, "Up to 12.5 Gigabit", 2),
        row("c6a.xlarge", 1.562, 12.5, "Up to 12.5 Gigabit", 4),
        row("c6a.2xlarge", 3.125, 12.5, "Up to 12.5 Gigabit", 8),
        row("c6a.4xlarge", 6.25, 12.5, "Up to 12.5 Gigabit", 8),
        row("c6a.8xlarge", 12.5, 12.5, "12.5 Gigabit", 8),
        row("c6a.32xlarge", 50.0, 50.0, "50 Gigabit", 8),
        row("c6a.metal", 50.0, 50.0, "50 Gigabit", 8),
        // The AWS Graviton2 compute ladder, on a 25 Gigabit host: a baseline ladder that is
        // NOT the size's share of that host — its narrowest size sustains more than its one
        // vCPU's share — and an adapter that gives every size, the one-vCPU one included, the
        // eight queues per interface its hardware carries.
        row("c6g.medium", 0.5, 10.0, "Up to 10 Gigabit", 8),
        row("c6g.large", 0.75, 10.0, "Up to 10 Gigabit", 8),
        row("c6g.xlarge", 1.25, 10.0, "Up to 10 Gigabit", 8),
        row("c6g.4xlarge", 5.0, 10.0, "Up to 10 Gigabit", 8),
        row("c6g.8xlarge", 12.0, 12.0, "12 Gigabit", 8),
        row("c6g.metal", 25.0, 25.0, "25 Gigabit", 8),
        // The AWS Graviton3 compute ladder, on a 30 Gigabit host: TWO burst ceilings rather
        // than one — 12.5 Gigabit at the three narrow sizes and 15 at the two above them — and
        // a queue count that grows a pair per vCPU from the one-vCPU size up.
        row("c7g.medium", 0.52, 12.5, "Up to 12.5 Gigabit", 1),
        row("c7g.large", 0.937, 12.5, "Up to 12.5 Gigabit", 2),
        row("c7g.xlarge", 1.876, 12.5, "Up to 12.5 Gigabit", 4),
        row("c7g.2xlarge", 3.75, 15.0, "Up to 15 Gigabit", 8),
        row("c7g.4xlarge", 7.5, 15.0, "Up to 15 Gigabit", 8),
        row("c7g.16xlarge", 30.0, 30.0, "30 Gigabit", 8),
        // The Intel in-memory-database family, on a 100 Gigabit host: a baseline ladder whose
        // steps are its own (the `2xlarge` sustains more than twice the `xlarge`), a 25 Gigabit
        // ceiling the three narrow sizes burst to, and queues that climb to sixteen on a
        // virtualized size and to the adapter's full thirty-two on the bare metal one.
        row("x2iedn.xlarge", 1.875, 25.0, "Up to 25 Gigabit", 4),
        row("x2iedn.2xlarge", 5.0, 25.0, "Up to 25 Gigabit", 8),
        row("x2iedn.4xlarge", 12.5, 25.0, "Up to 25 Gigabit", 8),
        row("x2iedn.8xlarge", 25.0, 25.0, "25 Gigabit", 16),
        row("x2iedn.16xlarge", 50.0, 50.0, "50 Gigabit", 16),
        row("x2iedn.24xlarge", 75.0, 75.0, "75 Gigabit", 16),
        row("x2iedn.32xlarge", 100.0, 100.0, "100 Gigabit", 16),
        row("x2iedn.metal", 100.0, 100.0, "100 Gigabit", 32),
        // And the network optimized size of the Volta accelerated family, whose one card
        // carries the whole host's 100 Gigabit with a network optimized adapter's queues.
        row("p3dn.24xlarge", 100.0, 100.0, "100 Gigabit", 32),
    ]
}

/// The one card `instance_type` reports, as (baseline Gbps, peak Gbps, text, ENA queues).
async fn reported_card(
    router: &MultiServiceRouter,
    instance_type: &str,
) -> (f64, f64, String, Option<i64>) {
    let case = instance_type;
    let body = described_instance_type(case, router, REGION, instance_type).await;
    let figure = |member: &str| -> f64 {
        instance_type_member_number(case, &body, &["networkInfo", "networkCards", "item", member])
    };
    let path = ["networkInfo", "networkCards", "item", "networkPerformance"];
    let performance = required_instance_type_member(case, &body, &path);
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
        figure("baselineBandwidthInGbps"),
        figure("peakBandwidthInGbps"),
        performance,
        queues,
    )
}

/// Rule: each of the four card members is the figure published for that instance type.
#[tokio::test]
async fn card_ladders_are_published_per_instance_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in published_cards() {
        let case = row.instance_type;
        let (baseline, peak, performance, queues) = reported_card(&router, case).await;
        assert!(
            (baseline - row.baseline_gbps).abs() < TOLERANCE,
            "case {case:?}: expected baselineBandwidthInGbps {}, got {baseline}",
            row.baseline_gbps
        );
        assert!(
            (peak - row.peak_gbps).abs() < TOLERANCE,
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
            "case {case:?}: expected defaultEnaQueueCountPerInterface {}, got {queues:?}",
            row.ena_queues
        );
    }
}

/// Rule, the invariants every row must hold: a card's text is the text OF its own two figures,
/// the type reports the same performance its one card does, and a size that bursts reports a
/// peak above its baseline while a size with a dedicated figure reports the two equal.
#[tokio::test]
async fn a_card_cannot_disagree_with_its_own_figures() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in published_cards() {
        let case = row.instance_type;
        let (baseline, peak, performance, _) = reported_card(&router, case).await;
        let bursts = performance.starts_with("Up to ");
        assert_eq!(
            bursts,
            peak - baseline > TOLERANCE,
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
        let reported = required_instance_type_member(case, &body, &["networkInfo", "networkPerformance"]);
        assert_eq!(
            reported, performance,
            "case {case:?}: the type and its one card report one networkPerformance, got \
             {reported:?} beside {performance:?}"
        );
    }
}

/// Rule, the sharp edge: the published card is NOT a function of the vCPUs the name gives.
/// Three pairs of families meet at one size and disagree — on the figures, on the ceiling they
/// burst to, and on the queues one interface is given.
#[tokio::test]
async fn two_families_at_one_size_publish_different_cards() {
    let (router, _engine) = super::ec2_query::emulator();

    for (left, right) in [
        // One vCPU each: 0.5 Gbps with eight queues per interface beside 0.52 with one.
        ("c6g.medium", "c7g.medium"),
        // Four vCPUs each: three ladders of one generation apart, bursting to 12.5 and to 25.
        ("c6a.xlarge", "x2iedn.xlarge"),
        // 128 vCPUs each: a 50 Gigabit compute host beside a 100 Gigabit memory one.
        ("c6a.32xlarge", "x2iedn.32xlarge"),
    ] {
        let case = format!("{left} beside {right}");
        let (left_baseline, left_peak, left_text, left_queues) = reported_card(&router, left).await;
        let (right_baseline, right_peak, right_text, right_queues) =
            reported_card(&router, right).await;
        let left_vcpus = described_vcpus(&router, left).await;
        let right_vcpus = described_vcpus(&router, right).await;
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

/// Rule: the interface types one card takes are the ordinary interface, plus BOTH forms of the
/// Elastic Fabric Adapter on a type the published list of EFA types names — which is a fact of
/// the type, so two sizes of one family answer differently.
#[tokio::test]
async fn a_card_lists_both_adapter_forms_on_an_efa_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for (case, offered_an_adapter) in [
        ("c6a.48xlarge", true),
        ("c6a.metal", true),
        ("c7g.16xlarge", true),
        ("c7g.metal", true),
        ("x2iedn.32xlarge", true),
        ("x2iedn.metal", true),
        ("p3dn.24xlarge", true),
        ("c6a.8xlarge", false),
        ("c6g.metal", false),
        ("c7g.4xlarge", false),
        ("x2iedn.8xlarge", false),
    ] {
        let body = described_instance_type(case, &router, REGION, case).await;
        let path = ["networkInfo", "networkCards", "item", "interfaceTypeSet"];
        let reported = reported_instance_type_list(case, &body, &path);
        let expected: Vec<&str> = if offered_an_adapter {
            vec!["interface", "efa", "efa-only"]
        } else {
            vec!["interface"]
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the card's interfaceTypeSet {expected:?}, got {reported:?}"
        );
        let efa = required_instance_type_member(case, &body, &["networkInfo", "efaSupported"]);
        assert_eq!(
            efa,
            offered_an_adapter.to_string(),
            "case {case:?}: the card's interface types and efaSupported {efa:?} must agree"
        );
    }
}

/// Rule: the core counts a type can be configured with are the ones AWS publishes for it —
/// a list of its own where its processor offers one, and every count up to its cores where the
/// counts are offered one at a time.
#[tokio::test]
async fn valid_cores_are_the_published_counts_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    // The sizes whose published lists are recorded: two that publish a quarter of ONE of their
    // two processors' cores up to all of them, in eighths of that processor's own count, and
    // then every core of both; one that publishes the even counts from four up to its own; and
    // two that take their cores ALL at once, so the one count they publish is the default.
    // Beside them two sizes whose counts are offered one at a time, which is what every count
    // up to the type's own cores means.
    for (case, expected) in [
        ("c6a.16xlarge", vec![4, 6, 8, 10, 12, 14, 16, 32]),
        ("c6a.32xlarge", vec![8, 12, 16, 20, 24, 28, 32, 64]),
        ("c6a.8xlarge", vec![4, 6, 8, 10, 12, 14, 16]),
        ("c6a.12xlarge", vec![24]),
        ("c6a.48xlarge", vec![96]),
        ("c6a.4xlarge", (1..=8).collect()),
        ("c6g.xlarge", (1..=4).collect()),
    ] {
        let body = described_instance_type(case, &router, REGION, case).await;
        let reported: Vec<i64> = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"])
            .iter()
            .map(|count| {
                count
                    .parse()
                    .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
            })
            .collect();
        let expected: Vec<i64> = expected.iter().map(|count| i64::from(*count)).collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected validCores {expected:?}, got {reported:?}"
        );
        // And the invariants a published list must hold whichever shape it has: it climbs, it
        // never passes the type's own cores, and the default IS one of the counts.
        let cores = instance_type_member_number(case, &body, &["vCpuInfo", "defaultCores"]) as i64;
        assert!(
            reported.windows(2).all(|pair| pair[0] < pair[1]),
            "case {case:?}: validCores {reported:?} must climb"
        );
        assert_eq!(
            reported.last(),
            Some(&cores),
            "case {case:?}: validCores {reported:?} must end at the {cores} cores the type has"
        );
    }
}

/// Rule: hibernation is offered on a size of a family the published prerequisites name whose
/// memory is under the bound they set, and on no size above it — a fact of the type's RAM
/// rather than of its position on the size ladder.
#[tokio::test]
async fn hibernation_follows_the_published_memory_bound() {
    let (router, _engine) = super::ec2_query::emulator();

    for (case, offered) in [
        ("c6a.large", true),
        ("c6a.8xlarge", true),
        ("c6a.12xlarge", true),
        ("c6a.16xlarge", true),
        ("c6a.24xlarge", false),
        ("c6a.48xlarge", false),
        // A bare metal size has no hypervisor to write its memory to the root volume.
        ("c6a.metal", false),
    ] {
        let body = described_instance_type(case, &router, REGION, case).await;
        let reported = required_instance_type_member(case, &body, &["hibernationSupported"]);
        let memory = instance_type_member_number(case, &body, &["memoryInfo", "sizeInMiB"]);
        assert_eq!(
            reported,
            offered.to_string(),
            "case {case:?}: expected hibernationSupported {offered} at {memory} MiB, got \
             {reported:?}"
        );
    }
}

/// Rule: an accelerated row reports the accelerators, the memory, the local devices and the
/// EBS performance AWS publishes for the type — none of which the size multiplier in its name
/// yields.
#[tokio::test]
async fn an_accelerated_row_reports_its_published_hardware() {
    let (router, _engine) = super::ec2_query::emulator();

    let case = "p3dn.24xlarge";
    let body = described_instance_type(case, &router, REGION, case).await;

    for (path, expected) in [
        (vec!["gpuInfo", "gpus", "item", "count"], "8"),
        (vec!["gpuInfo", "gpus", "item", "name"], "V100"),
        (vec!["gpuInfo", "gpus", "item", "manufacturer"], "NVIDIA"),
        (vec!["gpuInfo", "gpus", "item", "logicalGpuCount"], "8"),
        (
            vec!["gpuInfo", "gpus", "item", "memoryInfo", "sizeInMiB"],
            "32768",
        ),
        (vec!["gpuInfo", "totalGpuMemoryInMiB"], "262144"),
        (vec!["memoryInfo", "sizeInMiB"], "786432"),
        (vec!["instanceStorageInfo", "disks", "item", "count"], "2"),
        (
            vec!["instanceStorageInfo", "disks", "item", "sizeInGB"],
            "900",
        ),
        (vec!["instanceStorageInfo", "totalSizeInGB"], "1800"),
        (vec!["ebsInfo", "maximumEbsAttachments"], "17"),
        (vec!["ebsInfo", "attachmentLimitType"], "shared"),
        (vec!["nitroTpmSupport"], "unsupported"),
        (vec!["rebootMigrationSupport"], "unsupported"),
    ] {
        let reported = required_instance_type_member(case, &body, &path);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {path:?} {expected:?}, got {reported:?}"
        );
    }

    // The two figures written as decimals, read as numbers so the claim is about the figure
    // rather than about how many digits it is written with: ONE whole accelerator per partition,
    // and the processor's published sustained frequency.
    for (path, expected) in [
        (
            vec!["gpuInfo", "gpus", "item", "gpuPartitionSize"],
            1.0_f64,
        ),
        (vec!["processorInfo", "sustainedClockSpeedInGhz"], 2.5),
    ] {
        let reported = instance_type_member_number(case, &body, &path);
        assert!(
            (reported - expected).abs() < TOLERANCE,
            "case {case:?}: expected {path:?} {expected}, got {reported}"
        );
    }

    let workloads = reported_instance_type_list(case, &body, &["gpuInfo", "gpus", "item", "workloadSet"]);
    assert_eq!(
        workloads,
        vec!["ml-ai"],
        "case {case:?}: expected the accelerator's workloadSet [\"ml-ai\"], got {workloads:?}"
    );
    let classes = reported_instance_type_list(case, &body, &["supportedUsageClasses"]);
    assert_eq!(
        classes,
        vec!["capacity-block", "on-demand", "spot"],
        "case {case:?}: expected the published usage classes, got {classes:?}"
    );
    assert_published_ebs(case, &body, (19_000.0, 80_000.0, 19_000.0, 80_000.0));

    // The sharp edge: a type of the same family at a size the catalog publishes no accelerator
    // inventory for carries none at all, so the GPU figures above are the TYPE's and not the
    // family's.
    let other = "c6a.32xlarge";
    let body = described_instance_type(other, &router, REGION, other).await;
    let reported = reported_instance_type_member(other, &body, &["gpuInfo", "totalGpuMemoryInMiB"]);
    assert_eq!(
        reported, None,
        "case {other:?}: a type with no published accelerators reports no gpuInfo, got {reported:?}"
    );
}

/// The vCPUs `instance_type` reports, which is what makes two rows the same SIZE.
async fn described_vcpus(router: &MultiServiceRouter, instance_type: &str) -> i64 {
    let case = instance_type;
    let body = described_instance_type(case, router, REGION, instance_type).await;
    instance_type_member_number(case, &body, &["vCpuInfo", "defaultVCpus"]) as i64
}
