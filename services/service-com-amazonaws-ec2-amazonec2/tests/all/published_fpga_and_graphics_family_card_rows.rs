// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the accelerated families whose rows this fix
//! tabulates — the FPGA one, the fifth generation x86 graphics one and the AWS Graviton
//! graphics one — driven over the wire this service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test: EVERY PER-TYPE MEMBER `DescribeInstanceTypes` REPORTS IS THE FIGURE AWS
//! PUBLISHES FOR THAT ONE INSTANCE TYPE, read off a per-type table — never a function of the
//! family letter and the size multiplier in the type's name. So the bandwidth one network card
//! carries (`NetworkCardInfo$BaselineBandwidthInGbps` / `$PeakBandwidthInGbps`) and the text of
//! those same figures (`NetworkInfo$NetworkPerformance`, `NetworkCardInfo$NetworkPerformance`),
//! the ENA queues an interface of the type is given (`$DefaultEnaQueueCountPerInterface`), what
//! may be attached to its card (`$InterfaceTypes`), the volumes it holds attached and whether
//! that limit is the volumes' own (`EbsInfo$MaximumEbsAttachments` / `$AttachmentLimitType`),
//! its local devices (`InstanceStorageInfo`), its processor's sustained frequency
//! (`ProcessorInfo$SustainedClockSpeedInGhz`), the core counts it can be configured with
//! (`VCpuInfo$ValidCores`), the private addresses an interface from a secondary network takes
//! (`NetworkInfo$Ipv4AddressesPerSecondaryInterface`) and the workloads its accelerator is
//! published for (`GpuDeviceInfo$Workloads`) are each that type's own published fact.
//!
//! The table below spans what the rule generalises over: three families on three different
//! processors, sizes that burst above the share they sustain beside sizes that sustain what
//! they reach, a size that shares its host beside sizes that hold a whole one, accelerator
//! counts of one, two, four and eight, types with local devices and types with none, an
//! adapter that hands out thirty-two queues beside one that hands out eight, cards that take an
//! Elastic Fabric Adapter beside cards that take only an ordinary interface, and a bare metal
//! size — so no one row reads as the specification.
//!
//! The figures are the ones AWS states for each type: the family's own instance-type
//! specification page (accelerators, vCPUs, memory, local devices, network performance), the
//! "Amazon EBS optimized instance types" table, "Instance volume limits" (how many volumes a
//! size holds attached and whether that limit is the volumes' own) and the published ENA queue
//! counts of each family's adapter.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    described_instance_type, emulator, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
};

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-west-2";

/// How close two Gbps figures have to be to count as the same published figure.
const GBPS_TOLERANCE: f64 = 0.0001;

/// The body `DescribeInstanceTypes` answers for exactly one instance type.
async fn described(case: &str, router: &MultiServiceRouter, instance_type: &str) -> String {
    described_instance_type(case, router, REGION, instance_type).await
}

/// The path of one member of the type's FIRST network card.
fn card(member: &'static str) -> [&'static str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// The interface types a card takes where the type is offered NO Elastic Fabric Adapter: an
/// ordinary network interface, the one kind every card takes.
const PLAIN_INTERFACE_TYPES: &[&str] = &["interface"];

/// And the types a card of a type that IS offered one takes: both forms of the adapter beside
/// the ordinary interface — the one that carries an interface's traffic with the EFA transport,
/// and the one that carries that transport alone.
const EFA_INTERFACE_TYPES: &[&str] = &["interface", "efa", "efa-only"];

/// The workloads a graphics accelerator that also runs inference is published for
/// (`GpuDeviceInfo$Workloads`).
const GRAPHICS_AND_ML_AI_WORKLOADS: &[&str] = &["graphics", "ml-ai"];

/// How a type's cores may be configured, which is what fixes the counts `VCpuInfo$ValidCores`
/// publishes for it.
#[derive(Debug, Clone, Copy)]
enum CoreConfiguration {
    /// Every count up to the type's own default cores.
    EveryCount,
    /// Every count up to the cores of ONE compute complex, and then the multiples of a
    /// complex: a processor that enables its cores core by core inside a complex and a whole
    /// complex at a time beyond one.
    Complexes(i64),
    /// Its default alone — a type that takes its cores all at once.
    AllAtOnce,
}

/// The published row of one instance type: the per-type facts a client sizes its network, its
/// volumes, its storage and its accelerators from.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// `g5.12xlarge` and the like.
    instance_type: &'static str,
    /// "The network performance" of the instance, as the published table writes that column.
    network_performance: &'static str,
    /// The bandwidth ONE of its network cards carries, as (the figure it sustains, the figure
    /// it reaches) in Gbps.
    card_bandwidth: (f64, f64),
    /// The ENA queues each of its interfaces is given by default.
    default_queues: i64,
    /// What may be attached to one of its cards.
    interface_types: &'static [&'static str],
    /// The EBS volumes it holds attached, and whether that limit is the volumes' own or is
    /// shared with its interfaces and local devices.
    ebs_attachments: (i64, &'static str),
    /// Its local devices as (count, GB each), or `None` where it carries none at all.
    instance_store: Option<(i64, i64)>,
    /// Its processor's sustained all-core frequency, in GHz.
    sustained_ghz: f64,
    /// How its cores may be configured.
    cores: CoreConfiguration,
    /// The workloads its accelerator is published for, empty where it carries no GPU at all.
    workloads: &'static [&'static str],
    /// The private IPv4 addresses one interface attached from a secondary network takes, where
    /// the type publishes the figure at all.
    ipv4_per_secondary_interface: Option<i64>,
}

