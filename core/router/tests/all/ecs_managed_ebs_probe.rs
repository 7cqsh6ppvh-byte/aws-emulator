// SPDX-License-Identifier: CC0-1.0

//! The PROBE a task's own program makes of the Amazon EBS volume its launch configured at
//! launch, on a Fargate placement whose output is delivered to CloudWatch Logs.
//!
//! RULE: a volume a launch configures at launch is "the configuration for the Amazon EBS volume
//! that Amazon ECS creates and manages on your behalf ... with one volume created for each
//! task" (`TaskManagedEBSVolumeConfiguration`), created and attached while the task is
//! `PROVISIONING` and before its containers run, so a task that carries one SETTLES at
//! `lastStatus` `RUNNING` ("the last known status for the task", `Task$lastStatus`) with that
//! volume `in-use` in Amazon EC2 and one attachment to the task itself, and the program inside
//! the container finds the volume mounted where the revision's `MountPoint$containerPath` put
//! it, with the `filesystemType` the configuration asked for ("the available filesystem types
//! are `ext3`, `ext4`, and `xfs`. If no value is specified, the `xfs` filesystem type is used by
//! default") at the `sizeInGiB` it asked for — and what the program writes through that mount is
//! what it reads back. Everything it printed reaches the `awslogs` stream the log
//! configuration's `awslogs-stream-prefix` names, which is where a client reads it.
//!
//! Which matters because this is the whole of what a client that gives a task a volume can
//! observe: the task settling, the volume existing and being attached, and the task's own
//! program finding the storage it was promised. A flow that never settles leaves a polling
//! client — a deploy script, an IaC provider, an operator — with no answer about any of it.
//!
//! This suite lives beside the router because the three services have to agree: Amazon ECS
//! places the task, Amazon EC2 owns the volume and the subnet (and the internet gateway route
//! that lets the container image be fetched), CloudWatch Logs holds the stream the container's
//! output is delivered to, and IAM holds the roles the launch names — all four mounted on ONE
//! shared engine, as the production router mounts them.
//!
//! The rows differ along what the rule generalises over: the `filesystemType` the configuration
//! names (`ext4`, and none at all, which is the documented default) and the SIZE of the volume
//! behind the mount.
//!
//! Sources: `smithy_query(query="shape", shape="com.amazonaws.ecs#TaskManagedEBSVolumeConfiguration")`,
//! `smithy_query(query="doc", shape="com.amazonaws.ecs#Volume", member="configuredAtLaunch")`,
//! `smithy_query(query="doc", shape="com.amazonaws.ecs#Task", member="lastStatus")` and
//! `smithy_query(query="shape", shape="com.amazonaws.ec2#VolumeAttachment")`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The zone the one subnet below is in, which is where every volume is created.
const ZONE: &str = "us-west-2a";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The cluster every launch below runs in, and the one container of every revision.
const CLUSTER: &str = "ebsprobe";
const CONTAINER: &str = "app";

/// The image every container starts from: one held in a public registry, which is why the
/// subnet below is routed to an internet gateway.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The log group every container's output is delivered to, and the stream prefix its log
/// configuration names — so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/ebsprobe";
const STREAM_PREFIX: &str = "ecs";

/// The roles the flow names: the task execution role Amazon ECS acts as to deliver the
/// container's output, and the infrastructure role the volume configuration associates with the
/// volume (`TaskManagedEBSVolumeConfiguration$roleArn`).
const EXECUTION_ROLE_NAME: &str = "ecsProbeExecutionRole";
const INFRASTRUCTURE_ROLE_NAME: &str = "ecsProbeInfrastructureRole";
const ACCOUNT: &str = "000000000000";

/// The trust policy of a role Amazon ECS assumes for a task, and the one of the infrastructure
/// role it assumes to manage the volume.
const TRUST_ECS_TASKS: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ecs-tasks.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;
const TRUST_ECS: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ecs.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// What the execution role is granted, which is what the `awslogs` driver needs to deliver the
/// container's output.
const LOGS_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["logs:CreateLogStream","logs:PutLogEvents"],"Resource":"*"}]}"#;

/// The volume the revisions declare `configuredAtLaunch`, and where the container mounts it.
const VOLUME: &str = "ebs";
const MOUNT_PATH: &str = "/data";

/// What the program writes through its mount and reads back, which is what proves the mount is
/// the filesystem it really works over.
const MARKER: &str = "written-through-the-mount";

