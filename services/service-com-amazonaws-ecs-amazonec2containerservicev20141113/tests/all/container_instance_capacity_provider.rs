// SPDX-License-Identifier: CC0-1.0

//! WHICH capacity provider a registered container instance belongs to, driven end to end over
//! the shared wire harness in [`crate::ecs_wire`] with Amazon EC2 and Amazon EC2 Auto Scaling
//! mounted beside this service on one engine — so every host is a machine launched through
//! those services' OWN APIs and every value asserted is read back through
//! `ListContainerInstances` and `DescribeContainerInstances`.
//!
//! # The rule under test
//!
//! > A container instance reports as its `capacityProviderName` the capacity provider whose
//! > Auto Scaling group LAUNCHED the machine the registration is of, and none for a machine no
//! > provider's group launched.
//!
//! `ContainerInstance$capacityProviderName` is "The capacity provider that's associated with
//! the container instance", and the association a machine has is the group it came up in: a
//! provider over a caller's own capacity is the named binding onto ONE Auto Scaling group
//! (`AutoScalingGroupProvider$autoScalingGroupArn`, "The Amazon Resource Name (ARN) that
//! identifies the Auto Scaling group, or the Auto Scaling group name"), so an instance that
//! group launched is that provider's capacity — whereas a machine its owner launched itself
//! belongs to no group and so to no provider, however the cluster it joins is associated with
//! providers of its own.
//!
//! # What the rows span
//!
//! The table differs along what the rule generalises over: HOW the machine came up — launched
//! by the group a capacity provider binds onto, launched by a group no provider binds, and
//! launched by the caller outside any group — all three into the same cluster, which is
//! associated with the provider throughout. The case after the table is the same estate once
//! the provider is DELETED: a binding that is gone is no association, so the host that group
//! launched reports no provider either.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    auto_scaling, auto_scaling_group_arn, create_cluster, ec2_element, ec2_form,
    emulator_with_ec2, list, ok, poll_until, string, xml_element, SIGNED_REGION,
};

/// The cluster every host below joins.
const CLUSTER: &str = "providerhostbinding";

/// The AMI every launch boots. Well-formed (`ami-<17 hexadecimal digits>`), which is all a
/// launch needs; which AMI carries the container agent is not a fact this emulator publishes.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The instance type every host is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// `ContainerInstance$status` of a registered host.
const ACTIVE: &str = "ACTIVE";

/// The provider over one of the caller's groups, and the two groups: the one it binds onto and
/// one no provider binds.
const PROVIDER: &str = "providerhostbindingcp";
const BOUND_GROUP: &str = "providerhostbinding-bound-asg";
const UNBOUND_GROUP: &str = "providerhostbinding-unbound-asg";

/// How the machine of one row came up.
#[derive(Debug, Clone, Copy)]
enum CameUpAs {
    /// Launched by the Auto Scaling group the capacity provider binds onto.
    GroupOfTheProvider,
    /// Launched by an Auto Scaling group no capacity provider binds.
    GroupOfNoProvider,
    /// Launched by the caller, outside any group.
    CallersOwnLaunch,
}

/// One row: how the machine came up, and the provider its registration must report.
struct Row {
    case: &'static str,
    came_up_as: CameUpAs,
    reports: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "launched by the group the capacity provider binds onto",
        came_up_as: CameUpAs::GroupOfTheProvider,
        reports: Some(PROVIDER),
    },
    Row {
        case: "launched by a group no capacity provider binds",
        came_up_as: CameUpAs::GroupOfNoProvider,
        reports: None,
    },
    Row {
        case: "launched by the caller, outside any group",
        came_up_as: CameUpAs::CallersOwnLaunch,
        reports: None,
    },
];

/// The user data a host is launched with: the documented shell line that appends the container
/// agent's `ECS_CLUSTER` assignment to its configuration file, base64 as a launch carries it.
fn launched_into(cluster: &str) -> String {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD.encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ))
}

/// Create the launch template `group` launches from, through Amazon EC2's own API.
async fn create_launch_template(router: &MultiServiceRouter, group: &str, case: &str) -> String {
    let template = format!("{group}-lt");
    let user_data = launched_into(CLUSTER);
    ec2_form(
        router,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", template.as_str()),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ("LaunchTemplateData.UserData", user_data.as_str()),
        ],
        case,
    )
    .await;
    template
}

/// Create one Auto Scaling group holding no capacity, through that service's own API.
async fn create_group(router: &MultiServiceRouter, group: &str, case: &str) {
    let template = create_launch_template(router, group, case).await;
    let zone = format!("{SIGNED_REGION}a");
    auto_scaling(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("LaunchTemplate.LaunchTemplateName", template.as_str()),
            ("MinSize", "0"),
            ("MaxSize", "1"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", zone.as_str()),
        ],
        case,
    )
    .await;
}

