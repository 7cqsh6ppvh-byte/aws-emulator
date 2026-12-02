// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for two published facts no reading of an instance
//! type's NAME yields, driven over the wire this service speaks (`ec2Query`, through the
//! crate's shared [`super::ec2_query`] harness).
//!
//! The rules under test:
//!
//! 1. The core counts a type can be configured with — "the valid number of cores that can be
//!    configured for the instance type" (`VCpuInfo$ValidCores`) — are the set its PROCESSOR
//!    offers, not every count up to its default: where the processor enables the cores of one
//!    compute complex a core at a time and whole complexes beyond that one, the published set
//!    is every count up to a complex's cores and then the multiples of them, up to the type's
//!    own count; and a launch is held to exactly that set
//!    (`RunInstancesRequest$CpuOptions`).
//! 2. The sustained IOPS of a type — "the baseline input/output storage operations per
//!    seconds for an EBS-optimized instance type" (`EbsOptimizedInfo$BaselineIops`) — is the
//!    figure its own row of the published EBS table carries, which for a size that publishes
//!    half the dedicated figures of the size above it is not four per sustained Mbps as its
//!    narrower siblings' is.
//! 3. A card of a type offered an Elastic Fabric Adapter lists BOTH forms of it beside the
//!    ordinary interface (`NetworkCardInfo$InterfaceTypes`, the modelled
//!    `NetworkCardInterfaceType` values) and reports the Gbps pair and the ENA queue count
//!    its type publishes (`$BaselineBandwidthInGbps`, `$PeakBandwidthInGbps`,
//!    `$DefaultEnaQueueCountPerInterface`).
//!
//! The rows span what the rules generalise over: a whole size ladder from the size with one
//! core to the size that holds the host, sizes either side of the step a published set changes
//! at, the sizes of other families whose published sets have the other shapes (every count, a
//! step of two, a floor above that step, all the cores at once) so the complex rule reaches no
//! type it is not a fact of, and both ends of a network optimized ladder either side of the
//! size an adapter is first offered at. Each type is read back through the operation end to
//! end, one ec2Query call per type.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    assert_published_ebs, call, described_instance_type, element, instance_type_member_number,
    reported_instance_type_list, required_instance_type_member,
};
use super::wire::{param, Param};

/// The emulator the tests drive. The catalog is a published fact rather than stored state, so
/// the engine handle this hands back is not needed for the reading suites.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// The Region every call here is signed for: an instance type's published hardware is the same
/// in each, so one Region covers the rules.
const REGION: &str = "eu-central-1";

/// The image a launch here names.
const AMI: &str = "ami-0123456789abcdef0";

/// How close two published figures have to be to be the same figure.
const FIGURE_TOLERANCE: f64 = 0.0001;

/// The member path of one figure of the first (and, for every type here, only) network card.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// The core counts `instance_type` publishes, read off the operation that owns the catalog.
async fn published_cores(router: &MultiServiceRouter, case: &str, instance_type: &str) -> Vec<i64> {
    let body = described_instance_type(case, router, REGION, instance_type).await;
    reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"])
        .iter()
        .map(|count| {
            count
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
        })
        .collect()
}

/// Rule 1 as the report: the counts of a ladder whose processor takes its cores a core at a
/// time inside one compute complex and a whole complex beyond it, beside the ladders whose
/// published sets have each of the other shapes.
#[tokio::test]
async fn valid_cores_are_the_set_the_types_processor_offers() {
    let router = emulator();
    let every_count_to = |cores: i64| (1..=cores).collect::<Vec<i64>>();
    // Every count up to `complex`, then the multiples of it up to `cores` — rule 1's set.
    let by_complex = |complex: i64, cores: i64| {
        (1..=cores)
            .filter(|count| *count <= complex || count % complex == 0)
            .collect::<Vec<i64>>()
    };
    let step_two_from = |first: i64, last: i64| {
        (first..=last)
            .filter(|count| count % 2 == 0)
            .collect::<Vec<i64>>()
    };
    // (the type, the core counts it publishes). The compute complex of the processor the first
    // ladder is built on carries four cores, so its sizes from eight cores up publish the
    // counts up to four and then the multiples of four.
    let cases: [(&str, Vec<i64>); 15] = [
        // One core, so the one count it publishes is that core.
        ("c5ad.large", vec![1]),
        // Below a whole complex, where every count is inside one.
        ("c5ad.xlarge", every_count_to(2)),
        // Exactly one complex.
        ("c5ad.2xlarge", every_count_to(4)),
        // And from two complexes up, where the set stops being every count.
        ("c5ad.4xlarge", by_complex(4, 8)),
        ("c5ad.8xlarge", by_complex(4, 16)),
        ("c5ad.12xlarge", by_complex(4, 24)),
        ("c5ad.16xlarge", by_complex(4, 32)),
        // The size that holds the whole processor.
        ("c5ad.24xlarge", by_complex(4, 48)),
        // The same hardware generation's sizes whose published sets have the other shapes, so
        // the complex rule reaches no type it is not a fact of: the ladder that takes its
        // cores all at once from the `4xlarge` up, and the Intel ladder of the same
        // generation, whose counts go up in twos, start above that step on one size, and are
        // every count on the size that IS the host.
        ("c5a.4xlarge", vec![8]),
        ("c5a.24xlarge", vec![48]),
        ("c5.2xlarge", step_two_from(2, 4)),
        ("c5.18xlarge", step_two_from(4, 36)),
        ("c5.metal", every_count_to(48)),
        // A type of another family again whose counts go up in twos, and one whose cores are
        // configured one at a time.
        ("m5.4xlarge", step_two_from(2, 8)),
        ("m6a.2xlarge", every_count_to(4)),
    ];

    for (instance_type, valid_cores) in cases {
        let case = instance_type;
        let reported = published_cores(&router, case, instance_type).await;
        assert_eq!(
            reported, valid_cores,
            "case {case:?}: expected validCores {valid_cores:?}, got {reported:?}"
        );
    }
}

