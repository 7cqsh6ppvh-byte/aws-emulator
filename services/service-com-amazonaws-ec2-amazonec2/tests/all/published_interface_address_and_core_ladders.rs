// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceTypes` serves for the members AWS publishes one row per instance type:
//! the interfaces a type can attach and the addresses each of them takes ("IP addresses per
//! network interface per instance type"), the words of its "Network performance" column, the
//! core counts it can be configured with ("Optimize CPU options") and the sustained bandwidth of
//! its row in "Amazon EBS optimized instance types".
//!
//! The rule under test: each of those members is the figure AWS publishes for THAT instance
//! type, read off the type's own catalog row, rather than one derived from the family letter and
//! the size multiplier in its name. Two types of the SAME size publish different interface and
//! address limits, two sizes of ONE ladder publish the same address limit, a size's published
//! core counts are its own list rather than every count up to its cores, and a size's sustained
//! EBS bandwidth is its row's own figure rather than that row's maximum.
//!
//! The rows span what the rule generalises over: the place of a size on its ladder (the
//! narrowest size, middle ones, the size that holds the whole host and the two bare metal
//! sizes), the published table a family's rows come from (the one carrying 20 to 64 addresses per
//! interface, beside the one carrying 10 to 50 at the same sizes), the silicon (AMD EPYC, AWS
//! Graviton and Intel) and the form of the published column (`Up to` a ceiling against the figure
//! a size sustains).
//!
//! Every call goes over the wire the service speaks, through the shared `super::ec2_query`
//! harness.

use super::ec2_query::{
    self, described_instance_type, instance_type_member_number, reported_instance_type_list,
    required_instance_type_member,
};

/// The Region every call here is signed for. The published hardware of an instance type is the
/// same in every Region, so one Region covers the rule.
const REGION: &str = "us-west-2";

/// How close two reported figures have to be to be the same figure.
const FIGURE_TOLERANCE: f64 = 0.0001;

/// The member path of one figure of the first (and, for every type here, only) network card.
fn card(member: &str) -> [&str; 4] {
    ["networkInfo", "networkCards", "item", member]
}

/// One row of the published interface and address table: what the type's own row serves.
struct NetworkLadderRow {
    /// The case the row stands for, named in every assertion it fails.
    case: &'static str,
    instance_type: &'static str,
    /// `NetworkInfo$MaximumNetworkInterfaces`.
    interfaces: f64,
    /// `NetworkInfo$Ipv4AddressesPerInterface`, which `$Ipv6AddressesPerInterface` matches on a
    /// type offered IPv6.
    addresses_per_interface: f64,
    /// `NetworkInfo$NetworkPerformance`, the words of the published column, which the type's
    /// single network card reports as its own.
    performance: &'static str,
}

