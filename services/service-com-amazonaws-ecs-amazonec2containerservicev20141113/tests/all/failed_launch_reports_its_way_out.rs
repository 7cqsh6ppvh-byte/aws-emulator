// SPDX-License-Identifier: CC0-1.0

//! A launch Amazon ECS could NOT make is reported on its way OUT, and the interface the task
//! it placed holds is attached first whatever the launch asked for.
//!
//! The rules under test:
//!
//! * `Task$lastStatus` is "the last known status of the task" within the ECS task lifecycle,
//!   and a task Amazon ECS has marked for a stop — whatever recorded it — is on its way out
//!   from that instant: it reports the status a stopping task takes rather than one of the
//!   statuses of a task that is coming up (`PROVISIONING`, `PENDING`), and reaches `STOPPED`
//!   once the resources it holds have been released. So a task whose containers could not be
//!   launched at all (`Task$stopCode` `TaskFailedToStart`, with the failure as its
//!   `stoppedReason`) is never reported as still coming up while the elastic network
//!   interface it was allocated is being torn down.
//! * "If the network mode is `awsvpc`, the task is allocated an elastic network interface"
//!   (`RegisterTaskDefinition$networkMode`), and `AwsVpcConfiguration$assignPublicIp` is
//!   "whether the task's elastic network interface receives a public IP address" — a property
//!   of that interface's ADDRESSING alone. So the attachment of a task that was PLACED is
//!   driven to `ATTACHED` (one of the values `Attachment$status` lists: "`PRECREATED`,
//!   `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`, `DETACHED`, `DELETED`, and `FAILED`")
//!   and reports the interface's own details there, for every value of `assignPublicIp` and
//!   whatever the placement can reach — and the detaching statuses of that same list come
//!   later, once the task is on its way out.
//!
//! The rows differ along what the rules generalise over: the `assignPublicIp` the placement
//! states (both values of the member, and the member left out so its documented default
//! applies), the networking the task runs with (its own interface, or the networking of the
//! host that runs it, which is no interface at all), and WHY the launch could not be made —
//! a registry that answers the fetch at once, and a placement with no path off its VPC, whose
//! fetch is waited out instead.
//!
//! Every fact a row is read over is created through the OWNING service's API: the repository
//! half through Amazon ECR's, the VPC and subnet of the isolated placement through Amazon
//! EC2's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    ec2, ec2_element, list, ok, register_capacity, string, ACCOUNT, AWSVPC_SUBNET, SIGNED_REGION,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "failedlaunch";

/// `Task$lastStatus` values this suite reads: the two statuses of a task that is COMING UP,
/// the status a stopping task takes, and the terminal one.
const PROVISIONING: &str = "PROVISIONING";
const PENDING: &str = "PENDING";
const DEACTIVATING: &str = "DEACTIVATING";
const STOPPED: &str = "STOPPED";

/// `Task$desiredStatus` of a task that is wanted running, and of one that is on its way out.
const WANTED_RUNNING: &str = "RUNNING";
const WANTED_STOPPED: &str = "STOPPED";

/// `Task$stopCode` of a task Amazon ECS could not launch the containers of at all
/// (`smithy_query(query="shape",shape="TaskStopCode")` -> EssentialContainerExited,
/// InfrastructureHealth, ServiceSchedulerInitiated, SpotInterruption, TaskFailedToStart,
/// TerminationNotice, UserInitiated).
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";

/// `Attachment$type` of the interface an `awsvpc` task is allocated, and two of the
/// `Attachment$details` keys it reports ("for elastic network interfaces, this includes the
/// network interface ID, the MAC address, the subnet ID, and the private IPv4 address").
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";
const NETWORK_INTERFACE_ID: &str = "networkInterfaceId";
const SUBNET_ID: &str = "subnetId";

