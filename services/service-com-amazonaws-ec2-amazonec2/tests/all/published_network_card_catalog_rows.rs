// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the network CARDS of an instance type whose cards
//! are the published fact, rather than a share of the host read off the size multiplier in the
//! type's name: the network optimized Ice Lake compute family, the newest AWS Graviton compute
//! family and the two dense HDD storage families.
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness.
//!
//! The rules under test:
//!
//! 1. A card reports the bandwidth published for ITS instance type — the figure the type
//!    sustains and the figure it reaches — and the ENA queue figures of the adapter that card
//!    carries: the queues one interface is given by default, the queues the whole card holds and
//!    the most one interface may be given. None of them is a function of the size multiplier.
//! 2. A card reports the "Network performance" column published for ONE CARD of the type where
//!    the catalog holds one of its own — the ceiling that card's hardware reaches, which a type
//!    whose cards each carry less than the instance's whole figure publishes below it — and the
//!    instance's own column otherwise.
//! 3. The queues one card holds are the queues its published interfaces are given together, so
//!    a type's card total, its interfaces and its default queue count cannot disagree.
//! 4. A type that carries more than one card reports each of them: every card carries the
//!    instance's whole published bandwidth and takes its own share of the interfaces the type
//!    publishes.

use super::ec2_query::{
    self, described_instance_type, instance_type_member_number, reported_instance_type_member,
    required_instance_type_member,
};

/// The Region the catalog is read for.
const REGION: &str = "us-west-2";

/// The member path of one member of the type's first network card.
fn card(member: &str) -> [String; 4] {
    [
        "networkInfo".to_string(),
        "networkCards".to_string(),
        "item".to_string(),
        member.to_string(),
    ]
}

