// SPDX-License-Identifier: CC0-1.0

//! What the activity log records when a launch the account's own Amazon EC2 store would not
//! make is asked for, and what the reads and the termination of the log's activities answer.
//!
//! Three rules are driven end to end here, each over the awsQuery wire against Auto Scaling
//! and Amazon EC2 on ONE engine:
//!
//! 1. **An instance is only ever launched with parameters the service that OWNS instances
//!    would accept, and a launch it would not make places nothing and records why.** The
//!    group's launch source is resolved at the instant of the launch, so a source that has
//!    become unusable since the group was configured is not a request to refuse but a launch
//!    that placed nothing: the activity reads `Failed`, its `StatusMessage` is that service's
//!    own sentence for what it would not accept followed by the launch that was therefore not
//!    made, its `Description` states what the launch set out to do and names that message as
//!    the status reason, and its `Details` state the placement the group would have launched
//!    into — "if an attempt to launch instances failed, the StatusCode value is Failed or
//!    Cancelled and the StatusMessage element in the response indicates the cause of the
//!    failure" (`DescribeScalingActivities`' own documentation). Nothing else is recorded for
//!    it: no instance exists, so no termination of one can be.
//! 2. **`DescribeScalingActivities` resolves the group it reports from against the groups the
//!    account HOLDS**, and a name it holds none under is refused `ValidationError` with the
//!    absent-group sentence this service states — a group that has since been deleted
//!    included. Asking for the activities of deleted groups ("indicates whether to include
//!    scaling activity from deleted Auto Scaling groups", `IncludeDeletedGroups`) is what
//!    admits them to the ACCOUNT-WIDE sweep, and what keeps the name of a group the account
//!    no longer holds from being refused.
//! 3. **`TerminateInstanceInAutoScalingGroup` answers the activity of the termination of
//!    every instance it was asked for**, including one whose termination was already under
//!    way: the activity is this operation's only output and the handle a caller follows the
//!    step through, and a step that has only started is nothing of the way through
//!    (`Progress` 0).
//!
//! The tables span what each rule generalises over: the FORM of the launch parameter Amazon
//! EC2 would not accept (an instance type at a size its catalog does not offer, a family
//! nothing publishes, a security group of another VPC of the account, each beside the
//! published value that must still launch), which name a read asks the
//! activity log for (never held, deleted, deleted with the opt-in, held, and the
//! account-wide sweep with and without it), and which member the termination request names
//! its instance in.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::support::{
    borrowed, ec2_query, element_body, emulator, list_members, p, query, seed_subnets, tag_value,
    tag_values, vpc_of, xml_unescape, SeededSubnet, REGION, SEEDED_IMAGE_ID, SEEDED_INSTANCE_TYPE,
};

/// How long this suite waits for a condition the clock owes before calling it a failure.
///
/// A BACKSTOP, not a wait: every loop below looks AGAIN until the condition holds, so this
/// only turns a state that never arrives into a failure instead of a hang.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The service-common error code this service answers a bad request under.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence every failed launch of a group's instance ends with, spelled out here rather
/// than imported so a wrong constant in the implementation cannot make a row pass.
const LAUNCH_FAILED: &str = "Launching EC2 instance failed.";

/// What one scaling activity reports.
#[derive(Debug, Clone)]
struct ReportedActivity {
    description: String,
    cause: String,
    status_code: String,
    status_message: String,
    progress: String,
    details: String,
    end_time: String,
}

/// Read one activity out of an XML block that carries exactly one.
fn activity_of(block: &str) -> ReportedActivity {
    ReportedActivity {
        description: xml_unescape(&tag_value(block, "Description")),
        cause: xml_unescape(&tag_value(block, "Cause")),
        status_code: tag_value(block, "StatusCode"),
        status_message: xml_unescape(&tag_value(block, "StatusMessage")),
        progress: tag_value(block, "Progress"),
        details: xml_unescape(&tag_value(block, "Details")),
        end_time: tag_value(block, "EndTime"),
    }
}

/// Every activity an `Activities` list reports, in document order.
fn reported_activities(body: &str) -> Vec<ReportedActivity> {
    list_members(body, "Activities")
        .iter()
        .map(|block| activity_of(block))
        .collect()
}

