// SPDX-License-Identifier: CC0-1.0

//! WHICH target group a target-tracking policy's `ResourceLabel` may name — driven end to end
//! over the wire this service speaks (`awsQuery`), with Amazon EC2 and Elastic Load Balancing
//! v2 on the same engine, so the target groups the labels name are the account's own records.
//!
//! RULE: "you can't specify a resource label unless the target group is attached to the Auto
//! Scaling group" (`PredefinedMetricSpecification$ResourceLabel`) — the series such a label
//! names is counted over the TARGETS of that target group, which a group's instances are only
//! while the group is attached to it. So a put whose label names a target group the group is
//! not attached to is refused HTTP 400 `ValidationError` with the service's own sentence,
//! nothing is stored and the group's policy read reports no such policy; a put whose label
//! names one of the group's own attachments is served and read back.
//!
//! The label is "the final portion of the load balancer ARN and the final portion of the
//! target group ARN into a single value, separated by a forward slash (/)" (same member), so
//! the attachment is decided on its TARGET-GROUP half.
//!
//! The rows differ along what the rule generalises over: WHY the label is not one of the
//! group's attachments (a target group of the account that the group is not attached to, one
//! no account holds, a label naming no target group at all), WHICH of several attachments it
//! names, what the load-balancer half carries, and whether the attachment is still in place
//! when the put arrives.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, create_target_group, emulator, p, query,
    resource_label_for, seed_subnets, tag_value, tag_values, xml_unescape,
    LOAD_BALANCER_LABEL_PORTION,
};

/// The launch template every group here launches from, created over Amazon EC2's own wire.
const TEMPLATE: &str = "lt-resource-label-attachment";

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence AWS refuses such a put with, written out here rather than imported, so a
/// wrong constant in the implementation cannot make this suite pass.
const NOT_ATTACHED: &str = "Target group not attached to the Auto Scaling group";

/// The wire prefix a target-tracking put carries its predefined metric under.
const PREDEFINED: &str = "TargetTrackingConfiguration.PredefinedMetricSpecification";

/// The `TargetTypeEnum` of every target group here: an Auto Scaling group's own instances are
/// `instance` targets.
const TARGET_TYPE_INSTANCE: &str = "instance";

/// Which target group one row's label names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Labelled {
    /// The target group the group is attached to.
    Attached,
    /// That same target group, behind another load balancer's portion.
    AttachedUnderAnotherLoadBalancer,
    /// A SECOND attachment of the group.
    SecondAttachment,
    /// A target group of the account the group is NOT attached to.
    AnotherTargetGroupOfTheAccount,
    /// A target group no account holds.
    AbsentTargetGroup,
    /// A label naming no target group at all.
    NoTargetGroup,
}

/// One row: the case, which target group the label names, and whether the put is refused.
struct Row {
    case: &'static str,
    labelled: Labelled,
    refused: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the label of the target group the group is attached to",
        labelled: Labelled::Attached,
        refused: false,
    },
    Row {
        case: "that attachment behind another load balancer's portion",
        labelled: Labelled::AttachedUnderAnotherLoadBalancer,
        refused: false,
    },
    Row {
        case: "a second attachment of the same group",
        labelled: Labelled::SecondAttachment,
        refused: false,
    },
    Row {
        case: "a target group of the account the group is not attached to",
        labelled: Labelled::AnotherTargetGroupOfTheAccount,
        refused: true,
    },
    Row {
        case: "a target group no account holds",
        labelled: Labelled::AbsentTargetGroup,
        refused: true,
    },
    Row {
        case: "a label naming no target group at all",
        labelled: Labelled::NoTargetGroup,
        refused: true,
    },
];

/// The target groups one emulator of this suite holds: the two the group is attached to, and
/// one of the account it is not.
struct TargetGroups {
    attached: String,
    second_attachment: String,
    unattached: String,
}

/// The `(code, message)` of a refusal, the message unescaped as it was worded.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// Create the three target groups, over the wire of the service that owns them.
async fn target_groups(
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
) -> TargetGroups {
    let subnet = seed_subnets(engine, 1)
        .into_iter()
        .next()
        .expect("one seeded subnet");
    let vpc_id = crate::support::vpc_of(router, &subnet).await;
    TargetGroups {
        attached: create_target_group(router, "tg-label-attached", 80, TARGET_TYPE_INSTANCE, &vpc_id)
            .await,
        second_attachment: create_target_group(
            router,
            "tg-label-second",
            8080,
            TARGET_TYPE_INSTANCE,
            &vpc_id,
        )
        .await,
        unattached: create_target_group(
            router,
            "tg-label-unattached",
            8081,
            TARGET_TYPE_INSTANCE,
            &vpc_id,
        )
        .await,
    }
}

