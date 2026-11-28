// SPDX-License-Identifier: CC0-1.0

//! A REDUNDANT Elastic Load Balancing v2 attachment, and the ONE detach that clears it.
//!
//! The rule under test: a group's Elastic Load Balancing v2 attachments are ONE set keyed by
//! the target group the association names, so stating an association a group already holds —
//! through `AttachLoadBalancerTargetGroups`, through `AttachTrafficSources`, in either order
//! and however many times — leaves exactly ONE attachment, and ONE removal through EITHER
//! remover (`DetachLoadBalancerTargetGroups`, `DetachTrafficSources`) takes that attachment
//! out of every reader of it in the answer to that very call: no reader goes on naming it, in
//! `Removing` or in any other state. "You can use both the original
//! `AttachLoadBalancerTargetGroups` API operation and `AttachTrafficSources` on the same Auto
//! Scaling group" (`AttachLoadBalancerTargetGroups`), and `AttachTrafficSources` "is additive
//! and does not detach existing traffic sources from the Auto Scaling group" — additive over
//! one set, so a second statement of the same association adds nothing to remove.
//!
//! The four readers of that one set: `DescribeAutoScalingGroups`' `TargetGroupARNs` and its
//! `TrafficSources`, `DescribeLoadBalancerTargetGroups`, and
//! `DescribeTrafficSources(TrafficSourceType=elbv2)`.
//!
//! The table spans what the rule generalises over — whether the association was first stated
//! at create time or by an attach call, which call restates it, how many times and in which
//! order, whether the restating call states the type or leaves it to the identifier, how many
//! target groups the group holds, and which of the two removers takes them off. The recorded
//! sequence (stated at create, restated through both calls, removed by the legacy detach) is
//! ONE row of it.
//!
//! Every view is read three times in a row, before and after the removal: a read of an
//! attachment reports what the group holds and may not change it, so the second and third
//! read owe the first one's answer.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, create_target_group, emulator, list_members, p, query,
    seed_subnets, tag_value, vpc_of, SeededSubnet,
};

/// The `TargetTypeEnum` value of a target group whose targets are Amazon EC2 instances
/// (`TargetGroup$TargetType`: "`instance` - Targets are specified by instance ID"), the only
/// kind an Auto Scaling group may be associated with.
const TARGET_TYPE_INSTANCE: &str = "instance";

/// The `TrafficSourceIdentifier$Type` an Elastic Load Balancing v2 target group is a traffic
/// source under: "`elbv2` if `Identifier` is the ARN of an Application Load Balancer, Gateway
/// Load Balancer, or Network Load Balancer target group".
const TYPE_ELBV2: &str = "elbv2";

/// The state an attachment owing no registration is reported in: "all Auto Scaling instances
/// are registered with the load balancer or target group"
/// (`smithy_query(query="doc",shape="TrafficSourceState",member="State")`), which a group
/// holding no instance satisfies with none. What matters to this suite is that a HELD
/// attachment is reported in a live state, never in the `Removing`/`Removed` pair a removal
/// resolves through.
const STATE_ADDED: &str = "Added";

/// The port every target group of this suite listens on.
const TARGET_GROUP_PORT: i32 = 80;

/// The launch template every group here launches from.
const LAUNCH_TEMPLATE: &str = "lt-redundant-attach";

/// How often each view is re-read, to pin that reporting an attachment does not move it.
const READS_PER_VIEW: usize = 3;

/// A call that STATES an association of a target group with a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attach {
    /// `AttachLoadBalancerTargetGroups`, under `TargetGroupARNs`.
    Legacy,
    /// `AttachTrafficSources`, each identifier typed `elbv2`.
    TrafficSourceTyped,
    /// `AttachTrafficSources`, with the type left out, which the identifier's own ARN states.
    TrafficSourceUntyped,
}

/// The ONE call that takes the attachments off again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detach {
    /// `DetachLoadBalancerTargetGroups`, under `TargetGroupARNs`.
    Legacy,
    /// `DetachTrafficSources`, each identifier typed `elbv2`.
    TrafficSource,
}