/// Rule 1 as the CHECK a launch is held to: every count the type publishes may be asked for,
/// and a count between two of them — one the dense enumeration of a type's cores would have
/// offered — refuses the launch and mints nothing.
///
/// The counts are read off `DescribeInstanceTypes` rather than written here, so this suite and
/// the catalog cannot disagree about the type.
#[tokio::test]
async fn a_launch_is_held_to_the_core_counts_the_type_publishes() {
    let router = emulator();
    let instance_type = "c5ad.8xlarge";
    let case = format!("the published counts of {instance_type}");
    let published = published_cores(&router, &case, instance_type).await;
    let threads = required_instance_type_member(
        &case,
        &described_instance_type(&case, &router, REGION, instance_type).await,
        &["vCpuInfo", "defaultThreadsPerCore"],
    );

    // The offered half: the smallest count, the largest, and the first one above a whole
    // complex — three rows of one published set.
    let largest = published.last().copied().unwrap_or_default();
    let offered = [
        published.first().copied().unwrap_or_default(),
        published
            .iter()
            .copied()
            .find(|count| *count > 4)
            .unwrap_or(largest),
        largest,
    ];
    for cores in offered {
        let case = format!("{instance_type} launched on {cores} of its published cores");
        let body = launch(&router, &case, instance_type, &[
            param("CpuOptions.CoreCount", &cores.to_string()),
            param("CpuOptions.ThreadsPerCore", &threads),
        ])
        .await;
        let reported = element(&body, "coreCount");
        assert_eq!(
            reported.as_deref(),
            Some(cores.to_string().as_str()),
            "case {case:?}: expected the launch to run on {cores} cores, got {reported:?}"
        );
    }

    // The refused half: the counts the type does NOT publish, one between two published ones
    // and one past its largest.
    let between = (1..=largest)
        .find(|count| !published.contains(count))
        .unwrap_or_default();
    assert!(
        between > 0,
        "case {case:?}: {instance_type} must publish a set with a gap in it, got {published:?}"
    );
    for cores in [between, largest + 1] {
        let case = format!("{instance_type} asked for {cores} cores it does not publish");
        let (status, body) = call(
            &router,
            REGION,
            "RunInstances",
            &[
                param("ImageId", AMI),
                param("InstanceType", instance_type),
                param("MinCount", "1"),
                param("MaxCount", "1"),
                param("CpuOptions.CoreCount", &cores.to_string()),
                param("CpuOptions.ThreadsPerCore", &threads),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = super::ec2_query::error_code(&body);
        assert_eq!(
            code, "InvalidParameterValue",
            "case {case:?}: expected InvalidParameterValue, got {code:?} in {body}"
        );
        let message = super::ec2_query::error_message(&body);
        // The sentence EC2 words a CPU count the type does not publish with: the value, the
        // API member `CoreCount`, the instance type and the counts it does publish.
        let expected = format!(
            "A value of {cores} for CoreCount is not a valid value for the {instance_type} \
             instance type. Valid values are [{}].",
            published
                .iter()
                .map(i64::to_string)
                .collect::<Vec<String>>()
                .join(", ")
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
    }
}

/// Launch one instance of `instance_type` with `params` beside the image, and answer the body
/// the launch itself reported.
async fn launch(
    router: &MultiServiceRouter,
    case: &str,
    instance_type: &str,
    params: &[Param],
) -> String {
    let mut fields = vec![
        param("ImageId", AMI),
        param("InstanceType", instance_type),
        param("MinCount", "1"),
        param("MaxCount", "1"),
    ];
    fields.extend_from_slice(params);
    let (status, body) = call(router, REGION, "RunInstances", &fields).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from RunInstances, got {status} with body {body}"
    );
    body
}

/// One row of the EBS table: the type and the four figures its published row carries — the
/// Mbps and IOPS it sustains, then the Mbps and IOPS it can reach.
type EbsRow<'a> = (&'a str, (f64, f64, f64, f64));

/// Rule 2, over the ladder whose sustained figures are its own: the sizes whose IOPS is four
/// per sustained Mbps, the size that publishes HALF the dedicated figures of the size above it
/// instead, and the dedicated sizes above it.
#[tokio::test]
async fn the_sustained_ebs_figures_are_the_types_own_published_row() {
    let router = emulator();
    // (the type, its sustained Mbps and IOPS, the Mbps and IOPS it reaches)
    let cases: [EbsRow; 5] = [
        ("c5ad.large", (200.0, 800.0, 3_170.0, 13_300.0)),
        ("c5ad.2xlarge", (800.0, 3_200.0, 3_170.0, 13_300.0)),
        // Half the dedicated figures of the `8xlarge`, bandwidth and IOPS alike: 6,600 IOPS
        // rather than the 6,320 that four per Mbps would give.
        ("c5ad.4xlarge", (1_580.0, 6_600.0, 3_170.0, 13_300.0)),
        ("c5ad.8xlarge", (3_170.0, 13_300.0, 3_170.0, 13_300.0)),
        ("c5ad.24xlarge", (9_500.0, 40_000.0, 9_500.0, 40_000.0)),
    ];

    for (instance_type, ebs) in cases {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        assert_published_ebs(case, &body, ebs);
    }
}

/// One row of the card table: the type, the Gbps its card sustains and can reach, the ENA
/// queues one of its interfaces is given, and the interface types the card takes.
type CardRow<'a> = (&'a str, f64, f64, i64, &'a [&'a str]);

