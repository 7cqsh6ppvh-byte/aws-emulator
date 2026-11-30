// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves when ONE call reports several instance types: each
//! `instanceTypeSet` item carries the facts AWS publishes about ITS OWN type, and carries every
//! modelled member it carries when that type is described alone.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness.
//!
//! The rules under test:
//!
//! 1. Every item of a response reports the EBS performance, the attachment limit, the local
//!    instance store and the network performance published for ITS instance type, so two items
//!    of one response do not repeat one formula's figures.
//! 2. Every item carries the modelled `InstanceTypeInfo` and `NetworkInfo` members that are
//!    facts of every type — the network cards and their count, the adapter and host features,
//!    the processor's frequency — rather than leaving them absent on all but the first item.
//! 3. An item is the same read whether its type is described alone or beside others, and
//!    describing a type twice reports it identically: an instance type is a published fact that
//!    no read changes.
//! 4. Those published figures are facts of the TYPE, so they do not stand in the ratio of the
//!    size multipliers in two types' names, and two types of one size on different hardware do
//!    not report one figure.

use super::ec2_query::{self, MEGABITS_PER_MEGABYTE, indexed};

/// The Region the catalog is read for.
const REGION: &str = "us-west-2";

/// The types one call asks for below: a whole AWS Graviton2 compute optimized family with local
/// NVMe devices, both ends of its network optimized sibling's ladder, and both sizes of an
/// accelerated family — thirteen items in ONE response.
const DESCRIBED_TYPES: [&str; 13] = [
    "c6gd.medium",
    "c6gd.large",
    "c6gd.xlarge",
    "c6gd.2xlarge",
    "c6gd.4xlarge",
    "c6gd.8xlarge",
    "c6gd.12xlarge",
    "c6gd.16xlarge",
    "c6gd.metal",
    "c6gn.medium",
    "c6gn.16xlarge",
    "p5.4xlarge",
    "p5.48xlarge",
];

/// The 200 `DescribeInstanceTypes` answers for every type of `instance_types` at once.
async fn described_types(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    instance_types: &[&str],
) -> String {
    let (status, body) = ec2_query::call(
        router,
        REGION,
        "DescribeInstanceTypes",
        &indexed("InstanceType", instance_types),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {instance_types:?}, got {status} with body {body}"
    );
    body
}

/// The text of the member at `path` inside the item of `body` that reports `instance_type`, or
/// `None` when that item reports no such member.
///
/// The item is found by its OWN `<instanceType>`, so a member is never read off a neighbouring
/// item of the same response — which is the whole point of a multi-type read.
fn item_member(
    case: &str,
    body: &str,
    instance_type: &str,
    path: &[&str],
) -> Option<String> {
    let parsed = super::wire::document(case, body);
    let item = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && super::wire::child_text(*node, "instanceType").as_deref()
                    == Some(instance_type)
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no instanceTypeSet item for {instance_type} in {body}")
        });
    let (member, enclosing) = path
        .split_last()
        .unwrap_or_else(|| panic!("case {case:?}: a member path cannot be empty"));
    let mut node = item;
    for name in enclosing {
        node = super::wire::child(node, name)?;
    }
    super::wire::child_text(node, member)
}

/// The same member, or a panic naming the case and the type when the item carries none.
fn required_item_member(case: &str, body: &str, instance_type: &str, path: &[&str]) -> String {
    item_member(case, body, instance_type, path).unwrap_or_else(|| {
        panic!("case {case:?}: {instance_type} reported no {path:?}, got {body}")
    })
}

/// The same member read as a number, so a figure is never compared as text.
fn item_number(case: &str, body: &str, instance_type: &str, path: &[&str]) -> f64 {
    let text = required_item_member(case, body, instance_type, path);
    text.parse().unwrap_or_else(|_| {
        panic!("case {case:?}: {instance_type} reported {path:?} {text:?}, which is not a number")
    })
}

/// A member of one item's `ebsInfo.ebsOptimizedInfo`.
fn ebs(member: &str) -> [&str; 3] {
    ["ebsInfo", "ebsOptimizedInfo", member]
}