/// The markers the program writes around each section of its output, and the last line it
/// writes — which is what makes the lines before it the whole of what it wrote.
const MOUNTS_BEGIN: &str = "BEGIN-MOUNT";
const MOUNTS_END: &str = "END-MOUNT";
const READY: &str = "READY";

/// How many 1024-byte blocks one gibibyte is, which is the unit `sizeInGiB` is stated in and the
/// unit `df -k` counts in. Spelled out here rather than imported, so a wrong figure in the
/// implementation cannot make a row pass.
const BLOCKS_PER_GIB: u64 = 1024 * 1024;

/// `Attachment$type` of the volume a launch configured at launch, and the status an attachment
/// whose resource is in place reports.
const EBS_ATTACHMENT_TYPE: &str = "AmazonElasticBlockStorage";
const ATTACHED: &str = "ATTACHED";

/// The `lastStatus` a task reports once it is up.
const RUNNING: &str = "RUNNING";

/// The `VolumeState` of a volume something holds, and the `VolumeAttachmentState` of an
/// attachment that is in place.
const VOLUME_IN_USE: &str = "in-use";
const ATTACHMENT_ATTACHED: &str = "attached";

/// How often a poll looks again at the condition it waits on, and how long it keeps looking. The
/// deadline is generous on purpose: it is only here so output that never arrives fails the row
/// instead of hanging it, and nothing below asserts on how long anything took.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(120);

/// One emulator carrying Amazon EC2, IAM, CloudWatch Logs and Amazon ECS over ONE shared
/// engine, as the production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request here; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form-encoded query call, answered with its HTTP status and its body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// One ec2Query action that must succeed, as its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, text) = query(router, "ec2", EC2_API_VERSION, action, params).await;
    assert_eq!(
        status, 200,
        "EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// One IAM action that must succeed.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) {
    let (status, text) = query(router, "iam", IAM_API_VERSION, action, params).await;
    assert_eq!(
        status, 200,
        "IAM {action} must succeed, got {status} with {text}"
    );
}

/// One awsJson1_1 call, answered with its HTTP status and the parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    body: Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that must answer 200, as its body.
async fn ecs_ok(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = json_call(
        router,
        "ecs",
        &format!("AmazonEC2ContainerServiceV20141113.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One CloudWatch Logs call, answered with the status and the parsed body: a stream nothing has
/// been delivered to yet is answered a refusal a poll treats as "nothing yet".
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    json_call(router, "logs", &format!("Logs_20140328.{operation}"), body).await
}

/// The subnet every launch places its task in: one of a VPC routed to an internet gateway, so
/// the container image can be fetched from where the task is placed.
async fn routed_subnet(router: &MultiServiceRouter) -> String {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.92.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.92.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        )
        .await,
        "subnetId",
    );
    // "To use an internet gateway, your subnet's route table must contain a route that directs
    // internet-bound traffic to the internet gateway" (Amazon VPC User Guide).
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", vpc.as_str())]).await,
        "routeTableId",
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", table.as_str()),
            ("SubnetId", subnet.as_str()),
        ],
    )
    .await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway.as_str()),
        ],
    )
    .await;
    subnet
}

/// The two roles the launch names, made the way a client makes them, and the grant the
/// execution role needs to deliver the container's output.
async fn seed_roles(router: &MultiServiceRouter) {
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE_NAME),
            ("AssumeRolePolicyDocument", TRUST_ECS_TASKS),
        ],
    )
    .await;
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE_NAME),
            ("PolicyName", "deliverTheContainersOutput"),
            ("PolicyDocument", LOGS_POLICY),
        ],
    )
    .await;
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", INFRASTRUCTURE_ROLE_NAME),
            ("AssumeRolePolicyDocument", TRUST_ECS),
        ],
    )
    .await;
}

/// The program one row's container runs: it writes out the mount table the kernel publishes,
/// asks for the space on the filesystem its mount point is on, writes a file through the mount
/// and reads it back, says it is ready and then stays up.
fn program() -> String {
    format!(
        "echo {MOUNTS_BEGIN}; cat /proc/mounts; echo {MOUNTS_END}; \
         echo DF=$(df -k {MOUNT_PATH} | tail -1); \
         echo {MARKER} > {MOUNT_PATH}/probe.txt; \
         echo READ=$(cat {MOUNT_PATH}/probe.txt); \
         echo {READY}; while true; do sleep 1; done"
    )
}