/// One row of the table.
#[derive(Debug, Clone)]
struct Case {
    /// Whether the association is first stated by `CreateAutoScalingGroup$TargetGroupARNs`.
    /// When it is not, the first entry of `attaches` is what states it and the rest restate
    /// it; when it is, every entry of `attaches` restates what the group already holds.
    stated_at_create: bool,
    /// The attach calls made after the create, in order.
    attaches: Vec<Attach>,
    /// How many target groups the group comes to hold.
    target_groups: usize,
    /// The single call that removes them all.
    detach: Detach,
}

/// The four views of one group's Elastic Load Balancing v2 attachments, each as the sorted
/// list of what it names — sorted, so a view is compared as a set, and a list rather than a
/// set, so a duplicate entry fails the comparison instead of collapsing into it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Views {
    /// `DescribeAutoScalingGroups` -> `AutoScalingGroups[].TargetGroupARNs`.
    group_target_group_arns: Vec<String>,
    /// `DescribeAutoScalingGroups` -> the `elbv2` entries of
    /// `AutoScalingGroups[].TrafficSources[].Identifier`.
    group_traffic_sources: Vec<String>,
    /// `DescribeLoadBalancerTargetGroups` -> `LoadBalancerTargetGroups[]`, as
    /// `(LoadBalancerTargetGroupARN, State)`.
    described_target_groups: Vec<(String, String)>,
    /// `DescribeTrafficSources(TrafficSourceType=elbv2)` -> `TrafficSources[]`, as
    /// `(Identifier, State)`.
    described_traffic_sources: Vec<(String, String)>,
}

impl Views {
    /// The one answer every view owes when the group holds exactly `arns`, each attachment
    /// reported in `state`.
    fn holding(arns: &[String], state: &str) -> Self {
        let identifiers = sorted(arns.to_vec());
        let stated: Vec<(String, String)> = identifiers
            .iter()
            .map(|arn| (arn.clone(), state.to_string()))
            .collect();
        Self {
            group_target_group_arns: identifiers.clone(),
            group_traffic_sources: identifiers,
            described_target_groups: stated.clone(),
            described_traffic_sources: stated,
        }
    }

    /// The one answer every view owes when the group holds nothing: an empty list from each,
    /// with no entry left in any state.
    fn holding_nothing() -> Self {
        Self::holding(&[], STATE_ADDED)
    }
}

/// `values`, sorted, so a view is compared as the set of what it names.
fn sorted<T: Ord>(mut values: Vec<T>) -> Vec<T> {
    values.sort();
    values
}

/// Create the group `name` in `subnet`, with `arns` named under `TargetGroupARNs` when the
/// row states its association at create time. `DesiredCapacity` 0, so the group launches
/// nothing and no row waits on an instance.
async fn given_group(
    router: &MultiServiceRouter,
    name: &str,
    subnet: &SeededSubnet,
    arns: &[String],
) {
    let mut params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", LAUNCH_TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "0"),
        p("VPCZoneIdentifier", subnet.id.clone()),
    ];
    for (index, arn) in arns.iter().enumerate() {
        params.push(p(
            &format!("TargetGroupARNs.member.{}", index + 1),
            arn.clone(),
        ));
    }
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {name:?}: creating the group must succeed, got {status} with {body:?}"
    );
}

/// Post an `AttachLoadBalancerTargetGroups`/`DetachLoadBalancerTargetGroups` call for `arns`
/// and require it to be served: restating an association the group already holds is accepted,
/// not refused.
async fn legacy_call(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    group: &str,
    arns: &[String],
) {
    let mut params = vec![p("AutoScalingGroupName", group)];
    for (index, arn) in arns.iter().enumerate() {
        params.push(p(
            &format!("TargetGroupARNs.member.{}", index + 1),
            arn.clone(),
        ));
    }
    let (status, body) = query(router, action, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} of {arns:?} must be served, got {status} with {body:?}"
    );
}