/// Raise `group` to one instance, the way its OWNER adds capacity to a group whose managed
/// scaling is off, and answer the instance id Amazon EC2 Auto Scaling reports for it.
async fn scale_out(router: &MultiServiceRouter, group: &str, case: &str) -> String {
    auto_scaling(
        router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("DesiredCapacity", "1"),
            ("MinSize", "0"),
        ],
        case,
    )
    .await;
    let described = auto_scaling(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
        case,
    )
    .await;
    xml_element(&described, "InstanceId")
        .unwrap_or_else(|| panic!("case {case:?}: no instance of {group} in {described}"))
}

/// Launch ONE instance into the cluster through Amazon EC2's own API, outside any group, and
/// answer its instance id.
async fn launch_outside_a_group(router: &MultiServiceRouter, case: &str) -> String {
    let user_data = launched_into(CLUSTER);
    let launched = ec2_form(
        router,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", INSTANCE_TYPE),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("UserData", user_data.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&launched, "instanceId", case)
}

/// The container instances of the cluster, as a client reads them: `ListContainerInstances` and
/// then `DescribeContainerInstances` — never out of a store.
async fn described_hosts(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let listing = ok(
        router,
        "ListContainerInstances",
        json!({ "cluster": CLUSTER, "status": ACTIVE }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listing, "containerInstanceArns", case)
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    if arns.is_empty() {
        return Vec::new();
    }
    let body = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": CLUSTER, "containerInstances": arns }),
        case,
    )
    .await;
    list(&body, "containerInstances", case)
}

/// The host of the machine `instance_id`, once it has registered: the registration is the
/// agent's own and owed by the clock, so the suite waits for the CONDITION.
async fn settled_host(router: &MultiServiceRouter, instance_id: &str, case: &str) -> Value {
    poll_until(
        case,
        &format!("the machine {instance_id} to register as a container instance"),
        || async {
            described_hosts(router, case)
                .await
                .into_iter()
                .find(|host| {
                    host["ec2InstanceId"].as_str() == Some(instance_id)
                        && host["status"].as_str() == Some(ACTIVE)
                        && host["agentConnected"].as_bool() == Some(true)
                })
                .unwrap_or(Value::Null)
        },
        |host| !host.is_null(),
    )
    .await
}

#[tokio::test]
async fn a_registered_host_reports_the_capacity_provider_whose_group_launched_it() {
    let case = "the container-instance capacity-provider table";
    let router = emulator_with_ec2();
    create_cluster(&router, CLUSTER, case).await;
    create_group(&router, BOUND_GROUP, case).await;
    create_group(&router, UNBOUND_GROUP, case).await;
    let group_arn = auto_scaling_group_arn(&router, BOUND_GROUP, case).await;
    ok(
        &router,
        "CreateCapacityProvider",
        json!({
            "name": PROVIDER,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group_arn,
                "managedScaling": { "status": "DISABLED" },
                "managedTerminationProtection": "DISABLED",
            },
        }),
        case,
    )
    .await;
    ok(
        &router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": [PROVIDER],
            "defaultCapacityProviderStrategy": [
                { "capacityProvider": PROVIDER, "weight": 1, "base": 0 },
            ],
        }),
        case,
    )
    .await;

    let mut provider_host = String::new();
    for row in ROWS {
        let case = row.case;
        let instance_id = match row.came_up_as {
            CameUpAs::GroupOfTheProvider => scale_out(&router, BOUND_GROUP, case).await,
            CameUpAs::GroupOfNoProvider => scale_out(&router, UNBOUND_GROUP, case).await,
            CameUpAs::CallersOwnLaunch => launch_outside_a_group(&router, case).await,
        };
        let host = settled_host(&router, &instance_id, case).await;
        let reported = host["capacityProviderName"].as_str();
        assert_eq!(
            reported, row.reports,
            "case {case:?}: expected the host of {instance_id} to report capacityProviderName \
             {:?}, got {host}",
            row.reports
        );
        if matches!(row.came_up_as, CameUpAs::GroupOfTheProvider) {
            provider_host = string(&host, "containerInstanceArn", case);
        }
    }

    // The same estate once the BINDING is gone: a deleted provider is no association, so the
    // host its group launched reports none either.
    let case = "the provider that launched the host is deleted";
    ok(
        &router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": [],
            "defaultCapacityProviderStrategy": [],
        }),
        case,
    )
    .await;
    ok(
        &router,
        "DeleteCapacityProvider",
        json!({ "capacityProvider": PROVIDER }),
        case,
    )
    .await;
    let body = ok(
        &router,
        "DescribeContainerInstances",
        json!({ "cluster": CLUSTER, "containerInstances": [provider_host.clone()] }),
        case,
    )
    .await;
    let host = list(&body, "containerInstances", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the host {provider_host} back"));
    assert!(
        host.get("capacityProviderName").is_none_or(Value::is_null),
        "case {case:?}: expected the host {provider_host} to report no capacity provider once \
         the provider was deleted, got {host}"
    );
}
