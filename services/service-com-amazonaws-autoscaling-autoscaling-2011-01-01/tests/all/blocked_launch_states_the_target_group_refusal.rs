// SPDX-License-Identifier: CC0-1.0

//! WHAT a scale-out blocked by an attached target group that was deleted out of band SAYS,
//! and that repairing the attachment lifts the block.
//!
//! THE RULE: Amazon EC2 Auto Scaling re-validates the target groups a group is attached to on
//! every launch, as a read over the whole attached SET, so a launch that would have to register
//! in a target group Elastic Load Balancing v2 no longer holds places nothing and records a
//! `Failed` scaling activity whose `StatusMessage` is Amazon EC2 Auto Scaling's own fixed text
//! for a target-group update it could not make, naming the still-attached target groups taken
//! from the group's own attachment records, then the refusal that service answers a read
//! SELECTING those target groups with — its collection-level `TargetGroupNotFound` sentence,
//! which carries no identifier of its own — beside the service, status and code an AWS SDK
//! renders for a failed call, and last the launch that therefore did not happen. Once the
//! attachment is repaired (the ARN that resolves to nothing detached, a live target group
//! attached) the capacity the group was owed is launched and registered where it is now
//! attached.
//!
//! The embedded refusal is not written out twice: each row asks Elastic Load Balancing v2
//! itself for the same selection over its own wire (`DescribeTargetGroups` naming exactly the
//! deleted ARNs) and asserts that what the activity carries is the status, the code and the
//! message that service answers — so the activity reports what a client would read from a call
//! of its own, whatever that service's wording is.
//!
//! The rows span what the rule generalises over: how many target groups are attached and how
//! many of them are gone (so how many identifiers travel in the fixed text), how the attachment
//! was made (named by the group's own create, or added by a later
//! `AttachLoadBalancerTargetGroups`), the target group's own protocol and port, how many
//! instances the group holds before the blocked change and how far that change reaches.
//!
//! The sibling suites own the neighbouring subjects: `blocked_capacity_change_holds_the_group`
//! owns the group a RETRIED blocked change leaves behind,
//! `launch_refused_by_an_attachment_of_another_vpc` owns the refusal of a target group that
//! does resolve, and `target_group_attachment_resolution` owns the attach that is refused on
//! its input.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, elbv2_query, emulator, list_members, p, query, seed_subnets,
    tag_value, tag_values, vpc_of, xml_unescape,
};

/// The `TargetTypeEnum` value of a target group whose targets are Amazon EC2 instances
/// (`TargetGroup$TargetType`: "`instance` - Targets are specified by instance ID"), which is
/// the only kind an Auto Scaling group's own instances are registered in.
const TARGET_TYPE_INSTANCE: &str = "instance";

/// Amazon EC2 Auto Scaling's own fixed text for a target-group update it could not make, which
/// the blocked launch's `StatusMessage` opens with — spelled out here rather than imported, so
/// a wrong constant in the implementation cannot make a row pass.
const FAILED_TARGET_GROUP_UPDATE: &str = "Failed to update target group";

/// The sentence Amazon EC2 Auto Scaling ends the message of a launch that did not happen with.
const LAUNCH_FAILED: &str = "Launching EC2 instance failed.";

/// How Elastic Load Balancing v2 is named in the refusal a caller of it reports — the name an
/// AWS SDK renders in the exception it raises for a failed call to that service.
const ELBV2_SERVICE_NAME: &str = "ElasticLoadBalancingV2";

/// The `StatusCode` of a scaling activity that failed, and the one of a successful launch.
const FAILED: &str = "Failed";

/// How long a row waits for a clock-owed move it depends on, and how often it looks: far above
/// the spans this service owes them, because the deadline is only here so a failure is a
/// failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// Where the attachment of the target group that is deleted out of band comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttachedBy {
    /// Named by the group's own `CreateAutoScalingGroup$TargetGroupARNs`.
    GroupCreate,
    /// Added afterwards by `AttachLoadBalancerTargetGroups`.
    LaterAttach,
}

