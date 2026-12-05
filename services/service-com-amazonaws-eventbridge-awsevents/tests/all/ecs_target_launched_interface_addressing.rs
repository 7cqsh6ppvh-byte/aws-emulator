// SPDX-License-Identifier: CC0-1.0

//! The NETWORK of a task an Amazon ECS task target launched, as a client resolves it: the
//! interface the task's attachment names, and the public address that interface holds.
//!
//! The RULE asserted here: "if the network mode is `awsvpc`, the task is allocated an elastic
//! network interface" (`RegisterTaskDefinition$networkMode`), so a task that was PLACED has its
//! one `ElasticNetworkInterface` attachment driven to `ATTACHED` — one of the values
//! `Attachment$status` lists ("`PRECREATED`, `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`,
//! `DETACHED`, `DELETED`, and `FAILED`") — reporting the interface's own `Attachment$details`
//! there ("for elastic network interfaces ... includes the network interface ID, the MAC
//! address, the subnet ID, and the private IPv4 address"), and it stays there while the task is
//! wanted: the detaching statuses of that list come only once the task is on its way out.
//! `AwsVpcConfiguration$assignPublicIp` is "whether the task's elastic network interface
//! receives a public IP address", so it governs the ADDRESSING of that interface and nothing
//! about the attachment: Amazon EC2's own record of the interface the attachment names holds a
//! public address exactly when the target asked for one, and that address is a public one —
//! outside every IPv4 block reserved for something other than the internet.
//!
//! The rows differ along what the rule generalises over: which value of `AssignPublicIp` a
//! target states, the ORDER the two values are delivered in, whether they arrive as twin
//! targets of ONE rule or as a rule each, and how many tasks one target launches.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::target_dispatch::{
    described, ec2, emulator, fargate_parameters, given_cluster, given_revision, given_role,
    given_rule, invocations, publish, tasks_until, xml_text, Emulator, POLL_INTERVAL,
};

/// The action the role a task target names has to carry: EventBridge starts the task by making
/// this call on the cluster.
const RUN_TASK_ACTION: &str = "ecs:RunTask";

/// The blocks the test network is built out of, well inside the private ranges RFC 1918
/// reserves: one subnet for the gateway the tasks reach the registry through, one the tasks
/// themselves are placed in.
const VPC_CIDR: &str = "10.45.0.0/16";
const GATEWAY_SUBNET_CIDR: &str = "10.45.1.0/24";
const TASK_SUBNET_CIDR: &str = "10.45.2.0/24";

/// The destination of the route that carries traffic off a VPC.
const DEFAULT_ROUTE_DESTINATION: &str = "0.0.0.0/0";

/// `Attachment$type` of the interface an `awsvpc` task is allocated — "the type of the
/// attachment, such as `ElasticNetworkInterface`".
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";

/// The `Attachment$status` an attachment whose interface is IN PLACE reports.
const ATTACHED: &str = "ATTACHED";

/// The statuses of that same list that stand for an interface on its way OUT, which a task that
/// is still coming up or running never reports, and the one that stands for an attachment whose
/// resource could not be put in place at all.
const RELEASED_STATUSES: [&str; 3] = ["DETACHING", "DETACHED", "DELETED"];
const FAILED: &str = "FAILED";

/// The `Attachment$details` keys an elastic network interface reports itself under.
const SUBNET_ID: &str = "subnetId";
const NETWORK_INTERFACE_ID: &str = "networkInterfaceId";
const MAC_ADDRESS: &str = "macAddress";
const PRIVATE_IPV4_ADDRESS: &str = "privateIPv4Address";

/// The id prefix of an elastic network interface, which EC2 spells `eni-<hex>`.
const NETWORK_INTERFACE_ID_PREFIX: &str = "eni-";

/// The environment pair a target's `Input` carries into the run's `overrides`, which is what
/// says WHICH target a launched task came from: `RunTask$overrides` is "a list of container
/// overrides ... and the overrides it should receive".
const MARKER_NAME: &str = "MARKER";

/// The container the revisions of this suite declare, which the overrides above name.
const CONTAINER_NAME: &str = "app";

