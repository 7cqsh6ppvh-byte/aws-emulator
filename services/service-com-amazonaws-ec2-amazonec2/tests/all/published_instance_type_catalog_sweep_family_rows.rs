// SPDX-License-Identifier: CC0-1.0

//! The published hardware facts of the five instance-type families a catalog sweep of
//! `DescribeInstanceTypes` reads page by page, driven over the wire the service speaks
//! (`ec2Query`, an `application/x-www-form-urlencoded` POST answered with XML; README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! The rule under test is the catalog's own: AN INSTANCE TYPE'S HARDWARE IS A PUBLISHED FACT OF
//! THAT TYPE, AND THE TYPES THAT SHARE A HOST PUBLISH THAT HOST'S FIGURES. A family's EBS
//! bandwidth and IOPS, how many volumes it holds attached and whether that limit is the volumes'
//! own, the local devices it carries, its network performance, its processor's sustained
//! frequency and the idle timeout its connection tracking applies are the figures AWS publishes
//! for the one type — so a capability letter that adds or removes local devices does not move the
//! EBS ladder of the host, while a family built for the network publishes its own, wider ladder.
//!
//! The tables below span what the rule generalises over: five families on four different hosts,
//! the smallest and the largest size of each, the bare metal size beside the widest virtualized
//! one, a family with local devices and one without, a sustained figure that is a whole number of
//! Mbps and one that is not, and the three kinds of EBS attachment limit (a figure of the
//! volumes' own, a host's shared pool, and the pool the derivation counts).

use super::ec2_query::{call, element, indexed};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-east-1";

/// The megabits in a megabyte, which is all that separates the `Mbps` figures of
/// `EbsOptimizedInfo` from its `MB/s` ones.
const MEGABITS_PER_MEGABYTE: f64 = 8.0;

/// The tenths of an Mbps the rows below write a bandwidth in, so a published figure that is not
/// a whole number of Mbps (1,153.6) is exact in the table.
const TENTHS_PER_MBPS: i64 = 10;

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
    element(xml, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> reported, got {xml}"))
}

/// One member of a reported type as a number.
fn number(case: &str, xml: &str, name: &str) -> f64 {
    let text = required(case, xml, name);
    text.parse()
        .unwrap_or_else(|_| panic!("case {case:?}: <{name}> must be a number, got {text:?}"))
}

