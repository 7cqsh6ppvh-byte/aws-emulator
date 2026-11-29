// SPDX-License-Identifier: CC0-1.0

//! The ELASTIC NETWORK INTERFACE attachment of a task an Amazon ECS task target launched:
//! that it is ATTACHED, whatever the target's network configuration asked for.
//!
//! The RULE asserted here: "if the network mode is `awsvpc`, the task is allocated an
//! elastic network interface" (`RegisterTaskDefinition$networkMode`), and
//! `AwsVpcConfiguration$assignPublicIp` is "whether the task's elastic network interface
//! receives a public IP address" — a property of that interface's ADDRESSING and of nothing
//! else. So the attachment of a task that was PLACED is driven to `ATTACHED` (one of the
//! values `Attachment$status` lists) and reports the interface's own details there, for
//! every value of `assignPublicIp` and whatever the placement can reach; the detaching
//! statuses of that same list come later, and only once the task is on its way out.
//!
//! The rows differ along what the rule generalises over: the `AssignPublicIp` the target's
//! `NetworkConfiguration` states (both values of the member), whether the subnet the task is
//! placed in is routed off the VPC at all, and whether the two values are delivered as twin
//! targets of ONE rule or as a rule of their own — none of which the interface's attachment
//! depends on.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::target_dispatch::{
    described, ec2, ecs_ok, emulator, fargate_parameters, given_cluster, given_revision,
    given_role, given_rule, invocations, publish, tasks_until, xml_text, Emulator, POLL_INTERVAL,
};

/// The action the role a task target names has to carry: EventBridge starts the task by
/// making this call on the cluster.
const RUN_TASK_ACTION: &str = "ecs:RunTask";

/// The CIDR block the test VPC and its subnet are given, well inside the private ranges
/// RFC 1918 reserves.
const VPC_CIDR: &str = "10.43.0.0/16";
const SUBNET_CIDR: &str = "10.43.1.0/24";

/// `Attachment$type` of the interface an `awsvpc` task is allocated — "the type of the
/// attachment, such as `ElasticNetworkInterface`".
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";

/// The `Attachment$status` an attachment whose resource is IN PLACE reports, out of the
/// member's own list ("`PRECREATED`, `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`,
/// `DETACHED`, `DELETED`, and `FAILED`").
const ATTACHED: &str = "ATTACHED";

/// The statuses of that same list that stand for an interface on its way OUT, which a task
/// that is still coming up or running never reports.
const RELEASED_STATUSES: [&str; 3] = ["DETACHING", "DETACHED", "DELETED"];

/// The last of them: the status of an attachment whose interface is GONE.
const DELETED: &str = "DELETED";

/// The `Attachment$details` key the interface's own id is reported under.
const NETWORK_INTERFACE_ID: &str = "networkInterfaceId";

/// How long the whole launch of a task — its interface created, attached and reported — is
/// given. Generous: what the assertions below depend on is the attachment being driven to
/// its documented end, never how fast the host runs.
const ATTACHMENT_BUDGET: Duration = Duration::from_secs(90);

/// One row's placement: what the target's `NetworkConfiguration` states, and the subnet it
/// places the task in.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// What the row is about.
    case: &'static str,
    /// The `AssignPublicIp` the target's `awsvpcConfiguration` states.
    assign_public_ip: &'static str,
    /// Whether the subnet the task is placed in carries a default route off the VPC.
    routed: bool,
}