/// How long the whole launch of a task — its interface created, attached and reported — is
/// given. Generous: what the assertions below depend on is the attachment being driven to its
/// documented end, never how fast the host runs.
const ATTACHMENT_BUDGET: Duration = Duration::from_secs(90);

/// One target of a row: what it asks for, and how it is told apart from its twin.
#[derive(Debug, Clone, Copy)]
struct Target {
    /// The marker its `Input` carries into the run's overrides.
    marker: &'static str,
    /// The `AssignPublicIp` its `awsvpcConfiguration` states.
    assign_public_ip: &'static str,
    /// `EcsParameters$TaskCount`: "the number of tasks to create based on `TaskDefinition`. The
    /// default is 1."
    task_count: i64,
}

/// One row: the targets a delivery reaches, and whether they sit on one rule or on a rule each.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// What the row is about.
    case: &'static str,
    /// The targets, in the order the rule carries them.
    targets: &'static [Target],
    /// Whether each target goes on a rule of its own instead of being a twin of one rule.
    separate_rules: bool,
}

/// Every task an ECS target launched reports an `ATTACHED` interface, and the interface Amazon
/// EC2 holds under the id that attachment names carries a public address exactly when the
/// target's `AssignPublicIp` asked for one.
#[tokio::test]
async fn a_launched_tasks_interface_is_attached_and_addressed_as_the_target_asked() {
    let rows: [Row; 3] = [
        Row {
            case: "twin targets of one rule, the one asking for a public address first",
            targets: &[
                Target {
                    marker: "public",
                    assign_public_ip: "ENABLED",
                    task_count: 1,
                },
                Target {
                    marker: "private",
                    assign_public_ip: "DISABLED",
                    task_count: 1,
                },
            ],
            separate_rules: false,
        },
        Row {
            case: "twin targets of one rule, the one asking for none first",
            targets: &[
                Target {
                    marker: "private",
                    assign_public_ip: "DISABLED",
                    task_count: 1,
                },
                Target {
                    marker: "public",
                    assign_public_ip: "ENABLED",
                    task_count: 1,
                },
            ],
            separate_rules: false,
        },
        Row {
            case: "a rule each, the one asking for a public address launching two tasks",
            targets: &[
                Target {
                    marker: "public",
                    assign_public_ip: "ENABLED",
                    task_count: 2,
                },
                Target {
                    marker: "private",
                    assign_public_ip: "DISABLED",
                    task_count: 1,
                },
            ],
            separate_rules: true,
        },
    ];

    for row in rows {
        assert_row(row).await;
    }
}

