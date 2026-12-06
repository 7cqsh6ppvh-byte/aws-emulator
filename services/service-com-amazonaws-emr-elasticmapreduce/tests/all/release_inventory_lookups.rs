// SPDX-License-Identifier: CC0-1.0

//! The two catalog lookups that report what ONE Amazon EMR release supports, end to end
//! over the wire: `ListSupportedInstanceTypes` and `DescribeReleaseLabel`.
//!
//! Every case drives the real HTTP path — `POST /` with
//! `X-Amz-Target: ElasticMapReduce.<operation>` and an `awsJson1_1` body — through the
//! marker-following harness `tests/all/supported_instance_types.rs` owns, so these are
//! the same bytes an SDK client sends.
//!
//! THE RULES under test, one per lookup:
//!
//! * `SupportedInstanceTypes` is "the list of instance types that the release specified
//!   in ListSupportedInstanceTypesInput$ReleaseLabel supports", so it is the REQUESTED
//!   release's own inventory across both CPU architectures
//!   (`SupportedInstanceType$Architecture`, "for example X86_64 or AARCH64"), and each
//!   row reports the figures the service publishes for that size — `MemoryGB` included,
//!   which within a family scales with its size ladder except where Amazon EMR publishes
//!   a figure of its own for one size.
//! * `AvailableOSReleases` is "the list of available Amazon Linux release versions for an
//!   Amazon EMR release", so it is the Amazon Linux generation the REQUESTED release is
//!   built on, newest first, each `OSRelease$Label` in the release-note form the member
//!   documents ("formatted as shown in Amazon Linux 2 Release Notes. For example,
//!   2.0.20220218.1").
//!
//! The recorded case is one row of each table below.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::supported_instance_types::{at, row_for, types, Emr};

/// One row of the published-figure table: the memory, in GiB, the catalog publishes for
/// an instance type of a release that supports it.
///
/// SOURCE: the figures `ListSupportedInstanceTypes` publishes for the size
/// (`SupportedInstanceType$MemoryGB` and `$VCPU`). EC2 sizes a family in units of two
/// vCPUs (`large` 2, `xlarge` 4, `<n>xlarge` 4n) and a family's memory scales with that
/// ladder at a fixed number of GiB per vCPU — 4 general purpose, 2 compute optimised, 8
/// memory optimised, 7.625 for the Xen generation — EXCEPT where Amazon EMR publishes
/// another figure for one size, which it reports as published.
struct Published {
    release: &'static str,
    instance_type: &'static str,
    vcpu: i64,
    memory_gb: f64,
}

/// Rows differ along what the rule generalises over: the architecture (Graviton and
/// x86-64), the workload class and its memory ratio, the release the inventory is asked
/// for, the position on the size ladder, and whether the size's published figure follows
/// its family's ratio at all.
const PUBLISHED_MEMORY: &[Published] = &[
    // The Graviton general-purpose seventh generation: every size follows the
    // general-purpose ratio except `xlarge`, which Amazon EMR publishes as 15.25 GiB
    // (15,616 MiB) rather than the round 16 the ratio gives.
    Published { release: "emr-6.15.0", instance_type: "m7g.large", vcpu: 2, memory_gb: 8.0 },
    Published { release: "emr-6.15.0", instance_type: "m7g.xlarge", vcpu: 4, memory_gb: 15.25 },
    Published { release: "emr-6.15.0", instance_type: "m7g.2xlarge", vcpu: 8, memory_gb: 32.0 },
    Published { release: "emr-7.5.0", instance_type: "m7g.xlarge", vcpu: 4, memory_gb: 15.25 },
    Published { release: "emr-7.5.0", instance_type: "m7g.16xlarge", vcpu: 64, memory_gb: 256.0 },
    // The published figure belongs to the SIZE, not to the family or the architecture:
    // the same size of the Graviton generation before it keeps the ratio.
    Published { release: "emr-6.15.0", instance_type: "m6g.xlarge", vcpu: 4, memory_gb: 16.0 },
    Published { release: "emr-6.1.0", instance_type: "m6g.xlarge", vcpu: 4, memory_gb: 16.0 },
    // The other two ratios, on Graviton and on x86-64.
    Published { release: "emr-6.15.0", instance_type: "c7g.xlarge", vcpu: 4, memory_gb: 8.0 },
    Published { release: "emr-6.15.0", instance_type: "r7g.xlarge", vcpu: 4, memory_gb: 32.0 },
    Published { release: "emr-6.15.0", instance_type: "m5.xlarge", vcpu: 4, memory_gb: 16.0 },
    Published { release: "emr-7.5.0", instance_type: "c5.9xlarge", vcpu: 36, memory_gb: 72.0 },
    // The Xen generation's 7.625 GiB per vCPU reaches 15.25 GiB over two vCPUs by its
    // ratio, which is a different thing from a figure published for one size.
    Published { release: "emr-6.15.0", instance_type: "i3.large", vcpu: 2, memory_gb: 15.25 },
];