/// One row: what the configuration asks for, and what the guest must then find.
struct Row {
    case: &'static str,
    /// The revision the row runs.
    family: &'static str,
    /// `TaskManagedEBSVolumeConfiguration$filesystemType`, as the launch writes it — `None` for
    /// a launch that names none.
    filesystem_type: Option<&'static str>,
    /// The type the mount is then formatted with, which is the documented default for a launch
    /// that named none.
    formatted_as: &'static str,
    /// `TaskManagedEBSVolumeConfiguration$sizeInGiB`.
    size_in_gib: u64,
}

const ROWS: &[Row] = &[
    Row {
        case: "an ext4 volume of a few gibibytes",
        family: "ebsprobeext4",
        filesystem_type: Some("ext4"),
        formatted_as: "ext4",
        size_in_gib: 4,
    },
    Row {
        // "If no value is specified, the `xfs` filesystem type is used by default."
        case: "a volume whose configuration names no filesystem type",
        family: "ebsprobedefault",
        filesystem_type: None,
        formatted_as: "xfs",
        size_in_gib: 1,
    },
];

/// Register one row's revision: the volume the LAUNCH configures, the container that mounts it,
/// the program above and the `awslogs` configuration its output is delivered through.
async fn register(router: &MultiServiceRouter, row: &Row) {
    ecs_ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/{EXECUTION_ROLE_NAME}"),
            "runtimePlatform": { "operatingSystemFamily": "LINUX", "cpuArchitecture": "X86_64" },
            "volumes": [{ "name": VOLUME, "configuredAtLaunch": true }],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "command": ["sh", "-c", program()],
                "mountPoints": [{
                    "sourceVolume": VOLUME,
                    "containerPath": MOUNT_PATH,
                    "readOnly": false,
                }],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
        row.case,
    )
    .await;
}

/// `RunTask` one task of `row`, carrying the volume configuration it names, and answer its ARN.
async fn run_task(router: &MultiServiceRouter, row: &Row, subnet: &str) -> String {
    let mut managed = json!({
        "roleArn": format!("arn:aws:iam::{ACCOUNT}:role/{INFRASTRUCTURE_ROLE_NAME}"),
        "sizeInGiB": row.size_in_gib,
        "volumeType": "gp3",
    });
    if let Some(filesystem_type) = row.filesystem_type {
        managed["filesystemType"] = json!(filesystem_type);
    }
    let launched = ecs_ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": { "awsvpcConfiguration": {
                "subnets": [subnet],
                "assignPublicIp": "ENABLED",
            } },
            "volumeConfigurations": [{ "name": VOLUME, "managedEBSVolume": managed }],
        }),
        row.case,
    )
    .await;
    launched["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a task ARN, got {launched}", row.case))
        .to_string()
}

/// Look at the task behind `arn` until its `lastStatus` is `RUNNING`, and answer that view —
/// waiting for the CONDITION, not for a span.
async fn running_task(router: &MultiServiceRouter, arn: &str, case: &str) -> Value {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let read = ecs_ok(
            router,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [arn] }),
            case,
        )
        .await;
        let task = read["tasks"][0].clone();
        if task["lastStatus"].as_str() == Some(RUNNING) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task to reach {RUNNING}, got {task}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `AmazonElasticBlockStorage` attachment of one task view.