/// The published hardware of one instance type, as its row of AWS's tables states it.
struct PublishedRow {
    case: &'static str,
    instance_type: &'static str,
    /// `(sustained Mbps, sustained IOPS, the Mbps it reaches, the IOPS it reaches)`.
    ebs: (f64, f64, f64, f64),
    /// `EbsInfo$MaximumEbsAttachments`.
    attachments: &'static str,
    /// The local instance store as `(devices, GB each)`, or `None` for a type that carries
    /// none and reports no `instanceStorageInfo` at all.
    store: Option<(f64, f64)>,
    /// `NetworkInfo$NetworkPerformance`, as the published column writes it.
    network: &'static str,
}

/// Rule 1: every item of a thirteen-item response serves the figures published for its own type.
///
/// The rows differ along what the rule generalises over: the family and its hardware (a Graviton2
/// compute family with local NVMe devices, its network optimized sibling, an accelerated x86
/// family), the place of a size on its ladder (a size that bursts above the bandwidth it
/// sustains, the first size whose bandwidth is dedicated, the widest virtualized size, the bare
/// metal size that holds a whole host), the shape of the local store (one device, two smaller
/// devices, none at all) and the attachment pool the volumes come out of (one shared with the
/// interfaces and the local devices, the larger pool of a whole host, and a limit of the
/// volumes' own). The figures are each family's published instance-type page, the "Amazon EBS
/// optimized instance types" table and "Instance volume limits".
#[tokio::test]
async fn every_item_serves_the_hardware_published_for_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let body = described_types(
        "a response carrying thirteen instance types",
        &router,
        &DESCRIBED_TYPES,
    )
    .await;
    let rows: [PublishedRow; 13] = [
        PublishedRow {
            case: "the narrowest size of a Graviton2 compute family with local devices",
            instance_type: "c6gd.medium",
            ebs: (315.0, 2_500.0, 4_750.0, 20_000.0),
            attachments: "26",
            store: Some((1.0, 59.0)),
            network: "Up to 10 Gigabit",
        },
        PublishedRow {
            case: "the next step up that ladder",
            instance_type: "c6gd.large",
            ebs: (630.0, 3_600.0, 4_750.0, 20_000.0),
            attachments: "26",
            store: Some((1.0, 118.0)),
            network: "Up to 10 Gigabit",
        },
        PublishedRow {
            case: "a size whose sustained bandwidth is not a multiple of the one below it",
            instance_type: "c6gd.xlarge",
            ebs: (1_188.0, 6_000.0, 4_750.0, 20_000.0),
            attachments: "26",
            store: Some((1.0, 237.0)),
            network: "Up to 10 Gigabit",
        },
        PublishedRow {
            case: "the size below the one whose bandwidth is dedicated",
            instance_type: "c6gd.2xlarge",
            ebs: (2_375.0, 12_000.0, 4_750.0, 20_000.0),
            attachments: "26",
            store: Some((1.0, 474.0)),
            network: "Up to 10 Gigabit",
        },
        PublishedRow {
            case: "the first size whose bandwidth is dedicated",
            instance_type: "c6gd.4xlarge",
            ebs: (4_750.0, 20_000.0, 4_750.0, 20_000.0),
            attachments: "26",
            store: Some((1.0, 950.0)),
            network: "Up to 10 Gigabit",
        },
        PublishedRow {
            case: "the size whose network stops bursting",
            instance_type: "c6gd.8xlarge",
            ebs: (9_500.0, 40_000.0, 9_500.0, 40_000.0),
            attachments: "26",
            store: Some((1.0, 1_900.0)),
            network: "12 Gigabit",
        },
        PublishedRow {
            case: "a size whose two local devices are smaller than the host's own",
            instance_type: "c6gd.12xlarge",
            ebs: (14_250.0, 50_000.0, 14_250.0, 50_000.0),
            attachments: "25",
            store: Some((2.0, 1_425.0)),
            network: "20 Gigabit",
        },
        PublishedRow {
            case: "the widest virtualized size, which holds the whole host",
            instance_type: "c6gd.16xlarge",
            ebs: (19_000.0, 80_000.0, 19_000.0, 80_000.0),
            attachments: "25",
            store: Some((2.0, 1_900.0)),
            network: "25 Gigabit",
        },
        PublishedRow {
            case: "the bare metal size of that family, whose volumes come out of a larger pool",
            instance_type: "c6gd.metal",
            ebs: (19_000.0, 80_000.0, 19_000.0, 80_000.0),
            attachments: "31",
            store: Some((2.0, 1_900.0)),
            network: "25 Gigabit",
        },
        PublishedRow {
            case: "the narrowest size of the network optimized sibling, which has no local store",
            instance_type: "c6gn.medium",
            ebs: (760.0, 2_500.0, 9_500.0, 40_000.0),
            attachments: "27",
            store: None,
            network: "Up to 16 Gigabit",
        },
        PublishedRow {
            case: "the size of that sibling which holds the whole network optimized host",
            instance_type: "c6gn.16xlarge",
            ebs: (38_000.0, 160_000.0, 38_000.0, 160_000.0),
            attachments: "27",
            store: None,
            network: "100 Gigabit",
        },
        PublishedRow {
            case: "the narrow size of an accelerated family, whose volumes have a limit of their own",
            instance_type: "p5.4xlarge",
            ebs: (10_000.0, 32_500.0, 10_000.0, 32_500.0),
            attachments: "32",
            store: Some((1.0, 3_800.0)),
            network: "100 Gigabit",
        },
        PublishedRow {
            case: "the accelerated size that holds a whole host",
            instance_type: "p5.48xlarge",
            ebs: (80_000.0, 260_000.0, 80_000.0, 260_000.0),
            attachments: "64",
            store: Some((8.0, 3_800.0)),
            network: "3200 Gigabit",
        },
    ];

    for row in rows {
        let case = row.case;
        let instance_type = row.instance_type;
        let (baseline_mbps, baseline_iops, maximum_mbps, maximum_iops) = row.ebs;
        for (member, expected) in [
            ("baselineBandwidthInMbps", baseline_mbps),
            ("baselineIops", baseline_iops),
            ("maximumBandwidthInMbps", maximum_mbps),
            ("maximumIops", maximum_iops),
            (
                "baselineThroughputInMBps",
                baseline_mbps / MEGABITS_PER_MEGABYTE,
            ),
            (
                "maximumThroughputInMBps",
                maximum_mbps / MEGABITS_PER_MEGABYTE,
            ),
        ] {
            let actual = item_number(case, &body, instance_type, &ebs(member));
            assert!(
                (actual - expected).abs() < 0.001,
                "case {case:?}: expected {instance_type} to report {member} {expected}, got \
                 {actual}"
            );
        }

        let attachments =
            required_item_member(case, &body, instance_type, &["ebsInfo", "maximumEbsAttachments"]);
        assert_eq!(
            attachments, row.attachments,
            "case {case:?}: expected {instance_type} to report maximumEbsAttachments {:?}, got \
             {attachments:?}",
            row.attachments
        );

        let network =
            required_item_member(case, &body, instance_type, &["networkInfo", "networkPerformance"]);
        assert_eq!(
            network, row.network,
            "case {case:?}: expected {instance_type} to report networkPerformance {:?}, got \
             {network:?}",
            row.network
        );

        let supported =
            required_item_member(case, &body, instance_type, &["instanceStorageSupported"]);
        match row.store {
            Some((devices, gb_each)) => {
                assert_eq!(
                    supported, "true",
                    "case {case:?}: {instance_type} carries local devices, so \
                     instanceStorageSupported must be true, got {supported:?}"
                );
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
                    let actual = item_number(case, &body, instance_type, &path);
                    assert!(
                        (actual - expected).abs() < 0.001,
                        "case {case:?}: expected {instance_type} to report {path:?} {expected}, \
                         got {actual}"
                    );
                }
            }
            None => {
                assert_eq!(
                    supported, "false",
                    "case {case:?}: {instance_type} carries no local devices, so \
                     instanceStorageSupported must be false, got {supported:?}"
                );
                let reported =
                    item_member(case, &body, instance_type, &["instanceStorageInfo", "totalSizeInGB"]);
                assert_eq!(
                    reported, None,
                    "case {case:?}: {instance_type} carries no local devices, so it must report \
                     no instanceStorageInfo at all, got {reported:?}"
                );
            }
        }
    }
}