/// THE RULE: a row reports the figures the service publishes for its own instance type.
#[tokio::test]
async fn a_row_reports_the_memory_the_service_publishes_for_that_size() {
    let emr = Emr::new();
    for published in PUBLISHED_MEMORY {
        let Published { release, instance_type, vcpu, memory_gb } = published;
        let case = format!("{release}/{instance_type}");
        let rows = emr.all_supported(release).await;
        let row = row_for(&rows, instance_type)
            .unwrap_or_else(|| panic!("case {case:?}: {instance_type} must be reported"));

        assert_eq!(
            at(row, &["VCPU"]).as_i64(),
            Some(*vcpu),
            "case {case:?}: expected VCPU {vcpu}, got {row}"
        );
        let reported = at(row, &["MemoryGB"]).as_f64();
        assert!(
            reported.is_some_and(|reported| (reported - memory_gb).abs() < 0.001),
            "case {case:?}: expected MemoryGB {memory_gb}, got {reported:?}"
        );
    }
}

/// The releases whose inventory spans both architectures, and the AARCH64 workload
/// classes each of them publishes.
///
/// SOURCE: the Amazon EMR Management Guide's "Supported instance types" table — Graviton
/// reached the 5.31 and 6.1 lines, and `SupportedInstanceType$InstanceFamilyId` is the
/// workload class crossed with the generation. Rows differ along the release series.
const GRAVITON_RELEASES: &[&str] = &["emr-5.31.0", "emr-6.1.0", "emr-6.15.0", "emr-7.5.0"];

/// THE RULE: the inventory a release reports covers the architectures that release
/// supports, so a release that offers Graviton families publishes AARCH64 rows beside the
/// X86_64 ones — a client reading the inventory to choose an instance type finds them.
#[tokio::test]
async fn the_inventory_covers_both_architectures_of_the_requested_release() {
    let emr = Emr::new();
    for release in GRAVITON_RELEASES {
        let rows = emr.all_supported(release).await;
        let mut graviton_classes: BTreeSet<String> = BTreeSet::new();
        let mut x86_types = 0usize;
        for row in &rows {
            let architecture = at(row, &["Architecture"]).as_str().unwrap_or_default();
            let family_id = at(row, &["InstanceFamilyId"]).as_str().unwrap_or_default();
            match architecture {
                "AARCH64" => {
                    graviton_classes.insert(family_id.to_string());
                }
                "X86_64" => x86_types += 1,
                other => panic!("case {release:?}: unexpected Architecture {other:?} in {row}"),
            }
        }
        assert!(
            x86_types > 0,
            "case {release:?}: expected X86_64 rows among {} reported types",
            rows.len()
        );
        // Graviton is offered as general purpose, compute optimised and memory
        // optimised, all of them current generation.
        for class in ["GENERAL_CURRENT_GEN", "COMPUTE_CURRENT_GEN", "HI_MEM_CURRENT_GEN"] {
            assert!(
                graviton_classes.contains(class),
                "case {release:?}: expected an AARCH64 {class} row, got {graviton_classes:?}"
            );
        }
    }
}

