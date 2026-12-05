// SPDX-License-Identifier: CC0-1.0

//! Draining a host the cluster's capacity was LAUNCHED as moves the service work off it,
//! driven end to end over the shared wire harness in [`crate::ecs_wire`] with the Amazon EC2
//! service mounted beside this one on the same engine — so every host is launched through
//! EC2's OWN API rather than registered by hand, and every value asserted is read back
//! through `ListContainerInstances`, `DescribeContainerInstances`, `ListTasks`,
//! `DescribeTasks` and `DescribeServices`.
//!
//! # The rule under test
//!
//! > A RUNNING Amazon EC2 instance of the account whose user data configures the container
//! > agent with a cluster of the account is a registered container instance of that cluster —
//! > `ACTIVE`, with its agent connected, reporting its own `ec2InstanceId` — and
//! > `UpdateContainerInstancesState` with `DRAINING` then takes that host out of service:
//! > "Amazon ECS prevents new tasks from being scheduled for placement on the container
//! > instance and replacement service tasks are started on other container instances in the
//! > cluster if the resources are available". So each service task the drained host carried is
//! > stopped by the scheduler (`Task$stopCode` `ServiceSchedulerInitiated`, "the service
//! > scheduler initiated the stop") while still recording that host as the one that hosted it
//! > (`Task$containerInstanceArn`), a replacement under a NEW task ARN runs on a host that is
//! > still `ACTIVE`, the service is back at its desired count with nothing pending, and the
//! > drained host keeps `DRAINING` with no running and no pending tasks of its own. A task of
//! > the service on a host that was NOT drained is left where it is.
//!
//! # What the rows span
//!
//! One test per row, so each row converges on its own cluster: the rows differ along the
//! number of hosts the launches give the cluster (two and three) and the service's DESIRED
//! COUNT (one and two). Between them they cover a drain that empties the service's only task,
//! a drain that leaves a sibling task running on a host that stays `ACTIVE`, and a drain whose
//! replacement has to double up on the one host that is left.
//!
//! Every wait here ends on the CONDITION a client polls for
//! ([`crate::ecs_wire::poll_until`]), never on a span of the clock: the registration a launch
//! earns and the relocation a drain owes are both the clock's.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    count, create_cluster, ec2_element, ec2_form, emulator_with_ec2, list, ok, poll_until, string,
    SIGNED_REGION,
};

/// The AMI every launch below boots. Well-formed (`ami-<17 hexadecimal digits>`), which is all
/// a launch needs; which AMI carries the container agent is not a fact this emulator
/// publishes, so the registration is not keyed on it.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The instance type every host below is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// The instance profile a launch carries, as the documented ECS-on-EC2 setup names one.
const INSTANCE_PROFILE_ARN: &str = "arn:aws:iam::000000000000:instance-profile/ecsInstanceRole";

/// `ContainerInstance$status` of a registered host, and of one taken out of service.
const ACTIVE: &str = "ACTIVE";
const DRAINING: &str = "DRAINING";

/// `Task$lastStatus` of a task that is running, and of one that has stopped.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The `TaskStopCode` the service scheduler's own stop carries
/// (`smithy_query(query="shape", shape="com.amazonaws.ecs#TaskStopCode")` -> ...,
/// `ServiceSchedulerInitiated`, ...). Spelled out here rather than imported, so a wrong
/// constant in the implementation cannot make a row pass.
const SERVICE_SCHEDULER_INITIATED: &str = "ServiceSchedulerInitiated";

/// The user data a host is launched with: the documented shell line that appends the container
/// agent's `ECS_CLUSTER` assignment to its configuration file, base64 as a launch carries it
/// ("user data must be base64-encoded", `RunInstancesRequest$UserData`).
fn launched_into(cluster: &str) -> String {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD.encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ))
}