/// Rule 2: every item of a multi-type response carries the members modelled for every instance
/// type, whatever its position in the response.
///
/// The members are the ones `com.amazonaws.ec2#InstanceTypeInfo` and `#NetworkInfo` declare for
/// every type — the physical network cards and which of them is the default, the card list
/// itself, the adapter and host features, the processor's frequency and the memory — and the
/// claim is made for EVERY one of the thirteen items rather than for the first.
#[tokio::test]
async fn every_item_carries_the_members_modelled_for_every_type() {
    let (router, _engine) = ec2_query::emulator();
    let case = "a response carrying thirteen instance types";
    let body = described_types(case, &router, &DESCRIBED_TYPES).await;
    let modelled: [&[&str]; 12] = [
        &["memoryInfo", "sizeInMiB"],
        &["processorInfo", "sustainedClockSpeedInGhz"],
        &["networkInfo", "maximumNetworkCards"],
        &["networkInfo", "defaultNetworkCardIndex"],
        &["networkInfo", "networkCards", "item", "networkCardIndex"],
        &["networkInfo", "networkCards", "item", "baselineBandwidthInGbps"],
        &["networkInfo", "enaSrdSupported"],
        &["networkInfo", "flexibleEnaQueuesSupport"],
        &["networkInfo", "secondaryNetworkSupported"],
        &["phcSupport"],
        &["rebootMigrationSupport"],
        &["nitroTpmSupport"],
    ];

    for instance_type in DESCRIBED_TYPES {
        for path in modelled {
            let reported = item_member(case, &body, instance_type, path);
            assert!(
                reported.is_some(),
                "case {case:?}: {instance_type} reported no {path:?} — a member modelled for \
                 every instance type, got {reported:?}"
            );
        }
        let index =
            required_item_member(case, &body, instance_type, &["networkInfo", "defaultNetworkCardIndex"]);
        assert_eq!(
            index, "0",
            "case {case:?}: the first card is the default on every type, so {instance_type} must \
             report defaultNetworkCardIndex 0, got {index:?}"
        );
    }

    // The enum members whose published answer differs between the two Graviton2 families of the
    // response: ENA Express is offered on the network optimized host's wider sizes alone, and a
    // type with local devices is not migrated to another host on a user-initiated reboot,
    // because a migration cannot carry those devices' data over.
    for (instance_type, ena_srd, reboot_migration) in [
        ("c6gd.xlarge", "false", "unsupported"),
        ("c6gd.metal", "false", "unsupported"),
        ("c6gn.medium", "false", "supported"),
        ("c6gn.16xlarge", "true", "supported"),
    ] {
        let actual =
            required_item_member(case, &body, instance_type, &["networkInfo", "enaSrdSupported"]);
        assert_eq!(
            actual, ena_srd,
            "case {case:?}: expected {instance_type} to report enaSrdSupported {ena_srd:?}, got \
             {actual:?}"
        );
        let actual = required_item_member(case, &body, instance_type, &["rebootMigrationSupport"]);
        assert_eq!(
            actual, reboot_migration,
            "case {case:?}: expected {instance_type} to report rebootMigrationSupport \
             {reboot_migration:?}, got {actual:?}"
        );
    }

    // The accelerators of the accelerated family are the published inventory of EACH size, and
    // the total memory is one device's times the count.
    for (instance_type, count, total_mib) in [("p5.4xlarge", "1", 81_920.0), ("p5.48xlarge", "8", 655_360.0)] {
        let gpus = required_item_member(case, &body, instance_type, &["gpuInfo", "gpus", "item", "count"]);
        assert_eq!(
            gpus, count,
            "case {case:?}: expected {instance_type} to report {count} accelerators, got \
             {gpus:?}"
        );
        let memory = item_number(case, &body, instance_type, &["gpuInfo", "totalGpuMemoryInMiB"]);
        assert!(
            (memory - total_mib).abs() < 0.001,
            "case {case:?}: expected {instance_type} to report totalGpuMemoryInMiB {total_mib}, \
             got {memory}"
        );
    }
}

