// SPDX-License-Identifier: CC0-1.0

//! The CLASS of the public IPv4 address an `awsvpc` task's elastic network interface is
//! associated with, driven end to end over the two services that have to agree about it.
//!
//! RULE: a task whose placement asks for a public address gets a GLOBALLY ROUTABLE IPv4
//! address on the elastic network interface it was allocated, and a task whose placement asks
//! for none gets no association at all. `AwsVpcConfiguration$assignPublicIp` is "whether the
//! task's elastic network interface receives a public IP address" (its documented default is
//! `DISABLED`), and the interface reports the one it received as
//! `NetworkInterfaceAssociation$PublicIp` — "the address of the Elastic IP address bound to the
//! network interface"
//! (`smithy_query(query="shape",shape="NetworkInterfaceAssociation")` on Amazon EC2's model),
//! out of "Amazon's pool of IPv4 addresses" (`AllocateAddress`). Such an address is reachable
//! from the internet, which is the whole point of asking for one: a client reads the value to
//! decide whether the task HAS a public address — to put it in a DNS record, in an allow list
//! or in a health-check target, or merely to ask whether it is globally reachable — so an
//! address out of a range IANA reserves for a special purpose (loopback, the private blocks,
//! link-local, shared address space, a documentation block, reserved space) is rejected by
//! every such test and makes the task that was given one indistinguishable from the task that
//! was given none.
//!
//! Two stores have to agree for that to hold, so both services are mounted on one engine:
//! Amazon ECS places the task and reports the interface it allocated, and Amazon EC2 owns the
//! interface and serves the association on it. Everything is driven through the real
//! operations — the VPC and subnet through `CreateVpc`/`CreateSubnet`, the placement through
//! `RunTask`, the interface through `DescribeTasks` and `DescribeNetworkInterfaces` — so what
//! is asserted is what each service persisted, and no single address is the specification.
//!
//! The rows differ along what the rule generalises over: the `assignPublicIp` the placement
//! states (both values of the member, and the member left out so its documented default
//! applies), HOW MANY tasks one placement puts in the subnet (so two interfaces of one launch
//! cannot be published at one address), and the network each row places into.
//!
//! Every wait here is for the CONDITION — the interface the clock owes the task reaching
//! `ATTACHED` — rather than for a span, and the deadline is generous, so a loaded machine only
//! waits longer and nothing asserts on how long anything took.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    create_cluster, ec2, ec2_element, emulator_with_ec2, list, ok, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every row's tasks run in.
const CLUSTER: &str = "publicaddressclass";

/// The family every row places, and the one container of its revision.
const FAMILY: &str = "publicaddressclass-app";
const CONTAINER: &str = "app";

/// The image that container runs: a reference into a PUBLIC registry, which is no AWS service
/// and so is reached only over the internet. None of the rows' networks has a route off its
/// VPC, so no row's fetch is answered — the agent waits it out, which leaves every row's
/// interface attached while this suite reads it, whatever the row asked for.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// `AwsVpcConfiguration$assignPublicIp`'s two values.
const ENABLED: &str = "ENABLED";
const DISABLED: &str = "DISABLED";

/// `Attachment$type` of the interface an `awsvpc` task is allocated, the `Attachment$details`
/// key naming that interface, and the `Attachment$status` of one whose resource is in place.
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";
const NETWORK_INTERFACE_ID: &str = "networkInterfaceId";
const ATTACHED: &str = "ATTACHED";

/// How often a poll looks again at the task it is waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll keeps looking before it gives up. Generous: what it waits for is a move the
/// CLOCK owes and a poll ends the instant its condition holds, so the deadline only turns a
/// failure into a failure rather than a hang — it bounds no assertion.
const POLL_BUDGET: Duration = Duration::from_secs(60);

/// One row of the table: the placement it makes and the network it makes it into.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    /// The `startedBy` the row's placement carries, which is how its tasks are listed again.
    label: &'static str,
    /// The `assignPublicIp` the placement states, or `None` where it leaves the member out so
    /// the documented default applies.
    assign_public_ip: Option<&'static str>,
    /// How many tasks the one `RunTask` places.
    count: i64,
    /// The CIDR block of the row's VPC, which holds its subnet's.
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
}

impl Row {
    /// Whether the placement asked for a public address: the member set to `ENABLED`, and
    /// nothing else — the other value and the absent member both leave the task without one.
    fn asked_for_a_public_address(self) -> bool {
        self.assign_public_ip == Some(ENABLED)
    }
}

