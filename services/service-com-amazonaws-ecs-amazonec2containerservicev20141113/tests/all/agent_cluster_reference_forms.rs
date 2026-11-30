// SPDX-License-Identifier: CC0-1.0

//! WHICH CLUSTER an agent-configured Amazon EC2 host joins when the configuration names that
//! cluster in each FORM a `cluster` reference takes — driven end to end over the shared wire
//! harness in [`crate::ecs_wire`] with the Amazon EC2 service mounted beside this one on the
//! same engine, so every host is launched through EC2's OWN API and every value asserted is
//! read back through `ListContainerInstances`, `DescribeContainerInstances`, `StartTask` and
//! `DescribeTasks`.
//!
//! # The rule under test
//!
//! > A `cluster` reference names the same cluster in either form the member documents — "the
//! > short name or full Amazon Resource Name (ARN) of the cluster" — and the value the
//! > container agent is configured with IS such a reference
//! > (`RegisterContainerInstanceRequest$cluster`, which the agent passes straight through), so
//! > a host whose configuration names its cluster by ARN joins exactly the cluster a host
//! > naming it by short name joins. An ARN is a whole identifier: one whose Region or account
//! > segment is not this endpoint's names no cluster it can resolve ("Amazon ECS clusters are
//! > Region specific"), so a host configured with one joins nothing.
//!
//! # What the rows span
//!
//! The FORM the reference takes: the cluster's short name; the cluster's full ARN; an ARN whose
//! Region segment is another Region and one whose account segment is another account, each
//! naming a cluster this endpoint DOES hold, so a row that joined would prove the segments were
//! thrown away; and a well-formed ARN of this Region and account naming a cluster the account
//! does not hold. Each row has a cluster of its own, so what a row joined is read off that
//! cluster alone.
//!
//! # The behaviour behind the gate
//!
//! A second rule, exercised on the host joined BY ARN
//! ([`a_stale_report_never_moves_a_task_back_from_stopped`]) — the agent-reporting path such a
//! host exists for:
//!
//! > A task its own agent reports `STOPPED` is recorded `STOPPED` and wanted `STOPPED`
//! > (`Task$desiredStatus`), and a later report naming a stage BEHIND that one is a retry or a
//! > replay of a signal already delivered: the task's recorded status never moves backwards,
//! > whether the report is absorbed or refused as the client-class error the operation models.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    answered, create_cluster, ec2_element, ec2_form, emulator_with_ec2, list, ok, poll_until,
    string, ACCOUNT, SIGNED_REGION,
};

/// The AMI every launch boots. Well-formed (`ami-<17 hexadecimal digits>`), which is all a
/// launch needs; which AMI carries the container agent is not a fact this emulator publishes.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The instance type every host below is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// `ContainerInstance$status` of a registered host.
const ACTIVE: &str = "ACTIVE";

/// The file the agent reads its configuration out of on the instance it runs on.
const AGENT_CONFIG_PATH: &str = "/etc/ecs/ecs.config";

/// The statuses a task is reported at and read back under.
const PENDING: &str = "PENDING";
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The error codes `SubmitTaskStateChange` models at HTTP 400 — the client-class refusals a
/// report may legitimately earn (`smithy_query(query="operation",
/// operation="SubmitTaskStateChange")`: ClientException, ClusterNotFoundException,
/// InvalidParameterException; the two a stale report could be read as are these).
const CLIENT_CLASS_CODES: [&str; 2] = ["InvalidParameterException", "ClientException"];

/// A Region of this partition that is NOT the one these requests are signed for, so an ARN
/// carrying it is another Region's.
const ANOTHER_REGION: &str = "eu-central-1";

/// An account id that is not the one this emulator serves.
const ANOTHER_ACCOUNT: &str = "210987654321";

/// `bytes` as the base64 text that stands for them — the form `UserData` travels in ("user data
/// must be base64-encoded", `RunInstancesRequest$UserData`).
fn encoded(bytes: &[u8]) -> String {
    use ::base64::Engine as _;

    ::base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The cluster ARN `region` and `account` would mint for a cluster called `name`, as
/// `CreateCluster` spells one (`arn:aws:ecs:<region>:<account>:cluster/<name>`).
fn cluster_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:ecs:{region}:{account}:cluster/{name}")
}