/// Drive ONE row: place its tasks, and read each launched task's interface back through both
/// services that hold a view of it.
async fn assert_row(row: Row) {
    let case = row.case;
    let emulator = emulator();
    let subnet = given_routed_network(&emulator, case).await;
    let cluster = given_cluster(&emulator, case, "eni-addressing").await;
    let revision = given_revision(&emulator, case, "ebecs-eni-addressing", None).await;
    let role = given_role(
        &emulator,
        "events-run-task",
        SERVICE_PRINCIPAL,
        Some(RUN_TASK_ACTION),
    )
    .await;

    let mut targets = Vec::new();
    for target in row.targets {
        let mut parameters = fargate_parameters(&revision, &subnet);
        parameters["NetworkConfiguration"]["awsvpcConfiguration"]["AssignPublicIp"] =
            json!(target.assign_public_ip);
        parameters["TaskCount"] = json!(target.task_count);
        targets.push(json!({
            "Id": target.marker,
            "Arn": cluster,
            "RoleArn": role,
            "Input": marker_overrides(target.marker).to_string(),
            "EcsParameters": parameters,
        }));
    }
    if row.separate_rules {
        for (index, target) in targets.into_iter().enumerate() {
            given_rule(&emulator, &format!("to-the-task-{index}"), json!([target])).await;
        }
    } else {
        given_rule(&emulator, "to-the-targets", Value::Array(targets)).await;
    }

    publish(&emulator).await;

    let wanted: usize = row
        .targets
        .iter()
        .map(|target| {
            usize::try_from(target.task_count).expect("a row states a positive task count")
        })
        .sum();
    let arns = tasks_until(&emulator, case, &cluster, wanted).await;
    assert_eq!(
        arns.len(),
        wanted,
        "case {case:?}: expected one task per task the targets asked for, got {arns:?} ({:?})",
        invocations(&emulator)
    );

    // Every interface the row's tasks reported, and every public address they hold: one task
    // runs on one interface of its own, and an interface holds one address of its own.
    let mut interfaces: Vec<String> = Vec::new();
    let mut public_addresses: Vec<String> = Vec::new();
    for arn in &arns {
        let launched = awaited_task(&emulator, case, &cluster, arn).await;
        let marker = marker_of(&launched).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the launched task to run under the overrides its target \
                 named, got {launched}"
            )
        });
        let target = row
            .targets
            .iter()
            .find(|target| target.marker == marker)
            .unwrap_or_else(|| {
                panic!("case {case:?}: no target of this row carries the marker {marker:?}")
            });
        let attachment = eni_attachment(&launched);
        assert_eq!(
            attachment["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: expected the interface attachment of the {marker:?} target's task to \
             reach {ATTACHED}, got {attachment}"
        );
        // The attachment reports the interface it stands for, which is the join key a client
        // resolves the task's address through.
        assert_eq!(
            detail(&attachment, SUBNET_ID).as_deref(),
            Some(subnet.as_str()),
            "case {case:?}: expected the {marker:?} target's attachment to name the subnet the \
             target placed it in, got {attachment}"
        );
        let interface_id = detail(&attachment, NETWORK_INTERFACE_ID).unwrap_or_else(|| {
            panic!("case {case:?}: an attached interface reports its id, got {attachment}")
        });
        assert!(
            interface_id.starts_with(NETWORK_INTERFACE_ID_PREFIX),
            "case {case:?}: expected the attachment to name an elastic network interface, got \
             {interface_id:?}"
        );
        let mac = detail(&attachment, MAC_ADDRESS).unwrap_or_else(|| {
            panic!("case {case:?}: an attached interface reports its MAC address, got {attachment}")
        });
        let private = detail(&attachment, PRIVATE_IPV4_ADDRESS).unwrap_or_else(|| {
            panic!(
                "case {case:?}: an attached interface reports its private address, got \
                 {attachment}"
            )
        });

        // The interface the details name is one Amazon EC2 holds, and the two views of it agree.
        let interface = ec2_interface(&emulator, case, &interface_id).await;
        assert_eq!(
            xml_text(&interface, "subnetId").as_deref(),
            Some(subnet.as_str()),
            "case {case:?}: expected the interface {interface_id} to sit in the subnet the target \
             named, got {interface}"
        );
        assert_eq!(
            xml_text(&interface, "macAddress").as_deref(),
            Some(mac.as_str()),
            "case {case:?}: expected Amazon EC2 to report the MAC address the attachment of the \
             {marker:?} target's task reports, got {interface}"
        );
        assert_eq!(
            xml_text(&interface, "privateIpAddress").as_deref(),
            Some(private.as_str()),
            "case {case:?}: expected Amazon EC2 to report the private address the attachment of \
             the {marker:?} target's task reports, got {interface}"
        );

        // And the one thing `AssignPublicIp` governs: the public address of that interface,
        // which the interface reports as the association it holds.
        let public_ip = association_public_ip(&interface);
        let asked_for_one = target.assign_public_ip == "ENABLED";
        assert_eq!(
            public_ip.is_some(),
            asked_for_one,
            "case {case:?}: expected the interface of the {marker:?} target's task to hold a \
             public address: {asked_for_one}, got {public_ip:?} in {interface}"
        );
        if let Some(public_ip) = public_ip {
            assert_globally_routable(case, &marker, &public_ip);
            public_addresses.push(public_ip);
        }
        interfaces.push(interface_id);

        // Nothing has asked this task to stop, so the interface it runs on is still in place:
        // the detaching statuses come only once a task is on its way out.
        let held = described(&emulator, case, &cluster, std::slice::from_ref(arn))
            .await
            .first()
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            eni_attachment(&held)["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: expected the attachment of the {marker:?} target's task, which \
             nothing stopped, to stay {ATTACHED}, got {held}"
        );
    }

    let mut held = interfaces.clone();
    held.sort();
    held.dedup();
    assert_eq!(
        held.len(),
        interfaces.len(),
        "case {case:?}: expected each launched task its own interface, got {interfaces:?}"
    );
    let mut addresses = public_addresses.clone();
    addresses.sort();
    addresses.dedup();
    assert_eq!(
        addresses.len(),
        public_addresses.len(),
        "case {case:?}: expected each addressed interface its own public address, got \
         {public_addresses:?}"
    );
}