const ROWS: [Row; 4] = [
    Row {
        case: "a placement asking for a public address",
        label: "enabled",
        assign_public_ip: Some(ENABLED),
        count: 1,
        vpc_cidr: "10.21.0.0/16",
        subnet_cidr: "10.21.1.0/24",
    },
    Row {
        case: "one placement asking for a public address for two tasks",
        label: "enabledpair",
        assign_public_ip: Some(ENABLED),
        count: 2,
        vpc_cidr: "10.22.0.0/16",
        subnet_cidr: "10.22.7.0/24",
    },
    Row {
        case: "a placement asking for no public address",
        label: "disabled",
        assign_public_ip: Some(DISABLED),
        count: 1,
        vpc_cidr: "10.23.0.0/16",
        subnet_cidr: "10.23.1.0/24",
    },
    Row {
        case: "a placement leaving assignPublicIp to its documented default",
        label: "defaulted",
        assign_public_ip: None,
        count: 1,
        vpc_cidr: "172.19.0.0/16",
        subnet_cidr: "172.19.4.0/24",
    },
];

/// How many interfaces the rows together ask for a public address for.
const PUBLISHED_INTERFACES: usize = 3;

/// RULE: the interface of a task whose placement asked for a public address carries ONE
/// globally routable IPv4 address, no two interfaces carry the same one, and the interface of a
/// task whose placement asked for none carries no association at all.
#[tokio::test]
async fn an_awsvpc_task_is_given_a_globally_routable_address_only_where_the_launch_asked_for_one() {
    let router = emulator_with_ec2();
    create_cluster(&router, CLUSTER, "the cluster").await;
    register_revision(&router).await;

    // Every row placed first, so the interfaces the clock owes them are attached together
    // rather than one row's wait running after the next one's.
    let mut placed: Vec<(&Row, String, Vec<String>)> = Vec::new();
    for row in &ROWS {
        let subnet = isolated_subnet(&router, row).await;
        let tasks = place(&router, row, &subnet).await;
        placed.push((row, subnet, tasks));
    }

    // Every address this suite saw published, by the interface it was published on, so no two
    // interfaces can be published at one address.
    let mut published: BTreeMap<String, String> = BTreeMap::new();
    for (row, subnet, tasks) in &placed {
        for task_arn in tasks {
            let case = row.case;
            let interface = attached_interface(&router, row, task_arn, subnet).await;
            let reported = interface_public_addresses(&router, case, &interface).await;
            if row.asked_for_a_public_address() {
                let address = reported.first().cloned().unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a public address on {interface}, got \
                         {reported:?}"
                    )
                });
                // The interface reports the association on itself and on the private address
                // the public one is bound to, which is ONE address rather than two.
                for other in &reported {
                    assert_eq!(
                        other, &address,
                        "case {case:?}: every reading of {interface}'s public address is the \
                         same address, got {reported:?}"
                    );
                }
                assert_globally_routable(case, &address);
                let holder = published.insert(address.clone(), interface.clone());
                assert!(
                    holder.is_none(),
                    "case {case:?}: {address} is published on {interface} and on {holder:?}"
                );
            } else {
                assert!(
                    reported.is_empty(),
                    "case {case:?}: expected no public address on {interface} for a placement \
                     that asked for none, got {reported:?}"
                );
            }
        }
    }
    assert_eq!(
        published.len(),
        PUBLISHED_INTERFACES,
        "every interface a placement asked for an address for has one of its own, got \
         {published:?}"
    );
}

/// Assert that `published` is an IPv4 address of the class an Amazon-provided public address
/// has: it parses, and it is PUBLIC address space — space a registry allocates, as opposed to
/// the blocks the IANA IPv4 Special-Purpose Address Registry marks as not globally reachable
/// (loopback, the private blocks, link-local, shared address space, the documentation blocks,
/// reserved space).
///
/// That question is the OWNING service's, which already answers it for a range brought to AWS
/// (`ProvisionByoipCidr`, whose `Cidr` is "The public IPv4 or IPv6 address range"), so it is
/// asked of Amazon EC2 rather than of a catalogue written here.
fn assert_globally_routable(case: &str, published: &str) {
    let address: Ipv4Addr = published.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: {published:?} must be an IPv4 address: {error}")
    });
    assert!(
        service_com_amazonaws_ec2_amazonec2::state::cidr_block_is_public(&format!("{address}/32")),
        "case {case:?}: the public address of a task that asked for one must be globally \
         routable, got {published:?}"
    );
}

