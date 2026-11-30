// SPDX-License-Identifier: CC0-1.0

//! The published rows of the compute optimized family built on the fourth generation AMD
//! EPYC host, driven over the wire this service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML; README.md / OPERATIONS.md
//! "Wire protocol").
//!
//! The rule under test is the one `published_instance_type_hardware_facts` pins, applied to
//! this family: EVERY MEMBER AWS PUBLISHES PER INSTANCE TYPE COMES FROM THAT TYPE'S OWN ROW,
//! never from a formula over the size in its name. The members are the ones
//! `smithy_query(query="shape", shape="EbsInfo,EbsOptimizedInfo,VCpuInfo,NetworkInfo")`
//! models: `EbsInfo$EbsOptimizedInfo` (the four bandwidth and IOPS figures, plus the two
//! throughput readings of the same bandwidth), `EbsInfo$MaximumEbsAttachments` and
//! `$AttachmentLimitType`, `NetworkInfo$NetworkPerformance`, `$EnaSrdSupported`,
//! `$FlexibleEnaQueuesSupport`, `$SecondaryNetworkSupported`,
//! `$Ipv4AddressesPerSecondaryInterface`, `$EfaSupported`/`$EfaInfo`,
//! `ProcessorInfo$SustainedClockSpeedInGhz`, `InstanceTypeInfo$PhcSupport`,
//! `$RebootMigrationSupport`, `$AutoRecoverySupported`, `$SupportedBootModes` and the whole
//! of `VCpuInfo` — `DefaultCores`, `DefaultThreadsPerCore`, `ValidCores` and
//! `ValidThreadsPerCore`.
//!
//! The figures asserted below are the family's published ones: its rows of "Amazon EBS
//! optimized instance types" (the four EBS figures), "Instance volume limits" (how many
//! volumes a size holds attached and whether that limit is the volumes' own), the family's
//! own specification page (vCPUs, network performance, processor frequency, the Elastic
//! Fabric Adapter) and "CPU options" (the core counts a size can be configured with). The
//! table spans what the rule generalises over — the smallest size, each rung at which a
//! published figure stops scaling, the size that holds the whole host and the bare metal size
//! beside it — and the sizes any one report happened to name are rows among many.
//!
//! The second half of the rule is the one no size multiplier can serve: this family ships
//! with simultaneous multithreading DISABLED, so every vCPU of a size is a core of its own,
//! while the family of the generation below it — the same sizes on the same ladder — runs two
//! threads per core. Both are asserted at ONE size, so the size cannot be what produced
//! either answer.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    assert_published_ebs, call, indexed, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
};

/// The Region every call here is signed for; the catalog is the same in each.
const REGION: &str = "us-east-1";

/// The sustained all-core frequency the family's specification page publishes, in GHz, which
/// every size built on the host reports.
const SUSTAINED_GHZ: f64 = 3.7;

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

/// How the core counts a size can be configured with read (`VCpuInfo$ValidCores`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishedCores {
    /// Every count from one up to the size's own cores.
    EveryCount,
    /// The size's own cores ALONE: it takes them all at once.
    AllAtOnce,
}