/// The form the reference in one row's agent configuration takes.
#[derive(Debug, Clone, Copy)]
enum Reference {
    /// The cluster's short name, the form the documented launch line carries.
    ShortName,
    /// The cluster's full ARN, as `CreateCluster` minted it.
    FullArn,
    /// An ARN naming the row's cluster in ANOTHER Region.
    ArnOfAnotherRegion,
    /// An ARN naming the row's cluster under ANOTHER account.
    ArnOfAnotherAccount,
    /// A well-formed ARN of this Region and account naming a cluster the account does not hold.
    ArnOfAnAbsentCluster,
}

impl Reference {
    /// The reference this form spells for the cluster called `name`, whose own ARN is `arn`.
    fn spelled(self, name: &str, arn: &str) -> String {
        match self {
            Self::ShortName => name.to_string(),
            Self::FullArn => arn.to_string(),
            Self::ArnOfAnotherRegion => cluster_arn(ANOTHER_REGION, ACCOUNT, name),
            Self::ArnOfAnotherAccount => cluster_arn(SIGNED_REGION, ANOTHER_ACCOUNT, name),
            Self::ArnOfAnAbsentCluster => cluster_arn(SIGNED_REGION, ACCOUNT, ABSENT_CLUSTER),
        }
    }
}

/// The documented way of joining a cluster, which is what every row's launch carries: the shell
/// line that appends the agent's assignment to its configuration file.
fn user_data(reference: &str) -> String {
    encoded(format!("#!/bin/bash\necho ECS_CLUSTER={reference} >> {AGENT_CONFIG_PATH}\n").as_bytes())
}

/// One row: the form the reference takes, the cluster the row creates, and whether the host
/// must become capacity of it.
struct Row {
    case: &'static str,
    reference: Reference,
    cluster: &'static str,
    joins: bool,
}

/// The clusters the rows create — one per row, so what a row joined is read off its own
/// cluster.
const NAMED_CLUSTER: &str = "refformsnamed";
const ARN_CLUSTER: &str = "refformsarn";
const FOREIGN_REGION_CLUSTER: &str = "refformsregion";
const FOREIGN_ACCOUNT_CLUSTER: &str = "refformsaccount";
const ABSENT_ARN_CLUSTER: &str = "refformsabsentarn";

/// A cluster name no `CreateCluster` of this suite creates.
const ABSENT_CLUSTER: &str = "refformsabsent";

const ROWS: [Row; 5] = [
    Row {
        case: "the cluster's short name",
        reference: Reference::ShortName,
        cluster: NAMED_CLUSTER,
        joins: true,
    },
    Row {
        case: "the cluster's full ARN",
        reference: Reference::FullArn,
        cluster: ARN_CLUSTER,
        joins: true,
    },
    Row {
        case: "an ARN of another Region naming a cluster this endpoint holds",
        reference: Reference::ArnOfAnotherRegion,
        cluster: FOREIGN_REGION_CLUSTER,
        joins: false,
    },
    Row {
        case: "an ARN of another account naming a cluster this endpoint holds",
        reference: Reference::ArnOfAnotherAccount,
        cluster: FOREIGN_ACCOUNT_CLUSTER,
        joins: false,
    },
    Row {
        case: "an ARN naming a cluster the account does not hold",
        reference: Reference::ArnOfAnAbsentCluster,
        cluster: ABSENT_ARN_CLUSTER,
        joins: false,
    },
];

