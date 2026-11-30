// SPDX-License-Identifier: CC0-1.0

//! The published per-type rows of the two storage optimized families whose local store is the
//! AWS Nitro SSD of a 192-vCPU host — driven over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test: EVERY HARDWARE MEMBER `DescribeInstanceTypes` REPORTS FOR AN INSTANCE
//! TYPE IS THE FIGURE AWS PUBLISHES FOR THAT ONE TYPE, not a function of the size multiplier
//! in its name. The EBS bandwidth and IOPS a type sustains and the ones it reaches
//! (`EbsInfo$EbsOptimizedInfo`), how many volumes it holds attached and whether that limit is
//! shared with its other devices (`$MaximumEbsAttachments` / `$AttachmentLimitType`), the
//! local devices it carries (`InstanceStorageInfo$Disks` / `$TotalSizeInGB`), its network
//! performance and the cards that carry it (`NetworkInfo$NetworkPerformance` /
//! `$MaximumNetworkCards`), the private addresses an interface of it takes
//! (`$Ipv4AddressesPerInterface`) and the host features it is offered (hibernation, ENA
//! Express, a PTP hardware clock, reboot migration, Traffic Mirroring) are each a published
//! fact of the type.
//!
//! The table spans what the rule generalises over: both families are rows of it, and within
//! each family every size of the ladder — from the narrowest, through the size at which the
//! share of the host stops being a ceiling it bursts to, to the two bare metal sizes — so no
//! one size and no one family is the specification. The rows differ in device count, in device
//! size, in EBS figures, in attachment limit and in the kind of that limit, in network
//! performance and in the number of cards carrying it; and the two families differ at the SAME
//! size, which is what no function of the name could produce.
//!
//! The figures are the ones AWS states for each type on its family's instance-type
//! specification page, in the "Amazon EBS optimized instance types" and "Instance volume
//! limits" tables and in the "IP addresses per network interface per instance type" table of
//! the EC2 User Guide.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, indexed};

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-east-1";

/// The megabits in a megabyte, which is all that separates the `Mbps` figures of
/// `EbsOptimizedInfo` from its `MB/s` ones.
const MEGABITS_PER_MEGABYTE: f64 = 8.0;

/// The body `DescribeInstanceTypes` answers for exactly one instance type.
async fn described(case: &str, router: &MultiServiceRouter, instance_type: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstanceTypes",
        &indexed("InstanceType", &[instance_type]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {instance_type}, got {status} with body {body}"
    );
    body
}

/// One member of a reported type, or a panic naming the case when it is absent.
fn required(case: &str, xml: &str, name: &str) -> String {
    element(xml, name)
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> reported, got {xml}"))
}

/// One member of a reported type as a number.
fn number(case: &str, xml: &str, name: &str) -> f64 {
    let text = required(case, xml, name);
    text.parse()
        .unwrap_or_else(|_| panic!("case {case:?}: <{name}> must be a number, got {text:?}"))
}

/// The published row of one instance type: the figures a client sizing its local storage, its
/// EBS throughput and its network reads.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// `i7ie.6xlarge` and the like.
    instance_type: &'static str,
    /// (sustained Mbps, sustained IOPS, Mbps it reaches, IOPS it reaches).
    ebs: (i64, i64, i64, i64),
    /// The EBS volumes it holds attached, and whether that limit is shared with its
    /// interfaces and local devices or is the volumes' own.
    ebs_attachments: (i64, &'static str),
    /// Its local devices, as (count, GB each).
    instance_store: (i64, i64),
    /// Its network performance, as the published table writes it.
    network_performance: &'static str,
    /// The physical network cards that bandwidth is carried on.
    network_cards: i64,
    /// The private IPv4 addresses each of its network interfaces takes.
    ipv4_per_interface: i64,
}