/// The published rows of the three families.
const ROWS: &[Row] = &[
    Row {
        instance_type: "f2.6xlarge",
        network_performance: "12.5 Gigabit",
        card_bandwidth: (12.5, 12.5),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (32, "dedicated"),
        instance_store: Some((1, 940)),
        sustained_ghz: 3.4,
        cores: CoreConfiguration::Complexes(3),
        workloads: &[],
        ipv4_per_secondary_interface: Some(0),
    },
    Row {
        instance_type: "f2.12xlarge",
        network_performance: "25 Gigabit",
        card_bandwidth: (25.0, 25.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (32, "dedicated"),
        instance_store: Some((2, 940)),
        sustained_ghz: 3.4,
        cores: CoreConfiguration::Complexes(3),
        workloads: &[],
        ipv4_per_secondary_interface: Some(0),
    },
    Row {
        instance_type: "f2.48xlarge",
        network_performance: "100 Gigabit",
        card_bandwidth: (100.0, 100.0),
        default_queues: 16,
        interface_types: EFA_INTERFACE_TYPES,
        ebs_attachments: (128, "dedicated"),
        instance_store: Some((8, 940)),
        sustained_ghz: 3.4,
        cores: CoreConfiguration::AllAtOnce,
        workloads: &[],
        ipv4_per_secondary_interface: Some(0),
    },
    Row {
        instance_type: "g5.xlarge",
        network_performance: "Up to 10 Gigabit",
        card_bandwidth: (2.5, 10.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (25, "shared"),
        instance_store: Some((1, 250)),
        sustained_ghz: 3.3,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5.2xlarge",
        network_performance: "Up to 10 Gigabit",
        card_bandwidth: (5.0, 10.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (25, "shared"),
        instance_store: Some((1, 450)),
        sustained_ghz: 3.3,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5.4xlarge",
        network_performance: "Up to 25 Gigabit",
        card_bandwidth: (10.0, 25.0),
        default_queues: 32,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (25, "shared"),
        instance_store: Some((1, 600)),
        sustained_ghz: 3.3,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5.8xlarge",
        network_performance: "25 Gigabit",
        card_bandwidth: (25.0, 25.0),
        default_queues: 32,
        interface_types: EFA_INTERFACE_TYPES,
        ebs_attachments: (25, "shared"),
        instance_store: Some((1, 900)),
        sustained_ghz: 3.3,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5.48xlarge",
        network_performance: "100 Gigabit",
        card_bandwidth: (100.0, 100.0),
        default_queues: 32,
        interface_types: EFA_INTERFACE_TYPES,
        ebs_attachments: (9, "shared"),
        instance_store: Some((2, 3_800)),
        sustained_ghz: 3.3,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5g.xlarge",
        network_performance: "Up to 10 Gigabit",
        card_bandwidth: (1.25, 10.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (26, "shared"),
        instance_store: None,
        sustained_ghz: 2.5,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5g.4xlarge",
        network_performance: "Up to 10 Gigabit",
        card_bandwidth: (5.0, 10.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (26, "shared"),
        instance_store: None,
        sustained_ghz: 2.5,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5g.8xlarge",
        network_performance: "12 Gigabit",
        card_bandwidth: (12.0, 12.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (26, "shared"),
        instance_store: None,
        sustained_ghz: 2.5,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
    Row {
        instance_type: "g5g.metal",
        network_performance: "25 Gigabit",
        card_bandwidth: (25.0, 25.0),
        default_queues: 8,
        interface_types: PLAIN_INTERFACE_TYPES,
        ebs_attachments: (31, "shared"),
        instance_store: None,
        sustained_ghz: 2.5,
        cores: CoreConfiguration::EveryCount,
        workloads: GRAPHICS_AND_ML_AI_WORKLOADS,
        ipv4_per_secondary_interface: None,
    },
];

/// Rule: every member of the row above is the figure AWS publishes for that one instance type.
#[tokio::test]
async fn each_type_serves_the_figures_published_for_it() {
    let (router, _engine) = emulator();

    for row in ROWS {
        let case = row.instance_type;
        let body = described(case, &router, case).await;

        // The instance's own network column, and the column of the ONE card that carries it:
        // the card names what its hardware reaches, which for a single-card type is the
        // instance's own figure.
        for path in [
            vec!["networkInfo", "networkPerformance"],
            card("networkPerformance").to_vec(),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, row.network_performance,
                "case {case:?}: expected {path:?} {:?}, got {reported:?}",
                row.network_performance
            );
        }

        // The same published figure in Gbps, sustained and reached.
        let (baseline, peak) = row.card_bandwidth;
        for (member, expected) in [
            ("baselineBandwidthInGbps", baseline),
            ("peakBandwidthInGbps", peak),
        ] {
            let reported = instance_type_member_number(case, &body, &card(member));
            assert!(
                (reported - expected).abs() < GBPS_TOLERANCE,
                "case {case:?}: expected the card's {member} {expected}, got {reported}"
            );
        }

        // The queues its adapter hands an interface, which is the family's published count
        // whatever the size's vCPUs.
        let reported =
            instance_type_member_number(case, &body, &card("defaultEnaQueueCountPerInterface"));
        assert!(
            (reported - row.default_queues as f64).abs() < GBPS_TOLERANCE,
            "case {case:?}: expected defaultEnaQueueCountPerInterface {}, got {reported}",
            row.default_queues
        );

        // What may be attached to that card: both forms of the Elastic Fabric Adapter on a type
        // offered one, and the ordinary interface alone on a type offered none.
        let reported = reported_instance_type_list(
            case,
            &body,
            &["networkInfo", "networkCards", "item", "interfaceTypeSet"],
        );
        assert_eq!(
            reported, row.interface_types,
            "case {case:?}: expected the card's interfaceTypeSet {:?}, got {reported:?}",
            row.interface_types
        );

        // How many volumes it holds attached, and whether that limit is the volumes' own.
        let (attachments, limit_kind) = row.ebs_attachments;
        let reported =
            instance_type_member_number(case, &body, &["ebsInfo", "maximumEbsAttachments"]);
        assert!(
            (reported - attachments as f64).abs() < GBPS_TOLERANCE,
            "case {case:?}: expected maximumEbsAttachments {attachments}, got {reported}"
        );
        let reported =
            required_instance_type_member(case, &body, &["ebsInfo", "attachmentLimitType"]);
        assert_eq!(
            reported, limit_kind,
            "case {case:?}: expected attachmentLimitType {limit_kind:?}, got {reported:?}"
        );

        assert_instance_store(case, &body, row.instance_store);

        let reported = instance_type_member_number(
            case,
            &body,
            &["processorInfo", "sustainedClockSpeedInGhz"],
        );
        assert!(
            (reported - row.sustained_ghz).abs() < GBPS_TOLERANCE,
            "case {case:?}: expected sustainedClockSpeedInGhz {}, got {reported}",
            row.sustained_ghz
        );

        assert_valid_cores(case, &body, row.cores);

        // The workloads its accelerator is published for — a fact of the inventory, reported
        // only by a type that carries one.
        let reported = reported_instance_type_member(case, &body, &["gpuInfo", "gpus", "item", "workloadSet"]);
        if row.workloads.is_empty() {
            assert!(
                reported.is_none(),
                "case {case:?}: a type with no GPU publishes no workloadSet, got {reported:?}"
            );
        } else {
            let reported = reported_instance_type_list(
                case,
                &body,
                &["gpuInfo", "gpus", "item", "workloadSet"],
            );
            assert_eq!(
                reported, row.workloads,
                "case {case:?}: expected the accelerator's workloadSet {:?}, got {reported:?}",
                row.workloads
            );
        }

        // The addresses an interface attached from a secondary network takes, reported where
        // the type publishes the figure — none at all on a type that takes no such attachment.
        let reported = reported_instance_type_member(
            case,
            &body,
            &["networkInfo", "ipv4AddressesPerSecondaryInterface"],
        );
        match row.ipv4_per_secondary_interface {
            Some(addresses) => {
                let expected = addresses.to_string();
                assert_eq!(
                    reported.as_deref(),
                    Some(expected.as_str()),
                    "case {case:?}: expected ipv4AddressesPerSecondaryInterface {expected}, \
                     got {reported:?}"
                );
            }
            None => assert!(
                reported.is_none(),
                "case {case:?}: a type that publishes no secondary-interface addresses reports \
                 none, got {reported:?}"
            ),
        }
    }
}

/// The local devices of one reported type against the `(count, GB each)` AWS publishes for it,
/// the total being one device's size times the count so the two readings cannot disagree.
fn assert_instance_store(case: &str, body: &str, expected: Option<(i64, i64)>) {
    let reported = required_instance_type_member(case, body, &["instanceStorageSupported"]);
    let supported = expected.is_some().to_string();
    assert_eq!(
        reported, supported,
        "case {case:?}: expected instanceStorageSupported {supported}, got {reported:?}"
    );
    let Some((devices, gb_each)) = expected else {
        let reported =
            reported_instance_type_member(case, body, &["instanceStorageInfo", "totalSizeInGB"]);
        assert!(
            reported.is_none(),
            "case {case:?}: a type with no local store describes none, got {reported:?}"
        );
        return;
    };
    for (path, expected) in [
        (
            vec!["instanceStorageInfo", "disks", "item", "count"],
            devices,
        ),
        (
            vec!["instanceStorageInfo", "disks", "item", "sizeInGB"],
            gb_each,
        ),
        (
            vec!["instanceStorageInfo", "totalSizeInGB"],
            devices * gb_each,
        ),
    ] {
        let reported = instance_type_member_number(case, body, &path);
        assert!(
            (reported - expected as f64).abs() < GBPS_TOLERANCE,
            "case {case:?}: expected {path:?} {expected}, got {reported}"
        );
    }
}

/// The core counts of one reported type against the counts AWS publishes for it, which follow
/// from how its cores may be configured.
fn assert_valid_cores(case: &str, body: &str, cores: CoreConfiguration) {
    let default_cores =
        instance_type_member_number(case, body, &["vCpuInfo", "defaultCores"]) as i64;
    let reported: Vec<i64> = reported_instance_type_list(case, body, &["vCpuInfo", "validCores"])
        .iter()
        .map(|count| {
            count
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
        })
        .collect();
    let expected: Vec<i64> = match cores {
        CoreConfiguration::EveryCount => (1..=default_cores).collect(),
        CoreConfiguration::Complexes(complex) => (1..=default_cores)
            .filter(|count| *count <= complex || count % complex == 0)
            .collect(),
        CoreConfiguration::AllAtOnce => vec![default_cores],
    };
    assert_eq!(
        reported, expected,
        "case {case:?}: expected validCores {expected:?}, got {reported:?}"
    );
}

/// Rule: the counts AWS publishes for a type whose cores are enabled in complexes are the
/// type's own list — written out here for the recorded size of the FPGA family, so the rule the
/// table above applies cannot drift from the list AWS states.
#[tokio::test]
async fn the_fpga_family_publishes_its_own_core_counts() {
    let (router, _engine) = emulator();

    // The published lists: every count up to a complex's three cores, then the multiples of
    // three up to the size's own cores.
    let rows: &[(&str, &[i64])] = &[
        ("f2.6xlarge", &[1, 2, 3, 6, 9, 12]),
        ("f2.12xlarge", &[1, 2, 3, 6, 9, 12, 15, 18, 21, 24]),
    ];

    for (instance_type, expected) in rows {
        let case = *instance_type;
        let body = described(case, &router, case).await;
        let reported: Vec<i64> =
            reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"])
                .iter()
                .map(|count| {
                    count
                        .parse()
                        .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {count:?}"))
                })
                .collect();
        assert_eq!(
            reported, *expected,
            "case {case:?}: expected validCores {expected:?}, got {reported:?}"
        );
    }
}