/// Pairs of releases whose inventories differ, with an instance type the LATER release of
/// the pair supports and the earlier does not.
///
/// SOURCE: the same "Supported instance types" table: the Graviton seventh generation
/// reached the 6.15 line and the AMD seventh generation the 7.x series, so a release
/// before each point reports neither. Rows differ along the series the difference falls
/// in and the architecture of the family that makes the difference.
const INVENTORY_DIFFERENCES: &[(&str, &str, &str)] = &[
    ("emr-6.14.0", "emr-6.15.0", "m7g.xlarge"),
    ("emr-6.15.0", "emr-7.0.0", "m7a.xlarge"),
    ("emr-5.30.0", "emr-5.31.0", "m6g.xlarge"),
];

/// THE RULE: the inventory is the REQUESTED release's own, so two releases whose support
/// differs report different inventories — the answer is not one release-independent list.
#[tokio::test]
async fn the_inventory_is_the_requested_releases_own() {
    let emr = Emr::new();
    for (earlier, later, only_in_later) in INVENTORY_DIFFERENCES {
        let case = format!("{earlier} vs {later}");
        let earlier_types: BTreeSet<String> = types(&emr.all_supported(earlier).await)
            .into_iter()
            .collect();
        let later_types: BTreeSet<String> =
            types(&emr.all_supported(later).await).into_iter().collect();
        assert_ne!(
            earlier_types, later_types,
            "case {case:?}: two releases whose support differs must report different \
             inventories"
        );
        assert!(
            later_types.contains(*only_in_later),
            "case {case:?}: expected {later} to support {only_in_later}, got {} types without it",
            later_types.len()
        );
        assert!(
            !earlier_types.contains(*only_in_later),
            "case {case:?}: expected {earlier} NOT to support {only_in_later}, got it among {} \
             types",
            earlier_types.len()
        );
    }
}

/// The Amazon Linux generation one Amazon EMR release is built on: the prefix every
/// `OSRelease$Label` of that generation carries, or `None` for a release published before
/// Amazon Linux 2, which offers no Amazon Linux release to choose between.
///
/// SOURCE: `OSRelease$Label`'s documented form ("as shown in Amazon Linux 2 Release
/// Notes. For example, 2.0.20220218.1") and the Amazon EMR Release Guide, which builds
/// the 5.30-through-6.x releases on Amazon Linux 2 and the 7.x series on Amazon Linux
/// 2023. Rows differ along the generation and span the release at each boundary, one
/// below it and one well above.
const OS_GENERATIONS: &[(&str, Option<&str>)] = &[
    ("emr-5.29.0", None),
    ("emr-5.30.0", Some("2.0.")),
    ("emr-6.1.0", Some("2.0.")),
    ("emr-6.15.0", Some("2.0.")),
    ("emr-7.0.0", Some("2023.")),
    ("emr-7.5.0", Some("2023.")),
];

/// The `YYYYMMDD` stamp of an Amazon Linux release label: the THIRD dot-separated part of
/// both generations' forms (`2.0.<YYYYMMDD>.<n>`, `2023.<minor>.<YYYYMMDD>.<n>`).
fn datestamp(case: &str, label: &str) -> u32 {
    let stamp = label
        .split('.')
        .nth(2)
        .unwrap_or_else(|| panic!("case {case:?}: {label:?} must carry a dated third part"));
    assert_eq!(
        stamp.len(),
        8,
        "case {case:?}: expected an 8-digit YYYYMMDD in {label:?}, got {stamp:?}"
    );
    stamp
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected YYYYMMDD digits in {label:?}"))
}

