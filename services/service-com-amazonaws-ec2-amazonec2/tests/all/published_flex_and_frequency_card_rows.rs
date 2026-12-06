// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the instance types whose hardware figures are NOT a
//! function of their name: the flexible (`flex`) families of a host, whose guaranteed figures
//! are half the full-share family's of the same width, and a frequency-optimized family, whose
//! published figures are its own at every size.
//!
//! The rule under test: EVERY MEMBER OF `InstanceTypeInfo` THAT IS NOT A FUNCTION OF THE TYPE'S
//! NAME IS READ OFF THAT TYPE'S PUBLISHED CATALOG ROW. A size's vCPUs, cores and memory follow
//! from the size ladder its name carries; the EBS-optimized figures, the volume limit and its
//! kind, the network figures of its cards, the ENA queue counts of its adapter, the bandwidth
//! weightings its launch may ask for, its connection tracking timeout and its capability flags
//! do not — so a figure computed from the share of the host a size holds is wrong wherever AWS
//! publishes another, and a member AWS populates for every type is never absent.
//!
//! Each table spans what the rule generalises over: the family (two flexible families of one
//! eighth generation Intel host and a frequency-optimized fifth generation one), the place of a
//! size on its ladder (the narrowest size, the sizes that burst above what they sustain, the
//! first size whose share is dedicated and the widest size), and the member (the four EBS
//! figures, the two Gbps figures of a card, the three ENA queue figures, the volume limit and
//! the capability flags). The pairings of a `flex` size with the full-share size of the same
//! width are the point of the first table: one published figure of the host read two ways, so
//! neither family's row can be a function of the size alone.

use super::ec2_query::{
    self, assert_published_ebs, described_instance_type, instance_type_member_number,
    reported_instance_type_list, reported_instance_type_member, required_instance_type_member,
};

/// The Region every call here is signed for: the published hardware of an instance type is the
/// same in each, so one Region covers the rules.
const REGION: &str = "us-west-2";

/// How close two published Gbps figures have to be to be the same figure. One step of the third
/// decimal, because the published column carries three and a `flex` size's half of its
/// sibling's figure is truncated to them as well.
const FIGURE_TOLERANCE: f64 = 0.001;

/// The member path of one figure of the first — and, for every type here, only — network card.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// One pairing of a `flex` size with the full-share size of the same width on the same host.
struct FlexPair {
    case: &'static str,
    flex: &'static str,
    full_share: &'static str,
}

