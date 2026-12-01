// SPDX-License-Identifier: CC0-1.0

//! WHEN the capacity an Amazon EC2 instance launched into a cluster gives that cluster is
//! there, driven over the shared wire harness in [`crate::ecs_wire`] with the Amazon EC2
//! service mounted beside this one on the same engine.
//!
//! # The rule under test
//!
//! > The registration is the AGENT's, and the agent runs ON the machine: it registers the
//! > instance once that machine is up. So the capacity is due no later than the instance's own
//! > `pending` -> `running` move — a client that has seen Amazon EC2 report the instance
//! > `running` already sees the cluster report it, `ACTIVE` and agent-connected, with no
//! > further wait.
//!
//! `RegisterContainerInstance` is "only used by the Amazon ECS agent", which "registers an EC2
//! instance into the specified cluster", and "the EC2 launch type runs your tasks on Amazon
//! EC2 instances registered to your cluster" — so until the cluster reports the instance,
//! nothing can be placed on it. What the instance is waiting for is its own bring-up and
//! nothing else: there is no step between the machine coming up and the agent on it reporting
//! in, so a caller that waited for the machine has waited for the capacity too.
//!
//! The rows differ along what the rule generalises over: how many machines one launch brings
//! up, and which instance type they are.
//!
//! Nothing here asserts on the clock: each case waits for the CONDITION Amazon EC2 answers
//! (the instance reporting `running`) and then reads Amazon ECS ONCE, so what it proves is the
//! ORDER of the two — the capacity is never behind the machine.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    create_cluster, ec2_form, emulator_with_ec2, list, ok, poll_until, string, SIGNED_REGION,
};

/// The cluster every launch of this suite joins.
const CLUSTER: &str = "promptcapacity";

/// The AMI every launch boots. Well-formed, which is all a launch needs: which AMI carries the
/// container agent is not a fact this emulator publishes.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// `ContainerInstance$status` of a registered instance.
const ACTIVE: &str = "ACTIVE";

/// How Amazon EC2's `DescribeInstances` spells the state of a machine that is UP — the move
/// its own clock owes a launch.
const RUNNING_STATE: &str = "<name>running</name>";

/// One row: what the launch brings up.
struct Row {
    case: &'static str,
    instance_type: &'static str,
    /// How many machines the one launch asks for.
    count: usize,
    /// The CIDRs the row's own network is cut from, so each row launches into a network of its
    /// own.
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "one machine",
        instance_type: "t3.micro",
        count: 1,
        vpc_cidr: "10.70.0.0/16",
        subnet_cidr: "10.70.0.0/20",
    },
    Row {
        case: "two machines of one launch",
        instance_type: "t3.micro",
        count: 2,
        vpc_cidr: "10.71.0.0/16",
        subnet_cidr: "10.71.0.0/20",
    },
    Row {
        case: "one larger machine",
        instance_type: "m5.4xlarge",
        count: 1,
        vpc_cidr: "10.72.0.0/16",
        subnet_cidr: "10.72.0.0/20",
    },
];

/// Create one VPC and subnet for `row`, through Amazon EC2's own API, and answer the subnet's
/// id.
async fn network(router: &MultiServiceRouter, row: &Row) -> String {
    let vpc = crate::ecs_wire::ec2_element(
        &ec2_form(router, "CreateVpc", &[("CidrBlock", row.vpc_cidr)], row.case).await,
        "vpcId",
        row.case,
    );
    let zone = format!("{SIGNED_REGION}a");
    let subnet = ec2_form(
        router,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", row.subnet_cidr),
            ("AvailabilityZone", zone.as_str()),
        ],
        row.case,
    )
    .await;
    crate::ecs_wire::ec2_element(&subnet, "subnetId", row.case)
}