/// The rule over the interface, address and network-performance members: each type serves the
/// figures its own published row carries.
#[tokio::test]
async fn a_type_serves_the_interface_and_address_limits_published_for_it() {
    let (router, _engine) = ec2_query::emulator();
    let rows: [NetworkLadderRow; 17] = [
        NetworkLadderRow {
            case: "the narrowest size of a newest generation AMD ladder",
            instance_type: "c8a.medium",
            interfaces: 2.0,
            addresses_per_interface: 4.0,
            performance: "Up to 12.5 Gigabit",
        },
        NetworkLadderRow {
            case: "the next step up that ladder, whose addresses jump to the generation's own",
            instance_type: "c8a.large",
            interfaces: 3.0,
            addresses_per_interface: 20.0,
            performance: "Up to 12.5 Gigabit",
        },
        NetworkLadderRow {
            case: "a size that takes one more interface at the same address limit",
            instance_type: "c8a.xlarge",
            interfaces: 4.0,
            addresses_per_interface: 20.0,
            performance: "Up to 12.5 Gigabit",
        },
        NetworkLadderRow {
            case: "the next size up, whose interfaces stay four while its addresses double",
            instance_type: "c8a.2xlarge",
            interfaces: 4.0,
            addresses_per_interface: 40.0,
            performance: "Up to 15 Gigabit",
        },
        NetworkLadderRow {
            case: "a middle size of the ladder",
            instance_type: "c8a.4xlarge",
            interfaces: 8.0,
            addresses_per_interface: 40.0,
            performance: "Up to 15 Gigabit",
        },
        NetworkLadderRow {
            case: "the narrowest size whose network share is dedicated rather than a ceiling",
            instance_type: "c8a.8xlarge",
            interfaces: 10.0,
            addresses_per_interface: 40.0,
            performance: "15 Gigabit",
        },
        NetworkLadderRow {
            case: "a size whose addresses reach the generation's widest row",
            instance_type: "c8a.12xlarge",
            interfaces: 12.0,
            addresses_per_interface: 64.0,
            performance: "22.5 Gigabit",
        },
        NetworkLadderRow {
            case: "a third of the host",
            instance_type: "c8a.16xlarge",
            interfaces: 16.0,
            addresses_per_interface: 64.0,
            performance: "30 Gigabit",
        },
        NetworkLadderRow {
            case: "half the host, which takes no more interfaces than the size below it",
            instance_type: "c8a.24xlarge",
            interfaces: 16.0,
            addresses_per_interface: 64.0,
            performance: "40 Gigabit",
        },
        NetworkLadderRow {
            case: "the size that holds the whole host",
            instance_type: "c8a.48xlarge",
            interfaces: 24.0,
            addresses_per_interface: 64.0,
            performance: "75 Gigabit",
        },
        NetworkLadderRow {
            case: "the bare metal size of half a host, which is that half's hardware",
            instance_type: "c8a.metal-24xl",
            interfaces: 16.0,
            addresses_per_interface: 64.0,
            performance: "40 Gigabit",
        },
        NetworkLadderRow {
            case: "the bare metal size of the whole host, which is that host's hardware",
            instance_type: "c8a.metal-48xl",
            interfaces: 24.0,
            addresses_per_interface: 64.0,
            performance: "75 Gigabit",
        },
        NetworkLadderRow {
            case: "the narrowest size of a Graviton ladder that publishes the earlier table",
            instance_type: "c8g.medium",
            interfaces: 2.0,
            addresses_per_interface: 4.0,
            performance: "Up to 12.5 Gigabit",
        },
        NetworkLadderRow {
            case: "a size of that ladder, whose address limit is that earlier table's",
            instance_type: "c8g.2xlarge",
            interfaces: 4.0,
            addresses_per_interface: 15.0,
            performance: "Up to 15 Gigabit",
        },
        NetworkLadderRow {
            case: "the dedicated-share size of that ladder, at the width of the AMD one above",
            instance_type: "c8g.8xlarge",
            interfaces: 8.0,
            addresses_per_interface: 30.0,
            performance: "15 Gigabit",
        },
        NetworkLadderRow {
            case: "a Graviton size whose table is the one the AMD ladder above publishes",
            instance_type: "c9gd.large",
            interfaces: 3.0,
            addresses_per_interface: 20.0,
            performance: "Up to 15 Gigabit",
        },
        NetworkLadderRow {
            case: "an Intel size of the same table that holds its whole host",
            instance_type: "m8i-flex.16xlarge",
            interfaces: 16.0,
            addresses_per_interface: 64.0,
            performance: "Up to 30 Gigabit",
        },
    ];

    for row in rows {
        let case = row.case;
        let body = described_instance_type(case, &router, REGION, row.instance_type).await;
        for (member, expected) in [
            ("maximumNetworkInterfaces", row.interfaces),
            ("ipv4AddressesPerInterface", row.addresses_per_interface),
            // An interface of a type offered IPv6 takes as many IPv6 addresses as private IPv4
            // ones, so the two readings of one published limit cannot disagree.
            ("ipv6AddressesPerInterface", row.addresses_per_interface),
        ] {
            let actual = instance_type_member_number(case, &body, &["networkInfo", member]);
            assert!(
                (actual - expected).abs() < FIGURE_TOLERANCE,
                "case {case:?}: expected {} to report {member} {expected}, got {actual}",
                row.instance_type
            );
        }
        // The type's column and the words its single card reports are one published fact.
        for path in [
            vec!["networkInfo", "networkPerformance"],
            card("networkPerformance").to_vec(),
        ] {
            let reported = required_instance_type_member(case, &body, &path);
            assert_eq!(
                reported, row.performance,
                "case {case:?}: expected {} to report {path:?} {:?}, got {reported:?}",
                row.instance_type, row.performance
            );
        }
        // No card peaks above the ceiling its own column names, and none sustains more than it
        // peaks at.
        let sustained = instance_type_member_number(case, &body, &card("baselineBandwidthInGbps"));
        let reached = instance_type_member_number(case, &body, &card("peakBandwidthInGbps"));
        assert!(
            sustained <= reached + FIGURE_TOLERANCE,
            "case {case:?}: {} sustains {sustained} Gbps and reaches {reached} Gbps",
            row.instance_type
        );
    }
}

