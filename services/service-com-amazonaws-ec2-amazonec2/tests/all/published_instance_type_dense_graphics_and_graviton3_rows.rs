// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the dense HDD storage, memory-rich graphics, Intel
//! storage optimized and Graviton3 general purpose families: the hardware facts AWS publishes
//! per instance type, rather than figures computed from the family and size in the type's name.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness.
//!
//! The rules under test:
//!
//! 1. A network card reports the bandwidth published for ITS instance type — the Gigabit the
//!    type sustains and the Gigabit it reaches — so two sizes of one family do not stand in the
//!    ratio of their sizes and a size whose published column names a ceiling still reports the
//!    share it sustains under it.
//! 2. The ENA queues one interface is given by default are a figure of the adapter the type's
//!    card carries, published per instance type: a family whose adapter hands out one count
//!    publishes it at every size of its ladder, and a generation whose count grows with the
//!    size publishes the count of each size.
//! 3. Whether an instance is migrated to another host on a user-initiated reboot
//!    (`InstanceTypeInfo$RebootMigrationSupport`), the addresses an interface attached from a
//!    secondary network takes (`NetworkInfo$Ipv4AddressesPerSecondaryInterface`), the
//!    processor's sustained frequency and the workloads an accelerator is published for
//!    (`GpuDeviceInfo$Workloads`) are facts of the type, served from its published row.
//! 4. The core counts a type publishes (`VCpuInfo$ValidCores`) are the counts its hardware is
//!    offered with: every count up to its cores where they are taken one at a time, and the
//!    multiples of its processor sockets where they are taken one per socket.
//! 5. `EbsOptimizedInfo$BaselineBandwidthInMbps` and `$BaselineThroughputInMBps` are one
//!    published figure in two units: the integer member reports the whole Mbps and the
//!    megabytes carry the published figure whole, digits the Mbps member cannot hold included.

use super::ec2_query::{
    self, described_instance_type, instance_type_member_number, reported_instance_type_list,
    reported_instance_type_member, required_instance_type_member,
};

/// The Region the catalog is read for.
const REGION: &str = "us-west-2";

/// The member path of one member of the type's first (and, for every type below, only) network
/// card, in the shape the harness's readers take.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// What one type's card publishes: the pair of Gigabit figures and the queues one interface is
/// given by default.
struct CardRow {
    case: &'static str,
    instance_type: &'static str,
    baseline_gbps: f64,
    peak_gbps: f64,
    default_queues: &'static str,
}