/// One VPC and one subnet of the account, created through Amazon EC2's own API, which is where
/// the hosts of a row are launched.
async fn network(router: &MultiServiceRouter, cidr: &str, case: &str) -> String {
    let vpc = ec2_element(
        &ec2_form(router, "CreateVpc", &[("CidrBlock", cidr)], case).await,
        "vpcId",
        case,
    );
    let subnet_cidr = cidr.replace("0.0/16", "1.0/24");
    let zone = format!("{SIGNED_REGION}a");
    let created = ec2_form(
        router,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", subnet_cidr.as_str()),
            ("AvailabilityZone", zone.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&created, "subnetId", case)
}

/// Launch ONE instance into `subnet` configured for `cluster`, and answer its instance id.
async fn launch(router: &MultiServiceRouter, subnet: &str, cluster: &str, case: &str) -> String {
    let user_data = launched_into(cluster);
    let launched = ec2_form(
        router,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", INSTANCE_TYPE),
            ("SubnetId", subnet),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("IamInstanceProfile.Arn", INSTANCE_PROFILE_ARN),
            ("UserData", user_data.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&launched, "instanceId", case)
}

/// The container instances of `cluster`, as a client reads them: the listing first, then
/// `DescribeContainerInstances` over what it answered.
async fn described_hosts(router: &MultiServiceRouter, cluster: &str, case: &str) -> Vec<Value> {
    let listed = ok(
        router,
        "ListContainerInstances",
        json!({ "cluster": cluster }),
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
    let body = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": arns }),
        case,
    )
    .await;
    list(&body, "containerInstances", case)
}

/// One container instance of `cluster` by ARN.
async fn described_host(
    router: &MultiServiceRouter,
    cluster: &str,
    host: &str,
    case: &str,
) -> Value {
    let body = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": [host] }),
        case,
    )
    .await;
    list(&body, "containerInstances", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the host {host} back, got {body}"))
}

/// The tasks `arns` names, as `DescribeTasks` reports them.
async fn described_tasks(
    router: &MultiServiceRouter,
    cluster: &str,
    arns: &[String],
    case: &str,
) -> Vec<Value> {
    if arns.is_empty() {
        return Vec::new();
    }
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": arns }),
        case,
    )
    .await;
    list(&body, "tasks", case)
}

/// The tasks of `service` that are still wanted running, as a client reads them.
async fn wanted_tasks(
    router: &MultiServiceRouter,
    cluster: &str,
    service: &str,
    case: &str,
) -> Vec<Value> {
    let listed = ok(
        router,
        "ListTasks",
        json!({ "cluster": cluster, "serviceName": service, "desiredStatus": RUNNING }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listed, "taskArns", case)
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    described_tasks(router, cluster, &arns, case).await
}

/// The `taskArn` of a described task.
fn task_arn(task: &Value, case: &str) -> String {
    string(task, "taskArn", case)
}

/// The `containerInstanceArn` a described task records — the host that hosts it, which a task
/// placed on a cluster's own registered capacity always names.
fn task_host(task: &Value, case: &str) -> String {
    string(task, "containerInstanceArn", case)
}

/// Register one revision whose containers share the host's networking (`bridge`), which is
/// what an EC2-launch-type service runs, with the smallest reservation a container can make.
async fn register_definition(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "containerDefinitions": [{
                "name": "app",
                "image": "public.ecr.aws/docker/library/busybox:1.36",
                "essential": true,
                "cpu": 64,
                "memory": 64,
                "command": ["sh", "-c", "sleep infinity"],
            }],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// ONE row of the table: the hosts the launches give the cluster and the service's desired
/// count, on a cluster and a network of the row's own.
struct Row {
    /// What the row is about, carried into every assertion.
    case: &'static str,
    /// The cluster the hosts join and the service runs in.
    cluster: &'static str,
    /// The service the row drains work away from, and the family it runs.
    service: &'static str,
    family: &'static str,
    /// The private network the row's hosts are launched into.
    cidr: &'static str,
    /// How many hosts the row launches.
    hosts: usize,
    /// How many tasks its service wants running.
    desired: i64,
}

/// Drive one row: launch the hosts, place the service on them, drain the host carrying one of
/// its tasks, and assert the whole rule over what the emulator persisted.
async fn a_drain_moves_the_service_work_off_the_host(row: Row) {
    let Row {
        case,
        cluster,
        service,
        family,
        cidr,
        hosts,
        desired,
    } = row;
    let router = emulator_with_ec2();
    create_cluster(&router, cluster, case).await;
    let subnet = network(&router, cidr, case).await;

    let mut launched = BTreeSet::new();
    for _ in 0..hosts {
        launched.insert(launch(&router, &subnet, cluster, case).await);
    }
    assert_eq!(
        launched.len(),
        hosts,
        "case {case:?}: expected the launches to mint {hosts} distinct instances, got \
         {launched:?}"
    );

    // The registration is the AGENT's, owed by the clock with no further client request, so
    // the wait is for the condition a client polls for.
    let registered = poll_until(
        case,
        &format!("the {hosts} launched instances to register as {ACTIVE}, connected hosts"),
        || async {
            json!({ "containerInstances": described_hosts(&router, cluster, case).await })
        },
        |body| {
            list(body, "containerInstances", case)
                .iter()
                .filter(|host| {
                    host["status"].as_str() == Some(ACTIVE)
                        && host["agentConnected"].as_bool() == Some(true)
                })
                .count()
                == hosts
        },
    )
    .await;
    let registered = list(&registered, "containerInstances", case);
    let joined: BTreeSet<String> = registered
        .iter()
        .map(|host| string(host, "ec2InstanceId", case))
        .collect();
    assert_eq!(
        joined, launched,
        "case {case:?}: expected each launched instance to be joined to a container instance \
         of {cluster}, got {joined:?} for {launched:?}"
    );
    let host_arns: BTreeSet<String> = registered
        .iter()
        .map(|host| string(host, "containerInstanceArn", case))
        .collect();

    let definition = register_definition(&router, family, case).await;
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": cluster,
            "serviceName": service,
            "taskDefinition": definition,
            "desiredCount": desired,
            "launchType": "EC2",
            "deploymentConfiguration": {"minimumHealthyPercent": 100, "maximumPercent": 200},
        }),
        case,
    )
    .await;

    // The placement the scheduler owes: `desired` tasks RUNNING on the cluster's own hosts.
    let placed = poll_until(
        case,
        &format!("the service to hold {desired} {RUNNING} tasks on its registered hosts"),
        || async { json!({ "tasks": wanted_tasks(&router, cluster, service, case).await }) },
        |body| {
            let tasks = list(body, "tasks", case);
            tasks.len() == desired as usize
                && tasks
                    .iter()
                    .all(|task| task["lastStatus"].as_str() == Some(RUNNING))
        },
    )
    .await;
    let placed = list(&placed, "tasks", case);
    for task in &placed {
        let host = task_host(task, case);
        assert!(
            host_arns.contains(&host),
            "case {case:?}: expected the task to be hosted by one of {host_arns:?}, got {host:?}"
        );
    }

    // The host of one of those tasks is the one drained; the tasks ON it are the ones the
    // scheduler has to replace, and any sibling task elsewhere is the control.
    let drained = task_host(&placed[0], case);
    let doomed: BTreeSet<String> = placed
        .iter()
        .filter(|task| task_host(task, case) == drained)
        .map(|task| task_arn(task, case))
        .collect();
    let untouched: BTreeSet<String> = placed
        .iter()
        .filter(|task| task_host(task, case) != drained)
        .map(|task| task_arn(task, case))
        .collect();

    let answered = ok(
        &router,
        "UpdateContainerInstancesState",
        json!({
            "cluster": cluster,
            "containerInstances": [&drained],
            "status": DRAINING,
        }),
        case,
    )
    .await;
    assert!(
        list(&answered, "failures", case).is_empty(),
        "case {case:?}: expected the drain of {drained:?} to report no failures, got {answered}"
    );
    let updated = list(&answered, "containerInstances", case);
    assert_eq!(
        updated.len(),
        1,
        "case {case:?}: expected the drain to answer the one host it named, got {answered}"
    );
    assert_eq!(
        updated[0]["status"].as_str(),
        Some(DRAINING),
        "case {case:?}: expected the drain to report the status it stored, got {answered}"
    );

    // ...and then the relocation: the service back at its desired count, nothing of it on the
    // drained host, every replacement under a task ARN the drain had not already placed there.
    let relocated = poll_until(
        case,
        &format!(
            "the service's {desired} {RUNNING} tasks to sit off {drained:?} under new task ARNs"
        ),
        || async { json!({ "tasks": wanted_tasks(&router, cluster, service, case).await }) },
        |body| {
            let tasks = list(body, "tasks", case);
            tasks.len() == desired as usize
                && tasks.iter().all(|task| {
                    task["lastStatus"].as_str() == Some(RUNNING)
                        && task_host(task, case) != drained
                        && !doomed.contains(&task_arn(task, case))
                })
        },
    )
    .await;
    let relocated: BTreeSet<String> = list(&relocated, "tasks", case)
        .iter()
        .map(|task| task_arn(task, case))
        .collect();
    assert!(
        untouched.is_subset(&relocated),
        "case {case:?}: a task of the service on a host that was not drained stays where it \
         is, expected {untouched:?} among {relocated:?}"
    );

    // Each task the drained host carried is on its way out BY THE SCHEDULER, still recording
    // the host that hosted it.
    let doomed_arns: Vec<String> = doomed.iter().cloned().collect();
    let stopped = poll_until(
        case,
        &format!("the tasks {doomed_arns:?} of the drained host to reach {STOPPED}"),
        || async {
            json!({ "tasks": described_tasks(&router, cluster, &doomed_arns, case).await })
        },
        |body| {
            let tasks = list(body, "tasks", case);
            tasks.len() == doomed_arns.len()
                && tasks
                    .iter()
                    .all(|task| task["lastStatus"].as_str() == Some(STOPPED))
        },
    )
    .await;
    for task in list(&stopped, "tasks", case) {
        assert_eq!(
            (
                task["stopCode"].as_str(),
                task["containerInstanceArn"].as_str(),
            ),
            (Some(SERVICE_SCHEDULER_INITIATED), Some(drained.as_str())),
            "case {case:?}: expected the stop of a drained host's task to be the scheduler's \
             and to keep naming {drained:?}, got {task}"
        );
    }

    // The service is back where it was asked to be...
    let reported = poll_until(
        case,
        &format!("the service to report {desired} running and none pending"),
        || async {
            json!({
                "services": list(
                    &ok(
                        &router,
                        "DescribeServices",
                        json!({ "cluster": cluster, "services": [service] }),
                        case,
                    )
                    .await,
                    "services",
                    case,
                )
            })
        },
        |body| {
            list(body, "services", case).first().is_some_and(|reported| {
                count(reported, "runningCount", case) == desired
                    && count(reported, "pendingCount", case) == 0
            })
        },
    )
    .await;
    assert!(
        !list(&reported, "services", case).is_empty(),
        "case {case:?}: expected the service {service} to be reported, got {reported}"
    );

    // ...and the drained host keeps that status, carrying no work of its own.
    let host = poll_until(
        case,
        &format!("the drained host {drained:?} to carry no running or pending task"),
        || async { described_host(&router, cluster, &drained, case).await },
        |host| {
            count(host, "runningTasksCount", case) == 0 && count(host, "pendingTasksCount", case) == 0
        },
    )
    .await;
    assert_eq!(
        host["status"].as_str(),
        Some(DRAINING),
        "case {case:?}: expected the drained host to stay {DRAINING}, got {host}"
    );
}