/// Rule 3: an item of a multi-type response is the same read as the item of a response that
/// reports that type alone, and a second read reports it identically.
#[tokio::test]
async fn an_item_reads_the_same_alone_as_beside_others() {
    let (router, _engine) = ec2_query::emulator();
    let case = "one type described alone, beside twelve others, and then again";
    let together = described_types(case, &router, &DESCRIBED_TYPES).await;
    let compared: [&[&str]; 8] = [
        &["ebsInfo", "ebsOptimizedInfo", "baselineBandwidthInMbps"],
        &["ebsInfo", "maximumEbsAttachments"],
        &["instanceStorageInfo", "totalSizeInGB"],
        &["memoryInfo", "sizeInMiB"],
        &["networkInfo", "networkPerformance"],
        &["networkInfo", "networkCards", "item", "baselineBandwidthInGbps"],
        &["phcSupport"],
        &["rebootMigrationSupport"],
    ];

    for instance_type in ["c6gd.xlarge", "c6gn.16xlarge", "p5.48xlarge"] {
        let alone = described_types(case, &router, &[instance_type]).await;
        let again = described_types(case, &router, &[instance_type]).await;
        for path in compared {
            let beside = item_member(case, &together, instance_type, path);
            let on_its_own = item_member(case, &alone, instance_type, path);
            assert_eq!(
                beside, on_its_own,
                "case {case:?}: {instance_type} reported {path:?} {beside:?} beside other types \
                 and {on_its_own:?} on its own"
            );
            let twice = item_member(case, &again, instance_type, path);
            assert_eq!(
                on_its_own, twice,
                "case {case:?}: {instance_type} reported {path:?} {on_its_own:?} and then \
                 {twice:?}"
            );
        }
    }
}

