// SPDX-License-Identifier: CC0-1.0

//! WHICH call made the association does not change whether a target-tracking policy's
//! `ResourceLabel` may name that target group — driven end to end over the wire this service
//! speaks (`awsQuery`), with Amazon EC2 and Elastic Load Balancing v2 on the same engine, so
//! the target groups the labels name are the account's own records.
//!
//! RULE: "you can't specify a resource label unless the target group is attached to the Auto
//! Scaling group" (`PredefinedMetricSpecification$ResourceLabel`) — decided on the
//! ATTACHMENTS THE GROUP HOLDS, in either spelling an attachment takes, because a target group
//! associated with an Auto Scaling group is one association however the client stated it
//! (`AttachTrafficSources`: "after the operation completes, use the DescribeTrafficSources API
//! to return details about the state of the attachments between traffic sources and your Auto
//! Scaling group"). So a put whose label names a target group the group holds is served
//! whichever call associated it, and the same put is refused HTTP 400 `ValidationError` once
//! ANY remover takes that association out — including the remover of the other spelling.
//!
//! The rows differ along the call that made the association: the group's own create, the
//! legacy attach, the traffic-source attach with the `elbv2` type stated, and the same attach
//! with the type left out ("required if the identifier is the name of a Classic Load
//! Balancer", `TrafficSourceIdentifier$Type`, so an ARN may be stated without it). Each row
//! then has the association removed by the remover of the OTHER spelling, so neither surface
//! is the privileged one.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, create_target_group, emulator, p, query, resource_label_for,
    seed_subnets, tag_value, tag_values, xml_unescape,
};

/// The launch template every group here launches from, created over Amazon EC2's own wire.
const TEMPLATE: &str = "lt-resource-label-spellings";

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence AWS refuses such a put with, written out here rather than imported, so a
/// wrong constant in the implementation cannot make this suite pass.
const NOT_ATTACHED: &str = "Target group not attached to the Auto Scaling group";

/// The wire prefix a target-tracking put carries its predefined metric under.
const PREDEFINED: &str = "TargetTrackingConfiguration.PredefinedMetricSpecification";

/// The `TargetTypeEnum` of the target group here: an Auto Scaling group's own instances are
/// `instance` targets.
const TARGET_TYPE_INSTANCE: &str = "instance";

/// The traffic-source type an Elastic Load Balancing v2 target group ARN is stated under
/// (`TrafficSourceIdentifier$Type`: "`elbv2` if `Identifier` is the ARN of an Application Load
/// Balancer, Gateway Load Balancer, or Network Load Balancer target group").
const TRAFFIC_SOURCE_TYPE_ELBV2: &str = "elbv2";

/// Which call associates the target group with the group in one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attach {
    /// `CreateAutoScalingGroup$TargetGroupARNs`.
    CreatesTargetGroupArns,
    /// `AttachLoadBalancerTargetGroups`.
    LegacyTargetGroups,
    /// `AttachTrafficSources`, the identifier typed `elbv2`.
    TrafficSourceTyped,
    /// `AttachTrafficSources`, the type left out so the ARN says what it is.
    TrafficSourceUntyped,
}

/// Which call takes that association back out in one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detach {
    /// `DetachLoadBalancerTargetGroups`.
    Legacy,
    /// `DetachTrafficSources`, the identifier typed `elbv2`.
    TrafficSource,
}

/// One row: the case, the call that associates the target group and the call that removes it.
struct Row {
    case: &'static str,
    attach: Attach,
    detach: Detach,
}

const ROWS: &[Row] = &[
    Row {
        case: "attached by the group's own create, detached as a traffic source",
        attach: Attach::CreatesTargetGroupArns,
        detach: Detach::TrafficSource,
    },
    Row {
        case: "attached by the legacy attach, detached as a traffic source",
        attach: Attach::LegacyTargetGroups,
        detach: Detach::TrafficSource,
    },
    Row {
        case: "attached as a typed traffic source, detached by the legacy detach",
        attach: Attach::TrafficSourceTyped,
        detach: Detach::Legacy,
    },
    Row {
        case: "attached as an untyped traffic source, detached by the legacy detach",
        attach: Attach::TrafficSourceUntyped,
        detach: Detach::Legacy,
    },
];

/// The `(code, message)` of a refusal, the message unescaped as it was worded.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// Create the group, attached to `target_group` only when the row's create is what attaches it.
async fn create_group(
    router: &MultiServiceRouter,
    name: &str,
    row: &Row,
    target_group: &str,
) {
    let mut params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "0"),
        p("AvailabilityZones.member.1", "us-west-2a"),
    ];
    if row.attach == Attach::CreatesTargetGroupArns {
        params.push(p("TargetGroupARNs.member.1", target_group));
    }
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: the group {name:?} must be created, got {status}: {body}",
        row.case
    );
}