fn ebs_attachment(task: &Value) -> Value {
    task["attachments"]
        .as_array()
        .and_then(|attachments| {
            attachments
                .iter()
                .find(|attachment| attachment["type"].as_str() == Some(EBS_ATTACHMENT_TYPE))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// The value the attachment's `details` entry named `name` carries.
fn detail(attachment: &Value, name: &str) -> Option<String> {
    attachment["details"].as_array().and_then(|details| {
        details
            .iter()
            .find(|detail| detail["name"].as_str() == Some(name))
            .and_then(|detail| detail["value"].as_str().map(str::to_string))
    })
}

/// The lines the container of the task `arn` wrote, read again until it says it is ready.
async fn written_lines(router: &MultiServiceRouter, arn: &str, case: &str) -> Vec<String> {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
    let stream = format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}");
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let (status, body) = logs(
            router,
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream,
                "startFromHead": true,
            }),
        )
        .await;
        let lines: Vec<String> = if status == 200 {
            body["events"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        } else {
            Vec::new()
        };
        if lines.iter().any(|line| line == READY) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container's program to write {READY} in {stream}, got \
             {lines:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The lines between `begin` and `end` in what the program wrote — one section of its output.
fn section(lines: &[String], begin: &str, end: &str, case: &str) -> Vec<String> {
    let from = lines
        .iter()
        .position(|line| line == begin)
        .unwrap_or_else(|| panic!("case {case:?}: expected the {begin} marker, got {lines:?}"));
    let to = lines
        .iter()
        .position(|line| line == end)
        .unwrap_or_else(|| panic!("case {case:?}: expected the {end} marker, got {lines:?}"));
    lines[from + 1..to].to_vec()
}

/// The value the program wrote for `name`, and `None` for a name it wrote none for.
fn value_of(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// RULE: a Fargate task carrying a managed Amazon EBS volume settles RUNNING with that volume
/// `in-use` and attached to it, and the program inside its container finds the volume mounted
/// where the revision declared it, with the filesystem type and the size the configuration asked
/// for — all of it readable through the stream the log configuration names.
#[tokio::test]
async fn a_managed_ebs_task_settles_running_and_its_guest_probes_the_volume() {
    let router = emulator();
    let subnet = routed_subnet(&router).await;
    seed_roles(&router).await;
    let (status, body) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateLogGroup must succeed, got {status} with {body}"
    );
    ecs_ok(
        &router,
        "CreateCluster",
        json!({ "clusterName": CLUSTER }),
        "setup",
    )
    .await;

    // Every row's task is launched FIRST and read afterwards: the runs happen in parallel in the
    // one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for row in ROWS {
        register(&router, row).await;
        launched.push((row, run_task(&router, row, &subnet).await));
    }

    for (row, arn) in &launched {
        let case = row.case;
        let task = running_task(&router, arn, case).await;
        let attachment = ebs_attachment(&task);
        assert_eq!(
            attachment["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: expected the volume attachment in place, got {task}"
        );
        let volume_id = detail(&attachment, "volumeId").unwrap_or_default();
        assert!(
            volume_id.starts_with("vol-"),
            "case {case:?}: expected the attachment to name the volume Amazon EC2 minted, got \
             {attachment}"
        );

        // The volume the account holds for it: of the size the configuration asked for, in use,
        // with one attachment — to the task itself.
        let held = ec2(&router, "DescribeVolumes", &[("VolumeId.1", &volume_id)]).await;
        assert_eq!(
            elements(&held, "size").into_iter().next(),
            Some(row.size_in_gib.to_string()),
            "case {case:?}: expected a volume of {} GiB, got {held}",
            row.size_in_gib
        );
        assert!(
            elements(&held, "status").contains(&VOLUME_IN_USE.to_string()),
            "case {case:?}: expected the volume in use, got {held}"
        );
        assert_eq!(
            elements(&held, "associatedResource"),
            vec![arn.clone()],
            "case {case:?}: expected one attachment, to the task itself, got {held}"
        );
        assert!(
            elements(&held, "status").contains(&ATTACHMENT_ATTACHED.to_string()),
            "case {case:?}: expected that attachment in place, got {held}"
        );

        // And what the guest found: exactly one mount at the declared path, of the filesystem
        // type and the capacity the configuration asked for, and the bytes it wrote through that
        // mount read back.
        let lines = written_lines(&router, arn, case).await;
        let mounts = section(&lines, MOUNTS_BEGIN, MOUNTS_END, case);
        let declared: Vec<&String> = mounts
            .iter()
            .filter(|written| written.split_whitespace().nth(1) == Some(MOUNT_PATH))
            .collect();
        assert_eq!(
            declared.len(),
            1,
            "case {case:?}: expected exactly one mount at {MOUNT_PATH}, got {mounts:?}"
        );
        assert_eq!(
            declared[0].split_whitespace().nth(2),
            Some(row.formatted_as),
            "case {case:?}: expected the filesystem type the configuration asked for, got {:?}",
            declared[0]
        );
        let reported = value_of(&lines, "DF").unwrap_or_default();
        let blocks: u64 = reported
            .split_whitespace()
            .nth(1)
            .and_then(|size| size.parse().ok())
            .unwrap_or_else(|| panic!("case {case:?}: expected a block count, got {reported:?}"));
        let capacity = row.size_in_gib * BLOCKS_PER_GIB;
        assert!(
            blocks < capacity && blocks > capacity - capacity / 4,
            "case {case:?}: expected a little under {capacity} blocks of space, got {blocks} in \
             {reported:?}"
        );
        let read_back = value_of(&lines, "READ");
        assert_eq!(
            read_back.as_deref(),
            Some(MARKER),
            "case {case:?}: expected the bytes written through the mount back, got {read_back:?}"
        );
    }
}
