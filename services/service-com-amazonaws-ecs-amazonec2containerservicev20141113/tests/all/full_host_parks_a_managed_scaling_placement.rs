// SPDX-License-Identifier: CC0-1.0

//! WHEN a placement routed through a capacity provider whose managed scaling Amazon ECS runs is
//! accepted and left WAITING for capacity, driven end to end over the shared wire harness in
//! [`crate::ecs_wire`] with Amazon EC2 and Amazon EC2 Auto Scaling mounted beside this service
//! on one engine.
//!
//! # The rule under test
//!
//! > A task routed through a capacity provider whose managed scaling Amazon ECS runs is ACCEPTED
//! > and left waiting for capacity whenever no container instance of its cluster can take THAT
//! > task — not only when the cluster holds no container instance at all. "Amazon ECS manages
//! > the scale-in and scale-out actions of the Auto Scaling group", so a cluster whose hosts are
//! > all full has nothing to place the task on in exactly the same way as one that holds none,
//! > and Amazon ECS answers both by adding capacity: the task is reported `PROVISIONING` with no
//! > failure of its own, it is what the group's capacity is raised for, and it is placed on the
//! > host that capacity brings. A placement that says where it runs any OTHER way — a launch
//! > type named outright, a provider whose managed scaling is off — is one nothing will acquire
//! > capacity for, so "if your cluster doesn't have any registered container instances with the
//! > required CPU units available, the task fails" and `RunTask` answers it with the failure the
//! > placement earned.
//!
//! `Failure$reason` for such a placement names the resource that ran out on the host it was
//! rejected on, and `Failure$arn` "the ARN of the failed resource"; `ManagedScaling$status`
//! "determines whether to use managed scaling for the capacity provider", which is the whole of
//! what tells the two apart.
//!
//! The rows differ along what the rule generalises over: HOW the placement says where it runs (a
//! strategy over a provider whose managed scaling is on, the same strategy over one whose
//! managed scaling is off, and a launch type named outright), against the same cluster state —
//! one registered host with no room left for the task.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    auto_scaling, create_cluster, ec2_form, emulator_with_ec2, identity_document,
    identity_document_signature, list, ok, poll_until, string, SIGNED_REGION,
};

/// The AMI the group's machines boot. Well-formed, which is all a launch needs.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The machine type they run as, whose registration offers room for the parked task.
const INSTANCE_TYPE: &str = "t3.micro";

/// The image every container of this suite names.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The program every container of this suite runs: it only WAITS, so the task that FILLS the
/// first host goes on holding it for as long as this suite reads the cluster.
const PROGRAM: &str = "sleep 1700";

/// What the registered host offers: enough for exactly one task of this suite.
const HOST_CPU_UNITS: i64 = 1024;
const HOST_MEMORY_MIB: i64 = 512;

/// What each task reserves — the task-level size its revision states. Its memory is the whole of
/// the host's, so the host has no room for a second one.
const TASK_CPU_UNITS: i64 = 256;
const TASK_MEMORY_MIB: i64 = 512;

/// `Task$lastStatus` members this suite names.
const PROVISIONING: &str = "PROVISIONING";
const RUNNING: &str = "RUNNING";

/// The structured `Failure$reason` a placement short of the host's memory earns.
const RESOURCE_MEMORY: &str = "RESOURCE:MEMORY";

/// The ports the agent holds for itself, reported beside the amounts —
/// `PortMapping$hostPort`: "the default reserved ports are 22 for SSH, the Docker ports 2375 and
/// 2376, and the Amazon ECS container agent ports 51678-51680".
const AGENT_PORTS: [&str; 6] = ["22", "2375", "2376", "51678", "51679", "51680"];

/// The user data a machine of the group is launched with: the documented shell line that
/// appends the container agent's `ECS_CLUSTER` assignment to its configuration file, base64 as a
/// launch carries it.
fn launched_into(cluster: &str) -> String {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD.encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ))
}

/// Register one container instance into `cluster` through the agent's own call, and answer its
/// ARN.
async fn register_host(
    router: &MultiServiceRouter,
    cluster: &str,
    ec2_instance_id: &str,
    case: &str,
) -> String {
    let registered = ok(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": cluster,
            "instanceIdentityDocument": identity_document(ec2_instance_id),
            "instanceIdentityDocumentSignature": identity_document_signature(),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": HOST_CPU_UNITS },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": HOST_MEMORY_MIB },
                { "name": "PORTS", "type": "STRINGSET", "stringSetValue": AGENT_PORTS },
            ],
        }),
        case,
    )
    .await;
    string(
        &registered["containerInstance"],
        "containerInstanceArn",
        case,
    )
}