/// The member path above as the harness takes it.
fn card_path(path: &[String; 4]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

/// What one published row says about the card of its instance type.
struct CardRow {
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkCardInfo$BaselineBandwidthInGbps` and `$PeakBandwidthInGbps`.
    baseline_gbps: f64,
    peak_gbps: f64,
    /// `NetworkCardInfo$NetworkPerformance` — the card's own published column.
    performance: &'static str,
    /// `NetworkCardInfo$DefaultEnaQueueCountPerInterface`.
    default_queues: &'static str,
    /// `NetworkCardInfo$MaximumEnaQueueCount`, or `None` for a card whose row publishes no
    /// total — a bare metal size's queues cannot be redistributed, there being no hypervisor to
    /// redistribute them.
    queues_held: Option<&'static str>,
    /// `NetworkCardInfo$MaximumEnaQueueCountPerInterface`.
    queues_per_interface: Option<&'static str>,
    /// The interfaces of the type, as `NetworkCardInfo$MaximumNetworkInterfaces` reports them
    /// for ONE card.
    interfaces_per_card: &'static str,
}

/// The rows every assertion below reads.
///
/// They differ along what the rules generalise over: the family (a network optimized Intel one
/// carrying 200 Gigabit, the newest AWS Graviton compute one carrying 100, and the two dense
/// HDD storage families — one of them a previous generation that predates the Elastic Network
/// Adapter), the place of the size on its ladder (the narrowest size, one that bursts above
/// what it sustains, one whose bandwidth is dedicated, the size that holds a whole host and the
/// bare metal size of the same host), and whether the type's card publishes a column of its
/// own. The figures are each family's published network column and the ENA queue counts of its
/// adapter, read here through the catalog `crate::state::instance_type_info` projects.
const CARD_ROWS: [CardRow; 12] = [
    CardRow {
        case: "the narrowest size of the network optimized Ice Lake family",
        instance_type: "c6in.large",
        baseline_gbps: 3.125,
        peak_gbps: 25.0,
        performance: "Up to 25 Gigabit",
        default_queues: "2",
        queues_held: Some("6"),
        queues_per_interface: Some("2"),
        interfaces_per_card: "3",
    },
    CardRow {
        case: "a size of that family that bursts above what it sustains",
        instance_type: "c6in.2xlarge",
        baseline_gbps: 12.5,
        peak_gbps: 40.0,
        performance: "Up to 40 Gigabit",
        default_queues: "8",
        queues_held: Some("32"),
        queues_per_interface: Some("8"),
        interfaces_per_card: "4",
    },
    CardRow {
        case: "the size of that family whose bandwidth is dedicated",
        instance_type: "c6in.8xlarge",
        baseline_gbps: 50.0,
        peak_gbps: 50.0,
        performance: "50 Gigabit",
        default_queues: "16",
        queues_held: Some("128"),
        queues_per_interface: Some("32"),
        interfaces_per_card: "8",
    },
    CardRow {
        case: "the widest single-card size of that family",
        instance_type: "c6in.16xlarge",
        baseline_gbps: 100.0,
        peak_gbps: 100.0,
        performance: "100 Gigabit",
        default_queues: "16",
        queues_held: Some("240"),
        queues_per_interface: Some("32"),
        interfaces_per_card: "15",
    },
    CardRow {
        case: "the narrowest size of the newest Graviton compute family",
        instance_type: "c9g.medium",
        baseline_gbps: 0.5,
        peak_gbps: 15.0,
        performance: "Up to 15 Gigabit",
        default_queues: "2",
        queues_held: Some("4"),
        queues_per_interface: Some("2"),
        interfaces_per_card: "2",
    },
    CardRow {
        case: "the size of that family whose published row the corpus records",
        instance_type: "c9g.large",
        baseline_gbps: 1.0,
        peak_gbps: 15.0,
        performance: "Up to 15 Gigabit",
        default_queues: "2",
        queues_held: Some("6"),
        queues_per_interface: Some("2"),
        interfaces_per_card: "3",
    },
    CardRow {
        case: "a dedicated-bandwidth size of that family",
        instance_type: "c9g.12xlarge",
        baseline_gbps: 25.0,
        peak_gbps: 25.0,
        performance: "25 Gigabit",
        default_queues: "16",
        queues_held: Some("192"),
        queues_per_interface: Some("64"),
        interfaces_per_card: "12",
    },
    CardRow {
        case: "the bare metal size of that whole host",
        instance_type: "c9g.metal-48xl",
        baseline_gbps: 100.0,
        peak_gbps: 100.0,
        performance: "100 Gigabit",
        default_queues: "32",
        queues_held: Some("768"),
        queues_per_interface: Some("128"),
        interfaces_per_card: "24",
    },
    CardRow {
        case: "the narrowest previous generation dense HDD size, which predates the adapter",
        instance_type: "d2.xlarge",
        baseline_gbps: 1.25,
        peak_gbps: 2.8,
        performance: "Up to 10 Gigabit",
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        interfaces_per_card: "4",
    },
    CardRow {
        case: "the previous generation dense HDD size that holds a whole host",
        instance_type: "d2.8xlarge",
        baseline_gbps: 10.0,
        peak_gbps: 10.0,
        performance: "Up to 10 Gigabit",
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        interfaces_per_card: "8",
    },
    CardRow {
        case: "the narrowest dense HDD size on the Nitro System",
        instance_type: "d3.xlarge",
        baseline_gbps: 3.125,
        peak_gbps: 15.0,
        performance: "Up to 25 Gigabit",
        default_queues: "8",
        queues_held: None,
        queues_per_interface: None,
        interfaces_per_card: "4",
    },
    CardRow {
        case: "the dense HDD size that holds a whole Nitro host",
        instance_type: "d3.8xlarge",
        baseline_gbps: 25.0,
        peak_gbps: 25.0,
        performance: "Up to 25 Gigabit",
        default_queues: "32",
        queues_held: None,
        queues_per_interface: None,
        interfaces_per_card: "3",
    },
];

/// Rules 1 and 2: a card serves the bandwidth, the published column and the ENA queue figures
/// of its own instance type.
#[tokio::test]
async fn a_card_serves_the_figures_published_for_its_type() {
    let (router, _engine) = ec2_query::emulator();

    for row in CARD_ROWS {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        for (member, expected) in [
            ("baselineBandwidthInGbps", row.baseline_gbps),
            ("peakBandwidthInGbps", row.peak_gbps),
        ] {
            let path = card(member);
            let actual = instance_type_member_number(case, &body, &card_path(&path));
            assert!(
                (actual - expected).abs() < 0.005,
                "case {case:?}: expected the card of {} to report {member} {expected}, got \
                 {actual}",
                row.instance_type
            );
        }

        let path = card("networkPerformance");
        let performance = required_instance_type_member(case, &body, &card_path(&path));
        assert_eq!(
            performance, row.performance,
            "case {case:?}: expected the card of {} to report networkPerformance {:?}, got \
             {performance:?}",
            row.instance_type, row.performance
        );

        for (member, expected) in [
            ("defaultEnaQueueCountPerInterface", Some(row.default_queues)),
            ("maximumEnaQueueCount", row.queues_held),
            ("maximumEnaQueueCountPerInterface", row.queues_per_interface),
            ("maximumNetworkInterfaces", Some(row.interfaces_per_card)),
        ] {
            let path = card(member);
            let actual = reported_instance_type_member(case, &body, &card_path(&path));
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected the card of {} to report {member} {expected:?}, got \
                 {actual:?}",
                row.instance_type
            );
        }
    }
}

/// Rule 3, the invariant behind the rows: the queues a card holds are the queues its published
/// interfaces are given together, so the three figures of one card cannot disagree.
#[tokio::test]
async fn a_card_holds_the_queues_its_published_interfaces_are_given() {
    let (router, _engine) = ec2_query::emulator();

    for row in CARD_ROWS {
        let Some(queues_held) = row.queues_held else {
            continue;
        };
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        let read = |member: &str| {
            let path = card(member);
            instance_type_member_number(case, &body, &card_path(&path))
        };
        let held = read("maximumEnaQueueCount");
        let interfaces = read("maximumNetworkInterfaces");
        let default_queues = read("defaultEnaQueueCountPerInterface");
        assert!(
            (held - interfaces * default_queues).abs() < 0.005,
            "case {case:?}: {} holds {held} queues on a card of {interfaces} interfaces given \
             {default_queues} queues each, which is {}",
            row.instance_type,
            interfaces * default_queues
        );
        let published: f64 = queues_held
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: {queues_held:?} must be a number"));
        assert!(
            (held - published).abs() < 0.005,
            "case {case:?}: {} must hold the {queues_held} queues its row publishes, got {held}",
            row.instance_type
        );
    }
}

/// Rule 1, read across one family: a published figure is a FACT of the type, so two sizes of
/// one family do not stand in the ratio of their size multipliers.
#[tokio::test]
async fn one_family_s_cards_do_not_scale_by_their_size_multiplier() {
    let (router, _engine) = ec2_query::emulator();
    let case = "two sizes of the network optimized Ice Lake family";
    let baseline = |body: &str| {
        let path = card("baselineBandwidthInGbps");
        instance_type_member_number(case, body, &card_path(&path))
    };
    let eight = described_instance_type(case, &router, REGION, "c6in.8xlarge").await;
    let sixteen = described_instance_type(case, &router, REGION, "c6in.16xlarge").await;
    let (eight_gbps, sixteen_gbps) = (baseline(&eight), baseline(&sixteen));
    assert!(
        (sixteen_gbps - eight_gbps * 2.0).abs() < 0.005,
        "case {case:?}: the two sizes publish 50 and 100 Gbps, got {eight_gbps} and \
         {sixteen_gbps}"
    );

    let case = "a size that bursts against the one that sustains its ceiling";
    let four = described_instance_type(case, &router, REGION, "c6in.4xlarge").await;
    let peak = |body: &str| {
        let path = card("peakBandwidthInGbps");
        instance_type_member_number(case, body, &card_path(&path))
    };
    assert!(
        peak(&four) > baseline(&four),
        "case {case:?}: c6in.4xlarge bursts above the {} Gbps it sustains, got a peak of {}",
        baseline(&four),
        peak(&four)
    );
    assert!(
        (peak(&four) - baseline(&eight)).abs() < 0.005,
        "case {case:?}: c6in.4xlarge reaches the 50 Gbps the 8xlarge sustains, got {}",
        peak(&four)
    );
}

/// Rule 4: a type that carries two network cards reports both, each carrying the instance's
/// whole published bandwidth, publishing the ceiling that card reaches and taking its own share
/// of the interfaces the instance publishes.
#[tokio::test]
async fn every_card_of_a_two_card_type_is_reported() {
    let (router, _engine) = ec2_query::emulator();

    for (case, instance_type) in [
        (
            "the virtualized size that holds a whole two-card host",
            "c6in.32xlarge",
        ),
        ("the bare metal size of that same host", "c6in.metal"),
    ] {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let interfaces = instance_type_member_number(
            case,
            &body,
            &["networkInfo", "maximumNetworkInterfaces"],
        );
        assert!(
            (interfaces - 16.0).abs() < 0.005,
            "case {case:?}: {instance_type} takes eight interfaces on each of its two cards, so \
             sixteen in all, got {interfaces}"
        );
        let cards = network_cards(case, &body);
        assert_eq!(
            cards.len(),
            2,
            "case {case:?}: {instance_type} carries two network cards, got {}: {body}",
            cards.len()
        );
        for (index, figures) in cards.iter().enumerate() {
            assert_eq!(
                figures.performance.as_deref(),
                Some("Up to 170 Gigabit"),
                "case {case:?}: card {index} of {instance_type} publishes the ceiling its own \
                 hardware reaches, got {:?}",
                figures.performance
            );
            for (member, figure) in [
                ("baselineBandwidthInGbps", figures.baseline.as_deref()),
                ("peakBandwidthInGbps", figures.peak.as_deref()),
            ] {
                let reported: f64 = figure
                    .unwrap_or_default()
                    .parse()
                    .unwrap_or_else(|_| {
                        panic!(
                            "case {case:?}: card {index} of {instance_type} must report \
                             {member} as a number, got {figure:?}"
                        )
                    });
                assert!(
                    (reported - 200.0).abs() < 0.005,
                    "case {case:?}: card {index} of {instance_type} carries the instance's whole \
                     200 Gbps, got {member} {reported}"
                );
            }
            assert_eq!(
                figures.interfaces.as_deref(),
                Some("8"),
                "case {case:?}: card {index} of {instance_type} takes eight interfaces, got {:?}",
                figures.interfaces
            );
            assert_eq!(
                figures.default_queues.as_deref(),
                Some("32"),
                "case {case:?}: card {index} of {instance_type} gives an interface the adapter's \
                 full count of queues, got {:?}",
                figures.default_queues
            );
            assert_eq!(
                figures.index.as_deref(),
                Some(index.to_string().as_str()),
                "case {case:?}: the cards of {instance_type} are reported in index order, got \
                 {:?} at position {index}",
                figures.index
            );
        }
    }
}

/// What one reported network card carries, read card by card so a member of the SECOND card is
/// never read off the first.
struct ReportedCard {
    index: Option<String>,
    performance: Option<String>,
    baseline: Option<String>,
    peak: Option<String>,
    interfaces: Option<String>,
    default_queues: Option<String>,
}

/// Every network card the one reported instance type of `body` carries, in the order it
/// reported them.
fn network_cards(case: &str, body: &str) -> Vec<ReportedCard> {
    let parsed = super::wire::document(case, body);
    let network_info = parsed
        .descendants()
        .find(|node| {
            node.is_element() && super::wire::child(*node, "networkCards").is_some()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no network cards reported in {body}"));
    super::wire::set_items(network_info, "networkCards")
        .into_iter()
        .map(|item| ReportedCard {
            index: super::wire::child_text(item, "networkCardIndex"),
            performance: super::wire::child_text(item, "networkPerformance"),
            baseline: super::wire::child_text(item, "baselineBandwidthInGbps"),
            peak: super::wire::child_text(item, "peakBandwidthInGbps"),
            interfaces: super::wire::child_text(item, "maximumNetworkInterfaces"),
            default_queues: super::wire::child_text(item, "defaultEnaQueueCountPerInterface"),
        })
        .collect()
}