/// Rule, applied to what a `flex` size is GUARANTEED: the network bandwidth one of its cards
/// sustains, the ENA queues an interface of that card is given by default, the queues the whole
/// card holds and the ceiling one interface may be given are each half the figure the full-share
/// family of the same width publishes, while the bandwidth the size REACHES is that family's own
/// published figure.
///
/// The rows pair every step of the two flexible families' ladders — compute optimized rows for
/// the memory optimized one, and the general purpose one beside it — with the full-share size of
/// the same width, so the halving is asserted at the narrowest size, at each burst size, at the
/// first size whose sibling's share is dedicated and at the widest size of the ladder.
#[tokio::test]
async fn a_flex_size_is_guaranteed_half_of_its_full_share_sibling_s_card() {
    let (router, _engine) = ec2_query::emulator();
    let pairs: [FlexPair; 10] = [
        FlexPair {
            case: "the narrowest size of the memory optimized flexible family",
            flex: "r8i-flex.large",
            full_share: "c8i.large",
        },
        FlexPair {
            case: "the step above it, under the same burst ceiling",
            flex: "r8i-flex.xlarge",
            full_share: "c8i.xlarge",
        },
        FlexPair {
            case: "the size whose sibling reaches the next ceiling of the host's ladder",
            flex: "r8i-flex.2xlarge",
            full_share: "c8i.2xlarge",
        },
        FlexPair {
            case: "the widest size still below the host's dedicated share",
            flex: "r8i-flex.4xlarge",
            full_share: "c8i.4xlarge",
        },
        FlexPair {
            case: "the size whose sibling's share of the host is first dedicated",
            flex: "r8i-flex.8xlarge",
            full_share: "c8i.8xlarge",
        },
        FlexPair {
            case: "the first wide share of that host, whose queues per interface double",
            flex: "r8i-flex.12xlarge",
            full_share: "c8i.12xlarge",
        },
        FlexPair {
            case: "the widest size of the flexible ladder",
            flex: "r8i-flex.16xlarge",
            full_share: "c8i.16xlarge",
        },
        FlexPair {
            case: "the general purpose flexible family at its narrowest size",
            flex: "m8i-flex.large",
            full_share: "c8i.large",
        },
        FlexPair {
            case: "that family where its sibling's share is first dedicated",
            flex: "m8i-flex.8xlarge",
            full_share: "c8i.8xlarge",
        },
        FlexPair {
            case: "and at the widest size of its ladder",
            flex: "m8i-flex.16xlarge",
            full_share: "c8i.16xlarge",
        },
    ];

    for pair in pairs {
        let case = pair.case;
        let flex = described_instance_type(case, &router, REGION, pair.flex).await;
        let full = described_instance_type(case, &router, REGION, pair.full_share).await;

        let flex_baseline = instance_type_member_number(case, &flex, &card("baselineBandwidthInGbps"));
        let full_baseline = instance_type_member_number(case, &full, &card("baselineBandwidthInGbps"));
        assert!(
            (flex_baseline - full_baseline / 2.0).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected {} to sustain half the {full_baseline} Gbps of {}, got \
             {flex_baseline}",
            pair.flex,
            pair.full_share
        );

        let flex_peak = instance_type_member_number(case, &flex, &card("peakBandwidthInGbps"));
        let full_peak = instance_type_member_number(case, &full, &card("peakBandwidthInGbps"));
        assert!(
            (flex_peak - full_peak).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected {} to reach the {full_peak} Gbps {} publishes, got \
             {flex_peak}",
            pair.flex,
            pair.full_share
        );
        assert!(
            flex_baseline <= flex_peak + FIGURE_TOLERANCE,
            "case {case:?}: expected {} to sustain no more than the {flex_peak} Gbps it reaches, \
             got {flex_baseline}",
            pair.flex
        );

        for member in [
            "defaultEnaQueueCountPerInterface",
            "maximumEnaQueueCount",
            "maximumEnaQueueCountPerInterface",
        ] {
            let flex_queues = instance_type_member_number(case, &flex, &card(member));
            let full_queues = instance_type_member_number(case, &full, &card(member));
            assert!(
                (flex_queues - full_queues / 2.0).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected the card of {} to report {member} half the \
                 {full_queues} of {}, got {flex_queues}",
                pair.flex,
                pair.full_share
            );
        }

        // A member AWS populates for every type of these families: the interfaces a card takes
        // beyond the ones its type publishes, which is none on either family.
        let reported =
            reported_instance_type_member(case, &flex, &card("additionalFlexibleNetworkInterfaces"));
        assert_eq!(
            reported.as_deref(),
            Some("0"),
            "case {case:?}: expected the card of {} to report no interface beyond its published \
             ones, got {reported:?}",
            pair.flex
        );
    }
}