/// `Attachment$status` of an attachment whose resource is in place, and the statuses of the
/// release that follows — out of the member's own list of valid values.
const ATTACHED: &str = "ATTACHED";
const RELEASE_STATUSES: [&str; 3] = ["DETACHING", "DETACHED", "DELETED"];

/// `Attachment$status` of an attachment whose resource is GONE: the last of that list.
const DELETED: &str = "DELETED";

/// How often a row looks again at the task it placed. Short, because what it watches for is
/// a status the clock materialises and then leaves again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a row keeps looking before it gives up. Generous: every status waited for here is
/// one the CLOCK owes, and a wait ends the instant its condition holds, so the deadline only
/// turns a failure into a failure rather than a hang — it bounds no assertion.
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// A router carrying Amazon ECS, Amazon ECR and Amazon EC2 over ONE shared engine: the
/// registry that ANSWERS the fetch of a reference into this account's registry, and the
/// service that owns the VPC a placement is resolved against. The fixed `awsvpc` subnets the
/// fast rows place into are in the account's Amazon VPC records
/// ([`crate::ecs_wire::seed_awsvpc_subnets`]); the isolated placement builds its own network
/// through the Amazon EC2 API.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    crate::ecs_wire::seed_awsvpc_subnets(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_ecr_amazonec2containerregistry_v20150921::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// An image reference naming a repository of this account's registry in the Region the
/// requests are signed for: `<account>.dkr.ecr.<region>.amazonaws.com/<path>` (Amazon ECR
/// User Guide, the registry URI a pull uses). NOTHING creates that repository, so the registry
/// ANSWERS the fetch of this reference — which is what makes such a launch one that fails the
/// moment it is attempted.
fn absent_repository_image() -> String {
    format!("{ACCOUNT}.dkr.ecr.{SIGNED_REGION}.amazonaws.com/failedlaunch/app:1")
}

/// An image in a PUBLIC container registry, whose registry is no AWS service and so is
/// reachable only over the internet — nothing an isolated placement can reach, whatever
/// address the task is given.
const PUBLIC_IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The task execution role the Fargate revisions below declare: "Fargate requires task
/// definition to have execution role ARN to support ECR images", which is the registration
/// Amazon ECS refuses without one. Nothing here grants it anything — what these rows turn on
/// is the fetch that role makes, not the documents in force on it.
fn execution_role() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/ecs-exec")
}

/// One row of the table: the networking the placement states, and the family it registers.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    /// The family the row's revision is registered under.
    family: &'static str,
    /// `RegisterTaskDefinition$networkMode` the revision declares.
    network_mode: &'static str,
    /// The launch type the placement names.
    launch_type: &'static str,
    /// The `assignPublicIp` the placement states, or `None` where it leaves the member out.
    assign_public_ip: Option<&'static str>,
    /// The image the row's one container runs, which is what decides HOW its fetch fails.
    image: Image,
}

/// Which image a row's container runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Image {
    /// A reference into this account's own Amazon ECR registry for a repository that registry
    /// holds nothing of, which it ANSWERS the fetch of at once.
    AbsentRepository,
    /// A reference into a public registry, which an isolated placement cannot reach at all —
    /// a fetch nothing answers, so the agent waits it out.
    Public,
}

impl Image {
    /// The reference a row's container declares.
    fn reference(self) -> String {
        match self {
            Self::AbsentRepository => absent_repository_image(),
            Self::Public => PUBLIC_IMAGE.to_string(),
        }
    }
}