/// Rule 3, over a whole network optimized ladder: the sizes that burst above their baseline,
/// the size that holds half the host, the sizes that hold all of it, and the bare metal size —
/// the three largest being the ones an Elastic Fabric Adapter is offered on.
#[tokio::test]
async fn a_card_reports_the_adapter_forms_and_the_pair_its_type_publishes() {
    let router = emulator();
    let plain: &[&str] = &["interface"];
    let adapter: &[&str] = &["interface", "efa", "efa-only"];
    let cases: [CardRow; 7] = [
        ("c5n.large", 3.0, 25.0, 8, plain),
        ("c5n.xlarge", 5.0, 25.0, 8, plain),
        ("c5n.2xlarge", 10.0, 25.0, 8, plain),
        ("c5n.4xlarge", 15.0, 25.0, 32, plain),
        ("c5n.9xlarge", 50.0, 50.0, 32, adapter),
        ("c5n.18xlarge", 100.0, 100.0, 32, adapter),
        ("c5n.metal", 100.0, 100.0, 32, adapter),
    ];

    for (instance_type, baseline, peak, queues, interface_types) in cases {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        for (member, expected) in [
            ("baselineBandwidthInGbps", baseline),
            ("peakBandwidthInGbps", peak),
        ] {
            let actual = instance_type_member_number(case, &body, &card(member));
            assert!(
                (actual - expected).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected card {member} {expected}, got {actual}"
            );
        }
        let actual = instance_type_member_number(case, &body, &card("defaultEnaQueueCountPerInterface"));
        assert!(
            (actual - queues as f64).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected defaultEnaQueueCountPerInterface {queues}, got {actual}"
        );
        let reported = reported_instance_type_list(
            case,
            &body,
            &["networkInfo", "networkCards", "item", "interfaceTypeSet"],
        );
        assert_eq!(
            reported, interface_types,
            "case {case:?}: expected the card's interfaceTypeSet {interface_types:?}, got \
             {reported:?}"
        );
        // The adapter the list reports is the one the type itself reports being offered.
        let supported = required_instance_type_member(case, &body, &["networkInfo", "efaSupported"]);
        assert_eq!(
            supported,
            reported.contains(&"efa".to_string()).to_string(),
            "case {case:?}: efaSupported {supported:?} disagrees with the card's {reported:?}"
        );
    }
}