/// One row of published figures a type serves from its own catalog row.
struct PublishedRow {
    case: &'static str,
    instance_type: &'static str,
    /// `EbsInfo$EbsOptimizedInfo` as `(sustained Mbps, sustained IOPS, Mbps reached, IOPS
    /// reached)`.
    ebs: (f64, f64, f64, f64),
    /// `EbsInfo$MaximumEbsAttachments` and `$AttachmentLimitType`.
    attachments: (&'static str, &'static str),
    /// `NetworkInfo$NetworkPerformance`, which the single card of each of these types reports as
    /// its own column too.
    performance: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$DefaultEnaQueueCountPerInterface`.
    card_baseline_gbps: f64,
    card_queues: &'static str,
}

/// Rule: each type serves the figures of its OWN published row — the four EBS figures, the
/// volume limit and its kind, the published network column and the two card figures behind it.
///
/// The rows differ along the family (the memory optimized flexible family of an eighth
/// generation Intel host, the compute optimized full-share family of that same host, and the
/// frequency-optimized fifth generation family whose figures are no share of its host at all),
/// along the place of the size on its ladder (the narrowest size, a burst size, the first
/// dedicated size and the widest one) and along the volume limit's kind.
#[tokio::test]
async fn a_published_row_serves_the_figures_of_its_own_type() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [PublishedRow; 8] = [
        PublishedRow {
            case: "the narrowest size of the memory optimized flexible family",
            instance_type: "r8i-flex.large",
            ebs: (315.0, 2_500.0, 10_000.0, 40_000.0),
            attachments: ("32", "dedicated"),
            performance: "Up to 12.5 Gigabit",
            card_baseline_gbps: 0.468,
            card_queues: "1",
        },
        PublishedRow {
            case: "the size of that family whose EBS row the recording names",
            instance_type: "r8i-flex.2xlarge",
            ebs: (1_250.0, 6_000.0, 10_000.0, 40_000.0),
            attachments: ("32", "dedicated"),
            performance: "Up to 15 Gigabit",
            card_baseline_gbps: 1.875,
            card_queues: "4",
        },
        PublishedRow {
            case: "the size of that family whose sibling's share is first dedicated",
            instance_type: "r8i-flex.8xlarge",
            ebs: (5_000.0, 20_000.0, 10_000.0, 40_000.0),
            attachments: ("32", "dedicated"),
            performance: "Up to 15 Gigabit",
            card_baseline_gbps: 7.5,
            card_queues: "4",
        },
        PublishedRow {
            case: "the widest size of that family, whose volume limit steps up",
            instance_type: "r8i-flex.16xlarge",
            ebs: (10_000.0, 40_000.0, 20_000.0, 80_000.0),
            attachments: ("48", "dedicated"),
            performance: "Up to 30 Gigabit",
            card_baseline_gbps: 15.0,
            card_queues: "8",
        },
        PublishedRow {
            case: "the full-share compute optimized size of that host at its narrowest",
            instance_type: "c8i.large",
            ebs: (650.0, 3_600.0, 10_000.0, 40_000.0),
            attachments: ("32", "dedicated"),
            performance: "Up to 12.5 Gigabit",
            card_baseline_gbps: 0.937,
            card_queues: "2",
        },
        PublishedRow {
            case: "the full-share size whose sustained figure its own column does not name",
            instance_type: "c8i.2xlarge",
            ebs: (2_500.0, 12_000.0, 10_000.0, 40_000.0),
            attachments: ("32", "dedicated"),
            performance: "Up to 15 Gigabit",
            card_baseline_gbps: 3.75,
            card_queues: "8",
        },
        PublishedRow {
            case: "the narrowest size of the frequency-optimized family",
            instance_type: "m5zn.large",
            ebs: (800.0, 3_333.0, 3_170.0, 13_333.0),
            attachments: ("27", "shared"),
            performance: "Up to 25 Gigabit",
            card_baseline_gbps: 3.0,
            card_queues: "8",
        },
        PublishedRow {
            case: "the size of that family whose row publishes its own interface limits",
            instance_type: "m5zn.3xlarge",
            ebs: (4_750.0, 20_000.0, 4_750.0, 20_000.0),
            attachments: ("27", "shared"),
            performance: "Up to 25 Gigabit",
            card_baseline_gbps: 15.0,
            card_queues: "32",
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        assert_published_ebs(case, &body, row.ebs);

        for (path, expected) in [
            (vec!["ebsInfo", "maximumEbsAttachments"], row.attachments.0),
            (vec!["ebsInfo", "attachmentLimitType"], row.attachments.1),
            (vec!["networkInfo", "networkPerformance"], row.performance),
            (card("networkPerformance").to_vec(), row.performance),
            (
                card("defaultEnaQueueCountPerInterface").to_vec(),
                row.card_queues,
            ),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {} to report {path:?} {expected:?}, got {reported:?}",
                row.instance_type
            );
        }

        let baseline = instance_type_member_number(case, &body, &card("baselineBandwidthInGbps"));
        assert!(
            (baseline - row.card_baseline_gbps).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected the card of {} to sustain {} Gbps, got {baseline}",
            row.instance_type,
            row.card_baseline_gbps
        );
    }
}

/// Rule, applied to the members a flexible family publishes BECAUSE its share of the host is not
/// a fixed allocation, and to the invariants its ladder holds.
///
/// Every size publishes the weightings its bandwidth may be split with, this hardware
/// generation's own established-TCP idle timeout and the placement group strategies that place
/// an instance whose share is not fixed; none is offered a Dedicated Host, Nitro Enclaves, ENA
/// Express, Traffic Mirroring or an interface attachment from a secondary network, of which no
/// private address at all is available. Across the ladder the figures of a card never fall as
/// the size grows, and its default queue count stays under the ceiling one interface may be
/// given, which stays under the queues the whole card holds.
#[tokio::test]
async fn the_flexible_memory_family_publishes_what_its_share_of_the_host_allows() {
    let (router, _engine) = ec2_query::emulator();
    let ladder = [
        "r8i-flex.large",
        "r8i-flex.xlarge",
        "r8i-flex.2xlarge",
        "r8i-flex.4xlarge",
        "r8i-flex.8xlarge",
        "r8i-flex.12xlarge",
        "r8i-flex.16xlarge",
    ];
    let mut previous_baseline = 0.0;
    let mut previous_queues = 0.0;

    for instance_type in ladder {
        let case = instance_type;
        let body = described_instance_type(case, &router, REGION, instance_type).await;

        let weightings =
            reported_instance_type_list(case, &body, &["networkInfo", "bandwidthWeightings"]);
        assert_eq!(
            weightings,
            vec!["default", "ebs-1", "vpc-1"],
            "case {case:?}: expected the configurable bandwidth weightings, got {weightings:?}"
        );
        let strategies =
            reported_instance_type_list(case, &body, &["placementGroupInfo", "supportedStrategies"]);
        assert_eq!(
            strategies,
            vec!["partition", "spread"],
            "case {case:?}: a type whose share of its host is not a fixed allocation is offered \
             no cluster placement group, got {strategies:?}"
        );
        let features =
            reported_instance_type_list(case, &body, &["processorInfo", "supportedFeatures"]);
        assert_eq!(
            features,
            vec!["nested-virtualization", "metal-compatibility"],
            "case {case:?}: expected the processor features this generation's Intel flexible \
             families publish, got {features:?}"
        );
        let timeout = instance_type_member_number(
            case,
            &body,
            &[
                "networkInfo",
                "connectionTrackingConfiguration",
                "defaultTcpEstablishedTimeout",
            ],
        );
        assert!(
            (timeout - 350.0).abs() < FIGURE_TOLERANCE,
            "case {case:?}: expected this hardware generation's established-TCP idle timeout of \
             350 s, got {timeout}"
        );
        for (path, expected) in [
            (vec!["dedicatedHostsSupported"], "false"),
            (vec!["nitroEnclavesSupport"], "unsupported"),
            (vec!["networkInfo", "enaSrdSupported"], "false"),
            (vec!["networkInfo", "secondaryNetworkSupported"], "false"),
            (vec!["networkInfo", "trafficMirroringSupport"], "unsupported"),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {path:?} {expected:?}, got {reported:?}"
            );
        }
        let secondary_addresses = instance_type_member_number(
            case,
            &body,
            &["networkInfo", "ipv4AddressesPerSecondaryInterface"],
        );
        assert!(
            secondary_addresses.abs() < FIGURE_TOLERANCE,
            "case {case:?}: a type that takes no secondary attachment has no private address \
             available on one, got {secondary_addresses}"
        );

        let baseline = instance_type_member_number(case, &body, &card("baselineBandwidthInGbps"));
        let queues =
            instance_type_member_number(case, &body, &card("defaultEnaQueueCountPerInterface"));
        let ceiling =
            instance_type_member_number(case, &body, &card("maximumEnaQueueCountPerInterface"));
        let per_card = instance_type_member_number(case, &body, &card("maximumEnaQueueCount"));
        assert!(
            baseline >= previous_baseline,
            "case {case:?}: expected the sustained figure not to fall below the \
             {previous_baseline} Gbps of the narrower size, got {baseline}"
        );
        assert!(
            queues >= previous_queues,
            "case {case:?}: expected the default queue count not to fall below the \
             {previous_queues} of the narrower size, got {queues}"
        );
        assert!(
            queues <= ceiling,
            "case {case:?}: expected the default queue count to stay at or under the published \
             ceiling {ceiling}, got {queues}"
        );
        assert!(
            ceiling <= per_card,
            "case {case:?}: expected the per-interface ceiling to stay at or under the \
             {per_card} queues the card holds, got {ceiling}"
        );
        previous_baseline = baseline;
        previous_queues = queues;
    }
}