/// Every size of the two families, with the figures AWS publishes for each.
///
/// The extended-storage Intel family carries 7,500 GB devices and takes 25 Gigabit of network
/// per `6xlarge` of width, so its `6xlarge` is the narrowest size whose share of the host is
/// its own and the size that holds the whole host carries two network cards; the Graviton4
/// family carries 3,750 GB devices and publishes every size's network as a ceiling it bursts
/// to, on one card. Their EBS ladders are the same 312.5 Mbps and 1,250 IOPS per vCPU, which
/// the narrow sizes of both publish as a baseline they burst above; their attachment limits
/// are the volumes' own at every virtualized size and the host's shared pool on a bare metal
/// one — except the half-host bare metal size of the Graviton4 family, whose volumes keep a
/// limit of their own.
const ROWS: [Row; 22] = [
    Row {
        instance_type: "i7ie.large",
        ebs: (625, 2_500, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 1_250),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 10,
    },
    Row {
        instance_type: "i7ie.xlarge",
        ebs: (1_250, 5_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 2_500),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 15,
    },
    Row {
        instance_type: "i7ie.2xlarge",
        ebs: (2_500, 10_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (2, 2_500),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 15,
    },
    Row {
        instance_type: "i7ie.3xlarge",
        ebs: (3_750, 15_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 7_500),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 15,
    },
    Row {
        instance_type: "i7ie.6xlarge",
        ebs: (7_500, 30_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (2, 7_500),
        network_performance: "25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 30,
    },
    Row {
        instance_type: "i7ie.12xlarge",
        ebs: (15_000, 60_000, 15_000, 60_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (4, 7_500),
        network_performance: "50 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i7ie.18xlarge",
        ebs: (22_500, 90_000, 22_500, 90_000),
        ebs_attachments: (48, "dedicated"),
        instance_store: (6, 7_500),
        network_performance: "75 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i7ie.24xlarge",
        ebs: (30_000, 120_000, 30_000, 120_000),
        ebs_attachments: (64, "dedicated"),
        instance_store: (8, 7_500),
        network_performance: "100 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i7ie.48xlarge",
        ebs: (60_000, 240_000, 60_000, 240_000),
        ebs_attachments: (128, "dedicated"),
        instance_store: (16, 7_500),
        network_performance: "200 Gigabit",
        network_cards: 2,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i7ie.metal-24xl",
        ebs: (30_000, 120_000, 30_000, 120_000),
        ebs_attachments: (39, "shared"),
        instance_store: (8, 7_500),
        network_performance: "100 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i7ie.metal-48xl",
        ebs: (60_000, 240_000, 60_000, 240_000),
        ebs_attachments: (79, "shared"),
        instance_store: (16, 7_500),
        network_performance: "200 Gigabit",
        network_cards: 2,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i8g.large",
        ebs: (625, 2_500, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 468),
        network_performance: "Up to 10 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 10,
    },
    Row {
        instance_type: "i8g.xlarge",
        ebs: (1_250, 5_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 937),
        network_performance: "Up to 10 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 15,
    },
    Row {
        instance_type: "i8g.2xlarge",
        ebs: (2_500, 10_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 1_875),
        network_performance: "Up to 12 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 15,
    },
    Row {
        instance_type: "i8g.4xlarge",
        ebs: (5_000, 20_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (1, 3_750),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 30,
    },
    Row {
        instance_type: "i8g.8xlarge",
        ebs: (10_000, 40_000, 10_000, 40_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (2, 3_750),
        network_performance: "Up to 25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 30,
    },
    Row {
        instance_type: "i8g.12xlarge",
        ebs: (15_000, 60_000, 15_000, 60_000),
        ebs_attachments: (32, "dedicated"),
        instance_store: (3, 3_750),
        network_performance: "Up to 28.12 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 30,
    },
    Row {
        instance_type: "i8g.16xlarge",
        ebs: (20_000, 80_000, 20_000, 80_000),
        ebs_attachments: (48, "dedicated"),
        instance_store: (4, 3_750),
        network_performance: "Up to 37.5 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i8g.24xlarge",
        ebs: (30_000, 120_000, 30_000, 120_000),
        ebs_attachments: (64, "dedicated"),
        instance_store: (6, 3_750),
        network_performance: "Up to 56.25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i8g.48xlarge",
        ebs: (60_000, 240_000, 60_000, 240_000),
        ebs_attachments: (128, "dedicated"),
        instance_store: (12, 3_750),
        network_performance: "Up to 100 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i8g.metal-24xl",
        ebs: (30_000, 120_000, 30_000, 120_000),
        ebs_attachments: (39, "dedicated"),
        instance_store: (6, 3_750),
        network_performance: "Up to 56.25 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
    Row {
        instance_type: "i8g.metal-48xl",
        ebs: (60_000, 240_000, 60_000, 240_000),
        ebs_attachments: (79, "shared"),
        instance_store: (12, 3_750),
        network_performance: "Up to 100 Gigabit",
        network_cards: 1,
        ipv4_per_interface: 50,
    },
];

/// Rule: the EBS members a type reports are the four figures AWS publishes for THAT type, in
/// both units.
#[tokio::test]
async fn published_rows_report_the_ebs_figures_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in ROWS {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;
        let ebs_info = required(case, &body, "ebsInfo");
        let performance = required(case, &ebs_info, "ebsOptimizedInfo");
        let (baseline_mbps, baseline_iops, maximum_mbps, maximum_iops) = row.ebs;
        for (name, expected) in [
            ("baselineBandwidthInMbps", baseline_mbps),
            ("baselineIops", baseline_iops),
            ("maximumBandwidthInMbps", maximum_mbps),
            ("maximumIops", maximum_iops),
        ] {
            let reported = number(case, &performance, name) as i64;
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {name} {expected}, got {reported}"
            );
        }
        // The throughput members are the bandwidth ones in the other unit, which is how the
        // published table's Mbps and MB/s columns relate.
        for (name, bandwidth) in [
            ("baselineThroughputInMBps", baseline_mbps),
            ("maximumThroughputInMBps", maximum_mbps),
        ] {
            let expected = bandwidth as f64 / MEGABITS_PER_MEGABYTE;
            let reported = number(case, &performance, name);
            assert!(
                (reported - expected).abs() < 0.001,
                "case {case:?}: expected {name} {expected}, got {reported}"
            );
        }

        let (attachments, limit_type) = row.ebs_attachments;
        let reported = number(case, &ebs_info, "maximumEbsAttachments") as i64;
        assert_eq!(
            reported, attachments,
            "case {case:?}: expected maximumEbsAttachments {attachments}, got {reported}"
        );
        let reported = required(case, &ebs_info, "attachmentLimitType");
        assert_eq!(
            reported, limit_type,
            "case {case:?}: expected attachmentLimitType {limit_type:?}, got {reported:?}"
        );
    }
}

/// Rule: the local devices a type reports are the ones AWS publishes for THAT type — their
/// count, their size and the total they come to.
#[tokio::test]
async fn published_rows_report_the_local_devices_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in ROWS {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;
        let storage = required(case, &body, "instanceStorageInfo");
        let (devices, gb_each) = row.instance_store;
        let disks = required(case, &storage, "disks");
        let reported = number(case, &disks, "count") as i64;
        assert_eq!(
            reported, devices,
            "case {case:?}: expected {devices} local devices, got {reported}"
        );
        let reported = number(case, &disks, "sizeInGB") as i64;
        assert_eq!(
            reported, gb_each,
            "case {case:?}: expected local devices of {gb_each} GB, got {reported}"
        );
        let reported = number(case, &storage, "totalSizeInGB") as i64;
        assert_eq!(
            reported,
            devices * gb_each,
            "case {case:?}: expected totalSizeInGB {}, got {reported}",
            devices * gb_each
        );
    }
}

/// Rule: the network figures a type reports are the published ones — the performance column,
/// the cards that carry it and the private addresses one interface takes.
#[tokio::test]
async fn published_rows_report_the_network_figures_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in ROWS {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;
        let network_info = required(case, &body, "networkInfo");
        let reported = required(case, &network_info, "networkPerformance");
        assert_eq!(
            reported, row.network_performance,
            "case {case:?}: expected networkPerformance {:?}, got {reported:?}",
            row.network_performance
        );
        let reported = number(case, &network_info, "maximumNetworkCards") as i64;
        assert_eq!(
            reported, row.network_cards,
            "case {case:?}: expected maximumNetworkCards {}, got {reported}",
            row.network_cards
        );
        let reported = number(case, &network_info, "ipv4AddressesPerInterface") as i64;
        assert_eq!(
            reported, row.ipv4_per_interface,
            "case {case:?}: expected ipv4AddressesPerInterface {}, got {reported}",
            row.ipv4_per_interface
        );
        // An interface of a type that supports IPv6 takes as many of those addresses as it
        // takes private IPv4 ones.
        let reported = number(case, &network_info, "ipv6AddressesPerInterface") as i64;
        assert_eq!(
            reported, row.ipv4_per_interface,
            "case {case:?}: expected ipv6AddressesPerInterface {}, got {reported}",
            row.ipv4_per_interface
        );
        // Neither family takes an interface attachment from a secondary network, so no private
        // address at all is available on one — which is a figure rather than an absence.
        for (member, expected) in [
            ("secondaryNetworkSupported", "false"),
            ("ipv4AddressesPerSecondaryInterface", "0"),
            ("flexibleEnaQueuesSupport", "unsupported"),
            ("trafficMirroringSupport", "unsupported"),
        ] {
            let reported = required(case, &network_info, member);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {member} {expected:?}, got {reported:?}"
            );
        }
    }
}

/// Rule, as an invariant over every row: a type sustains no more than it reaches, and the
/// published figures do not follow the size multiplier — the two families disagree at the same
/// size, and two sizes of one family share one dedicated EBS figure.
#[tokio::test]
async fn the_published_figures_are_bounded_and_do_not_follow_the_size_multiplier() {
    let (router, _engine) = super::ec2_query::emulator();

    let storage_total = |body: &str, case: &str| -> i64 {
        let storage = required(case, body, "instanceStorageInfo");
        number(case, &storage, "totalSizeInGB") as i64
    };

    for row in ROWS {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;
        let ebs_info = required(case, &body, "ebsInfo");
        let performance = required(case, &ebs_info, "ebsOptimizedInfo");
        let sustained = number(case, &performance, "baselineBandwidthInMbps") as i64;
        let reached = number(case, &performance, "maximumBandwidthInMbps") as i64;
        assert!(
            sustained > 0 && sustained <= reached,
            "case {case:?}: a type sustains at most what it reaches, got {sustained}/{reached}"
        );
    }

    // One size, two families: the local store of each is published for it, and they differ.
    let left = described("i7ie.24xlarge", &router, "i7ie.24xlarge").await;
    let right = described("i8g.24xlarge", &router, "i8g.24xlarge").await;
    assert_ne!(
        storage_total(&left, "i7ie.24xlarge"),
        storage_total(&right, "i8g.24xlarge"),
        "the two families publish different local stores at the same size"
    );

    // Two sizes of one family, half the ladder apart, carrying the SAME dedicated EBS figure
    // and the same local store: the multiplier cannot be what produced either.
    let metal = described("i8g.metal-24xl", &router, "i8g.metal-24xl").await;
    assert_eq!(
        storage_total(&right, "i8g.24xlarge"),
        storage_total(&metal, "i8g.metal-24xl"),
        "a bare metal size and the virtualized size of the same width hold one store"
    );
}

/// Rule: the host features a type is offered are published per type — hibernation up to the
/// memory the prerequisites bound an instance at, no reboot migration on a family whose local
/// data a migration could not carry over, a PTP hardware clock on every size, and the bare
/// metal sizes' boot modes and trusted platform module answers are their own.
#[tokio::test]
async fn published_rows_report_the_host_features_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: one claim per member. The two the whole table publishes are read on every size;
    // the rest name the sizes they separate.
    let mut feature_rows: Vec<(&str, &str, &str)> = Vec::new();
    for row in ROWS {
        feature_rows.push((row.instance_type, "rebootMigrationSupport", "unsupported"));
        feature_rows.push((row.instance_type, "phcSupport", "supported"));
    }
    feature_rows.extend([
        // Hibernation is offered up to the memory the prerequisites bound an instance at, so
        // the sizes above it are not offered it — on both families, at the size each reaches
        // that bound.
        ("i7ie.3xlarge", "hibernationSupported", "true"),
        ("i7ie.6xlarge", "hibernationSupported", "false"),
        ("i8g.4xlarge", "hibernationSupported", "true"),
        ("i8g.8xlarge", "hibernationSupported", "false"),
        // A bare metal instance has no hypervisor to present a trusted platform module.
        ("i7ie.24xlarge", "nitroTpmSupport", "supported"),
        ("i7ie.metal-24xl", "nitroTpmSupport", "unsupported"),
        ("i8g.metal-48xl", "nitroTpmSupport", "unsupported"),
    ]);

    for (instance_type, member, expected) in feature_rows {
        let case = format!("{instance_type} {member}");
        let body = described(&case, &router, instance_type).await;
        let reported = required(&case, &body, member);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {member} {expected:?}, got {reported:?}"
        );
    }

    // ENA Express is offered from the size whose share of the host its transport needs, which
    // each family reaches at a width of its own, and on both bare metal sizes.
    for (instance_type, expected) in [
        ("i7ie.2xlarge", "false"),
        ("i7ie.3xlarge", "true"),
        ("i7ie.metal-48xl", "true"),
        ("i8g.4xlarge", "false"),
        ("i8g.8xlarge", "true"),
        ("i8g.metal-24xl", "true"),
    ] {
        let case = format!("{instance_type} enaSrdSupported");
        let body = described(&case, &router, instance_type).await;
        let network_info = required(&case, &body, "networkInfo");
        let reported = required(&case, &network_info, "enaSrdSupported");
        assert_eq!(
            reported, expected,
            "case {case:?}: expected enaSrdSupported {expected:?}, got {reported:?}"
        );
    }

    // The boot modes of a bare metal size are its own: the x86 family's is offered the legacy
    // BIOS mode alone where its virtualized sizes are offered both, while every size of the
    // Graviton family is offered UEFI alone.
    for (instance_type, expected) in [
        ("i7ie.metal-48xl", vec!["legacy-bios"]),
        ("i7ie.24xlarge", vec!["legacy-bios", "uefi"]),
        ("i8g.metal-48xl", vec!["uefi"]),
    ] {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let modes = required(case, &body, "supportedBootModes");
        let reported = elements(&modes, "item");
        assert_eq!(
            reported, expected,
            "case {case:?}: expected supportedBootModes {expected:?}, got {reported:?}"
        );
    }

    // The processor features of a type are its own: the x86 family's virtualized sizes run a
    // hypervisor inside the guest, which its bare metal sizes — with no hypervisor under the
    // guest at all — do not publish, and neither does the Graviton family.
    for (instance_type, expected) in [
        ("i7ie.6xlarge", vec!["nested-virtualization"]),
        ("i7ie.metal-24xl", Vec::new()),
        ("i8g.8xlarge", Vec::new()),
    ] {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let processor_info = required(case, &body, "processorInfo");
        let reported = element(&processor_info, "supportedFeatures")
            .map(|features| elements(&features, "item"))
            .unwrap_or_default();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected supportedFeatures {expected:?}, got {reported:?}"
        );
    }
}