/// Launch `row.count` machines into `subnet`, configured for [`CLUSTER`] the documented way
/// ("echo ECS_CLUSTER=<cluster> >> /etc/ecs/ecs.config" in the user data, base64 as a launch
/// carries it), and answer the instance ids Amazon EC2 minted.
async fn launch(router: &MultiServiceRouter, row: &Row, subnet: &str) -> Vec<String> {
    use ::base64::Engine as _;

    let user_data = ::base64::engine::general_purpose::STANDARD.encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={CLUSTER} >> /etc/ecs/ecs.config\n"
    ));
    let count = row.count.to_string();
    let launched = ec2_form(
        router,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", row.instance_type),
            ("SubnetId", subnet),
            ("MinCount", count.as_str()),
            ("MaxCount", count.as_str()),
            ("UserData", user_data.as_str()),
        ],
        row.case,
    )
    .await;
    let ids: Vec<String> = instance_ids(&launched);
    assert_eq!(
        ids.len(),
        row.count,
        "case {:?}: expected {} launched instance id(s), got {ids:?}",
        row.case,
        row.count
    );
    ids
}

/// Every `instanceId` an Amazon EC2 XML body carries, in the order it carries them.
fn instance_ids(xml: &str) -> Vec<String> {
    xml.split("<instanceId>")
        .skip(1)
        .filter_map(|rest| rest.split("</instanceId>").next())
        .map(str::to_string)
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

/// Whether Amazon EC2 reports every one of `ids` RUNNING as of now — read through that
/// service's own describe, which is also what materialises the bring-up its clock owes.
async fn all_running(router: &MultiServiceRouter, ids: &[String], case: &str) -> bool {
    let named: Vec<(String, String)> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (format!("InstanceId.{}", index + 1), id.clone()))
        .collect();
    let params: Vec<(&str, &str)> = named
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let described = ec2_form(router, "DescribeInstances", &params, case).await;
    described.matches(RUNNING_STATE).count() == ids.len()
}

/// The container instances [`CLUSTER`] reports NOW, as `DescribeContainerInstances` reports
/// them — one read, with nothing waited for between it and the read that found the machines
/// up.
async fn capacity(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let listed = ok(
        router,
        "ListContainerInstances",
        json!({ "cluster": CLUSTER }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listed, "containerInstanceArns", case)
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": CLUSTER, "containerInstances": arns }),
        case,
    )
    .await;
    list(&described, "containerInstances", case)
}

#[tokio::test]
async fn a_launched_machine_is_the_cluster_s_capacity_as_soon_as_it_is_up() {
    let router = emulator_with_ec2();
    create_cluster(&router, CLUSTER, "setup").await;

    let mut joined: BTreeSet<String> = BTreeSet::new();
    for row in ROWS {
        let case = row.case;
        let subnet = network(&router, row).await;
        let launched = launch(&router, row, &subnet).await;

        // Wait for the MACHINES, which is the one thing the capacity waits for: the condition
        // Amazon EC2 answers, looked for until it holds.
        poll_until(
            case,
            "Amazon EC2 to report every launched machine running",
            || async { json!(all_running(&router, &launched, case).await) },
            |reported| reported == &json!(true),
        )
        .await;

        // And now, with nothing waited for in between, the cluster already reports them.
        let reported = capacity(&router, case).await;
        joined.extend(launched.iter().cloned());
        let registered: BTreeSet<String> = reported
            .iter()
            .filter(|instance| {
                instance["status"].as_str() == Some(ACTIVE)
                    && instance["agentConnected"].as_bool() == Some(true)
            })
            .filter_map(|instance| instance["ec2InstanceId"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            registered, joined,
            "case {case:?}: expected the cluster to report every machine that is up as ACTIVE, \
             agent-connected capacity, got {reported:?}"
        );
        // Each of them carries the registration's own identity: the ARN of a container
        // instance of THIS cluster.
        for instance in &reported {
            let arn = string(instance, "containerInstanceArn", case);
            assert!(
                arn.contains(&format!("container-instance/{CLUSTER}/")),
                "case {case:?}: expected a container instance of {CLUSTER}, got {arn}"
            );
        }
    }
}