/// One row of the blocked-scale-out table.
struct Row {
    case: &'static str,
    /// The `Protocol` and `Port` the row's target groups are created with: a target group's
    /// traffic is its own, and the refusal is about the target group being gone rather than
    /// about what it carried.
    protocol: &'static str,
    port: i32,
    /// How many target groups the group is attached to, and how many of them — the first
    /// `gone`, in attachment order — are deleted out from under it.
    attached: usize,
    gone: usize,
    attached_by: AttachedBy,
    /// How many instances the group holds before the blocked change, and the capacity that
    /// change asks for.
    held: i32,
    asked: i32,
}

/// ROW 1: the group's only attached target group — a TCP one on the port a client reaches an
/// instance's shell on — is deleted, and the scale-out asks for one more instance.
#[tokio::test]
async fn a_blocked_scale_out_states_the_refusal_for_the_one_attached_target_group() {
    blocked_scale_out_states_the_refusal(
        1,
        Row {
            case: "the only attached target group, a TCP one, is gone",
            protocol: "TCP",
            port: 22,
            attached: 1,
            gone: 1,
            attached_by: AttachedBy::GroupCreate,
            held: 1,
            asked: 2,
        },
    )
    .await;
}

/// ROW 2: BOTH attached target groups are deleted, so the fixed text names two identifiers.
#[tokio::test]
async fn a_blocked_scale_out_names_every_attached_target_group_that_is_gone() {
    blocked_scale_out_states_the_refusal(
        2,
        Row {
            case: "both attached target groups are gone, so two identifiers are named",
            protocol: "HTTP",
            port: 80,
            attached: 2,
            gone: 2,
            attached_by: AttachedBy::GroupCreate,
            held: 1,
            asked: 2,
        },
    )
    .await;
}

/// ROW 3: the target group that is gone was attached by a LATER attach, one of two, and the
/// group already holds two instances.
#[tokio::test]
async fn a_blocked_scale_out_states_the_refusal_for_a_later_attachment() {
    blocked_scale_out_states_the_refusal(
        3,
        Row {
            case: "one of two target groups, attached by a later attach, is gone and the group \
                   holds two instances",
            protocol: "TLS",
            port: 443,
            attached: 2,
            gone: 1,
            attached_by: AttachedBy::LaterAttach,
            held: 2,
            asked: 3,
        },
    )
    .await;
}