/// Register the revision every row places: an `awsvpc`, Fargate-compatible revision whose one
/// container runs an image held in a public registry.
async fn register_revision(router: &MultiServiceRouter) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            // A documented Fargate task size: 256 CPU units with 512 MiB of memory.
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            // "Fargate requires task definition to have execution role ARN to support ECR
            // images", which is the registration Amazon ECS refuses without one.
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/ecs-exec"),
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "command": ["sleep", "600"],
            }],
        }),
        "the revision",
    )
    .await;
}

/// The row's own network, created through Amazon EC2's own API: a VPC of its own block with one
/// subnet in it and NO route for traffic leaving the VPC.
async fn isolated_subnet(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let vpc = ec2_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", row.vpc_cidr)], case).await,
        "vpcId",
        case,
    );
    ec2_element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", row.subnet_cidr),
                ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
            ],
            case,
        )
        .await,
        "subnetId",
        case,
    )
}

/// Place the row's tasks into `subnet`, answering the ARN of each.
async fn place(router: &MultiServiceRouter, row: &Row, subnet: &str) -> Vec<String> {
    let case = row.case;
    let mut configuration = json!({ "subnets": [subnet] });
    if let Some(assign_public_ip) = row.assign_public_ip {
        configuration["assignPublicIp"] = json!(assign_public_ip);
    }
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": FAMILY,
            "launchType": "FARGATE",
            "count": row.count,
            "startedBy": row.label,
            "networkConfiguration": { "awsvpcConfiguration": configuration },
        }),
        case,
    )
    .await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len() as i64,
        row.count,
        "case {case:?}: expected RunTask to place {} task(s), got {placed}",
        row.count
    );
    tasks
        .iter()
        .map(|task| string(task, "taskArn", case))
        .collect()
}

/// The id of the elastic network interface the task `task_arn` was allocated, looked for until
/// its attachment reports it in place.
async fn attached_interface(
    router: &MultiServiceRouter,
    row: &Row,
    task_arn: &str,
    subnet: &str,
) -> String {
    let case = row.case;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let described = ok(
            router,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
            case,
        )
        .await;
        let task = list(&described, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the task {task_arn} back, got {described}")
            });
        let attachment = task["attachments"]
            .as_array()
            .and_then(|attachments| {
                attachments
                    .iter()
                    .find(|attachment| {
                        attachment["type"].as_str() == Some(ELASTIC_NETWORK_INTERFACE)
                    })
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!("case {case:?}: an awsvpc task carries one interface attachment, got {task}")
            });
        let settled = attachment["status"].as_str() == Some(ATTACHED);
        if let Some(interface) = settled.then(|| detail(&attachment, NETWORK_INTERFACE_ID)).flatten()
        {
            assert_eq!(
                detail(&attachment, "subnetId").as_deref(),
                Some(subnet),
                "case {case:?}: expected the attachment to name the subnet the placement did, \
                 got {attachment}"
            );
            return interface;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task's interface to reach {ATTACHED} with its own id, \
             last {attachment}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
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

/// Every public address Amazon EC2 reports on the interface `network_interface_id` — the one on
/// the interface's own association and the one on the private address it is bound to, which are
/// readings of ONE address, and no value at all for an interface holding none.
async fn interface_public_addresses(
    router: &MultiServiceRouter,
    case: &str,
    network_interface_id: &str,
) -> Vec<String> {
    let reported = ec2(
        router,
        "DescribeNetworkInterfaces",
        &[("NetworkInterfaceId.1", network_interface_id)],
        case,
    )
    .await;
    // The interface the attachment named is one Amazon EC2 holds, so what follows is read off
    // that interface rather than off an empty report.
    assert_eq!(
        ec2_element(&reported, "networkInterfaceId", case),
        network_interface_id,
        "case {case:?}: expected Amazon EC2 to report {network_interface_id}, got {reported}"
    );
    let addresses = all_elements(&reported, "publicIp");
    if addresses.is_empty() {
        assert!(
            !reported.contains("<association>"),
            "case {case:?}: an interface holding no public address reports no association at \
             all, got {reported}"
        );
    }
    addresses
}

/// The text of every `<name>` element of an XML body, in the order they appear.
fn all_elements(xml: &str, name: &str) -> Vec<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let mut found: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        found.push(after[..end].to_string());
        rest = &after[end + close.len()..];
    }
    found
}