/// Make the row's association, when a call after the create is what makes it.
async fn attach(router: &MultiServiceRouter, name: &str, row: &Row, target_group: &str) {
    let (operation, params) = match row.attach {
        Attach::CreatesTargetGroupArns => return,
        Attach::LegacyTargetGroups => (
            "AttachLoadBalancerTargetGroups",
            vec![
                p("AutoScalingGroupName", name),
                p("TargetGroupARNs.member.1", target_group),
            ],
        ),
        Attach::TrafficSourceTyped => (
            "AttachTrafficSources",
            vec![
                p("AutoScalingGroupName", name),
                p("TrafficSources.member.1.Identifier", target_group),
                p("TrafficSources.member.1.Type", TRAFFIC_SOURCE_TYPE_ELBV2),
            ],
        ),
        Attach::TrafficSourceUntyped => (
            "AttachTrafficSources",
            vec![
                p("AutoScalingGroupName", name),
                p("TrafficSources.member.1.Identifier", target_group),
            ],
        ),
    };
    let (status, body) = query(router, operation, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: {operation} must be served, got {status}: {body}",
        row.case
    );
}

/// Take the row's association back out, through the remover of the other spelling.
async fn detach(router: &MultiServiceRouter, name: &str, row: &Row, target_group: &str) {
    let (operation, params) = match row.detach {
        Detach::Legacy => (
            "DetachLoadBalancerTargetGroups",
            vec![
                p("AutoScalingGroupName", name),
                p("TargetGroupARNs.member.1", target_group),
            ],
        ),
        Detach::TrafficSource => (
            "DetachTrafficSources",
            vec![
                p("AutoScalingGroupName", name),
                p("TrafficSources.member.1.Identifier", target_group),
                p("TrafficSources.member.1.Type", TRAFFIC_SOURCE_TYPE_ELBV2),
            ],
        ),
    };
    let (status, body) = query(router, operation, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: {operation} must be served, got {status}: {body}",
        row.case
    );
}

/// The put one row makes, tracking the request count per target of `resource_label`.
async fn put_policy(
    router: &MultiServiceRouter,
    group: &str,
    policy: &str,
    resource_label: &str,
) -> (u16, String) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("PolicyName", policy),
        p("PolicyType", "TargetTrackingScaling"),
        p(
            &format!("{PREDEFINED}.PredefinedMetricType"),
            "ALBRequestCountPerTarget",
        ),
        p(&format!("{PREDEFINED}.ResourceLabel"), resource_label),
        p("TargetTrackingConfiguration.TargetValue", "1000"),
    ];
    query(router, "PutScalingPolicy", &borrowed(&params)).await
}

/// The policy names the group's own policy read reports.
async fn described_policy_names(
    router: &MultiServiceRouter,
    group: &str,
    case: &str,
) -> Vec<String> {
    let (status, body) = query(router, "DescribePolicies", &[("AutoScalingGroupName", group)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePolicies must answer 200, got {status}: {body}"
    );
    tag_values(&body, "PolicyName")
}

#[tokio::test]
async fn a_per_target_policy_follows_the_attachment_however_it_was_made() {
    for row in ROWS {
        let case = row.case;
        let (router, engine) = emulator();
        create_launch_template(&router, TEMPLATE).await;
        let subnet = seed_subnets(&engine, 1)
            .into_iter()
            .next()
            .expect("one seeded subnet");
        let vpc_id = crate::support::vpc_of(&router, &subnet).await;
        let target_group = create_target_group(
            &router,
            "tg-label-spellings",
            80,
            TARGET_TYPE_INSTANCE,
            &vpc_id,
        )
        .await;
        let resource_label = resource_label_for(&target_group);
        let group = "asg-resource-label-spellings";
        create_group(&router, group, row, &target_group).await;
        attach(&router, group, row, &target_group).await;

        let served = "tracked-while-attached";
        let (status, body) = put_policy(&router, group, served, &resource_label).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a label naming the group's own attachment must be served, got \
             {status}: {body}"
        );
        assert_eq!(
            described_policy_names(&router, group, case).await,
            vec![served.to_string()],
            "case {case:?}: the served put must leave the policy to read"
        );

        detach(&router, group, row, &target_group).await;

        let (status, body) = put_policy(&router, group, "tracked-once-detached", &resource_label)
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: the same put must be refused once the association is gone, got \
             {status}: {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            (answered.0.as_str(), answered.1.as_str()),
            (VALIDATION_ERROR, NOT_ATTACHED),
            "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
        );
        let reported = described_policy_names(&router, group, case).await;
        assert_eq!(
            reported,
            vec![served.to_string()],
            "case {case:?}: only the policy put while the target group was attached may be read \
             back, got {reported:?}"
        );
    }
}