/// The published figures of one instance type.
#[derive(Debug, Clone, Copy)]
struct Published {
    /// `c8gn.12xlarge` and the like.
    instance_type: &'static str,
    /// The sustained bandwidth, in TENTHS of an Mbps, and the sustained IOPS.
    baseline: (i64, i64),
    /// The bandwidth it can reach, in the same tenths, and the IOPS it can reach.
    maximum: (i64, i64),
    /// The EBS volumes it holds attached, and whether that limit is the volumes' own.
    ebs_attachments: (i64, &'static str),
    /// Its local devices as (count, GB each), or `None` where it carries none.
    instance_store: Option<(i64, i64)>,
    /// "The network performance", as the published table writes that column.
    network_performance: &'static str,
    /// Its processor's sustained frequency, in GHz.
    sustained_ghz: f64,
}

/// Rule: every one of those figures is the published fact of the type, whichever family and
/// whichever size.
#[tokio::test]
async fn swept_family_hardware_members_are_the_published_facts_of_the_type() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the two ends of the eighth generation Graviton network optimized ladder and the
    // rung its sustained share first reaches the family's ceiling at; the two ends of the
    // eighth generation Intel compute ladder and both of its bare metal sizes; three sizes of
    // the dense NVMe storage family, whose sustained bandwidth is not a whole number of Mbps
    // and whose device size changes between two neighbouring sizes; the two ends of the seventh
    // generation Graviton memory ladder and its bare metal size; and four sizes of the newest
    // generation Graviton memory family with local devices, including the one whose share of
    // the host is one whole device.
    let rows = [
        Published {
            instance_type: "c8gn.medium",
            baseline: (12_500, 2_500),
            maximum: (100_000, 40_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: None,
            network_performance: "Up to 25 Gigabit",
            sustained_ghz: 2.8,
        },
        Published {
            instance_type: "c8gn.8xlarge",
            baseline: (200_000, 80_000),
            maximum: (200_000, 80_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: None,
            network_performance: "100 Gigabit",
            sustained_ghz: 2.8,
        },
        Published {
            instance_type: "c8gn.12xlarge",
            baseline: (300_000, 120_000),
            maximum: (300_000, 120_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: None,
            network_performance: "150 Gigabit",
            sustained_ghz: 2.8,
        },
        Published {
            instance_type: "c8gn.48xlarge",
            baseline: (1_200_000, 480_000),
            maximum: (1_200_000, 480_000),
            ebs_attachments: (128, "dedicated"),
            instance_store: None,
            network_performance: "600 Gigabit",
            sustained_ghz: 2.7,
        },
        Published {
            instance_type: "c8i.large",
            baseline: (6_500, 3_600),
            maximum: (100_000, 40_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: None,
            network_performance: "Up to 12.5 Gigabit",
            sustained_ghz: 3.9,
        },
        Published {
            instance_type: "c8i.96xlarge",
            baseline: (800_000, 480_000),
            maximum: (800_000, 480_000),
            ebs_attachments: (128, "dedicated"),
            instance_store: None,
            network_performance: "100 Gigabit",
            sustained_ghz: 3.9,
        },
        Published {
            instance_type: "c8i.metal-48xl",
            baseline: (600_000, 240_000),
            maximum: (600_000, 240_000),
            ebs_attachments: (128, "dedicated"),
            instance_store: None,
            network_performance: "75 Gigabit",
            sustained_ghz: 3.9,
        },
        Published {
            instance_type: "c8i.metal-96xl",
            baseline: (800_000, 480_000),
            maximum: (800_000, 480_000),
            ebs_attachments: (79, "dedicated"),
            instance_store: None,
            network_performance: "100 Gigabit",
            sustained_ghz: 3.9,
        },
        // The sustained 1,153.6 Mbps of this row is the figure whose two readings disagree
        // unless the table holds it in tenths: a 1,153 Mbps column against a 144.2 MB/s one.
        Published {
            instance_type: "i3en.xlarge",
            baseline: (11_536, 6_000),
            maximum: (47_500, 20_000),
            ebs_attachments: (26, "shared"),
            instance_store: Some((1, 2_500)),
            network_performance: "Up to 25 Gigabit",
            sustained_ghz: 3.1,
        },
        Published {
            instance_type: "i3en.3xlarge",
            baseline: (34_608, 18_000),
            maximum: (47_500, 20_000),
            ebs_attachments: (26, "shared"),
            instance_store: Some((1, 7_500)),
            network_performance: "Up to 25 Gigabit",
            sustained_ghz: 3.1,
        },
        Published {
            instance_type: "i3en.24xlarge",
            baseline: (190_000, 80_000),
            maximum: (190_000, 80_000),
            ebs_attachments: (19, "shared"),
            instance_store: Some((8, 7_500)),
            network_performance: "100 Gigabit",
            sustained_ghz: 3.1,
        },
        Published {
            instance_type: "r7g.medium",
            baseline: (3_150, 2_500),
            maximum: (100_000, 40_000),
            ebs_attachments: (27, "shared"),
            instance_store: None,
            network_performance: "Up to 12.5 Gigabit",
            sustained_ghz: 2.6,
        },
        Published {
            instance_type: "r7g.8xlarge",
            baseline: (100_000, 40_000),
            maximum: (100_000, 40_000),
            ebs_attachments: (27, "shared"),
            instance_store: None,
            network_performance: "15 Gigabit",
            sustained_ghz: 2.6,
        },
        Published {
            instance_type: "r7g.metal",
            baseline: (200_000, 80_000),
            maximum: (200_000, 80_000),
            ebs_attachments: (27, "shared"),
            instance_store: None,
            network_performance: "30 Gigabit",
            sustained_ghz: 2.6,
        },
        Published {
            instance_type: "r9gd.xlarge",
            baseline: (15_000, 6_080),
            maximum: (120_000, 48_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: Some((1, 237)),
            network_performance: "Up to 15 Gigabit",
            sustained_ghz: 3.3,
        },
        Published {
            instance_type: "r9gd.12xlarge",
            baseline: (180_000, 72_000),
            maximum: (180_000, 72_000),
            ebs_attachments: (32, "dedicated"),
            instance_store: Some((3, 950)),
            network_performance: "25 Gigabit",
            sustained_ghz: 3.3,
        },
        Published {
            instance_type: "r9gd.16xlarge",
            baseline: (240_000, 96_000),
            maximum: (240_000, 96_000),
            ebs_attachments: (48, "dedicated"),
            instance_store: Some((1, 3_800)),
            network_performance: "33.33 Gigabit",
            sustained_ghz: 3.3,
        },
        Published {
            instance_type: "r9gd.metal-48xl",
            baseline: (720_000, 288_000),
            maximum: (720_000, 288_000),
            ebs_attachments: (79, "shared"),
            instance_store: Some((3, 3_800)),
            network_performance: "100 Gigabit",
            sustained_ghz: 3.3,
        },
    ];

    for row in rows {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;
        let ebs_info = required(case, &body, "ebsInfo");
        let performance = required(case, &ebs_info, "ebsOptimizedInfo");

        // The bandwidth members carry the whole Mbps of the published figure and the throughput
        // members the megabytes of the WHOLE figure, fraction included, which is how the
        // published table's Mbps and MB/s columns relate.
        let (baseline_tenths, baseline_iops) = row.baseline;
        let (maximum_tenths, maximum_iops) = row.maximum;
        for (name, tenths) in [
            ("baselineBandwidthInMbps", baseline_tenths),
            ("maximumBandwidthInMbps", maximum_tenths),
        ] {
            let expected = tenths / TENTHS_PER_MBPS;
            let reported = number(case, &performance, name) as i64;
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {name} {expected}, got {reported}"
            );
        }
        for (name, tenths) in [
            ("baselineThroughputInMBps", baseline_tenths),
            ("maximumThroughputInMBps", maximum_tenths),
        ] {
            let expected = tenths as f64 / TENTHS_PER_MBPS as f64 / MEGABITS_PER_MEGABYTE;
            let reported = number(case, &performance, name);
            assert!(
                (reported - expected).abs() < 0.0001,
                "case {case:?}: expected {name} {expected}, got {reported}"
            );
        }
        for (name, expected) in [
            ("baselineIops", baseline_iops),
            ("maximumIops", maximum_iops),
        ] {
            let reported = number(case, &performance, name) as i64;
            assert_eq!(
                reported, expected,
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

        let storage = element(&body, "instanceStorageInfo");
        match row.instance_store {
            Some((devices, gb_each)) => {
                let storage = storage.unwrap_or_else(|| {
                    panic!("case {case:?}: expected an instanceStorageInfo, got {body}")
                });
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
            None => assert!(
                storage.is_none(),
                "case {case:?}: a type with no local devices reports no instanceStorageInfo, \
                 got {storage:?}"
            ),
        }

        let network_info = required(case, &body, "networkInfo");
        let reported = required(case, &network_info, "networkPerformance");
        assert_eq!(
            reported, row.network_performance,
            "case {case:?}: expected networkPerformance {:?}, got {reported:?}",
            row.network_performance
        );

        let processor_info = required(case, &body, "processorInfo");
        let reported = number(case, &processor_info, "sustainedClockSpeedInGhz");
        assert!(
            (reported - row.sustained_ghz).abs() < 0.001,
            "case {case:?}: expected sustainedClockSpeedInGhz {}, got {reported}",
            row.sustained_ghz
        );
    }
}

/// Rule: the two families that share a host publish that host's EBS ladder, and the capability
/// letter that adds local devices moves only the devices.
#[tokio::test]
async fn a_family_publishes_the_ebs_ladder_of_the_host_it_shares() {
    let (router, _engine) = super::ec2_query::emulator();

    let sustained = |body: &str, case: &str| -> (i64, i64) {
        let ebs_info = required(case, body, "ebsInfo");
        let performance = required(case, &ebs_info, "ebsOptimizedInfo");
        (
            number(case, &performance, "baselineBandwidthInMbps") as i64,
            number(case, &performance, "baselineIops") as i64,
        )
    };

    // Rows: each pair is one host, read through the family with the `d` capability letter and
    // the family without it, at one size — the host's EBS ladder is the same and only the local
    // devices differ.
    let pairs = [("c8i.16xlarge", "c8id.16xlarge"), ("r7g.4xlarge", "r7gd.4xlarge")];

    for (left, right) in pairs {
        let case = format!("{left} against {right}");
        let left_body = described(&case, &router, left).await;
        let right_body = described(&case, &router, right).await;
        assert_eq!(
            sustained(&left_body, &case),
            sustained(&right_body, &case),
            "case {case:?}: the two families of one host publish one sustained EBS figure"
        );
        let left_store = element(&left_body, "instanceStorageInfo");
        let right_store = element(&right_body, "instanceStorageInfo");
        assert_ne!(
            left_store.is_none(),
            right_store.is_none(),
            "case {case:?}: exactly one of the pair carries local devices, got {left_store:?} \
             and {right_store:?}"
        );
    }

    // And two families that share a host AND its local devices, differing only in the memory
    // their names give them, publish every hardware figure alike.
    for (left, right) in [
        ("r9gd.24xlarge", "c9gd.24xlarge"),
        ("r9gd.16xlarge", "c9gd.16xlarge"),
    ] {
        let case = format!("{left} against {right}");
        let left_body = described(&case, &router, left).await;
        let right_body = described(&case, &router, right).await;
        assert_eq!(
            sustained(&left_body, &case),
            sustained(&right_body, &case),
            "case {case:?}: the two families of one host publish one sustained EBS figure"
        );
        assert_eq!(
            element(&left_body, "instanceStorageInfo"),
            element(&right_body, "instanceStorageInfo"),
            "case {case:?}: the two families of one host carry the same local devices"
        );
        assert_ne!(
            element(&left_body, "memoryInfo"),
            element(&right_body, "memoryInfo"),
            "case {case:?}: the two families differ in the memory their names give them"
        );
    }

    // And the network optimized letter DOES move the ladder: twice the plain family's figure at
    // the same rung.
    for (network, plain) in [("c8gn.12xlarge", "c8g.12xlarge"), ("c8gn.4xlarge", "c8g.4xlarge")] {
        let case = format!("{network} against {plain}");
        let network_body = described(&case, &router, network).await;
        let plain_body = described(&case, &router, plain).await;
        let (network_mbps, network_iops) = sustained(&network_body, &case);
        let (plain_mbps, plain_iops) = sustained(&plain_body, &case);
        assert_eq!(
            (network_mbps, network_iops),
            (plain_mbps * 2, plain_iops * 2),
            "case {case:?}: the network optimized family sustains twice the plain family's \
             figures, got {network_mbps}/{network_iops} against {plain_mbps}/{plain_iops}"
        );
    }
}

/// Rule: the idle timeout a type's connection tracking applies to an established TCP connection
/// is a fact of the type's own hardware, not one figure for the whole catalog.
#[tokio::test]
async fn the_established_tcp_timeout_is_the_hardware_generations_own() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the newest hardware generations, which publish the shorter timeout, against the
    // earlier ones, which publish the catalog-wide default.
    let rows = [
        ("c8gn.medium", 350),
        ("c8gn.48xlarge", 350),
        ("c8i.large", 350),
        ("c8i.metal-96xl", 350),
        ("r9gd.16xlarge", 350),
        ("i3en.xlarge", 432_000),
        ("r7g.8xlarge", 432_000),
    ];

    for (instance_type, expected) in rows {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let network_info = required(case, &body, "networkInfo");
        let tracking = required(case, &network_info, "connectionTrackingConfiguration");
        let reported = number(case, &tracking, "defaultTcpEstablishedTimeout") as i64;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected defaultTcpEstablishedTimeout {expected}, got {reported}"
        );
    }
}