/// Drive one row: the group settles on what it was configured for, an attachment is deleted out
/// of band, the scale-out is served and places nothing while stating why, and the client's own
/// repair lets the owed capacity land and register.
async fn blocked_scale_out_states_the_refusal(index: usize, row: Row) {
    let case = row.case;
    let (router, engine) = emulator();
    let subnets = seed_subnets(&engine, 1);
    let vpc = vpc_of(&router, &subnets[0]).await;
    let template = format!("lt-blocked-refusal-{index}");
    create_launch_template(&router, &template).await;

    // The target groups the group is attached to, in attachment order: the ones the create
    // names, and — for the row whose attachment is made later — the ones a following attach
    // adds.
    let mut attached: Vec<String> = Vec::new();
    for position in 0..row.attached {
        attached.push(
            target_group(
                &router,
                case,
                &format!("tg-blocked-refusal-{index}-{position}"),
                row.protocol,
                row.port,
                &vpc,
            )
            .await,
        );
    }
    let (at_create, later): (&[String], &[String]) = match row.attached_by {
        AttachedBy::GroupCreate => (attached.as_slice(), &[]),
        AttachedBy::LaterAttach => (&[], attached.as_slice()),
    };

    let group = format!("asg-blocked-refusal-{index}");
    let mut params = vec![
        p("AutoScalingGroupName", &group),
        p("LaunchTemplate.LaunchTemplateName", &template),
        p("MinSize", "0"),
        p("MaxSize", "6"),
        p("DesiredCapacity", row.held.to_string()),
        p("VPCZoneIdentifier", subnets[0].id.clone()),
        p("HealthCheckType", "EC2"),
    ];
    for (position, arn) in at_create.iter().enumerate() {
        params.push(p(
            format!("TargetGroupARNs.member.{}", position + 1).as_str(),
            arn.clone(),
        ));
    }
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group must be created, got {status} with {body:?}"
    );
    change_attachments(
        &router,
        case,
        &group,
        "AttachLoadBalancerTargetGroups",
        later,
    )
    .await;

    // Everything the group was configured for is in service and registered where it is
    // attached, which is the state the deletion then takes a target group away from.
    let before = settled(&router, case, &group, row.held).await;
    for arn in &attached {
        assert_eq!(
            registered_ids(&router, case, arn).await,
            sorted(&before),
            "case {case:?}: the target group {arn:?} must hold the group's instances before \
             anything is deleted"
        );
    }

    // The obstacle: the first `gone` attachments are deleted in the service that owns them,
    // out from under the group, which goes on reporting them.
    let gone: Vec<String> = attached.iter().take(row.gone).cloned().collect();
    for arn in &gone {
        let (status, body) =
            elbv2_query(&router, "DeleteTargetGroup", &[p("TargetGroupArn", arn)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: deleting the target group {arn:?} must succeed, got {status} with \
             {body:?}"
        );
    }

    // What Elastic Load Balancing v2 ITSELF answers a read selecting exactly those target
    // groups with: the refusal the group's activity has to carry, read off that service rather
    // than written out here.
    let refusal = selection_refusal(&router, case, &gone).await;
    let expected = format!(
        "{FAILED_TARGET_GROUP_UPDATE} {}: {} (Service: {ELBV2_SERVICE_NAME}, Status Code: {}, \
         Error Code: {}). {LAUNCH_FAILED}",
        gone.join(", "),
        refusal.message,
        refusal.status,
        refusal.code,
    );

    // The scale-out is SERVED, places nothing, and says why in those words.
    let (status, body) = query(
        &router,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", group.as_str()),
            ("DesiredCapacity", row.asked.to_string().as_str()),
            ("HonorCooldown", "false"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the blocked scale-out must be served, got {status} with {body:?}"
    );

    let failed = failed_messages(&router, case, &group).await;
    assert!(
        failed.contains(&expected),
        "case {case:?}: expected a {FAILED} activity stating {expected:?}, got {failed:?}"
    );
    let held = group_instances(&router, case, &group).await;
    assert_eq!(
        held.0, before,
        "case {case:?}: the blocked scale-out must leave the group holding the instances it had \
         ({before:?}), got {:?}",
        held.0
    );
    assert_eq!(
        held.2,
        row.asked.to_string(),
        "case {case:?}: the group records the capacity it was asked for ({}), got {:?}",
        row.asked,
        held.2
    );

    // The client's own repair: the ARNs that resolve to nothing come off, and a live target
    // group goes on.
    let fresh = target_group(
        &router,
        case,
        &format!("tg-blocked-refusal-fresh-{index}"),
        row.protocol,
        row.port,
        &vpc,
    )
    .await;
    change_attachments(
        &router,
        case,
        &group,
        "AttachLoadBalancerTargetGroups",
        std::slice::from_ref(&fresh),
    )
    .await;
    change_attachments(
        &router,
        case,
        &group,
        "DetachLoadBalancerTargetGroups",
        &gone,
    )
    .await;

    // The capacity the blocked change was owed lands, with nothing further asked for, and every
    // instance is a target of every target group the group is still attached to — the fresh one
    // included.
    let after = settled(&router, case, &group, row.asked).await;
    let live: Vec<String> = attached
        .iter()
        .filter(|arn| !gone.contains(arn))
        .chain(std::iter::once(&fresh))
        .cloned()
        .collect();
    for arn in &live {
        assert_eq!(
            registered_ids(&router, case, arn).await,
            sorted(&after),
            "case {case:?}: the target group {arn:?} must hold every instance of the group \
             ({after:?})"
        );
    }
}

/// The status, error code and message Elastic Load Balancing v2 answers a read SELECTING the
/// target groups `arns` with — its own refusal for exactly the selection the launch's
/// re-validation makes, asked over that service's own wire.
struct SelectionRefusal {
    status: u16,
    code: String,
    message: String,
}

async fn selection_refusal(
    router: &MultiServiceRouter,
    case: &str,
    arns: &[String],
) -> SelectionRefusal {
    let params: Vec<(String, String)> = arns
        .iter()
        .enumerate()
        .map(|(position, arn)| {
            p(
                format!("TargetGroupArns.member.{}", position + 1).as_str(),
                arn.clone(),
            )
        })
        .collect();
    let (status, body) = elbv2_query(router, "DescribeTargetGroups", &params).await;
    let code = tag_value(&body, "Code");
    let message = xml_unescape(&tag_value(&body, "Message"));
    assert!(
        status >= 400 && !code.is_empty() && !message.is_empty(),
        "case {case:?}: Elastic Load Balancing v2 must refuse a read selecting {arns:?}, got \
         {status} with {body:?}"
    );
    SelectionRefusal {
        status,
        code,
        message,
    }
}

/// Create one target group over Elastic Load Balancing v2's own wire, with the row's own
/// protocol and port, and answer the ARN that service minted.
async fn target_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    protocol: &str,
    port: i32,
    vpc_id: &str,
) -> String {
    let (status, body) = elbv2_query(
        router,
        "CreateTargetGroup",
        &[
            p("Name", name),
            p("TargetType", TARGET_TYPE_INSTANCE),
            p("Protocol", protocol),
            p("Port", port.to_string()),
            p("VpcId", vpc_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateTargetGroup {name:?} ({protocol}:{port}) must succeed, got {status} \
         with {body:?}"
    );
    let arn = tag_value(&body, "TargetGroupArn");
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateTargetGroup must report the target group's ARN, got {body:?}"
    );
    arn
}

/// Attach or detach `arns` through `action`, which must be served. A call with nothing to
/// change is not made at all.
async fn change_attachments(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    action: &str,
    arns: &[String],
) {
    if arns.is_empty() {
        return;
    }
    let mut params = vec![p("AutoScalingGroupName", group)];
    for (position, arn) in arns.iter().enumerate() {
        params.push(p(
            format!("TargetGroupARNs.member.{}", position + 1).as_str(),
            arn.clone(),
        ));
    }
    let (status, body) = query(router, action, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} of {arns:?} must be served, got {status} with {body:?}"
    );
}