/// Rules 1 and 2, over the four families' ladders.
///
/// The rows differ along what the rules generalise over: the family (a previous generation dense
/// HDD one on the Xen hypervisor, an Intel storage optimized one, and the Graviton3 general
/// purpose one with local NVMe), the place of a size on its ladder (the smallest size, a middle
/// size that bursts above the share it sustains, the first size whose bandwidth is dedicated,
/// and the bare metal size that holds the whole host) and the adapter's own queue count (one
/// count across a whole ladder against a count that grows with the size). The figures are each
/// family's published network column and the ENA queue counts of its adapter, read here through
/// the catalog `crate::state::instance_type_info` projects.
#[tokio::test]
async fn a_card_serves_the_bandwidth_and_queues_published_for_its_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [CardRow; 14] = [
        CardRow {
            case: "the smallest size of the dense HDD family, whose column names no figure",
            instance_type: "d2.xlarge",
            baseline_gbps: 1.25,
            peak_gbps: 2.8,
            default_queues: "8",
        },
        CardRow {
            case: "the next step up that ladder",
            instance_type: "d2.2xlarge",
            baseline_gbps: 2.5,
            peak_gbps: 10.0,
            default_queues: "8",
        },
        CardRow {
            case: "the step above it, which sustains twice as much",
            instance_type: "d2.4xlarge",
            baseline_gbps: 5.0,
            peak_gbps: 10.0,
            default_queues: "8",
        },
        CardRow {
            case: "the dense HDD size that holds the whole host",
            instance_type: "d2.8xlarge",
            baseline_gbps: 10.0,
            peak_gbps: 10.0,
            default_queues: "8",
        },
        CardRow {
            case: "the smallest Intel storage optimized size, whose figure is its own",
            instance_type: "i4i.large",
            baseline_gbps: 0.781,
            peak_gbps: 10.0,
            default_queues: "2",
        },
        CardRow {
            case: "the size above it, under the same ceiling",
            instance_type: "i4i.xlarge",
            baseline_gbps: 1.875,
            peak_gbps: 10.0,
            default_queues: "4",
        },
        CardRow {
            case: "a size that sustains its step of the host and names a higher ceiling",
            instance_type: "i4i.2xlarge",
            baseline_gbps: 4.687,
            peak_gbps: 12.0,
            default_queues: "8",
        },
        CardRow {
            case: "the widest Intel storage optimized size that still bursts",
            instance_type: "i4i.4xlarge",
            baseline_gbps: 9.375,
            peak_gbps: 25.0,
            default_queues: "8",
        },
        CardRow {
            case: "the first Intel storage optimized size with a dedicated share",
            instance_type: "i4i.8xlarge",
            baseline_gbps: 18.75,
            peak_gbps: 18.75,
            default_queues: "8",
        },
        CardRow {
            case: "a dedicated share the published column writes truncated",
            instance_type: "i4i.12xlarge",
            baseline_gbps: 28.125,
            peak_gbps: 28.125,
            default_queues: "8",
        },
        CardRow {
            case: "the one-vCPU size of the Graviton3 general purpose family",
            instance_type: "m7gd.medium",
            baseline_gbps: 0.52,
            peak_gbps: 12.5,
            default_queues: "1",
        },
        CardRow {
            case: "the size above it, whose adapter hands out one queue pair per vCPU",
            instance_type: "m7gd.large",
            baseline_gbps: 0.937,
            peak_gbps: 12.5,
            default_queues: "2",
        },
        CardRow {
            case: "a Graviton3 size whose column names the higher ceiling",
            instance_type: "m7gd.4xlarge",
            baseline_gbps: 7.5,
            peak_gbps: 15.0,
            default_queues: "8",
        },
        CardRow {
            case: "the Graviton3 bare metal size, which holds the whole host",
            instance_type: "m7gd.metal",
            baseline_gbps: 30.0,
            peak_gbps: 30.0,
            default_queues: "8",
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        for (member, expected) in [
            ("baselineBandwidthInGbps", row.baseline_gbps),
            ("peakBandwidthInGbps", row.peak_gbps),
        ] {
            let path = card(member);
            let actual = instance_type_member_number(case, &body, &path);
            assert!(
                (actual - expected).abs() < 0.0005,
                "case {case:?}: expected the card of {} to report {member} {expected}, got \
                 {actual}",
                row.instance_type
            );
        }

        let path = card("defaultEnaQueueCountPerInterface");
        let queues = reported_instance_type_member(case, &body, &path);
        assert_eq!(
            queues.as_deref(),
            Some(row.default_queues),
            "case {case:?}: expected the card of {} to report \
             defaultEnaQueueCountPerInterface {:?}, got {queues:?}",
            row.instance_type,
            row.default_queues
        );
    }
}

/// Rule 1, the invariant behind the rows: a published figure is a fact of the type, so the
/// bandwidth of two sizes of one family does not stand in the ratio of their sizes, and no size
/// sustains more than it reaches.
#[tokio::test]
async fn a_published_pair_is_not_the_ratio_of_two_sizes() {
    let (router, _engine) = ec2_query::emulator();
    let case = "a size against the one four times its width";
    let baseline = |body: &str| {
        let path = card("baselineBandwidthInGbps");
        instance_type_member_number(case, body, &path)
    };
    let peak = |body: &str| {
        let path = card("peakBandwidthInGbps");
        instance_type_member_number(case, body, &path)
    };

    for (narrow, wide) in [("i4i.xlarge", "i4i.4xlarge"), ("m7gd.large", "m7gd.8xlarge")] {
        let narrow_body = described_instance_type(case, &router, REGION, narrow).await;
        let wide_body = described_instance_type(case, &router, REGION, wide).await;
        let (narrow_gbps, wide_gbps) = (baseline(&narrow_body), baseline(&wide_body));
        assert!(
            wide_gbps > narrow_gbps,
            "case {case:?}: {wide} must sustain more than {narrow}, got {wide_gbps} against \
             {narrow_gbps}"
        );
        assert!(
            (wide_gbps - narrow_gbps * 4.0).abs() > 0.0005,
            "case {case:?}: {wide} sustains {wide_gbps} Gbps, four times the {narrow_gbps} Gbps \
             of {narrow} — a size-derived figure rather than a published one"
        );
        for (instance_type, body) in [(narrow, &narrow_body), (wide, &wide_body)] {
            let (sustained, reached) = (baseline(body), peak(body));
            assert!(
                reached >= sustained,
                "case {case:?}: {instance_type} reports a peak of {reached} Gbps under the \
                 {sustained} Gbps it sustains"
            );
        }
    }
}