/// Create the one VPC and subnet every launch below is placed in, and answer the subnet's id.
async fn network(router: &MultiServiceRouter, case: &str) -> String {
    let vpc = ec2_element(
        &ec2_form(router, "CreateVpc", &[("CidrBlock", "10.90.0.0/16")], case).await,
        "vpcId",
        case,
    );
    let zone = format!("{SIGNED_REGION}a");
    let subnet = ec2_form(
        router,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", "10.90.0.0/20"),
            ("AvailabilityZone", zone.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&subnet, "subnetId", case)
}

/// Launch ONE instance whose agent is configured with `reference` into `subnet`, answering the
/// instance id Amazon EC2 minted.
async fn launch(
    router: &MultiServiceRouter,
    reference: &str,
    subnet: &str,
    case: &str,
) -> String {
    let user_data = user_data(reference);
    let launched = ec2_form(
        router,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", INSTANCE_TYPE),
            ("SubnetId", subnet),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("UserData", user_data.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&launched, "instanceId", case)
}

/// Every container instance of `cluster`, read back through the listing a client walks first and
/// the describe over what it answered.
async fn described(router: &MultiServiceRouter, cluster: &str, case: &str) -> Vec<Value> {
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

/// The `ec2InstanceId`s `cluster` reports `ACTIVE`, agent-connected capacity for.
async fn capacity_of(router: &MultiServiceRouter, cluster: &str, case: &str) -> BTreeSet<String> {
    described(router, cluster, case)
        .await
        .iter()
        .filter(|instance| {
            instance["status"].as_str() == Some(ACTIVE)
                && instance["agentConnected"].as_bool() == Some(true)
        })
        .filter_map(|instance| instance["ec2InstanceId"].as_str().map(str::to_string))
        .collect()
}

/// The same reading as a JSON array, for the poll that waits on it.
async fn capacity_reading(router: &MultiServiceRouter, cluster: &str, case: &str) -> Value {
    json!(capacity_of(router, cluster, case)
        .await
        .into_iter()
        .collect::<Vec<String>>())
}

/// RULE: the cluster an agent-configured host joins is the one its reference NAMES, in either
/// form a `cluster` member takes — and no cluster at all when the ARN's Region or account is not
/// this endpoint's, or when it names a cluster the account does not hold.
#[tokio::test]
async fn a_host_joins_the_cluster_its_agent_reference_names_in_either_form() {
    let case = "the reference-form table";
    let router = emulator_with_ec2();
    let subnet = network(&router, case).await;

    // Every row's cluster is created and its host launched before anything is read, so the
    // whole table shares one registration span rather than waiting one out per row.
    let mut launched: Vec<String> = Vec::new();
    for row in &ROWS {
        let arn = create_cluster(&router, row.cluster, row.case).await;
        let reference = row.reference.spelled(row.cluster, &arn);
        launched.push(launch(&router, &reference, &subnet, row.case).await);
    }

    for (row, instance_id) in ROWS.iter().zip(&launched) {
        if !row.joins {
            continue;
        }
        let wanted = json!([instance_id]);
        let read = poll_until(
            row.case,
            "the host to become capacity of the cluster its reference names",
            || capacity_reading(&router, row.cluster, row.case),
            |reported| reported == &wanted,
        )
        .await;
        assert_eq!(
            read, wanted,
            "case {:?}: expected {} to report capacity for {instance_id:?}, got {read}",
            row.case, row.cluster
        );
    }

    // And every row whose reference names no cluster of this endpoint is capacity of NONE of the
    // clusters — read after the joining rows have settled, so this is not merely a registration
    // that had not happened yet.
    let unjoined: Vec<&String> = ROWS
        .iter()
        .zip(&launched)
        .filter(|(row, _)| !row.joins)
        .map(|(_, instance_id)| instance_id)
        .collect();
    for row in &ROWS {
        let held = capacity_of(&router, row.cluster, row.case).await;
        for instance_id in &unjoined {
            assert!(
                !held.contains(instance_id.as_str()),
                "case {:?}: expected {} to report no capacity for the host whose reference names \
                 no cluster of this endpoint ({instance_id:?}), got {held:?}",
                row.case,
                row.cluster
            );
        }
    }
}

/// One task of `cluster`, as `DescribeTasks` reports it.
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// The registration `cluster` holds for the Amazon EC2 instance `instance_id`, or `Value::Null`
/// when it holds none — the reading the poll that waits for a host to register looks at.
async fn registration_of(
    router: &MultiServiceRouter,
    cluster: &str,
    instance_id: &str,
    case: &str,
) -> Value {
    described(router, cluster, case)
        .await
        .into_iter()
        .find(|instance| instance["ec2InstanceId"].as_str() == Some(instance_id))
        .unwrap_or(Value::Null)
}

/// RULE: a task its agent reported `STOPPED` stays stopped — a later report of a stage behind
/// that one never moves `lastStatus` or `desiredStatus` back, whether it is absorbed or refused
/// with one of the client-class errors the operation models.
#[tokio::test]
async fn a_stale_report_never_moves_a_task_back_from_stopped() {
    let case = "the ordering of an agent's task reports";
    let router = emulator_with_ec2();
    let cluster = "refformsordering";
    let cluster_arn = create_cluster(&router, cluster, case).await;
    let subnet = network(&router, case).await;
    // The host is joined BY ARN: the gate this rule sits behind is a real agent host of the
    // cluster the launch named, so the reference form under test is what stands it up.
    let instance_id = launch(&router, &cluster_arn, &subnet, case).await;

    let registered = poll_until(
        case,
        "the launched host to register as a container instance of the cluster its ARN names",
        || registration_of(&router, &cluster_arn, &instance_id, case),
        |reported| !reported.is_null(),
    )
    .await;
    let container_instance = string(&registered, "containerInstanceArn", case);

    let definition = ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": "refformsordering",
            "networkMode": "bridge",
            "requiresCompatibilities": ["EC2"],
            "containerDefinitions": [{
                "name": "app",
                "image": "public.ecr.aws/docker/library/busybox:1.36",
                "essential": true,
                "cpu": 64,
                "memory": 128,
                "command": ["sh", "-c", "sleep infinity"],
            }],
        }),
        case,
    )
    .await;
    let revision = string(&definition["taskDefinition"], "taskDefinitionArn", case);

    // The rows differ along the STALE stage reported after the terminal one: each is a stage
    // behind `STOPPED`, and each gets a task of its own so the rows do not read each other's.
    for stale in [RUNNING, PENDING, "DEACTIVATING"] {
        let started = ok(
            &router,
            "StartTask",
            json!({
                "cluster": cluster_arn,
                "containerInstances": [container_instance.clone()],
                "taskDefinition": revision.clone(),
            }),
            case,
        )
        .await;
        assert_eq!(
            list(&started, "failures", case),
            Vec::<Value>::new(),
            "case {case:?}: expected the start on the registered host to fail nothing, got \
             {started}"
        );
        let task = list(&started, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the start to place one task, got {started}")
            });
        let task_arn = string(&task, "taskArn", case);

        // The agent reports on a task that is RUNNING, which is a stage the clock owes the
        // start, so the case waits for the CONDITION.
        poll_until(
            case,
            "the started task to be running before its agent reports it stopped",
            || described_task(&router, &cluster_arn, &task_arn, case),
            |reported| reported["lastStatus"] == json!(RUNNING),
        )
        .await;

        ok(
            &router,
            "SubmitTaskStateChange",
            json!({
                "cluster": cluster_arn,
                "task": task_arn.clone(),
                "status": STOPPED,
                "reason": "the agent's terminal report",
            }),
            case,
        )
        .await;
        let stopped = poll_until(
            case,
            "the task the agent reported stopped to read back stopped",
            || described_task(&router, &cluster_arn, &task_arn, case),
            |reported| {
                reported["lastStatus"] == json!(STOPPED)
                    && reported["desiredStatus"] == json!(STOPPED)
            },
        )
        .await;
        assert_eq!(
            (
                stopped["lastStatus"].as_str(),
                stopped["desiredStatus"].as_str(),
            ),
            (Some(STOPPED), Some(STOPPED)),
            "case {case:?}: expected the terminal report to leave the task stopped, got {stopped}"
        );

        // The stale report: either outcome is a correct answer, and NEITHER may move the task.
        let (status, body) = answered(
            &router,
            "SubmitTaskStateChange",
            json!({
                "cluster": cluster_arn,
                "task": task_arn.clone(),
                "status": stale,
                "reason": "a stale retry of a signal already delivered",
            }),
        )
        .await;
        let wire_type = body["__type"].as_str().unwrap_or_default();
        assert!(
            status == 200
                || (status == 400 && CLIENT_CLASS_CODES.iter().any(|code| wire_type.contains(code))),
            "case {case:?}: expected the stale {stale} report to be acknowledged or refused with \
             a client-class error, got {status} with {body}"
        );

        let read = described_task(&router, &cluster_arn, &task_arn, case).await;
        assert_eq!(
            (read["lastStatus"].as_str(), read["desiredStatus"].as_str()),
            (Some(STOPPED), Some(STOPPED)),
            "case {case:?}: expected the stale {stale} report to move neither status of the \
             stopped task, got {read}"
        );
    }
}