/// A task whose launch Amazon ECS could not make reports the way OUT it is taking — never a
/// coming-up status — from the instant that failure is recorded, and reaches `STOPPED` with
/// the stop code of a launch that was never made, with the interface it held released.
#[tokio::test]
async fn a_failed_launch_reports_the_way_out_it_takes_and_never_a_coming_up_status() {
    let rows: [Row; 4] = [
        Row {
            case: "an awsvpc task asking for no public address",
            family: "failedlaunch-private",
            network_mode: "awsvpc",
            launch_type: "FARGATE",
            assign_public_ip: Some("DISABLED"),
            image: Image::AbsentRepository,
        },
        Row {
            case: "an awsvpc task asking for a public address",
            family: "failedlaunch-public",
            network_mode: "awsvpc",
            launch_type: "FARGATE",
            assign_public_ip: Some("ENABLED"),
            image: Image::AbsentRepository,
        },
        Row {
            case: "an awsvpc task leaving assignPublicIp to its documented default",
            family: "failedlaunch-default",
            network_mode: "awsvpc",
            launch_type: "FARGATE",
            assign_public_ip: None,
            image: Image::AbsentRepository,
        },
        Row {
            case: "a task sharing the networking of the host that runs it",
            family: "failedlaunch-bridge",
            network_mode: "bridge",
            launch_type: "EC2",
            assign_public_ip: None,
            image: Image::AbsentRepository,
        },
    ];

    for row in rows {
        let case = row.case;
        let router = emulator();
        ok(
            &router,
            "CreateCluster",
            json!({ "clusterName": CLUSTER }),
            case,
        )
        .await;
        // "The EC2 launch type runs your tasks on Amazon EC2 instances registered to your
        // cluster", so such a placement needs capacity; a Fargate one needs none.
        if row.launch_type == "EC2" {
            register_capacity(&router, CLUSTER, case).await;
        }
        given_revision(&router, case, row).await;
        let task_arn = place(&router, case, row, AWSVPC_SUBNET).await;

        // Everything the task reported, in the order it reported it: each read materialises
        // what the clock owes, so the statuses collected here are the statuses a client
        // polling this task is handed.
        let seen = watch_until_stopped(&router, case, &task_arn).await;

        assert!(
            seen.iter()
                .any(|reading| reading.desired_status == WANTED_RUNNING),
            "case {case:?}: the task was placed to RUN, so it is reported wanted running while \
             it comes up, got {seen:?}"
        );
        assert!(
            seen.iter().any(|reading| reading.last_status == DEACTIVATING
                && reading.desired_status == WANTED_STOPPED),
            "case {case:?}: expected the task to report the way out it was taking \
             ({DEACTIVATING}), got {seen:?}"
        );
        assert!(
            !seen.iter().any(|reading| reading.desired_status == WANTED_STOPPED
                && (reading.last_status == PENDING || reading.last_status == PROVISIONING)),
            "case {case:?}: a task on its way out never reports a coming-up status, got \
             {seen:?}"
        );
        // And the record it settles on: the stop of a launch that was never made, with the
        // failure the attempt answered.
        let settled = describe(&router, case, &task_arn).await;
        assert_eq!(
            string(&settled, "lastStatus", case),
            STOPPED,
            "case {case:?}: expected the task to settle {STOPPED}, got {settled}"
        );
        assert_eq!(
            string(&settled, "stopCode", case),
            TASK_FAILED_TO_START,
            "case {case:?}: expected the stop code of a launch that was never made, got \
             {settled}"
        );
        assert!(
            !string(&settled, "stoppedReason", case).is_empty(),
            "case {case:?}: expected the stop to say why the launch could not be made, got \
             {settled}"
        );
        assert!(
            settled["startedAt"].is_null(),
            "case {case:?}: a task that never ran has no startedAt, got {settled}"
        );
        match row.network_mode {
            // The interface such a task was allocated is torn down with it, and the
            // attachment that stood for it keeps naming the interface it HELD.
            "awsvpc" => {
                let attachment = interface_attachment(&settled).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: an awsvpc task carries one interface attachment, got \
                         {settled}"
                    )
                });
                assert_eq!(
                    attachment["status"].as_str(),
                    Some(DELETED),
                    "case {case:?}: expected the interface of a stopped task to be gone, got \
                     {attachment}"
                );
                assert!(
                    detail(&attachment, NETWORK_INTERFACE_ID).is_some(),
                    "case {case:?}: expected the released attachment to keep naming the \
                     interface it held, got {attachment}"
                );
            }
            // A task that shares the networking of its host is allocated none.
            _ => assert!(
                interface_attachment(&settled).is_none(),
                "case {case:?}: a task sharing its host's networking holds no interface \
                 attachment, got {settled}"
            ),
        }
    }
}