/// One type's published host features and accelerator facts.
struct TypeFacts {
    case: &'static str,
    instance_type: &'static str,
    /// `InstanceTypeInfo$RebootMigrationSupport`.
    reboot_migration: &'static str,
    /// `NetworkInfo$Ipv4AddressesPerSecondaryInterface`, where the type publishes one.
    ipv4_per_secondary_interface: Option<&'static str>,
    /// `ProcessorInfo$SustainedClockSpeedInGhz`.
    sustained_ghz: f64,
}

/// Rule 3: each of these members is served from the type's published row.
///
/// The rows differ along the family (a previous generation dense HDD one, the memory-rich
/// graphics pair and the Graviton3 general purpose one), along the size (the two sizes of one
/// family publish the same host features) and along whether the type takes an interface
/// attachment from a secondary network at all.
#[tokio::test]
async fn a_type_serves_the_host_features_published_for_it() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [TypeFacts; 6] = [
        TypeFacts {
            case: "the smallest dense HDD size",
            instance_type: "d2.xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: None,
            sustained_ghz: 2.4,
        },
        TypeFacts {
            case: "a middle dense HDD size",
            instance_type: "d2.2xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: None,
            sustained_ghz: 2.4,
        },
        TypeFacts {
            case: "the dense HDD size that holds the whole host",
            instance_type: "d2.8xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: None,
            sustained_ghz: 2.4,
        },
        TypeFacts {
            case: "the smaller memory-rich graphics size",
            instance_type: "gr6.4xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: Some("0"),
            sustained_ghz: 3.4,
        },
        TypeFacts {
            case: "the larger memory-rich graphics size",
            instance_type: "gr6.8xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: Some("0"),
            sustained_ghz: 3.4,
        },
        TypeFacts {
            case: "a Graviton3 general purpose size with local NVMe",
            instance_type: "m7gd.xlarge",
            reboot_migration: "unsupported",
            ipv4_per_secondary_interface: Some("0"),
            sustained_ghz: 2.6,
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let migration = required_instance_type_member(case, &body, &["rebootMigrationSupport"]);
        assert_eq!(
            migration, row.reboot_migration,
            "case {case:?}: expected {} to report rebootMigrationSupport {:?}, got {migration:?}",
            row.instance_type, row.reboot_migration
        );

        let addresses = reported_instance_type_member(
            case,
            &body,
            &["networkInfo", "ipv4AddressesPerSecondaryInterface"],
        );
        assert_eq!(
            addresses.as_deref(),
            row.ipv4_per_secondary_interface,
            "case {case:?}: expected {} to report ipv4AddressesPerSecondaryInterface {:?}, got \
             {addresses:?}",
            row.instance_type,
            row.ipv4_per_secondary_interface
        );

        let ghz = instance_type_member_number(
            case,
            &body,
            &["processorInfo", "sustainedClockSpeedInGhz"],
        );
        assert!(
            (ghz - row.sustained_ghz).abs() < 0.0005,
            "case {case:?}: expected {} to report sustainedClockSpeedInGhz {}, got {ghz}",
            row.instance_type,
            row.sustained_ghz
        );
    }
}

/// Rule 3, for the accelerator inventory: the workloads a GPU is published for are the ones its
/// instance type's row names, which two families carrying the same device need not share.
#[tokio::test]
async fn an_accelerator_serves_the_workloads_published_for_its_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, &[&str]); 3] = [
        (
            "the smaller memory-rich graphics size",
            "gr6.4xlarge",
            &["graphics", "ml-ai"],
        ),
        (
            "the larger memory-rich graphics size",
            "gr6.8xlarge",
            &["graphics", "ml-ai"],
        ),
        (
            "the graphics family's own size carrying the same device",
            "g6.4xlarge",
            &["ml-ai"],
        ),
    ];

    for (case, instance_type, expected) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let workloads =
            reported_instance_type_list(case, &body, &["gpuInfo", "gpus", "item", "workloadSet"]);
        assert_eq!(
            workloads, expected,
            "case {case:?}: expected the accelerator of {instance_type} to publish \
             workloadSet {expected:?}, got {workloads:?}"
        );
    }
}