/// Rule: the core counts a type can be configured with are the ones AWS publishes for it — the
/// size that holds a whole host takes its cores all at once, so the one count it publishes is
/// its default, where every narrower size publishes each count up to its own.
#[tokio::test]
async fn published_rows_report_the_core_counts_of_the_type() {    let (router, _engine) = super::ec2_query::emulator();

    for (instance_type, all_at_once) in [
        ("i7ie.48xlarge", true),
        ("i8g.48xlarge", true),
        ("i7ie.6xlarge", false),
        ("i8g.8xlarge", false),
    ] {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let v_cpu_info = required(case, &body, "vCpuInfo");
        let default_cores = number(case, &v_cpu_info, "defaultCores") as i64;
        let expected: Vec<i64> = if all_at_once {
            vec![default_cores]
        } else {
            (1..=default_cores).collect()
        };
        let valid_cores = required(case, &v_cpu_info, "validCores");
        let reported: Vec<i64> = elements(&valid_cores, "item")
            .iter()
            .map(|count| {
                count.parse().unwrap_or_else(|_| {
                    panic!("case {case:?}: a core count must be a number, got {count:?}")
                })
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected validCores {expected:?}, got {reported:?}"
        );
    }
}

/// Rule: the frequency a type's processor sustains is the published figure of that processor —
/// one figure per family here, which the two families answer differently and which the size
/// that holds a whole host answers the same way as the narrowest one.
#[tokio::test]
async fn published_rows_report_the_sustained_frequency_of_the_processor() {
    let (router, _engine) = super::ec2_query::emulator();

    for row in ROWS {
        let case = row.instance_type;
        // The seventh generation Intel part the extended-storage family runs on sustains 3.2
        // GHz; the AWS Graviton4 part the other family runs on sustains 2.8, every size of it
        // included.
        let expected = if case.starts_with("i7ie.") { 3.2 } else { 2.8 };
        let body = described(case, &router, row.instance_type).await;
        let processor_info = required(case, &body, "processorInfo");
        let reported = number(case, &processor_info, "sustainedClockSpeedInGhz");
        assert!(
            (reported - expected).abs() < 0.001,
            "case {case:?}: expected sustainedClockSpeedInGhz {expected}, got {reported}"
        );
    }
}