/// Register one revision the cluster's own capacity runs, sized so that one task of it fills the
/// host above.
async fn register_revision(router: &MultiServiceRouter, family: &str, case: &str) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "cpu": TASK_CPU_UNITS.to_string(),
            "memory": TASK_MEMORY_MIB.to_string(),
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "cpu": TASK_CPU_UNITS,
                "memory": TASK_MEMORY_MIB,
                "command": ["sh", "-c", PROGRAM],
            }],
        }),
        case,
    )
    .await;
}

/// Create one Auto Scaling group of the account over a launch template that joins `cluster`, and
/// a capacity provider over it whose managed scaling is `managed_scaling`, associated with the
/// cluster.
async fn provider_over_a_group(
    router: &MultiServiceRouter,
    cluster: &str,
    group: &str,
    provider: &str,
    managed_scaling: &str,
    case: &str,
) {
    let template = format!("{group}-lt");
    ec2_form(
        router,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", template.as_str()),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ("LaunchTemplateData.UserData", &launched_into(cluster)),
        ],
        case,
    )
    .await;
    let zone = format!("{SIGNED_REGION}a");
    auto_scaling(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("LaunchTemplate.LaunchTemplateName", template.as_str()),
            ("MinSize", "0"),
            ("MaxSize", "2"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", zone.as_str()),
        ],
        case,
    )
    .await;
    ok(
        router,
        "CreateCapacityProvider",
        json!({
            "name": provider,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group,
                "managedScaling": { "status": managed_scaling, "targetCapacity": 100 },
            },
        }),
        case,
    )
    .await;
    let listed = ok(
        router,
        "DescribeClusters",
        json!({ "clusters": [cluster], "include": ["ATTACHMENTS"] }),
        case,
    )
    .await;
    let mut providers: Vec<Value> = list(&listed, "clusters", case)
        .first()
        .map(|cluster| {
            cluster["capacityProviders"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .unwrap_or_default();
    providers.push(json!(provider));
    ok(
        router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": cluster,
            "capacityProviders": providers,
            "defaultCapacityProviderStrategy": [],
        }),
        case,
    )
    .await;
}