/// What a type's published `VCpuInfo$ValidCores` list is: every count up to its cores, or its
/// default count alone on a size that takes its cores all at once.
enum PublishedCores {
    /// Every count from one up to the type's cores.
    EveryCountUpTo(i32),
    /// The type's own default count, and nothing else.
    DefaultAlone(i32),
}

impl PublishedCores {
    /// The counts this shape publishes, in the order the type reports them.
    fn counts(&self) -> Vec<String> {
        match self {
            Self::EveryCountUpTo(cores) => (1..=*cores).map(|count| count.to_string()).collect(),
            Self::DefaultAlone(cores) => vec![cores.to_string()],
        }
    }
}

/// The rule over `VCpuInfo$ValidCores`: the counts a type publishes are its own list, which is
/// not every count up to its cores on every size of a ladder.
#[tokio::test]
async fn a_type_serves_the_core_counts_published_for_it() {
    let (router, _engine) = ec2_query::emulator();
    let rows = [
        (
            "the narrowest size, one core and so one count",
            "c8a.medium",
            PublishedCores::EveryCountUpTo(1),
        ),
        (
            "a size whose cores are taken one at a time",
            "c8a.2xlarge",
            PublishedCores::EveryCountUpTo(8),
        ),
        (
            "the widest size of the ladder that still takes them one at a time",
            "c8a.8xlarge",
            PublishedCores::EveryCountUpTo(32),
        ),
        (
            "the narrowest size that takes its cores all at once",
            "c8a.12xlarge",
            PublishedCores::DefaultAlone(48),
        ),
        (
            "a third of the host, which takes them all at once too",
            "c8a.16xlarge",
            PublishedCores::DefaultAlone(64),
        ),
        (
            "half the host",
            "c8a.24xlarge",
            PublishedCores::DefaultAlone(96),
        ),
        (
            "the size that holds the whole host",
            "c8a.48xlarge",
            PublishedCores::DefaultAlone(192),
        ),
        (
            "the bare metal size of half a host, which takes any count",
            "c8a.metal-24xl",
            PublishedCores::EveryCountUpTo(96),
        ),
        (
            "the bare metal size of the whole host, which takes any count",
            "c8a.metal-48xl",
            PublishedCores::EveryCountUpTo(192),
        ),
        (
            "a Graviton size of the newest generation that takes its cores all at once",
            "c9gd.16xlarge",
            PublishedCores::DefaultAlone(64),
        ),
        (
            "a size of that same ladder that takes any count",
            "c9gd.12xlarge",
            PublishedCores::EveryCountUpTo(48),
        ),
    ];

    for (case, instance_type, published) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        let reported = reported_instance_type_list(case, &body, &["vCpuInfo", "validCores"]);
        let expected = published.counts();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {instance_type} to publish validCores {expected:?}, got \
             {reported:?}"
        );
        // Whatever its shape, the list ends at the cores the type runs by default: a caller
        // cannot ask for more cores than the type has.
        let cores = instance_type_member_number(case, &body, &["vCpuInfo", "defaultCores"]);
        let widest: f64 = reported
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: {instance_type} published no core count"))
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: a core count, got {reported:?}"));
        assert!(
            (widest - cores).abs() < FIGURE_TOLERANCE,
            "case {case:?}: {instance_type} runs {cores} cores and publishes {widest} as its \
             widest count"
        );
    }
}