/// Every `AvailableOSReleases` label `release` reports.
async fn os_releases(emr: &Emr, release: &str) -> Vec<String> {
    let payload = emr
        .ok("DescribeReleaseLabel", json!({ "ReleaseLabel": release }))
        .await;
    assert_eq!(
        at(&payload, &["ReleaseLabel"]).as_str(),
        Some(release),
        "case {release:?}: the described release is reported back, got {payload}"
    );
    // "The pagination token. Reserved for future use. Currently set to null."
    // (`DescribeReleaseLabelOutput$NextToken` doc.)
    assert!(
        at(&payload, &["NextToken"]).is_null(),
        "case {release:?}: NextToken is reserved and reported as null, got {payload}"
    );
    match at(&payload, &["AvailableOSReleases"]) {
        Value::Null => Vec::new(),
        Value::Array(labels) => labels
            .iter()
            .map(|entry| {
                at(entry, &["Label"])
                    .as_str()
                    .unwrap_or_else(|| panic!("case {release:?}: every entry carries a Label, got {entry}"))
                    .to_string()
            })
            .collect(),
        other => panic!("case {release:?}: AvailableOSReleases must be a list, got {other}"),
    }
}

/// THE RULE: `AvailableOSReleases` is the Amazon Linux generation the REQUESTED release is
/// built on, newest first, every label in the documented release-note form.
#[tokio::test]
async fn available_os_releases_are_the_requested_releases_own_generation_newest_first() {
    let emr = Emr::new();
    for (release, generation) in OS_GENERATIONS {
        let labels = os_releases(&emr, release).await;
        let Some(prefix) = generation else {
            assert!(
                labels.is_empty(),
                "case {release:?}: a release built before Amazon Linux 2 offers no Amazon Linux \
                 release to choose between, got {labels:?}"
            );
            continue;
        };
        assert!(
            !labels.is_empty(),
            "case {release:?}: expected the Amazon Linux releases of the {prefix} generation, got \
             none"
        );
        let mut previous: Option<u32> = None;
        for label in &labels {
            assert!(
                label.starts_with(*prefix),
                "case {release:?}: expected a {prefix} generation label, got {label:?}"
            );
            let stamp = datestamp(release, label);
            if let Some(previous) = previous {
                assert!(
                    stamp < previous,
                    "case {release:?}: expected newest first, got {stamp} after {previous} in \
                     {labels:?}"
                );
            }
            previous = Some(stamp);
        }
        let distinct: BTreeSet<&String> = labels.iter().collect();
        assert_eq!(
            distinct.len(),
            labels.len(),
            "case {release:?}: expected no repeated label, got {labels:?}"
        );
    }
}

/// THE RULE, read the other way: the list is derived from the requested release, so
/// releases built on different Amazon Linux generations share no label at all, and
/// `MaxResults` — "Reserved for future use. Currently set to null." — does not trim the
/// answer.
#[tokio::test]
async fn available_os_releases_differ_between_generations_and_are_not_trimmed() {
    let emr = Emr::new();
    let amazon_linux_2 = os_releases(&emr, "emr-6.15.0").await;
    let amazon_linux_2023 = os_releases(&emr, "emr-7.5.0").await;
    let shared: Vec<&String> = amazon_linux_2
        .iter()
        .filter(|label| amazon_linux_2023.contains(label))
        .collect();
    assert!(
        shared.is_empty(),
        "case \"emr-6.15.0 vs emr-7.5.0\": two generations share no Amazon Linux release, got \
         {shared:?}"
    );

    for max_results in [1, 100] {
        let payload = emr
            .ok(
                "DescribeReleaseLabel",
                json!({ "ReleaseLabel": "emr-6.15.0", "MaxResults": max_results }),
            )
            .await;
        let labels = at(&payload, &["AvailableOSReleases"])
            .as_array()
            .map(|labels| labels.len())
            .unwrap_or_default();
        assert_eq!(
            labels,
            amazon_linux_2.len(),
            "case {max_results}: a reserved MaxResults does not trim the answer, got {labels} of \
             {} labels",
            amazon_linux_2.len()
        );
    }
}