/// Post an `AttachTrafficSources`/`DetachTrafficSources` call for `arns`, with the `elbv2`
/// type stated or left out, and require it to be served.
async fn traffic_source_call(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    group: &str,
    arns: &[String],
    typed: bool,
) {
    let mut params = vec![p("AutoScalingGroupName", group)];
    for (index, arn) in arns.iter().enumerate() {
        let prefix = format!("TrafficSources.member.{}", index + 1);
        params.push(p(&format!("{prefix}.Identifier"), arn.clone()));
        if typed {
            params.push(p(&format!("{prefix}.Type"), TYPE_ELBV2));
        }
    }
    let (status, body) = query(router, action, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} of {arns:?} must be served, got {status} with {body:?}"
    );
}

/// Make the attach call `attach` for every ARN in `arns`.
async fn attach(
    router: &MultiServiceRouter,
    case: &str,
    attach: Attach,
    group: &str,
    arns: &[String],
) {
    match attach {
        Attach::Legacy => {
            legacy_call(
                router,
                case,
                "AttachLoadBalancerTargetGroups",
                group,
                arns,
            )
            .await;
        }
        Attach::TrafficSourceTyped => {
            traffic_source_call(router, case, "AttachTrafficSources", group, arns, true).await;
        }
        Attach::TrafficSourceUntyped => {
            traffic_source_call(router, case, "AttachTrafficSources", group, arns, false).await;
        }
    }
}

/// Read all four views of what `group` is attached to, ONCE.
async fn read_views(router: &MultiServiceRouter, case: &str, group: &str) -> Views {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group's own read must succeed, got {status} with {body:?}"
    );
    let group_target_group_arns = sorted(
        list_members(&body, "TargetGroupARNs")
            .into_iter()
            .map(str::to_string)
            .collect(),
    );
    let group_traffic_sources = sorted(
        list_members(&body, "TrafficSources")
            .into_iter()
            .filter(|member| tag_value(member, "Type") == TYPE_ELBV2)
            .map(|member| tag_value(member, "Identifier"))
            .collect(),
    );

    let (status, body) = query(
        router,
        "DescribeLoadBalancerTargetGroups",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLoadBalancerTargetGroups must succeed, got {status} with \
         {body:?}"
    );
    let described_target_groups = sorted(
        list_members(&body, "LoadBalancerTargetGroups")
            .into_iter()
            .map(|member| {
                (
                    tag_value(member, "LoadBalancerTargetGroupARN"),
                    tag_value(member, "State"),
                )
            })
            .collect(),
    );

    // The read that asks for ONE kind of traffic source: an association of a target group is
    // of that kind whichever call recorded it.
    let (status, body) = query(
        router,
        "DescribeTrafficSources",
        &[
            ("AutoScalingGroupName", group),
            ("TrafficSourceType", TYPE_ELBV2),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeTrafficSources must succeed, got {status} with {body:?}"
    );
    let described_traffic_sources = sorted(
        list_members(&body, "TrafficSources")
            .into_iter()
            .map(|member| (tag_value(member, "Identifier"), tag_value(member, "State")))
            .collect(),
    );

    Views {
        group_target_group_arns,
        group_traffic_sources,
        described_target_groups,
        described_traffic_sources,
    }
}

/// Require every one of `READS_PER_VIEW` consecutive reads of the four views to answer
/// `expected`: a read reports the attachments and may not move them, so the answer owed is the
/// same every time, with nothing to converge to.
async fn views_report(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    expected: &Views,
    what: &str,
) {
    for read in 1..=READS_PER_VIEW {
        let reported = read_views(router, case, group).await;
        assert_eq!(
            &reported, expected,
            "case {case:?}: read {read} of the four views {what} expected {expected:?}, got \
             {reported:?}"
        );
    }
}