/// The instances the group reports, their lifecycle states, and the `DesiredCapacity` it
/// reports.
async fn group_instances(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> (Vec<String>, Vec<String>, String) {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group {group:?} must be readable, got {status} with {body:?}"
    );
    (
        tag_values(&body, "InstanceId"),
        tag_values(&body, "LifecycleState"),
        tag_value(&body, "DesiredCapacity"),
    )
}

/// The `StatusMessage` of every activity the group reports whose `StatusCode` is `Failed`,
/// read inside each activity so a message is the one its own activity carries.
async fn failed_messages(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeScalingActivities",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the activities of {group:?} must be readable, got {status} with {body:?}"
    );
    list_members(&body, "Activities")
        .into_iter()
        .filter(|activity| tag_value(activity, "StatusCode") == FAILED)
        .map(|activity| xml_unescape(&tag_value(activity, "StatusMessage")))
        .collect()
}

/// The ids the target group `arn` holds as targets, as a client reads them off Elastic Load
/// Balancing v2's own `DescribeTargetHealth`, sorted so the comparison is about the set.
async fn registered_ids(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<String> {
    let (status, body) =
        elbv2_query(router, "DescribeTargetHealth", &[p("TargetGroupArn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeTargetHealth for {arn:?} must succeed, got {status} with {body:?}"
    );
    sorted(&tag_values(&body, "Id"))
}

/// `ids`, sorted: every comparison of registrations here is about the SET of instances.
fn sorted(ids: &[String]) -> Vec<String> {
    let mut sorted = ids.to_vec();
    sorted.sort();
    sorted
}

/// Look at the group until it holds `count` instances, every one of them `InService`, or
/// [`DEADLINE`] passes; answer their ids in the order it reports them.
async fn settled(router: &MultiServiceRouter, case: &str, group: &str, count: i32) -> Vec<String> {
    let wanted = usize::try_from(count).expect("a configured capacity is not negative");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (ids, states, _) = group_instances(router, case, group).await;
        if ids.len() == wanted && states.iter().all(|state| state == "InService") {
            return ids;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group must hold {wanted} instance(s) in service, got {ids:?} in \
             {states:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}