/// Read one group's scaling activities, newest first.
async fn activities_of(router: &MultiServiceRouter, group: &str) -> Vec<ReportedActivity> {
    let (status, body) = query(
        router,
        "DescribeScalingActivities",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeScalingActivities for {group} expected 200, got {status}: {body}"
    );
    reported_activities(&body)
}

/// Look again until the group's log holds exactly `wanted` activities, all of them finished,
/// and answer them.
async fn settled_activities(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: usize,
) -> Vec<ReportedActivity> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = activities_of(router, group).await;
        if reported.len() == wanted
            && reported
                .iter()
                .all(|activity| !activity.end_time.is_empty())
        {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {group} never settled at {wanted} activity(ies); last \
             read {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Look again until the account no longer holds `group`, or the deadline passes.
///
/// A forced delete of a group that still holds instances STARTS the delete — the group is
/// reported under `Status` "Delete in progress" until the instances it terminated have ended
/// — so a case about a name the account holds no group under waits for the record to go.
async fn group_gone(router: &MultiServiceRouter, case: &str, group: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = described(router, group).await;
        if tag_values(&body, "AutoScalingGroupName").is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deleted group {group} is still reported; last read {body}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Look again until the group reports exactly `wanted` instances in `state`, answering the
/// ids it last read.
async fn instances_in_state(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    state: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = described(router, group).await;
        let ids = tag_values(&body, "InstanceId");
        let states = tag_values(&body, "LifecycleState");
        let matching: Vec<String> = ids
            .iter()
            .zip(states.iter())
            .filter(|(_, held)| held.as_str() == state)
            .map(|(id, _)| id.clone())
            .collect();
        if matching.len() == wanted {
            return matching;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {group} never reported {wanted} instance(s) in {state}; \
             last read {states:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// What `DescribeAutoScalingGroups` reports for one group.
async fn described(router: &MultiServiceRouter, group: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeAutoScalingGroups for {group} expected 200, got {status}: {body}"
    );
    body
}

/// The placement document an activity about an instance of a group placed in `subnet` states.
///
/// SOURCE: the `Activity.Details` document Amazon EC2 Auto Scaling writes — a JSON object
/// whose members are `Availability Zone ID`, `Subnet ID` and `Availability Zone`, in that
/// order. Written out here rather than read from the implementation, with the zone's id taken
/// from Amazon EC2's own catalog for the Region.
fn expected_details(subnet: &SeededSubnet) -> String {
    let zone_id = ec2::availability_zones_in_region(REGION)
        .into_iter()
        .find(|zone| zone.zone_name == subnet.zone)
        .map(|zone| zone.zone_id)
        .unwrap_or_else(|| panic!("the Region {REGION} must hold the zone {}", subnet.zone));
    format!(
        "{{\"Availability Zone ID\":\"{zone_id}\",\"Subnet ID\":\"{}\",\
         \"Availability Zone\":\"{}\"}}",
        subnet.id, subnet.zone
    )
}

/// Create one launch template over Amazon EC2's own wire, stating the published image and
/// instance type every group here is configured with, and answer its name.
async fn create_template(router: &MultiServiceRouter, name: &str) {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", SEEDED_IMAGE_ID),
            p("LaunchTemplateData.InstanceType", SEEDED_INSTANCE_TYPE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateLaunchTemplate for {name:?} expected 200, got {status}: {body}"
    );
}

/// Add one version to a launch template over Amazon EC2's own wire, stating `instance_type`.
async fn create_template_version(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    instance_type: &str,
) {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", SEEDED_IMAGE_ID),
            p("LaunchTemplateData.InstanceType", instance_type),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion for {name:?} expected 200, got {status}: \
         {body}"
    );
}

/// Create one Auto Scaling group that floats on the newest version of `template`, placed in
/// `subnet`, holding `desired` instances.
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    template: &str,
    subnet: &SeededSubnet,
    desired: i32,
) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", desired.to_string()),
        p("VPCZoneIdentifier", subnet.id.clone()),
        p("LaunchTemplate.LaunchTemplateName", template),
        // The group floats on the template's newest version, so the launch reads whichever
        // version that word names at the instant it is made.
        p("LaunchTemplate.Version", "$Latest"),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup for {name:?} expected 200, got {status}: {body}"
    );
}

/// Ask the group for one instance.
async fn set_desired_capacity(router: &MultiServiceRouter, case: &str, name: &str, desired: i32) {
    let (status, body) = query(
        router,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", name),
            ("DesiredCapacity", &desired.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SetDesiredCapacity {desired} expected 200, got {status}: {body}"
    );
}

/// One row of the launch-parameter table: the instance type the group's launch source states
/// by the time the launch is made, and whether Amazon EC2 offers it.
struct TypeRow {
    case: &'static str,
    instance_type: &'static str,
    offered: bool,
}

/// RULE 1: a launch Amazon EC2 would not make places nothing and records the failure, with
/// the reason, the description, the placement and the two-clause cause of the step the group
/// took — while a launch it would make still places its instance.
#[tokio::test]
async fn a_launch_of_an_instance_type_amazon_ec2_does_not_offer_records_a_failed_activity() {
    // The forms the rule generalises over. The unoffered values are the two shapes an
    // instance type can miss the published catalog by; the control is the published type
    // every other group in this suite launches.
    let rows = [
        TypeRow {
            case: "a published family at a size it does not offer",
            instance_type: "t3.bogus",
            offered: false,
        },
        TypeRow {
            case: "a family nothing publishes at all",
            instance_type: "zz9.plural",
            offered: false,
        },
        TypeRow {
            case: "a published instance type",
            instance_type: SEEDED_INSTANCE_TYPE,
            offered: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let (router, engine) = emulator();
        let subnets = seed_subnets(&engine, 1);
        let template = format!("lt-launch-failure-{index}");
        create_template(&router, &template).await;
        let group = format!("asg-launch-failure-{index}");
        create_group(&router, row.case, &group, &template, &subnets[0], 0).await;
        // The launch source becomes what it is only AFTER the group was configured: the
        // version the group floats on is added here, so nothing but the launch itself can
        // judge it.
        create_template_version(&router, row.case, &template, row.instance_type).await;
        set_desired_capacity(&router, row.case, &group, 1).await;

        // One activity either way: the step the group took to meet the capacity it was
        // asked for, and no other.
        let settled = settled_activities(&router, row.case, &group, 1).await;
        let activity = settled[0].clone();

        if row.offered {
            assert_eq!(
                (activity.status_code.as_str(), activity.progress.as_str()),
                ("Successful", "100"),
                "case {:?}: an offered type must be launched, got {activity:?}",
                row.case
            );
            let launched = instances_in_state(&router, row.case, &group, "InService", 1).await;
            assert_eq!(
                activity.description,
                format!("Launching a new EC2 instance: {}", launched[0]),
                "case {:?}: the activity names the instance it launched, got {activity:?}",
                row.case
            );
            assert!(
                activity.status_message.is_empty(),
                "case {:?}: a launch that succeeded states no status message, got {activity:?}",
                row.case
            );
            continue;
        }

        // The reason is the owning service's own sentence for the value it would not accept,
        // followed by the launch that was therefore not made. Written out here, with the
        // type the launch source stated as its only variable part.
        let expected_message =
            format!("Invalid value '{}' for InstanceType. {LAUNCH_FAILED}", row.instance_type);
        assert_eq!(
            (activity.status_code.as_str(), activity.progress.as_str()),
            ("Failed", "100"),
            "case {:?}: a launch that placed nothing has failed, got {activity:?}",
            row.case
        );
        assert_eq!(
            activity.status_message, expected_message,
            "case {:?}: expected the reason {expected_message:?}, got {:?}",
            row.case, activity.status_message
        );
        assert_eq!(
            activity.description,
            format!("Launching a new EC2 instance.  Status Reason: {expected_message}"),
            "case {:?}: the description states what the launch set out to do and the status \
             reason, got {:?}",
            row.case,
            activity.description
        );
        assert_eq!(
            activity.details,
            expected_details(&subnets[0]),
            "case {:?}: the activity states the placement the launch was made for, got {:?}",
            row.case,
            activity.details
        );
        // The cause states the request that asked for the capacity and the step the group
        // took to meet it, in that order, separated the way this service separates clauses.
        let clauses: Vec<&str> = activity.cause.split("  ").collect();
        assert_eq!(
            clauses.len(),
            2,
            "case {:?}: expected the request's clause and the convergence's, got {:?}",
            row.case,
            activity.cause
        );
        assert!(
            clauses[1].ends_with(
                "an instance was started in response to a difference between desired and \
                 actual capacity, increasing the capacity from 0 to 1."
            ),
            "case {:?}: expected the convergence clause, got {:?}",
            row.case,
            clauses[1]
        );

        // And nothing was placed: the group holds no instance, so there is no second
        // activity for the termination of one.
        let body = described(&router, &group).await;
        assert!(
            tag_values(&body, "InstanceId").is_empty(),
            "case {:?}: a launch that failed leaves the group holding no instance, got {body}",
            row.case
        );
    }
}

/// Create one VPC of the account over Amazon EC2's own wire and answer its id.
async fn create_vpc(router: &MultiServiceRouter, case: &str, cidr_block: &str) -> String {
    let (status, body) = ec2_query(router, "CreateVpc", &[p("CidrBlock", cidr_block)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpc expected 200, got {status}: {body}"
    );
    let vpc_id = tag_value(&body, "vpcId");
    assert!(
        !vpc_id.is_empty(),
        "case {case:?}: CreateVpc must report the VPC's id, got {body}"
    );
    vpc_id
}

/// Create one security group of `vpc_id` over Amazon EC2's own wire and answer its id.
async fn create_security_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    vpc_id: &str,
) -> String {
    let (status, body) = ec2_query(
        router,
        "CreateSecurityGroup",
        &[
            p("GroupName", name),
            p("GroupDescription", "a security group of this account"),
            p("VpcId", vpc_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSecurityGroup expected 200, got {status}: {body}"
    );
    let group_id = tag_value(&body, "groupId");
    assert!(
        !group_id.is_empty(),
        "case {case:?}: CreateSecurityGroup must report the group's id, got {body}"
    );
    group_id
}

/// Add one version to a launch template over Amazon EC2's own wire, naming `security_group`
/// as the group every instance launched from it comes up in.
async fn create_template_version_with_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    security_group: &str,
) {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", SEEDED_IMAGE_ID),
            p("LaunchTemplateData.InstanceType", SEEDED_INSTANCE_TYPE),
            p("LaunchTemplateData.SecurityGroupId.1", security_group),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion for {name:?} expected 200, got {status}: \
         {body}"
    );
}

/// RULE 1, the other form a launch parameter can be one Amazon EC2 would not accept: a
/// security group cannot be applied to an interface in the network the instance is placed in.
/// The activity records that service's own sentence for the pair, and the launch places
/// nothing — while a group of the network the instances go in still launches.
#[tokio::test]
async fn a_launch_whose_security_group_is_in_another_vpc_records_a_failed_activity() {
    // (case, whether the security group the launch source names is one of the VPC the group
    // places into)
    let rows: &[(&str, bool)] = &[
        ("a security group of the VPC the group places into", true),
        ("a security group of another VPC of the account", false),
    ];

    for (index, (case, own_vpc)) in rows.iter().enumerate() {
        let (router, engine) = emulator();
        let subnets = seed_subnets(&engine, 1);
        let placed_in = vpc_of(&router, &subnets[0]).await;
        let security_group = if *own_vpc {
            create_security_group(&router, case, &format!("asg-launch-own-{index}"), &placed_in)
                .await
        } else {
            let other = create_vpc(&router, case, "10.90.0.0/16").await;
            create_security_group(&router, case, &format!("asg-launch-other-{index}"), &other).await
        };

        let template = format!("lt-launch-network-{index}");
        create_template(&router, &template).await;
        let group = format!("asg-launch-network-{index}");
        create_group(&router, case, &group, &template, &subnets[0], 0).await;
        // As above: the version naming the security group is added AFTER the group was
        // configured, so the launch itself is what judges it.
        create_template_version_with_group(&router, case, &template, &security_group).await;
        set_desired_capacity(&router, case, &group, 1).await;

        let settled = settled_activities(&router, case, &group, 1).await;
        let activity = settled[0].clone();
        if *own_vpc {
            assert_eq!(
                (activity.status_code.as_str(), activity.progress.as_str()),
                ("Successful", "100"),
                "case {case:?}: a group of the launch subnet's own VPC must be launched with, \
                 got {activity:?}"
            );
            instances_in_state(&router, case, &group, "InService", 1).await;
            continue;
        }

        // The owning service's own sentence for the pair it would not launch, written out
        // here: the ids of the security group and the subnet are its only variable parts,
        // followed by the launch that was therefore not made.
        let expected_message = format!(
            "Security group {security_group} and subnet {} belong to different networks. \
             {LAUNCH_FAILED}",
            subnets[0].id
        );
        assert_eq!(
            (activity.status_code.as_str(), activity.progress.as_str()),
            ("Failed", "100"),
            "case {case:?}: a launch that placed nothing has failed, got {activity:?}"
        );
        assert_eq!(
            activity.status_message, expected_message,
            "case {case:?}: expected the reason {expected_message:?}, got {:?}",
            activity.status_message
        );
        assert_eq!(
            activity.description,
            format!("Launching a new EC2 instance.  Status Reason: {expected_message}"),
            "case {case:?}: the description states what the launch set out to do and the \
             status reason, got {:?}",
            activity.description
        );
        assert_eq!(
            activity.details,
            expected_details(&subnets[0]),
            "case {case:?}: the activity states the placement the launch was made for, got \
             {:?}",
            activity.details
        );
        let body = described(&router, &group).await;
        assert!(
            tag_values(&body, "InstanceId").is_empty(),
            "case {case:?}: a launch that failed leaves the group holding no instance, got \
             {body}"
        );
    }
}

/// One row of the activity-read table: which name the read asks for, whether it asks for the
/// activities of deleted groups, and what it must answer: the refusal, or how many of the
/// account's activities it reports.
struct ReadRow {
    case: &'static str,
    /// Which group the read names, or none at all for the account-wide read.
    name: Name,
    include_deleted: bool,
    refused: bool,
    /// How many activities a read that is SERVED must report: `None` for one whose count is
    /// the account's own history (asserted as "at least one").
    activities: Option<usize>,
}

/// Which group a read names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    /// The group the account holds.
    Held,
    /// The group the account created and deleted.
    Deleted,
    /// A name no group of the account ever answered to.
    NeverHeld,
    /// No group at all: the account-wide read.
    AccountWide,
}

/// RULE 2: the activity log of a name the account holds no group under is refused, deleted
/// groups included — and the read that asks for the activities of deleted groups reaches
/// them.
#[tokio::test]
async fn the_activity_log_of_a_group_the_account_does_not_hold_is_refused() {
    let (router, engine) = emulator();
    let subnets = seed_subnets(&engine, 1);
    create_template(&router, "lt-activity-reads").await;

    let held = "asg-activity-read-held";
    let deleted = "asg-activity-read-deleted";
    for name in [held, deleted] {
        create_group(&router, name, name, "lt-activity-reads", &subnets[0], 1).await;
        instances_in_state(&router, name, name, "InService", 1).await;
    }
    let (status, body) = query(
        &router,
        "DeleteAutoScalingGroup",
        &[("AutoScalingGroupName", deleted), ("ForceDelete", "true")],
    )
    .await;
    assert_eq!(
        status, 200,
        "DeleteAutoScalingGroup for {deleted} expected 200, got {status}: {body}"
    );
    group_gone(&router, "the deleted group", deleted).await;
    let rows = [
        ReadRow {
            case: "the group the account holds",
            name: Name::Held,
            include_deleted: false,
            refused: false,
            activities: None,
        },
        ReadRow {
            case: "a name no group ever answered to",
            name: Name::NeverHeld,
            include_deleted: false,
            refused: true,
            activities: None,
        },
        ReadRow {
            case: "a name no group ever answered to, asking for deleted groups",
            name: Name::NeverHeld,
            include_deleted: true,
            refused: true,
            activities: None,
        },
        ReadRow {
            case: "the group the account deleted",
            name: Name::Deleted,
            include_deleted: false,
            refused: true,
            activities: None,
        },
        ReadRow {
            // RECORDED: asking for the activities of deleted groups is what keeps the name
            // of a group the account no longer holds from being refused, and what that name
            // then selects is nothing — the activities themselves are reported by the
            // account-wide read below, which this table asserts reports them.
            case: "the group the account deleted, asking for deleted groups",
            name: Name::Deleted,
            include_deleted: true,
            refused: false,
            activities: Some(0),
        },
        ReadRow {
            // And the account-wide read that asks for them is where a deleted group's own
            // activities are reached: the launch each group made, and the delete of the one
            // that is gone.
            case: "every group of the account, asking for deleted groups",
            name: Name::AccountWide,
            include_deleted: true,
            refused: false,
            activities: Some(3),
        },
        ReadRow {
            // Without the opt-in the sweep reports the held group's activity alone.
            case: "every group of the account",
            name: Name::AccountWide,
            include_deleted: false,
            refused: false,
            activities: Some(1),
        },
    ];

    for row in rows {
        let mut params = Vec::new();
        let named = match row.name {
            Name::Held => Some(held),
            Name::Deleted => Some(deleted),
            Name::NeverHeld => Some("asg-activity-read-never-held"),
            Name::AccountWide => None,
        };
        if let Some(name) = named {
            params.push(p("AutoScalingGroupName", name));
        }
        if row.include_deleted {
            params.push(p("IncludeDeletedGroups", "true"));
        }
        let (status, body) =
            query(&router, "DescribeScalingActivities", &borrowed(&params)).await;
        if !row.refused {
            assert_eq!(
                status, 200,
                "case {:?}: expected the read to be served, got {status}: {body}",
                row.case
            );
            let reported = reported_activities(&body);
            match row.activities {
                Some(wanted) => assert_eq!(
                    reported.len(),
                    wanted,
                    "case {:?}: expected {wanted} activities, got {reported:?}",
                    row.case
                ),
                None => assert!(
                    !reported.is_empty(),
                    "case {:?}: expected the group's own activities, got {body}",
                    row.case
                ),
            }
            continue;
        }
        let name = named.expect("a refused read names a group");
        assert_eq!(
            status, 400,
            "case {:?}: expected the read to be refused, got {status}: {body}",
            row.case
        );
        assert_eq!(
            tag_value(&body, "Code"),
            VALIDATION_ERROR,
            "case {:?}: expected {VALIDATION_ERROR}, got {body}",
            row.case
        );
        // The whole sentence, written out: the fixed absent-group text this service states,
        // with the name the request carried as its only variable part.
        let expected = format!("AutoScalingGroup name not found - AutoScalingGroup {name} not found");
        let message = xml_unescape(&tag_value(&body, "Message"));
        assert_eq!(
            message, expected,
            "case {:?}: expected {expected:?}, got {message:?}",
            row.case
        );
    }
}

/// RULE 3: every termination this operation is asked for is answered with its activity, the
/// one already under way included — the step a hook is holding the instance at — at the
/// milestone a step the group has begun is at.
#[tokio::test]
async fn a_termination_is_answered_with_its_activity_even_when_already_under_way() {
    // The two members a request names its instances in: one instance, or a list of them.
    for (index, named_as_list) in [false, true].into_iter().enumerate() {
        let case = if named_as_list {
            "named through InstanceIds"
        } else {
            "named through InstanceId"
        };
        let (router, engine) = emulator();
        let subnets = seed_subnets(&engine, 1);
        let template = format!("lt-restated-terminate-{index}");
        create_template(&router, &template).await;
        let group = format!("asg-restated-terminate-{index}");
        create_group(&router, case, &group, &template, &subnets[0], 1).await;
        let in_service = instances_in_state(&router, case, &group, "InService", 1).await;
        let instance_id = in_service[0].clone();

        let terminate = |decrement: bool| {
            let mut params = vec![
                p("AutoScalingGroupName", group.clone()),
                p(
                    "ShouldDecrementDesiredCapacity",
                    if decrement { "true" } else { "false" },
                ),
            ];
            if named_as_list {
                params.push(p("InstanceIds.member.1", instance_id.clone()));
            } else {
                params.push(p("InstanceId", instance_id.clone()));
            }
            params
        };

        let (status, body) = query(
            &router,
            "TerminateInstanceInAutoScalingGroup",
            &borrowed(&terminate(true)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first termination expected 200, got {status}: {body}"
        );
        let answered = answered_activity(case, &body, named_as_list);
        assert_eq!(
            (answered.status_code.as_str(), answered.progress.as_str()),
            ("InProgress", "0"),
            "case {case:?}: a termination that has just started is nothing of the way \
             through, got {answered:?}"
        );
        assert_eq!(
            answered.details,
            expected_details(&subnets[0]),
            "case {case:?}: the activity states where the instance it is taking out of \
             service is, got {answered:?}"
        );
        assert!(
            answered
                .cause
                .contains(&format!("instance {instance_id} was taken out of service in \
                     response to a user request, shrinking the capacity from 1 to 0.")),
            "case {case:?}: expected the cause of a termination a user asked for, got {:?}",
            answered.cause
        );

        // The same instance again, while it is still on its way out. A termination this
        // service carried through is a fact as soon as the call that asked for it answered,
        // so the state a LATER call can still find one leaving in is the one a termination
        // hook holds it in: the group below carries such a hook, so its member waits at
        // `Terminating:Wait` until that action is resolved.
        let held_group = format!("asg-restated-held-{index}");
        create_group(&router, case, &held_group, &template, &subnets[0], 1).await;
        let held_in_service = instances_in_state(&router, case, &held_group, "InService", 1).await;
        let held_instance = held_in_service[0].clone();
        let (status, body) = query(
            &router,
            "PutLifecycleHook",
            &[
                ("AutoScalingGroupName", held_group.as_str()),
                ("LifecycleHookName", "hold-the-termination"),
                (
                    "LifecycleTransition",
                    "autoscaling:EC2_INSTANCE_TERMINATING",
                ),
                ("HeartbeatTimeout", "3600"),
                ("DefaultResult", "CONTINUE"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutLifecycleHook expected 200, got {status}: {body}"
        );
        let terminate_held = |decrement: bool| {
            let mut params = vec![
                p("AutoScalingGroupName", held_group.clone()),
                p(
                    "ShouldDecrementDesiredCapacity",
                    if decrement { "true" } else { "false" },
                ),
            ];
            if named_as_list {
                params.push(p("InstanceIds.member.1", held_instance.clone()));
            } else {
                params.push(p("InstanceId", held_instance.clone()));
            }
            params
        };
        let (status, body) = query(
            &router,
            "TerminateInstanceInAutoScalingGroup",
            &borrowed(&terminate_held(true)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: terminating the held instance expected 200, got {status}: {body}"
        );
        let (status, body) = query(
            &router,
            "TerminateInstanceInAutoScalingGroup",
            &borrowed(&terminate_held(false)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the second termination expected 200, got {status}: {body}"
        );
        let restated = answered_activity(case, &body, named_as_list);
        assert_eq!(
            (
                restated.description.as_str(),
                restated.status_code.as_str(),
                restated.progress.as_str(),
                restated.cause.as_str(),
            ),
            (
                format!("Terminating EC2 instance: {held_instance}").as_str(),
                "InProgress",
                "0",
                "",
            ),
            "case {case:?}: expected the activity of the termination under way, at the \
             milestone a step the group has begun is at, got {restated:?}"
        );
        assert_eq!(
            restated.details,
            expected_details(&subnets[0]),
            "case {case:?}: the restated termination states the instance's placement, got \
             {restated:?}"
        );
        let described = described(&router, &held_group).await;
        assert_eq!(
            tag_value(&described, "DesiredCapacity"),
            "0",
            "case {case:?}: the capacity is decremented once per instance taken out of \
             service, got {described}"
        );
    }
}

/// The ONE activity an answer carries, in the member the form of the request selects: a
/// request naming one instance is answered `Activity`, a request naming a list `Activities`.
fn answered_activity(case: &str, body: &str, named_as_list: bool) -> ReportedActivity {
    if named_as_list {
        let reported = reported_activities(body);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected one activity per instance named, got {reported:?}"
        );
        return reported[0].clone();
    }
    let block = element_body(body, "Activity").unwrap_or_else(|| {
        panic!("case {case:?}: a request naming one instance is answered one Activity, got {body}")
    });
    activity_of(block)
}