/// One task, as `DescribeTasks` reports it.
async fn described_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    case: &str,
) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// Fill the one host of `cluster`: register it, register the revision and run one task on it,
/// waited until it is RUNNING so the host really holds it. Answers the host's ARN.
async fn filled_host(
    router: &MultiServiceRouter,
    cluster: &str,
    ec2_instance_id: &str,
    case: &str,
) -> String {
    create_cluster(router, cluster, case).await;
    let host = register_host(router, cluster, ec2_instance_id, case).await;
    register_revision(router, cluster, case).await;
    let run = ok(
        router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": cluster,
            "count": 1,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    assert_eq!(
        list(&run, "failures", case),
        Vec::<Value>::new(),
        "case {case:?}: expected the first task to be placed on the empty host, got {run}"
    );
    let first = string(
        &list(&run, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected one task, got {run}")),
        "taskArn",
        case,
    );
    poll_until(
        case,
        "the first task to reach RUNNING on the host it fills",
        || described_task(router, cluster, &first, case),
        |task| task["lastStatus"] == json!(RUNNING),
    )
    .await;
    host
}

/// RULE: a placement through a provider whose managed scaling Amazon ECS runs is accepted and
/// parked when the cluster's hosts are full, and the capacity Amazon ECS then acquires is what
/// it runs on.
#[tokio::test]
async fn a_full_cluster_parks_a_placement_whose_provider_can_acquire_capacity() {
    let case = "a cluster whose only host is full, placing through managed scaling";
    let router = emulator_with_ec2();
    let cluster = "fullhostparked";
    let full = filled_host(&router, cluster, "i-0cc00000000000001", case).await;
    provider_over_a_group(
        &router,
        cluster,
        "full-host-parked-asg",
        "fullhostparkedprovider",
        "ENABLED",
        case,
    )
    .await;

    // The placement the host has no room for: Amazon ECS can satisfy it by adding capacity, so
    // it is ACCEPTED, reported as still being provisioned, and earns no failure of its own.
    let run = ok(
        &router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": cluster,
            "count": 1,
            "capacityProviderStrategy": [
                { "capacityProvider": "fullhostparkedprovider", "weight": 1 },
            ],
        }),
        case,
    )
    .await;
    assert_eq!(
        list(&run, "failures", case),
        Vec::<Value>::new(),
        "case {case:?}: expected no failure for a placement Amazon ECS acquires capacity for, \
         got {run}"
    );
    let parked = list(&run, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task to be accepted, got {run}"));
    let parked_arn = string(&parked, "taskArn", case);
    assert_eq!(
        (
            parked["lastStatus"].clone(),
            parked["containerInstanceArn"].clone()
        ),
        (json!(PROVISIONING), Value::Null),
        "case {case:?}: expected the accepted task to be waiting for capacity on no host, got \
         {parked}"
    );

    // ...and the capacity Amazon ECS acquires for it is what it then runs on: a host of the
    // group, read back through `DescribeTasks`, and never the full one.
    let placed = poll_until(
        case,
        "the parked task to run on the capacity Amazon ECS acquired for it",
        || described_task(&router, cluster, &parked_arn, case),
        |task| task["lastStatus"] == json!(RUNNING),
    )
    .await;
    let host = string(&placed, "containerInstanceArn", case);
    assert_ne!(
        host, full,
        "case {case:?}: expected the task on the acquired host rather than the full one, got \
         {placed}"
    );
    let described = ok(
        &router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": [host.clone()] }),
        case,
    )
    .await;
    let acquired = list(&described, "containerInstances", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the acquired host back, got {described}"));
    assert_eq!(
        (
            acquired["status"].clone(),
            acquired["agentConnected"].clone(),
            acquired["runningTasksCount"].clone()
        ),
        (json!("ACTIVE"), json!(true), json!(1)),
        "case {case:?}: expected the acquired host to report the task it runs, got {acquired}"
    );
}

/// One row of the refusal table: how a placement against the same full cluster says where it
/// runs, when nothing will acquire capacity for it.
struct Refused {
    case: &'static str,
    cluster: &'static str,
    ec2_instance_id: &'static str,
    /// The `capacityProviderStrategy` the run carries and the managed-scaling status of the
    /// provider it names, or `None` for the row that names a launch type outright.
    through_a_provider: Option<&'static str>,
}

const REFUSED: &[Refused] = &[
    Refused {
        case: "the launch type named outright: nothing acquires capacity for it",
        cluster: "fullhostlaunchtype",
        ec2_instance_id: "i-0cc00000000000002",
        through_a_provider: None,
    },
    Refused {
        case: "a provider whose managed scaling is off: its capacity is its owner's",
        cluster: "fullhostunscaled",
        ec2_instance_id: "i-0cc00000000000003",
        through_a_provider: Some("DISABLED"),
    },
];

/// RULE (the other half): a placement nothing will acquire capacity for is answered with the
/// failure the full host earned, and places no task at all.
#[tokio::test]
async fn a_full_cluster_refuses_a_placement_nothing_will_acquire_capacity_for() {
    let router = emulator_with_ec2();
    for row in REFUSED {
        let case = row.case;
        let full = filled_host(&router, row.cluster, row.ec2_instance_id, case).await;
        let mut request = json!({
            "cluster": row.cluster,
            "taskDefinition": row.cluster,
            "count": 1,
        });
        match row.through_a_provider {
            Some(managed_scaling) => {
                let group = format!("{}-asg", row.cluster);
                let provider = format!("{}provider", row.cluster);
                provider_over_a_group(
                    &router,
                    row.cluster,
                    &group,
                    &provider,
                    managed_scaling,
                    case,
                )
                .await;
                request["capacityProviderStrategy"] =
                    json!([{ "capacityProvider": provider, "weight": 1 }]);
            }
            None => request["launchType"] = json!("EC2"),
        }
        let run = ok(&router, "RunTask", request, case).await;
        assert_eq!(
            list(&run, "tasks", case),
            Vec::<Value>::new(),
            "case {case:?}: expected no task placed on a cluster whose host is full, got {run}"
        );
        let failures = list(&run, "failures", case);
        // `Failure$arn` is "the ARN of the failed resource" — the host the placement was
        // rejected on, named by the id alone, which is the form Amazon ECS answers a placement
        // failure with.
        let host_id = full.rsplit('/').next().unwrap_or_default().to_string();
        assert_eq!(
            failures.len(),
            1,
            "case {case:?}: expected one failure, one per host the placement was refused on, \
             got {run}"
        );
        let failure = &failures[0];
        assert_eq!(
            failure["reason"],
            json!(RESOURCE_MEMORY),
            "case {case:?}: expected the resource that ran out on the host, got {failure}"
        );
        assert!(
            failure["arn"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!("container-instance/{host_id}"))),
            "case {case:?}: expected the failure to name the full host {full}, got {failure}"
        );
    }
}
