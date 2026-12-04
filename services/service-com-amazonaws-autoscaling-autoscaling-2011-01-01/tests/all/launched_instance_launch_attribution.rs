// SPDX-License-Identifier: CC0-1.0

//! WHO launched an instance of an Auto Scaling group, as Amazon EC2 reports it: the requester
//! the reservation names.
//!
//! RULE under test: an instance of a group is launched by a request Amazon EC2 Auto Scaling
//! makes ON THE CALLER'S BEHALF, so the reservation that launch created names the service that
//! made it — "the ID of the requester that launched the instances on your behalf (for example,
//! Amazon Web Services Management Console or Auto Scaling)" (`Reservation$RequesterId`). A
//! launch a CLIENT makes for itself has no requester to name, so that reservation carries the
//! member not at all — which is what attributes an instance to the group that launched it
//! rather than to the account that owns it.
//!
//! The idempotency token the same launch carried is the other half of that attribution, held
//! to its own rule in `launched_instance_client_token`, which drives the table below.
//!
//! The rows span what the rule generalises over: which launch SOURCE the group names (a launch
//! template by name, by id with an explicit version, and a mixed instances policy), how the
//! capacity was asked for (by the create and by a later `SetDesiredCapacity`), how many
//! instances one capacity change launches (one and two), and where the group places them (its
//! subnets and an Availability Zone alone). So no row is the specification.
//!
//! Both services are mounted on ONE engine and driven over their own wire protocols — awsQuery
//! for Auto Scaling, ec2Query for Amazon EC2 — so what these assertions read is what a client
//! is given, read back through the service that OWNS the instances.

use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::support::{
    borrowed, create_launch_template, described_group_until, ec2_query, emulator, p, query,
    seed_subnets, tag_value, tag_values, REGION, SEEDED_IMAGE_ID,
};

/// Which launch source the group names.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Source {
    /// `LaunchTemplate.LaunchTemplateName`.
    TemplateByName,
    /// `LaunchTemplate.LaunchTemplateId` with the version Amazon EC2 assigned the template.
    TemplateByIdAndVersion,
    /// A mixed instances policy naming the same template.
    MixedPolicy,
}

/// Which capacity change launched the instances.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AskedBy {
    /// `CreateAutoScalingGroup`'s own `DesiredCapacity`.
    Create,
    /// A later `SetDesiredCapacity`.
    SetDesiredCapacity,
}

/// Where the group places its instances.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Placed {
    /// `VPCZoneIdentifier` over this many seeded subnets.
    Subnets(usize),
    /// `AvailabilityZones` naming one zone of the Region, with no subnet at all.
    ZoneAlone,
}

/// One row of the table: one group, and the capacity change that launches its instances.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    pub(crate) source: Source,
    pub(crate) asked_by: AskedBy,
    pub(crate) placed: Placed,
    /// How much capacity the group is asked for, which is how many instances it launches.
    pub(crate) capacity: usize,
}

/// The ONE table both halves of the attribution are held to: a launch a group made is a launch
/// a group made however its source is named, however its capacity was asked for, however many
/// instances it placed and wherever it placed them.
pub(crate) fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a template named by name, capacity asked for by the create, two instances \
                   over two subnets",
            source: Source::TemplateByName,
            asked_by: AskedBy::Create,
            placed: Placed::Subnets(2),
            capacity: 2,
        },
        Row {
            case: "a template named by id and version, capacity asked for by \
                   SetDesiredCapacity, one instance in one subnet",
            source: Source::TemplateByIdAndVersion,
            asked_by: AskedBy::SetDesiredCapacity,
            placed: Placed::Subnets(1),
            capacity: 1,
        },
        Row {
            case: "a mixed instances policy, capacity asked for by SetDesiredCapacity, two \
                   instances in a zone with no subnet",
            source: Source::MixedPolicy,
            asked_by: AskedBy::SetDesiredCapacity,
            placed: Placed::ZoneAlone,
            capacity: 2,
        },
    ]
}