/// The interface an `awsvpc` task is allocated is ATTACHED while the task comes up whatever
/// `assignPublicIp` asked for — including a placement whose launch will FAIL because it has
/// no path off its VPC at all, which is what `assignPublicIp` decides for a subnet routed
/// through an internet gateway.
///
/// The two rows are the two values of the member over the same kind of isolated network, run
/// together so neither waits out the other's fetch.
#[tokio::test]
async fn an_awsvpc_tasks_interface_is_attached_whatever_assign_public_ip_asks_for() {
    let (private, public) = ::tokio::join!(
        isolated_placement_reaches_attached("the member asking for no public address", "DISABLED"),
        isolated_placement_reaches_attached("the member asking for a public address", "ENABLED"),
    );
    // Each row ran in an emulator of its own, and each was handed the id of an interface
    // Amazon EC2 holds in the subnet its placement named (asserted per row): what the rule is
    // about is that EACH task was given one and it was attached.
    for (case, interface_id) in [("DISABLED", private), ("ENABLED", public)] {
        assert!(
            !interface_id.is_empty(),
            "case {case:?}: expected the task's attachment to name the interface it runs on, \
             got {interface_id:?}"
        );
    }
}

/// Place one `awsvpc` task with `assign_public_ip` into a subnet with NO route off its VPC,
/// wait for its interface attachment to settle, and assert it settled `ATTACHED` with the
/// interface's own identity on it; answers the interface's id.
async fn isolated_placement_reaches_attached(
    case: &'static str,
    assign_public_ip: &'static str,
) -> String {
    let router = emulator();
    ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        case,
    )
    .await;
    let subnet = isolated_subnet(&router, case).await;
    let row = Row {
        case,
        family: "failedlaunch-isolated",
        network_mode: "awsvpc",
        launch_type: "FARGATE",
        assign_public_ip: Some(assign_public_ip),
        image: Image::Public,
    };
    given_revision(&router, case, row).await;
    let task_arn = place(&router, case, row, &subnet).await;

    // The attachment settles where the clock takes it: `ATTACHED` is where the progression of
    // an interface being attached ends, and a release status is where the wait ends with
    // whatever it found — which is the divergence this row exists to catch.
    let deadline = Instant::now() + POLL_BUDGET;
    let attachment = loop {
        let task = describe(&router, case, &task_arn).await;
        let attachment = interface_attachment(&task).unwrap_or_else(|| {
            panic!("case {case:?}: an awsvpc task carries one interface attachment, got {task}")
        });
        let status = attachment["status"].as_str().unwrap_or_default().to_string();
        if status == ATTACHED || RELEASE_STATUSES.contains(&status.as_str()) || status == "FAILED" {
            break attachment;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the task's interface attachment never settled, last {attachment}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        attachment["status"].as_str(),
        Some(ATTACHED),
        "case {case:?}: expected the interface of a placed task to be {ATTACHED}, got \
         {attachment}"
    );
    assert_eq!(
        detail(&attachment, SUBNET_ID).as_deref(),
        Some(subnet.as_str()),
        "case {case:?}: expected the attachment to name the subnet the placement did, got \
         {attachment}"
    );
    let interface_id = detail(&attachment, NETWORK_INTERFACE_ID).unwrap_or_else(|| {
        panic!("case {case:?}: an attached interface reports its own id, got {attachment}")
    });
    // And that id is an interface Amazon EC2 holds, in the subnet the placement named: the
    // attachment names a resource a client can resolve, not an id of its own.
    let interface = ec2(
        &router,
        "DescribeNetworkInterfaces",
        &[("NetworkInterfaceId.1", interface_id.as_str())],
        case,
    )
    .await;
    assert_eq!(
        ec2_element(&interface, "subnetId", case),
        subnet,
        "case {case:?}: expected Amazon EC2 to hold {interface_id} in {subnet}, got {interface}"
    );
    interface_id
}