/// RULE, the smallest estate it holds of: two launched hosts and a service of one task, where
/// the drain empties the only task the service has.
#[tokio::test]
async fn draining_the_host_of_a_single_task_service_relocates_it() {
    a_drain_moves_the_service_work_off_the_host(Row {
        case: "two launched hosts, a service of one task",
        cluster: "draincapacityone",
        service: "draincapacityone-service",
        family: "draincapacityone-family",
        cidr: "10.71.0.0/16",
        hosts: 2,
        desired: 1,
    })
    .await;
}

/// RULE, where the replacement has to double up: two launched hosts and a service of two
/// tasks, so the one host left ACTIVE takes every task the drained host carried.
#[tokio::test]
async fn draining_one_of_two_hosts_relocates_every_task_it_carried() {
    a_drain_moves_the_service_work_off_the_host(Row {
        case: "two launched hosts, a service of two tasks",
        cluster: "draincapacitypair",
        service: "draincapacitypair-service",
        family: "draincapacitypair-family",
        cidr: "10.72.0.0/16",
        hosts: 2,
        desired: 2,
    })
    .await;
}

/// RULE, with capacity to spare: three launched hosts and a service of two tasks, where a
/// sibling task on a host that stays ACTIVE is left where it is.
#[tokio::test]
async fn draining_one_of_three_hosts_leaves_the_other_tasks_where_they_are() {
    a_drain_moves_the_service_work_off_the_host(Row {
        case: "three launched hosts, a service of two tasks",
        cluster: "draincapacitytrio",
        service: "draincapacitytrio-service",
        family: "draincapacitytrio-family",
        cidr: "10.73.0.0/16",
        hosts: 3,
        desired: 2,
    })
    .await;
}