/// Create the group `row` describes under a name of its own and answer the instance ids its
/// capacity change launched, once the group reports all of them.
pub(crate) async fn launched_group_instances(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    index: usize,
    row: &Row,
) -> Vec<String> {
    let case = row.case;
    let template = format!("lt-attribution-{index}");
    let (template_id, template_version) = create_launch_template(router, &template).await;
    let group = format!("asg-attribution-{index}");

    let mut params: Vec<(String, String)> = vec![
        p("AutoScalingGroupName", group.clone()),
        p("MinSize", "0"),
        p("MaxSize", row.capacity.to_string()),
    ];
    match row.source {
        Source::TemplateByName => {
            params.push(p("LaunchTemplate.LaunchTemplateName", template.clone()));
        }
        Source::TemplateByIdAndVersion => {
            params.push(p("LaunchTemplate.LaunchTemplateId", template_id));
            params.push(p("LaunchTemplate.Version", template_version));
        }
        Source::MixedPolicy => {
            params.push(p(
                "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification\
                 .LaunchTemplateName",
                template.clone(),
            ));
        }
    }
    match row.placed {
        Placed::Subnets(count) => {
            let subnets = seed_subnets(engine, count);
            let identifier = subnets
                .iter()
                .map(|subnet| subnet.id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            params.push(p("VPCZoneIdentifier", identifier));
        }
        Placed::ZoneAlone => params.push(p("AvailabilityZones.member.1", first_zone())),
    }
    if matches!(row.asked_by, AskedBy::Create) {
        params.push(p("DesiredCapacity", row.capacity.to_string()));
    }
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );
    if matches!(row.asked_by, AskedBy::SetDesiredCapacity) {
        let capacity = row.capacity.to_string();
        let (status, body) = query(
            router,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", group.as_str()),
                ("DesiredCapacity", capacity.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: SetDesiredCapacity expected 200, got {status}: {body}"
        );
    }

    // Looked for again until the group reports the capacity it was asked for, so the ids are
    // the ones the capacity change really placed however fast the host runs.
    let body = described_group_until(
        router,
        case,
        &group,
        &format!("reported {} instance(s)", row.capacity),
        |body| tag_values(body, "InstanceId").len() == row.capacity,
    )
    .await;
    let instance_ids = tag_values(&body, "InstanceId");
    assert_eq!(
        instance_ids.len(),
        row.capacity,
        "case {case:?}: expected {} launched instance(s), got {instance_ids:?}",
        row.capacity
    );
    instance_ids
}

/// The first Availability Zone of the Region, from Amazon EC2's own catalog for it rather than
/// written out here.
fn first_zone() -> String {
    ec2::availability_zones_in_region(REGION)
        .first()
        .map(|zone| zone.zone_name.clone())
        .expect("the Region has Availability Zones")
}

/// What Amazon EC2 reports for ONE instance id: the `ClientToken` of the instance and the
/// `RequesterId` of the reservation it sits in, each `None` when the reply carries no such
/// member.
///
/// Read off a `DescribeInstances` that named exactly that instance, so both members belong to
/// it and to no other.
pub(crate) async fn attribution(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> (Option<String>, Option<String>) {
    let (status, body) =
        ec2_query(router, "DescribeInstances", &[p("InstanceId.1", instance_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances({instance_id}) expected 200, got {status}: {body}"
    );
    let tokens = tag_values(&body, "clientToken");
    let requesters = tag_values(&body, "requesterId");
    assert!(
        tokens.len() <= 1 && requesters.len() <= 1,
        "case {case:?}: one instance reports at most one of each member, got {tokens:?} and \
         {requesters:?} in {body}"
    );
    (tokens.into_iter().next(), requesters.into_iter().next())
}

/// RULE: the reservation of every instance a group launched names the requester that launched
/// it, and names the same one on every read.
#[tokio::test]
async fn the_reservation_of_a_group_s_instance_names_its_requester() {
    let (router, engine) = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        for instance_id in launched_group_instances(&router, &engine, index, row).await {
            let (_, requester) = attribution(&router, case, &instance_id).await;
            let requester = requester.unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the reservation of {instance_id} must name its requester, \
                     got no member"
                )
            });
            assert!(
                !requester.is_empty(),
                "case {case:?}: the reservation of {instance_id} must name its requester, got \
                 {requester:?}"
            );
            // The requester is a fact of the launch, so a later read reports the same one:
            // nothing about it is minted per read.
            let (_, again) = attribution(&router, case, &instance_id).await;
            assert_eq!(
                again.as_deref(),
                Some(requester.as_str()),
                "case {case:?}: {instance_id} must name the same requester on every read, got \
                 {again:?} after {requester:?}"
            );
        }
    }
}

/// The other side of the rule: an instance a CLIENT launched for itself has no requester to
/// name, so the two launches are told apart by the member rather than by the instance's id.
#[tokio::test]
async fn an_instance_the_client_launched_itself_names_no_requester() {
    let case = "a client's own RunInstances beside a group's launch";
    let (router, engine) = emulator();
    let row = Row {
        case,
        source: Source::TemplateByName,
        asked_by: AskedBy::Create,
        placed: Placed::Subnets(1),
        capacity: 1,
    };
    let instance_ids = launched_group_instances(&router, &engine, 0, &row).await;
    let group_instance = instance_ids
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: the group must report its instance"));
    let subnet = seed_subnets(&engine, 1)
        .first()
        .map(|subnet| subnet.id.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the account must hold a subnet"));

    // The client's own launch, made through Amazon EC2's own wire in the same account.
    let (status, body) = ec2_query(
        &router,
        "RunInstances",
        &[
            p("ImageId", SEEDED_IMAGE_ID),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("SubnetId", subnet),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances expected 200, got {status}: {body}"
    );
    let own_instance = tag_value(&body, "instanceId");
    assert!(
        !own_instance.is_empty(),
        "case {case:?}: RunInstances must report the instance it launched, got {body}"
    );

    let (_, group_requester) = attribution(&router, case, group_instance).await;
    assert!(
        group_requester
            .as_deref()
            .is_some_and(|requester| !requester.is_empty()),
        "case {case:?}: the group's instance {group_instance} must name its requester, got \
         {group_requester:?}"
    );
    let (own_token, own_requester) = attribution(&router, case, &own_instance).await;
    assert_eq!(
        own_requester, None,
        "case {case:?}: the client's own launch {own_instance} names no requester, got \
         {own_requester:?}"
    );
    // The client supplied no token either, which EC2 renders as the empty member rather than
    // as a token of somebody else's launch.
    assert_eq!(
        own_token.as_deref(),
        Some(""),
        "case {case:?}: the client's own launch {own_instance} carried no token, got \
         {own_token:?}"
    );
}