/// The `TaskOverride` document a target's `Input` carries: the marker that says which target a
/// run was made from, as an environment pair of the revision's one container.
fn marker_overrides(marker: &str) -> Value {
    json!({
        "containerOverrides": [{
            "name": CONTAINER_NAME,
            "environment": [{ "name": MARKER_NAME, "value": marker }],
        }],
    })
}

/// The marker the overrides `task` runs under carry, which says which target launched it.
fn marker_of(task: &Value) -> Option<String> {
    task["overrides"]["containerOverrides"]
        .as_array()?
        .iter()
        .flat_map(|container| container["environment"].as_array().into_iter().flatten())
        .find(|pair| pair["name"] == json!(MARKER_NAME))
        .and_then(|pair| pair["value"].as_str().map(str::to_string))
}

/// The one `ElasticNetworkInterface` attachment a task carries, or `Value::Null` while it
/// carries none.
fn eni_attachment(task: &Value) -> Value {
    task["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|attachment| attachment["type"].as_str() == Some(ELASTIC_NETWORK_INTERFACE))
        .cloned()
        .unwrap_or(Value::Null)
}

/// What `DescribeTasks` reports for `arn`, read again until its interface attachment has
/// settled — `ATTACHED`, or one of the statuses of a RELEASE, which is where the wait ends with
/// whatever it found: the attachment of a task that was placed has to pass through `ATTACHED`
/// first, so a release observed instead is the answer the caller asserts on.
async fn awaited_task(emulator: &Emulator, case: &str, cluster: &str, arn: &str) -> Value {
    let deadline = Instant::now() + ATTACHMENT_BUDGET;
    loop {
        let task = described(emulator, case, cluster, &[arn.to_string()])
            .await
            .first()
            .cloned()
            .unwrap_or(Value::Null);
        let attachment = eni_attachment(&task);
        let status = attachment["status"].as_str().unwrap_or_default().to_string();
        if status == ATTACHED || status == FAILED || RELEASED_STATUSES.contains(&status.as_str()) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the interface attachment of {arn} never settled, last {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The value of the `Attachment$details` entry called `name`, where the attachment reports one.
fn detail(attachment: &Value, name: &str) -> Option<String> {
    attachment["details"]
        .as_array()?
        .iter()
        .find(|detail| detail["name"].as_str() == Some(name))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
}

/// Assert that `published` is an address of the class an Amazon-provided public address has: it
/// parses as IPv4, and it is PUBLIC address space — not one of the blocks the IANA IPv4
/// Special-Purpose Address Registry marks as not globally reachable (loopback, the private
/// blocks, link-local, shared address space, the documentation blocks, reserved space).
///
/// That question is the OWNING service's, which already answers it for a range brought to AWS
/// (`ProvisionByoipCidr`, whose `Cidr` is "The public IPv4 or IPv6 address range"), so it is
/// asked of Amazon EC2 rather than of a catalogue restated here.
fn assert_globally_routable(case: &str, marker: &str, published: &str) {
    let address: Ipv4Addr = published.parse().unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the public address of the {marker:?} target's task to be an \
             IPv4 address, got {published:?} ({error})"
        )
    });
    assert!(
        ::service_com_amazonaws_ec2_amazonec2::state::cidr_block_is_public(&format!(
            "{address}/32"
        )),
        "case {case:?}: expected the public address of the {marker:?} target's task to be \
         globally routable, got {published:?}"
    );
}

/// The public address the interface `interface` holds, read off the association it is reported
/// under (`NetworkInterface$Association.PublicIp`), and `None` for an interface holding no
/// association at all — so a public address of some other resource in the same answer is not
/// read as this interface's.
fn association_public_ip(interface: &str) -> Option<String> {
    let open = "<association>";
    let start = interface.find(open)? + open.len();
    let end = interface[start..].find("</association>")? + start;
    xml_text(&interface[start..end], "publicIp")
}

/// The interface Amazon EC2 holds under `interface_id`, as a client reads it: the id the task's
/// attachment reported has to resolve there.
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

/// A VPC with two subnets: one carrying the default route to an internet gateway, holding the
/// public NAT gateway, and one — the subnet the tasks are placed in — whose default route goes
/// to that NAT gateway. "With a public NAT gateway, internet-bound traffic from a private
/// subnet can be routed to the NAT gateway" (`CreateNatGateway`), for a task that was given a
/// public address and for one that was not alike, so neither value of `AssignPublicIp` decides
/// whether the placement reaches the registry its image is held in. Answers the subnet the
/// tasks go in.
async fn given_routed_network(emulator: &Emulator, case: &str) -> String {
    let vpc = ec2_element(emulator, case, "CreateVpc", &[("CidrBlock", VPC_CIDR)], "vpcId").await;
    let gateway_subnet = ec2_element(
        emulator,
        case,
        "CreateSubnet",
        &[("VpcId", &vpc), ("CidrBlock", GATEWAY_SUBNET_CIDR)],
        "subnetId",
    )
    .await;
    let task_subnet = ec2_element(
        emulator,
        case,
        "CreateSubnet",
        &[("VpcId", &vpc), ("CidrBlock", TASK_SUBNET_CIDR)],
        "subnetId",
    )
    .await;

    // "To use an internet gateway, your subnet's route table must contain a route that directs
    // internet-bound traffic to the internet gateway" (Amazon VPC User Guide).
    let gateway = ec2_element(
        emulator,
        case,
        "CreateInternetGateway",
        &[],
        "internetGatewayId",
    )
    .await;
    ec2_ok(
        emulator,
        case,
        "AttachInternetGateway",
        &[("VpcId", &vpc), ("InternetGatewayId", &gateway)],
    )
    .await;
    let gateway_table = given_route_table(emulator, case, &vpc, &gateway_subnet).await;
    given_default_route(emulator, case, &gateway_table, ("GatewayId", &gateway)).await;

    // A public NAT gateway holds an Elastic IP address of the account
    // (`CreateNatGatewayRequest$AllocationId`).
    let address = ec2_element(
        emulator,
        case,
        "AllocateAddress",
        &[("Domain", "vpc")],
        "allocationId",
    )
    .await;
    let nat_gateway = ec2_element(
        emulator,
        case,
        "CreateNatGateway",
        &[("SubnetId", &gateway_subnet), ("AllocationId", &address)],
        "natGatewayId",
    )
    .await;
    let task_table = given_route_table(emulator, case, &vpc, &task_subnet).await;
    given_default_route(
        emulator,
        case,
        &task_table,
        ("NatGatewayId", &nat_gateway),
    )
    .await;

    task_subnet
}

/// A route table of `vpc` associated with `subnet` — the table that then decides where that
/// subnet's traffic goes.
async fn given_route_table(emulator: &Emulator, case: &str, vpc: &str, subnet: &str) -> String {
    let table = ec2_element(
        emulator,
        case,
        "CreateRouteTable",
        &[("VpcId", vpc)],
        "routeTableId",
    )
    .await;
    ec2_ok(
        emulator,
        case,
        "AssociateRouteTable",
        &[("RouteTableId", &table), ("SubnetId", subnet)],
    )
    .await;
    table
}

/// Add the default route to `table`, pointing at the target the `(parameter, value)` pair names.
async fn given_default_route(
    emulator: &Emulator,
    case: &str,
    table: &str,
    target: (&str, &str),
) {
    ec2_ok(
        emulator,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", table),
            ("DestinationCidrBlock", DEFAULT_ROUTE_DESTINATION),
            target,
        ],
    )
    .await;
}

/// One Amazon EC2 call that must succeed, answered with its XML body.
async fn ec2_ok(
    emulator: &Emulator,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = ec2(emulator, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ec2 {action} answered {status}: {body}"
    );
    body
}

/// The text of the first `<element>` one such call answered with.
async fn ec2_element(
    emulator: &Emulator,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
    element: &str,
) -> String {
    let body = ec2_ok(emulator, case, action, params).await;
    xml_text(&body, element)
        .unwrap_or_else(|| panic!("case {case:?}: no {element} in the {action} answer {body}"))
}