/// The interface attachment of a task an ECS target launched reaches `ATTACHED` and reports
/// the interface it runs on there — for both values of `AssignPublicIp` and whether or not
/// the subnet it is placed in is routed anywhere.
#[tokio::test]
async fn a_launched_tasks_interface_attachment_reaches_attached_for_every_assign_public_ip() {
    let rows: [Row; 4] = [
        Row {
            case: "a routed subnet, the member asking for a public address",
            assign_public_ip: "ENABLED",
            routed: true,
        },
        Row {
            case: "a routed subnet, the member asking for none",
            assign_public_ip: "DISABLED",
            routed: true,
        },
        Row {
            case: "a subnet with no route off the VPC, the member asking for none",
            assign_public_ip: "DISABLED",
            routed: false,
        },
        Row {
            case: "a subnet with no route off the VPC, the member asking for a public address",
            assign_public_ip: "ENABLED",
            routed: false,
        },
    ];

    for row in rows {
        let case = row.case;
        let emulator = emulator();
        let subnet = given_network(&emulator, case, row.routed).await;
        let cluster = given_cluster(&emulator, case, "eni-attached").await;
        let revision = given_revision(&emulator, case, "ebecs-eni-attached", None).await;
        let role = given_role(
            &emulator,
            "events-run-task",
            SERVICE_PRINCIPAL,
            Some(RUN_TASK_ACTION),
        )
        .await;
        let mut parameters = fargate_parameters(&revision, &subnet);
        parameters["NetworkConfiguration"]["awsvpcConfiguration"]["AssignPublicIp"] =
            json!(row.assign_public_ip);
        given_rule(
            &emulator,
            "to-the-task",
            json!([{
                "Id": "the-task",
                "Arn": cluster,
                "RoleArn": role,
                "EcsParameters": parameters,
            }]),
        )
        .await;

        publish(&emulator).await;

        let arns = tasks_until(&emulator, case, &cluster, 1).await;
        assert_eq!(
            arns.len(),
            1,
            "case {case:?}: expected the one task the delivery ran, got {arns:?} ({:?})",
            invocations(&emulator)
        );
        let attachment = awaited_attachment(&emulator, case, &cluster, &arns[0]).await;
        assert_eq!(
            attachment["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: expected the task's interface attachment to reach {ATTACHED}, got \
             {attachment}"
        );
        // The interface the attachment names there is one Amazon EC2 holds: the details are
        // the interface's own, so the id is a join key a client can really resolve.
        let interface_id = detail(&attachment, NETWORK_INTERFACE_ID).unwrap_or_else(|| {
            panic!("case {case:?}: an attached interface reports its id, got {attachment}")
        });
        assert_eq!(
            xml_text(
                &ec2_interface(&emulator, case, &interface_id).await,
                "subnetId"
            )
            .as_deref(),
            Some(subnet.as_str()),
            "case {case:?}: expected the interface {interface_id} to sit in the subnet the \
             target named, got the Amazon EC2 record of another subnet"
        );
    }
}

/// Twin targets of ONE rule, the same cluster, revision and subnet, differing only in
/// `AssignPublicIp`: BOTH tasks the delivery runs reach `ATTACHED`, which is what a client
/// that resolves a task's interface off `Task$attachments` waits for.
#[tokio::test]
async fn twin_targets_differing_only_in_assign_public_ip_both_reach_attached() {
    let case = "twin targets of one rule, ENABLED and DISABLED";
    let emulator = emulator();
    let subnet = given_network(&emulator, case, true).await;
    let cluster = given_cluster(&emulator, case, "eni-twins").await;
    let revision = given_revision(&emulator, case, "ebecs-eni-twins", None).await;
    let role = given_role(
        &emulator,
        "events-run-task",
        SERVICE_PRINCIPAL,
        Some(RUN_TASK_ACTION),
    )
    .await;
    let mut targets = Vec::new();
    for (id, assign_public_ip) in [("public", "ENABLED"), ("private", "DISABLED")] {
        let mut parameters = fargate_parameters(&revision, &subnet);
        parameters["NetworkConfiguration"]["awsvpcConfiguration"]["AssignPublicIp"] =
            json!(assign_public_ip);
        targets.push(json!({
            "Id": id,
            "Arn": cluster,
            "RoleArn": role,
            "Input": json!({ "marker": id }).to_string(),
            "EcsParameters": parameters,
        }));
    }
    given_rule(&emulator, "to-the-twins", Value::Array(targets)).await;

    publish(&emulator).await;

    let arns = tasks_until(&emulator, case, &cluster, 2).await;
    assert_eq!(
        arns.len(),
        2,
        "case {case:?}: expected one task per target, got {arns:?} ({:?})",
        invocations(&emulator)
    );
    let mut interfaces = Vec::new();
    for arn in &arns {
        let attachment = awaited_attachment(&emulator, case, &cluster, arn).await;
        assert_eq!(
            attachment["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: expected the interface attachment of {arn} to reach {ATTACHED}, got \
             {attachment}"
        );
        interfaces.push(detail(&attachment, NETWORK_INTERFACE_ID).unwrap_or_else(|| {
            panic!("case {case:?}: an attached interface reports its id, got {attachment}")
        }));
    }
    // One interface each: the twins are two tasks, and each runs on its own.
    assert_ne!(
        interfaces[0], interfaces[1],
        "case {case:?}: expected each task its own interface, got {interfaces:?}"
    );
}

/// The attachment of a task that was placed leaves `ATTACHED` only once the task is on its
/// way OUT: it is still `ATTACHED` after the task has been seen attached, and reaches
/// `DELETED` after a stop was asked for — the interface Amazon ECS created for a task is
/// torn down with that task.
#[tokio::test]
async fn an_attached_interface_is_released_only_after_the_task_is_stopped() {
    let case = "a private placement, stopped after its interface was attached";
    let emulator = emulator();
    let subnet = given_network(&emulator, case, true).await;
    let cluster = given_cluster(&emulator, case, "eni-release").await;
    let revision = given_revision(&emulator, case, "ebecs-eni-release", None).await;
    let role = given_role(
        &emulator,
        "events-run-task",
        SERVICE_PRINCIPAL,
        Some(RUN_TASK_ACTION),
    )
    .await;
    let mut parameters = fargate_parameters(&revision, &subnet);
    parameters["NetworkConfiguration"]["awsvpcConfiguration"]["AssignPublicIp"] = json!("DISABLED");
    given_rule(
        &emulator,
        "to-the-task",
        json!([{
            "Id": "the-task",
            "Arn": cluster,
            "RoleArn": role,
            "EcsParameters": parameters,
        }]),
    )
    .await;

    publish(&emulator).await;

    let arns = tasks_until(&emulator, case, &cluster, 1).await;
    assert_eq!(
        arns.len(),
        1,
        "case {case:?}: expected the one task the delivery ran, got {arns:?} ({:?})",
        invocations(&emulator)
    );
    let attachment = awaited_attachment(&emulator, case, &cluster, &arns[0]).await;
    assert_eq!(
        attachment["status"].as_str(),
        Some(ATTACHED),
        "case {case:?}: expected the task's interface attachment to reach {ATTACHED}, got \
         {attachment}"
    );

    // Nothing has asked the task to stop, so the interface it runs on is still in place.
    let held = eni_attachment(&emulator, case, &cluster, &arns[0]).await;
    assert_eq!(
        held["status"].as_str(),
        Some(ATTACHED),
        "case {case:?}: expected the attachment of a task nothing stopped to stay {ATTACHED}, \
         got {held}"
    );

    ecs_ok(
        &emulator,
        case,
        "StopTask",
        &json!({ "cluster": cluster, "task": arns[0], "reason": "the test asked" }),
    )
    .await;

    // And once the stop was asked for, the release runs to its documented end.
    let deadline = Instant::now() + ATTACHMENT_BUDGET;
    let last = loop {
        let read = eni_attachment(&emulator, case, &cluster, &arns[0]).await;
        if read["status"].as_str() == Some(DELETED) {
            break read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the attachment of a stopped task to reach {DELETED}, got \
             {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    // The interface it reported is torn down with the task, so the details it held are still
    // what names the interface the task HELD.
    assert!(
        detail(&last, NETWORK_INTERFACE_ID).is_some(),
        "case {case:?}: expected the released attachment to keep naming the interface it \
         held, got {last}"
    );
}

/// The one `ElasticNetworkInterface` attachment `DescribeTasks` reports for `arn`, or
/// `Value::Null` while the task carries none.
async fn eni_attachment(emulator: &Emulator, case: &str, cluster: &str, arn: &str) -> Value {
    described(emulator, case, cluster, &[arn.to_string()])
        .await
        .first()
        .and_then(|task| task["attachments"].as_array().cloned())
        .into_iter()
        .flatten()
        .find(|attachment| attachment["type"].as_str() == Some(ELASTIC_NETWORK_INTERFACE))
        .unwrap_or(Value::Null)
}

/// The interface attachment of `arn`, read again until it is ATTACHED — or until it reaches
/// one of the statuses of a RELEASE, which is where the wait ends with whatever it found:
/// the attachment of a task that was placed has to pass through `ATTACHED` first, so a
/// release observed instead is the answer the caller asserts on.
async fn awaited_attachment(emulator: &Emulator, case: &str, cluster: &str, arn: &str) -> Value {
    let deadline = Instant::now() + ATTACHMENT_BUDGET;
    loop {
        let attachment = eni_attachment(emulator, case, cluster, arn).await;
        let status = attachment["status"].as_str().unwrap_or_default().to_string();
        if status == ATTACHED || RELEASED_STATUSES.contains(&status.as_str()) || status == "FAILED"
        {
            return attachment;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the interface attachment of {arn} never settled, last {attachment}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The value of the `Attachment$details` entry called `name`, where the attachment reports
/// one.
fn detail(attachment: &Value, name: &str) -> Option<String> {
    attachment["details"]
        .as_array()?
        .iter()
        .find(|detail| detail["name"].as_str() == Some(name))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
}

/// The interface Amazon EC2 holds under `interface_id`, as a client reads it: the id the
/// task's attachment reported has to resolve there.
async fn ec2_interface(emulator: &Emulator, case: &str, interface_id: &str) -> String {
    let (status, body) = ec2(
        emulator,
        "DescribeNetworkInterfaces",
        &[("NetworkInterfaceId.1", interface_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the id {interface_id} the task's attachment reports is an interface \
         Amazon EC2 holds; DescribeNetworkInterfaces answered {status}: {body}"
    );
    body
}

/// A VPC, a subnet in it, and — when `routed` — an internet gateway with the default route
/// to it in the VPC's main route table. Answers the subnet id.
async fn given_network(emulator: &Emulator, case: &str, routed: bool) -> String {
    let (status, created) = ec2(emulator, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpc answered {status}: {created}"
    );
    let vpc = xml_text(&created, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: no vpcId in {created}"));
    let (status, created) = ec2(
        emulator,
        "CreateSubnet",
        &[("VpcId", &vpc), ("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSubnet answered {status}: {created}"
    );
    let subnet = xml_text(&created, "subnetId")
        .unwrap_or_else(|| panic!("case {case:?}: no subnetId in {created}"));
    if !routed {
        return subnet;
    }
    let (status, created) = ec2(emulator, "CreateInternetGateway", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateInternetGateway answered {status}: {created}"
    );
    let gateway = xml_text(&created, "internetGatewayId")
        .unwrap_or_else(|| panic!("case {case:?}: no internetGatewayId in {created}"));
    let (status, attached) = ec2(
        emulator,
        "AttachInternetGateway",
        &[("VpcId", &vpc), ("InternetGatewayId", &gateway)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AttachInternetGateway answered {status}: {attached}"
    );
    let (status, tables) = ec2(
        emulator,
        "DescribeRouteTables",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeRouteTables answered {status}: {tables}"
    );
    let table = xml_text(&tables, "routeTableId")
        .unwrap_or_else(|| panic!("case {case:?}: no routeTableId in {tables}"));
    let (status, routed) = ec2(
        emulator,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRoute answered {status}: {routed}"
    );
    subnet
}