/// The published facts of one size of the family.
#[derive(Debug, Clone, Copy)]
struct PublishedRow {
    /// `c7a.12xlarge` and the like.
    instance_type: &'static str,
    /// (sustained Mbps, sustained IOPS, Mbps it reaches, IOPS it reaches).
    ebs: (f64, f64, f64, f64),
    /// How many Amazon EBS volumes the size holds attached, and whether that limit is the
    /// volumes' own (`dedicated`) or shared with its interfaces and devices.
    ebs_attachments: (f64, &'static str),
    /// Its network performance, as the published table writes that column.
    network_performance: &'static str,
    /// Its vCPUs, which are also its CORES: the family ships with multithreading disabled.
    vcpus: f64,
    /// How its published core counts read.
    valid_cores: PublishedCores,
}

/// Rule: every published member of a size comes from that size's own row.
#[tokio::test]
async fn published_rows_are_served_per_instance_type() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the smallest size; the three below the rung at which the family's EBS bandwidth
    // stops bursting; that rung; each wider rung, where the attachment limit grows in its own
    // steps rather than with the size; the size that holds the whole host; and the bare metal
    // size of the same width, whose limit is its host's own.
    let rows = [
        PublishedRow {
            instance_type: "c7a.medium",
            ebs: (325.0, 2_500.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "Up to 12.5 Gigabit",
            vcpus: 1.0,
            valid_cores: PublishedCores::EveryCount,
        },
        PublishedRow {
            instance_type: "c7a.large",
            ebs: (650.0, 3_600.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "Up to 12.5 Gigabit",
            vcpus: 2.0,
            valid_cores: PublishedCores::EveryCount,
        },
        PublishedRow {
            instance_type: "c7a.xlarge",
            ebs: (1_250.0, 6_000.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "Up to 12.5 Gigabit",
            vcpus: 4.0,
            valid_cores: PublishedCores::EveryCount,
        },
        PublishedRow {
            instance_type: "c7a.2xlarge",
            ebs: (2_500.0, 12_000.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "Up to 12.5 Gigabit",
            vcpus: 8.0,
            valid_cores: PublishedCores::EveryCount,
        },
        PublishedRow {
            instance_type: "c7a.4xlarge",
            ebs: (5_000.0, 20_000.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "Up to 12.5 Gigabit",
            vcpus: 16.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.8xlarge",
            ebs: (10_000.0, 40_000.0, 10_000.0, 40_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "12.5 Gigabit",
            vcpus: 32.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.12xlarge",
            ebs: (15_000.0, 60_000.0, 15_000.0, 60_000.0),
            ebs_attachments: (32.0, "dedicated"),
            network_performance: "18.75 Gigabit",
            vcpus: 48.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.16xlarge",
            ebs: (20_000.0, 80_000.0, 20_000.0, 80_000.0),
            ebs_attachments: (48.0, "dedicated"),
            network_performance: "25 Gigabit",
            vcpus: 64.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.24xlarge",
            ebs: (30_000.0, 120_000.0, 30_000.0, 120_000.0),
            ebs_attachments: (64.0, "dedicated"),
            network_performance: "37.5 Gigabit",
            vcpus: 96.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.32xlarge",
            ebs: (40_000.0, 160_000.0, 40_000.0, 160_000.0),
            ebs_attachments: (88.0, "dedicated"),
            network_performance: "50 Gigabit",
            vcpus: 128.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.48xlarge",
            ebs: (40_000.0, 240_000.0, 40_000.0, 240_000.0),
            ebs_attachments: (128.0, "dedicated"),
            network_performance: "50 Gigabit",
            vcpus: 192.0,
            valid_cores: PublishedCores::AllAtOnce,
        },
        PublishedRow {
            instance_type: "c7a.metal-48xl",
            ebs: (40_000.0, 240_000.0, 40_000.0, 240_000.0),
            ebs_attachments: (79.0, "dedicated"),
            network_performance: "50 Gigabit",
            vcpus: 192.0,
            // The bare metal size IS the whole host, so it takes any count of its cores.
            valid_cores: PublishedCores::EveryCount,
        },
    ];

    for row in rows {
        let case = row.instance_type;
        let body = described(case, &router, row.instance_type).await;

        assert_published_ebs(case, &body, row.ebs);

        let (attachments, limit_type) = row.ebs_attachments;
        let reported =
            instance_type_member_number(case, &body, &["ebsInfo", "maximumEbsAttachments"]);
        assert!(
            (reported - attachments).abs() < f64::EPSILON,
            "case {case:?}: expected maximumEbsAttachments {attachments}, got {reported}"
        );
        let reported = required_instance_type_member(case, &body, &["ebsInfo", "attachmentLimitType"]);
        assert_eq!(
            reported, limit_type,
            "case {case:?}: expected attachmentLimitType {limit_type:?}, got {reported:?}"
        );

        let reported =
            required_instance_type_member(case, &body, &["networkInfo", "networkPerformance"]);
        assert_eq!(
            reported, row.network_performance,
            "case {case:?}: expected networkPerformance {:?}, got {reported:?}",
            row.network_performance
        );

        let reported = instance_type_member_number(
            case,
            &body,
            &["processorInfo", "sustainedClockSpeedInGhz"],
        );
        assert!(
            (reported - SUSTAINED_GHZ).abs() < 0.001,
            "case {case:?}: expected sustainedClockSpeedInGhz {SUSTAINED_GHZ}, got {reported}"
        );

        // Multithreading is disabled on the family, so the size's vCPUs ARE its cores and the
        // one thread count it can be configured with is one.
        let reported = instance_type_member_number(case, &body, &["vCpuInfo", "defaultVCpus"]);
        assert!(
            (reported - row.vcpus).abs() < f64::EPSILON,
            "case {case:?}: expected defaultVCpus {}, got {reported}",
            row.vcpus
        );
        let reported = instance_type_member_number(case, &body, &["vCpuInfo", "defaultCores"]);
        assert!(
            (reported - row.vcpus).abs() < f64::EPSILON,
            "case {case:?}: expected defaultCores {} (one core per vCPU), got {reported}",
            row.vcpus
        );
        let reported =
            instance_type_member_number(case, &body, &["vCpuInfo", "defaultThreadsPerCore"]);
        assert!(
            (reported - 1.0).abs() < f64::EPSILON,
            "case {case:?}: expected defaultThreadsPerCore 1, got {reported}"
        );
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validThreadsPerCore"]);
        assert_eq!(
            reported,
            vec!["1".to_string()],
            "case {case:?}: a size with one thread per core can be configured with that one \
             alone, got {reported:?}"
        );

        let cores = row.vcpus as i64;
        let expected: Vec<String> = match row.valid_cores {
            PublishedCores::EveryCount => (1..=cores).map(|count| count.to_string()).collect(),
            PublishedCores::AllAtOnce => vec![cores.to_string()],
        };
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"]);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the published core counts {expected:?}, got {reported:?}"
        );
    }
}

/// Rule: how many threads a core runs is a fact of the TYPE, so two families on the same size
/// ladder answer differently at one size — and the core counts, the EBS figures and the
/// attachment limit kind follow that answer rather than the size.
#[tokio::test]
async fn one_size_two_families_report_their_own_vcpu_and_ebs_facts() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the 48-vCPU size of the family built on the fourth generation host, which ships
    // with multithreading disabled, and the 48-vCPU size of the compute optimized family of
    // the generation below it, which runs two threads per core out of the same ladder.
    let rows = [
        ("c7a.12xlarge", 48.0, 1.0, vec!["1".to_string()], "dedicated"),
        (
            "c6a.12xlarge",
            24.0,
            2.0,
            vec!["1".to_string(), "2".to_string()],
            "shared",
        ),
    ];

    for (instance_type, cores, threads, valid_threads, limit_type) in rows {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let reported = instance_type_member_number(case, &body, &["vCpuInfo", "defaultVCpus"]);
        assert!(
            (reported - 48.0).abs() < f64::EPSILON,
            "case {case:?}: both rows are the 48-vCPU size, got defaultVCpus {reported}"
        );
        let reported = instance_type_member_number(case, &body, &["vCpuInfo", "defaultCores"]);
        assert!(
            (reported - cores).abs() < f64::EPSILON,
            "case {case:?}: expected defaultCores {cores}, got {reported}"
        );
        let reported =
            instance_type_member_number(case, &body, &["vCpuInfo", "defaultThreadsPerCore"]);
        assert!(
            (reported - threads).abs() < f64::EPSILON,
            "case {case:?}: expected defaultThreadsPerCore {threads}, got {reported}"
        );
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validThreadsPerCore"]);
        assert_eq!(
            reported, valid_threads,
            "case {case:?}: expected validThreadsPerCore {valid_threads:?}, got {reported:?}"
        );
        let reported =
            required_instance_type_member(case, &body, &["ebsInfo", "attachmentLimitType"]);
        assert_eq!(
            reported, limit_type,
            "case {case:?}: expected attachmentLimitType {limit_type:?}, got {reported:?}"
        );
    }

    // And the EBS figures of the two differ at that one size, so no function of the size
    // produced either: the newer family's volumes are attached to hardware of its own.
    let left = described("c7a.12xlarge", &router, "c7a.12xlarge").await;
    let right = described("c6a.12xlarge", &router, "c6a.12xlarge").await;
    let attachments = |body: &str, case: &str| -> f64 {
        instance_type_member_number(case, body, &["ebsInfo", "maximumEbsAttachments"])
    };
    assert_ne!(
        attachments(&left, "c7a.12xlarge") as i64,
        attachments(&right, "c6a.12xlarge") as i64,
        "two families of one size publish different EBS attachment limits"
    );
}

/// Rule: the adapter and host features a size is offered with are published per type, so a
/// feature probe reads the published answer for the size it asks about.
#[tokio::test]
async fn adapter_and_host_features_are_published_per_size() {
    let (router, _engine) = super::ec2_query::emulator();

    // Rows: the number of ENA queues cannot be changed on this family's adapter and it takes
    // no interface attachment from a secondary network — so no private address at all is
    // available on one — at every size, bare metal included; ENA Express is offered from the
    // rung that carries the family's dedicated network share up, and on the bare metal size,
    // which has no hypervisor for the features a hypervisor provides and so is published
    // per type; and the local PTP hardware clock and reboot migration are offered on the
    // virtualized sizes and on that bare metal one, which is also offered CloudWatch action
    // based recovery that the hypervisor-backed rule would deny it.
    let rows: [(&str, &[&str], &str); 22] = [
        ("c7a.medium", &["networkInfo", "flexibleEnaQueuesSupport"], "unsupported"),
        ("c7a.4xlarge", &["networkInfo", "flexibleEnaQueuesSupport"], "unsupported"),
        ("c7a.32xlarge", &["networkInfo", "flexibleEnaQueuesSupport"], "unsupported"),
        ("c7a.metal-48xl", &["networkInfo", "flexibleEnaQueuesSupport"], "unsupported"),
        ("c7a.medium", &["networkInfo", "secondaryNetworkSupported"], "false"),
        ("c7a.12xlarge", &["networkInfo", "secondaryNetworkSupported"], "false"),
        ("c7a.metal-48xl", &["networkInfo", "secondaryNetworkSupported"], "false"),
        ("c7a.medium", &["networkInfo", "ipv4AddressesPerSecondaryInterface"], "0"),
        ("c7a.24xlarge", &["networkInfo", "ipv4AddressesPerSecondaryInterface"], "0"),
        ("c7a.large", &["networkInfo", "enaSrdSupported"], "false"),
        ("c7a.8xlarge", &["networkInfo", "enaSrdSupported"], "false"),
        ("c7a.12xlarge", &["networkInfo", "enaSrdSupported"], "true"),
        ("c7a.metal-48xl", &["networkInfo", "enaSrdSupported"], "true"),
        ("c7a.24xlarge", &["networkInfo", "efaSupported"], "false"),
        ("c7a.32xlarge", &["networkInfo", "efaSupported"], "false"),
        ("c7a.48xlarge", &["networkInfo", "efaSupported"], "true"),
        ("c7a.metal-48xl", &["networkInfo", "efaSupported"], "true"),
        ("c7a.2xlarge", &["phcSupport"], "supported"),
        ("c7a.metal-48xl", &["phcSupport"], "supported"),
        ("c7a.16xlarge", &["rebootMigrationSupport"], "supported"),
        ("c7a.metal-48xl", &["rebootMigrationSupport"], "supported"),
        ("c7a.metal-48xl", &["autoRecoverySupported"], "true"),
    ];

    for (instance_type, path, expected) in rows {
        let case = format!("{instance_type} {path:?}");
        let body = described(&case, &router, instance_type).await;
        let reported = required_instance_type_member(&case, &body, path);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {path:?} {expected:?}, got {reported:?}"
        );
    }

    // The Elastic Fabric Adapter the two widest sizes are offered is ONE adapter on each, and
    // a size that is offered none reports no `EfaInfo` at all rather than a count of zero.
    for instance_type in ["c7a.48xlarge", "c7a.metal-48xl"] {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let reported = instance_type_member_number(
            case,
            &body,
            &["networkInfo", "efaInfo", "maximumEfaInterfaces"],
        );
        assert!(
            (reported - 1.0).abs() < f64::EPSILON,
            "case {case:?}: expected one Elastic Fabric Adapter, got {reported}"
        );
    }
    for instance_type in ["c7a.medium", "c7a.24xlarge", "c7a.32xlarge"] {
        let case = instance_type;
        let body = described(case, &router, instance_type).await;
        let reported = reported_instance_type_member(
            case,
            &body,
            &["networkInfo", "efaInfo", "maximumEfaInterfaces"],
        );
        assert!(
            reported.is_none(),
            "case {case:?}: a size offered no adapter reports no efaInfo, got {reported:?}"
        );
    }

    // A bare metal size of an x86 family boots the legacy BIOS alone: UEFI reaches every x86
    // size built on the Nitro System except a bare metal one, which has no hypervisor to
    // present it — while a virtualized size of the same family boots either way.
    let body = described("c7a.metal-48xl", &router, "c7a.metal-48xl").await;
    let reported = reported_instance_type_list("c7a.metal-48xl", &body, &["supportedBootModes"]);
    assert_eq!(
        reported,
        vec!["legacy-bios".to_string()],
        "case \"c7a.metal-48xl\": expected the legacy BIOS boot mode alone, got {reported:?}"
    );
    let body = described("c7a.12xlarge", &router, "c7a.12xlarge").await;
    let reported = reported_instance_type_list("c7a.12xlarge", &body, &["supportedBootModes"]);
    assert!(
        reported.contains(&"uefi".to_string()),
        "case \"c7a.12xlarge\": a virtualized x86 Nitro size boots UEFI too, got {reported:?}"
    );
}