/// RULE: restating an association a group already holds leaves exactly one attachment, and ONE
/// detach through either remover clears it from all four views at once.
#[tokio::test]
async fn one_detach_clears_a_redundantly_attached_target_group_from_every_view() {
    let (router, engine) = emulator();
    let subnets = seed_subnets(&engine, 1);
    let vpc_id = vpc_of(&router, &subnets[0]).await;
    create_launch_template(&router, LAUNCH_TEMPLATE).await;

    let rows: Vec<Case> = vec![
        // The recorded sequence: attached at create, restated through both attach calls, then
        // removed by the legacy detach once.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::Legacy, Attach::TrafficSourceTyped],
            target_groups: 1,
            detach: Detach::Legacy,
        },
        // The same, removed through the other remover.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::Legacy, Attach::TrafficSourceTyped],
            target_groups: 1,
            detach: Detach::TrafficSource,
        },
        // The restatements in the other order, over more than one target group.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::TrafficSourceTyped, Attach::Legacy],
            target_groups: 2,
            detach: Detach::Legacy,
        },
        // The same call twice: the legacy attach is idempotent on its own.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::Legacy, Attach::Legacy],
            target_groups: 1,
            detach: Detach::Legacy,
        },
        // And the traffic-source attach twice, over two target groups.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::TrafficSourceTyped, Attach::TrafficSourceTyped],
            target_groups: 2,
            detach: Detach::TrafficSource,
        },
        // Restated as a traffic source whose type the identifier itself states.
        Case {
            stated_at_create: true,
            attaches: vec![Attach::TrafficSourceUntyped],
            target_groups: 1,
            detach: Detach::Legacy,
        },
        // No restatement at all: one statement, one removal.
        Case {
            stated_at_create: true,
            attaches: Vec::new(),
            target_groups: 1,
            detach: Detach::Legacy,
        },
        // First stated by the legacy attach, then restated through both calls twice over,
        // across three target groups.
        Case {
            stated_at_create: false,
            attaches: vec![
                Attach::Legacy,
                Attach::TrafficSourceTyped,
                Attach::Legacy,
                Attach::TrafficSourceTyped,
            ],
            target_groups: 3,
            detach: Detach::Legacy,
        },
        // First stated as a traffic source, then restated through the legacy call.
        Case {
            stated_at_create: false,
            attaches: vec![Attach::TrafficSourceTyped, Attach::Legacy],
            target_groups: 1,
            detach: Detach::TrafficSource,
        },
        // First stated as an untyped traffic source, restated through the legacy call, removed
        // through the traffic-source remover.
        Case {
            stated_at_create: false,
            attaches: vec![Attach::TrafficSourceUntyped, Attach::Legacy],
            target_groups: 2,
            detach: Detach::TrafficSource,
        },
    ];

    for (row, case) in rows.into_iter().enumerate() {
        let label = format!(
            "row {row}: {} target group(s), stated_at_create={}, attaches={:?}, removed by \
             {:?}",
            case.target_groups, case.stated_at_create, case.attaches, case.detach
        );
        assert!(
            case.stated_at_create || !case.attaches.is_empty(),
            "case {label:?}: a row that states nothing at create must state it through an \
             attach call"
        );

        let mut arns: Vec<String> = Vec::new();
        for index in 0..case.target_groups {
            arns.push(
                create_target_group(
                    &router,
                    &format!("tg-redundant-{row}-{index}"),
                    TARGET_GROUP_PORT,
                    TARGET_TYPE_INSTANCE,
                    &vpc_id,
                )
                .await,
            );
        }
        let group = format!("asg-redundant-{row}");
        let at_create: &[String] = if case.stated_at_create { &arns } else { &[] };
        given_group(&router, &group, &subnets[0], at_create).await;
        for call in &case.attaches {
            attach(&router, &label, *call, &group, &arns).await;
        }

        views_report(
            &router,
            &label,
            &group,
            &Views::holding(&arns, STATE_ADDED),
            "after the attaches",
        )
        .await;

        // ONE removal, naming every target group the group holds exactly once.
        match case.detach {
            Detach::Legacy => {
                legacy_call(
                    &router,
                    &label,
                    "DetachLoadBalancerTargetGroups",
                    &group,
                    &arns,
                )
                .await;
            }
            Detach::TrafficSource => {
                traffic_source_call(
                    &router,
                    &label,
                    "DetachTrafficSources",
                    &group,
                    &arns,
                    true,
                )
                .await;
            }
        }

        views_report(
            &router,
            &label,
            &group,
            &Views::holding_nothing(),
            "after the one detach",
        )
        .await;
    }
}