/// Rule 4: a published figure is a fact of the TYPE, so it neither follows the ratio of two
/// types' size multipliers nor is shared by two types of one size on different hardware.
#[tokio::test]
async fn published_hardware_does_not_follow_the_size_multiplier() {
    let (router, _engine) = ec2_query::emulator();
    let case = "a size one and a half times another of its own family";
    let body = described_types(case, &router, &DESCRIBED_TYPES).await;
    let iops = |instance_type| item_number(case, &body, instance_type, &ebs("baselineIops"));
    let (eight, twelve) = (iops("c6gd.8xlarge"), iops("c6gd.12xlarge"));
    assert!(
        twelve > eight,
        "case {case:?}: the wider size must sustain more I/O, got {twelve} against {eight}"
    );
    assert!(
        (twelve - eight * 1.5).abs() > 0.001,
        "case {case:?}: c6gd.12xlarge sustains {twelve} IOPS, one and a half times the {eight} \
         of c6gd.8xlarge — a size-derived figure rather than a published one"
    );

    let case = "two families whose narrowest sizes have the same vCPUs and memory";
    let bandwidth =
        |instance_type| item_number(case, &body, instance_type, &ebs("baselineBandwidthInMbps"));
    let (compute, network_optimized) = (bandwidth("c6gd.medium"), bandwidth("c6gn.medium"));
    assert!(
        (compute - network_optimized).abs() > 0.001,
        "case {case:?}: c6gd.medium and c6gn.medium both sustain {compute} Mbps, so the figure \
         is read off the size rather than off each type's published row"
    );

    let case = "two sizes of one family whose local devices are not one ratio";
    let devices = |instance_type| {
        item_number(
            case,
            &body,
            instance_type,
            &["instanceStorageInfo", "disks", "item", "sizeInGB"],
        )
    };
    let (eight, twelve) = (devices("c6gd.8xlarge"), devices("c6gd.12xlarge"));
    assert!(
        twelve < eight,
        "case {case:?}: the wider size holds two SMALLER devices than the narrower one's single \
         device, got {twelve} GB against {eight} GB"
    );
}