/// The rule over the two EBS bandwidth figures: a size serves the sustained and the maximum
/// figures of its OWN row, which are the same figure only where that row publishes them so.
#[tokio::test]
async fn a_size_serves_the_ebs_figures_of_its_own_published_row() {
    let (router, _engine) = ec2_query::emulator();
    let rows = [
        (
            "a size below the family's dedicated row, which bursts above its baseline",
            "c8a.4xlarge",
            (5_000.0, 20_000.0, 10_000.0, 40_000.0),
        ),
        (
            "the narrowest size whose bandwidth is dedicated",
            "c8a.8xlarge",
            (10_000.0, 40_000.0, 10_000.0, 40_000.0),
        ),
        (
            "a middle size of the dedicated ladder",
            "c8a.12xlarge",
            (15_000.0, 60_000.0, 15_000.0, 60_000.0),
        ),
        (
            "half the host",
            "c8a.24xlarge",
            (30_000.0, 120_000.0, 30_000.0, 120_000.0),
        ),
        (
            "the size that holds the whole host, whose sustained figure is its row's own rather \
             than that row's maximum",
            "c8a.48xlarge",
            (60_000.0, 240_000.0, 40_000.0, 240_000.0),
        ),
        (
            "the bare metal size of the same width, which sustains exactly its maximum",
            "c8a.metal-48xl",
            (40_000.0, 240_000.0, 40_000.0, 240_000.0),
        ),
    ];

    for (case, instance_type, ebs) in rows {
        let body = described_instance_type(case, &router, REGION, instance_type).await;
        ec2_query::assert_published_ebs(case, &body, ebs);
    }
}

/// The rule itself: no function of the size multiplier yields these limits, because two sizes of
/// one ladder publish the SAME address limit while two types of one size publish different ones.
#[tokio::test]
async fn the_published_limits_are_the_types_own_rather_than_a_function_of_its_size() {
    let (router, _engine) = ec2_query::emulator();
    let addresses = |case: &str, body: &str| {
        instance_type_member_number(case, body, &["networkInfo", "ipv4AddressesPerInterface"])
    };

    for (case, narrower, wider) in [(
        "the addresses per interface of two sizes one step apart",
        "c8a.4xlarge",
        "c8a.8xlarge",
    )] {
        let narrow_body = described_instance_type(case, &router, REGION, narrower).await;
        let wide_body = described_instance_type(case, &router, REGION, wider).await;
        let (narrow, wide) = (addresses(case, &narrow_body), addresses(case, &wide_body));
        assert!(
            (narrow - wide).abs() < FIGURE_TOLERANCE,
            "case {case:?}: {narrower} and {wider} publish one address limit, got {narrow} \
             against {wide}"
        );
    }

    for (case, member, one, other) in [
        (
            "two families of one size publish their own address limits",
            "ipv4AddressesPerInterface",
            "c8a.2xlarge",
            "c8g.2xlarge",
        ),
        (
            "two families of one size publish their own interface limits",
            "maximumNetworkInterfaces",
            "c8a.8xlarge",
            "c8g.8xlarge",
        ),
    ] {
        let one_body = described_instance_type(case, &router, REGION, one).await;
        let other_body = described_instance_type(case, &router, REGION, other).await;
        let first = instance_type_member_number(case, &one_body, &["networkInfo", member]);
        let second = instance_type_member_number(case, &other_body, &["networkInfo", member]);
        assert!(
            (first - second).abs() > FIGURE_TOLERANCE,
            "case {case:?}: {one} and {other} are the same size, so a {member} read off that \
             size makes the two agree — got {first} against {second}"
        );
    }
}