/// What one reading of the task reported.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    last_status: String,
    desired_status: String,
}

/// Read the task until it reports `STOPPED`, answering every DISTINCT status pair it reported
/// on the way, in order.
async fn watch_until_stopped(
    router: &MultiServiceRouter,
    case: &str,
    task_arn: &str,
) -> Vec<Reading> {
    let deadline = Instant::now() + POLL_BUDGET;
    let mut seen: Vec<Reading> = Vec::new();
    loop {
        let task = describe(router, case, task_arn).await;
        let reading = Reading {
            last_status: string(&task, "lastStatus", case),
            desired_status: string(&task, "desiredStatus", case),
        };
        let settled = reading.last_status == STOPPED;
        if seen.last() != Some(&reading) {
            seen.push(reading);
        }
        if settled {
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach {STOPPED}, got {seen:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One task, as `DescribeTasks` reports it.
async fn describe(router: &MultiServiceRouter, case: &str, task_arn: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// The one `ElasticNetworkInterface` attachment a task carries, where it carries one.
fn interface_attachment(task: &Value) -> Option<Value> {
    task["attachments"]
        .as_array()?
        .iter()
        .find(|attachment| attachment["type"].as_str() == Some(ELASTIC_NETWORK_INTERFACE))
        .cloned()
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

/// Register the row's revision: one essential container running an image no registry this
/// emulator holds will serve from where the task is placed, Fargate-sized where the row is a
/// Fargate one.
async fn given_revision(router: &MultiServiceRouter, case: &str, row: Row) {
    let mut definition = json!({
        "family": row.family,
        "networkMode": row.network_mode,
        "containerDefinitions": [{
            "name": "app",
            "image": row.image.reference(),
            "memory": 128,
            "essential": true,
            "command": ["sleep", "600"],
        }],
    });
    if row.launch_type == "FARGATE" {
        definition["requiresCompatibilities"] = json!(["FARGATE"]);
        // A documented Fargate task size: 256 CPU units with 512 MiB of memory.
        definition["cpu"] = json!("256");
        definition["memory"] = json!("512");
        definition["executionRoleArn"] = json!(execution_role());
    }
    ok(router, "RegisterTaskDefinition", definition, case).await;
}

/// Place ONE task of the row's family into `subnet` and answer its ARN.
async fn place(router: &MultiServiceRouter, case: &str, row: Row, subnet: &str) -> String {
    let mut request = json!({
        "cluster": CLUSTER,
        "taskDefinition": row.family,
        "launchType": row.launch_type,
        "count": 1,
    });
    if row.network_mode == "awsvpc" {
        let mut configuration = json!({ "subnets": [subnet] });
        if let Some(assign_public_ip) = row.assign_public_ip {
            configuration["assignPublicIp"] = json!(assign_public_ip);
        }
        request["networkConfiguration"] = json!({ "awsvpcConfiguration": configuration });
    }
    let placed = ok(router, "RunTask", request, case).await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
}

/// A subnet with NO route for traffic leaving its VPC, created through Amazon EC2's own API:
/// nothing a public registry is reached over is routable from such a placement, whatever
/// address the task is given.
async fn isolated_subnet(router: &MultiServiceRouter, case: &str) -> String {
    let vpc = ec2_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.97.0.0/16")], case).await,
        "vpcId",
        case,
    );
    ec2_element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.97.0.0/20"),
                ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
            ],
            case,
        )
        .await,
        "subnetId",
        case,
    )
}