/// The label one row states.
fn label(row: &Row, held: &TargetGroups) -> String {
    match row.labelled {
        Labelled::Attached => resource_label_for(&held.attached),
        Labelled::AttachedUnderAnotherLoadBalancer => {
            let attached = resource_label_for(&held.attached);
            let (_, target_group) = attached
                .split_once("/targetgroup/")
                .expect("the label names a target group");
            format!("app/other-alb/7788990011223344/targetgroup/{target_group}")
        }
        Labelled::SecondAttachment => resource_label_for(&held.second_attachment),
        Labelled::AnotherTargetGroupOfTheAccount => resource_label_for(&held.unattached),
        // An ARN of the published form that Elastic Load Balancing v2's own mint never
        // issued, so no account holds a target group under it.
        Labelled::AbsentTargetGroup => format!(
            "{LOAD_BALANCER_LABEL_PORTION}/targetgroup/tg-label-never-created/0123456789abcdef"
        ),
        Labelled::NoTargetGroup => LOAD_BALANCER_LABEL_PORTION.to_string(),
    }
}

/// Create the group, attached to its two target groups.
async fn create_group(router: &MultiServiceRouter, name: &str, held: &TargetGroups) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "0"),
        p("AvailabilityZones.member.1", "us-west-2a"),
        p("TargetGroupARNs.member.1", held.attached.clone()),
        p("TargetGroupARNs.member.2", held.second_attachment.clone()),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "the group {name:?} must be created, got {status}: {body}"
    );
}

/// The put one row makes, with the label it states.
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
async fn a_per_target_policy_names_a_target_group_the_group_is_attached_to() {
    for row in ROWS {
        let case = row.case;
        let (router, engine) = emulator();
        create_launch_template(&router, TEMPLATE).await;
        let held = target_groups(&router, &engine).await;
        let group = "asg-resource-label-attachment";
        create_group(&router, group, &held).await;

        let policy = "tracked";
        let (status, body) = put_policy(&router, group, policy, &label(row, &held)).await;
        if row.refused {
            assert_eq!(
                status, 400,
                "case {case:?}: a label naming no attachment of the group must be refused, got \
                 {status}: {body}"
            );
            let answered = refusal(&body);
            assert_eq!(
                (answered.0.as_str(), answered.1.as_str()),
                (VALIDATION_ERROR, NOT_ATTACHED),
                "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
            );
            assert!(
                described_policy_names(&router, group, case).await.is_empty(),
                "case {case:?}: the refused put must leave the group no policy to read"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: a label naming one of the group's attachments must be served, got \
             {status}: {body}"
        );
        assert_eq!(
            described_policy_names(&router, group, case).await,
            vec![policy.to_string()],
            "case {case:?}: the served put must leave the policy to read"
        );
    }
}

/// RULE, driven by the group's own STATE: the very same put is served while the target group
/// is attached and refused once it is detached, so the answer follows the attachments the
/// group holds rather than anything about the request.
#[tokio::test]
async fn detaching_the_target_group_refuses_the_same_put() {
    let (router, engine) = emulator();
    create_launch_template(&router, TEMPLATE).await;
    let held = target_groups(&router, &engine).await;
    let group = "asg-resource-label-detached";
    create_group(&router, group, &held).await;
    let resource_label = resource_label_for(&held.attached);

    let (status, body) = put_policy(&router, group, "tracked-while-attached", &resource_label).await;
    assert_eq!(
        status, 200,
        "the put naming an attachment must be served, got {status}: {body}"
    );

    let (status, body) = query(
        &router,
        "DetachLoadBalancerTargetGroups",
        &[
            ("AutoScalingGroupName", group),
            ("TargetGroupARNs.member.1", held.attached.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "detaching the target group must be served, got {status}: {body}"
    );

    let (status, body) = put_policy(&router, group, "tracked-once-detached", &resource_label).await;
    assert_eq!(
        status, 400,
        "the same put must be refused once the target group is detached, got {status}: {body}"
    );
    let answered = refusal(&body);
    assert_eq!(
        (answered.0.as_str(), answered.1.as_str()),
        (VALIDATION_ERROR, NOT_ATTACHED),
        "expected this rule's refusal, got {answered:?} with {body}"
    );
    let reported = described_policy_names(&router, group, "detached").await;
    assert_eq!(
        reported,
        vec!["tracked-while-attached".to_string()],
        "only the policy put while the target group was attached may be read back, got \
         {reported:?}"
    );
}