/// Rule 4: the core counts a type publishes are the counts its hardware is offered with.
///
/// The rows differ along how the cores are taken: one at a time on the size carved out of a
/// single processor socket, one per socket on the size whose cores sit on both of the host's
/// sockets.
#[tokio::test]
async fn a_type_publishes_the_core_counts_its_hardware_is_offered_with() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, Vec<i32>); 2] = [
        (
            "a size carved out of one processor socket",
            "gr6.4xlarge",
            (1..=8).collect(),
        ),
        (
            "the size whose cores sit on both of the host's sockets",
            "gr6.8xlarge",
            (1..=8).map(|step| step * 2).collect(),
        ),
    ];

    for (case, instance_type, expected) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let counts: Vec<i32> = reported_instance_type_list(
            case,
            &body,
            &["vCpuInfo", "validCores"],
        )
        .iter()
        .map(|count| {
            count
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
        })
        .collect();
        assert_eq!(
            counts, expected,
            "case {case:?}: expected {instance_type} to publish validCores {expected:?}, got \
             {counts:?}"
        );
    }
}

/// Rule 5: the two readings of one published sustained EBS bandwidth.
///
/// The rows differ along whether the published figure is a whole number of Mbps: a row whose
/// figure is reports megabytes that are an eighth of it, while the row whose published figure
/// carries digits the integer member cannot hold reports that member truncated and the
/// megabytes whole.
#[tokio::test]
async fn one_published_ebs_bandwidth_is_served_in_both_its_units() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [(&str, &str, i64, &str); 3] = [
        (
            "a published figure that carries more digits than the Mbps member holds",
            "m7gd.xlarge",
            1_250,
            "156.25039999999998",
        ),
        (
            "the size above it, whose figure is a whole number of Mbps",
            "m7gd.2xlarge",
            2_500,
            "312.5",
        ),
        (
            "a dense HDD size, whose pre-Nitro figure is fixed",
            "d2.4xlarge",
            2_000,
            "250",
        ),
    ];

    for (case, instance_type, mbps, throughput) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported_mbps = instance_type_member_number(
            case,
            &body,
            &["ebsInfo", "ebsOptimizedInfo", "baselineBandwidthInMbps"],
        );
        assert!(
            (reported_mbps - mbps as f64).abs() < 0.5,
            "case {case:?}: expected {instance_type} to report baselineBandwidthInMbps {mbps}, \
             got {reported_mbps}"
        );
        let reported = required_instance_type_member(
            case,
            &body,
            &["ebsInfo", "ebsOptimizedInfo", "baselineThroughputInMBps"],
        );
        let expected: f64 = throughput
            .parse()
            .expect("the published megabytes per second");
        let actual: f64 = reported.parse().unwrap_or_else(|_| {
            panic!("case {case:?}: baselineThroughputInMBps must be a number, got {reported:?}")
        });
        assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "case {case:?}: expected {instance_type} to report baselineThroughputInMBps \
             {throughput}, got {reported}"
        );
    }
}

/// Reading a type twice reports it identically: a published row is a fact, so neither call
/// changes what the other sees.
#[tokio::test]
async fn describing_a_type_twice_reports_the_same_row() {
    let (router, _engine) = ec2_query::emulator();
    let case = "the same type read twice";
    for instance_type in ["d2.2xlarge", "gr6.8xlarge", "i4i.12xlarge", "m7gd.xlarge"] {
        let first = described_instance_type(case, &router, REGION, instance_type).await;
        let second = described_instance_type(case, &router, REGION, instance_type).await;
        for member in ["baselineBandwidthInGbps", "peakBandwidthInGbps"] {
            let path = card(member);
            let before = reported_instance_type_member(case, &first, &path);
            let after = reported_instance_type_member(case, &second, &path);
            assert_eq!(
                before, after,
                "case {case:?}: {instance_type} reported {member} {before:?} and then {after:?}"
            );
        }
        for path in [
            vec!["rebootMigrationSupport"],
            vec!["processorInfo", "sustainedClockSpeedInGhz"],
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
